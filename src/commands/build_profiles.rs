//! Build profiles for the commands that start Unity: the profile that --profile names, and a
//! profile left active in the project, which --force deactivates in a Unity run of its own.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail};

use crate::cli::Verbosity;
use crate::cli_build::InjectAction;
use crate::commands::build_cmd::inject_build_script;
use crate::commands::build_cmd::{BuildIn, LogView, unity_failure};
use crate::commands::builder_script::ensure_builder_usable;
use crate::commands::project_setup::ProjectSetup;
use crate::commands::unity_command_builder::{UnityCommandBuilder, print_command_if_verbose};
use crate::style_definitions::Tone;
use crate::unity::active_build_settings::ActiveBuildSettings;
use crate::unity::build_profile::{BuildProfile, find_build_profiles, resolve_build_profile};
use crate::unity::find_unity_editor_process;
use crate::unity::{ProjectPath, Version};
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::{CommandError, build_command_line, wait_with_log};
use crate::utils::status_line::print_status;
use crate::utils::warn_non_fatal;
use crate::utils::{fail_unless_dry_run, remove_old_log_file};

/// The method of the builder script (`UnityBuilder.cs`) that deactivates the active build profile.
const DEACTIVATE_FUNCTION: &str = "Ucom.UnityBuilder.DeactivateBuildProfile";

/// The build profile that `value` (`--profile`) names, for a project that runs in Unity
/// `version`.
pub(super) fn requested_profile(
    project: &ProjectPath,
    version: Version,
    value: &str,
) -> anyhow::Result<BuildProfile> {
    let Some(profiles) = project.build_profiles(version) else {
        bail!("Build profiles need Unity 6 or newer, not Unity {version}");
    };
    resolve_build_profile(&profiles, project, value).cloned()
}

/// A build profile that is active in the project.
pub(super) struct ActiveProfile {
    /// The profile, if it is in the project's `Assets`.
    profile: Option<BuildProfile>,
    guid: String,
}

impl fmt::Display for ActiveProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.profile {
            Some(p) => write!(f, "'{}' ({})", p.name, p.path),
            None => write!(f, "with GUID {} (not found in Assets)", self.guid),
        }
    }
}

impl ActiveProfile {
    /// The active profile with `guid`, looked up in the project's `Assets`.
    fn find(project: &ProjectPath, guid: String) -> Self {
        let profile = find_build_profiles(project)
            .into_iter()
            .find(|p| p.guid.as_deref() == Some(guid.as_str()));
        Self { profile, guid }
    }
}

/// The project's active build settings, or `None` if they are unknown. Before Unity 6 there are no
/// build profiles, so nothing is read. If the settings cannot be read, warns.
fn active_settings(setup: &ProjectSetup) -> Option<ActiveBuildSettings> {
    if !setup.unity_version.supports_build_profiles() {
        return None;
    }
    ActiveBuildSettings::read(&setup.project).unwrap_or_else(|e| {
        warn_non_fatal!("{e:#}; not checked whether a build profile is active");
        None
    })
}

/// The error for a build profile still active in a command without --profile.
fn still_active(active: &ActiveProfile) -> anyhow::Error {
    anyhow!(
        "The build profile {active} is still active in the project, so it would decide the \
         platform and scripting defines. Use --profile, or add --force to deactivate it first."
    )
}

/// The leftover profile rule: a command without --profile (`requested`) must not run with a
/// build profile that is still active in the project, since that profile would decide its
/// platform and scripting defines. Returns the profile to deactivate first with `force`; without
/// it an error. With --profile there is nothing to deactivate: `-activeBuildProfile` replaces the
/// active one.
pub(super) fn profile_to_deactivate(
    setup: &ProjectSetup,
    requested: Option<&BuildProfile>,
    force: bool,
) -> anyhow::Result<Option<ActiveProfile>> {
    if requested.is_some() {
        return Ok(None);
    }
    let leftover = active_settings(setup)
        .and_then(|s| s.build_profile)
        .map(|guid| ActiveProfile::find(&setup.project, guid));
    match leftover {
        Some(active) if !force => Err(still_active(&active)),
        leftover => Ok(leftover),
    }
}

/// The build profile rules for a build in the open Unity editor, which switches profiles itself
/// with `force`: without it, the active profile must be the requested one (`requested`), or
/// none without --profile. Nothing is refused if the active profile is unknown.
pub(super) fn ensure_open_editor_profile(
    setup: &ProjectSetup,
    requested: Option<&BuildProfile>,
    force: bool,
) -> anyhow::Result<()> {
    if force {
        return Ok(());
    }
    let Some(settings) = active_settings(setup) else {
        return Ok(());
    };
    // Only an error needs the active profile's name, and so the walk through Assets.
    match (requested, settings.build_profile) {
        (None, None) => Ok(()),
        (Some(p), Some(guid)) if p.guid.as_deref() == Some(guid.as_str()) => Ok(()),
        (None, Some(guid)) => Err(still_active(&ActiveProfile::find(&setup.project, guid))),
        (Some(p), active) => bail!(
            "The open Unity editor has {}, not '{}'. Add --force to switch to it.",
            active.map_or_else(
                || "no build profile active".to_owned(),
                |guid| format!(
                    "the build profile {} active",
                    ActiveProfile::find(&setup.project, guid)
                )
            ),
            p.name
        ),
    }
}

/// The leftover profile rule ([`profile_to_deactivate`]) for a command that deactivates with
/// [`deactivate_with_injected_script`], including the checks that this is possible
/// ([`ensure_deactivation_possible`]). In a dry run, which still shows what would be run, errors
/// are only warnings.
pub(super) fn checked_profile_to_deactivate(
    setup: &ProjectSetup,
    requested: Option<&BuildProfile>,
    force: bool,
    dry_run: bool,
) -> anyhow::Result<Option<ActiveProfile>> {
    let deactivation =
        fail_unless_dry_run(dry_run, profile_to_deactivate(setup, requested, force))?;
    if deactivation.is_some() {
        fail_unless_dry_run(dry_run, ensure_deactivation_possible(setup))?;
    }
    Ok(deactivation)
}

/// Returns an error if ucom cannot deactivate a build profile in a Unity run of its own: the
/// project is open in the Unity editor, or the builder script that does it cannot be used. (A
/// build checks the builder script itself, and builds in an open editor instead.)
fn ensure_deactivation_possible(setup: &ProjectSetup) -> anyhow::Result<()> {
    if find_unity_editor_process(&setup.project).is_some() {
        bail!(
            "The project is open in the Unity editor, so ucom cannot deactivate the build profile \
             in a Unity run of its own. Close the editor, or deactivate the profile in its Build \
             Profiles window."
        );
    }
    ensure_builder_usable(setup.unity_version, &setup.project)
}

/// For a dry run: prints the command line of the Unity run that deactivates `deactivation`, if
/// there is one.
pub(super) fn print_deactivation(
    deactivation: Option<&ActiveProfile>,
    project: &ProjectPath,
    editor_exe: &Path,
) {
    if deactivation.is_some() {
        println!(
            "{}",
            build_command_line(&deactivate_command(project, editor_exe))
        );
    }
}

/// The end of a line that announces a command run with `profile`: `, build profile 'name'`, or
/// nothing.
pub(super) fn profile_suffix(profile: Option<&BuildProfile>) -> String {
    profile
        .map(|p| format!(", build profile '{}'", p.name))
        .unwrap_or_default()
}

/// Deactivates `active` ([`deactivate`]), with the builder script added to the project for that
/// run only if it does not have it.
pub(super) fn deactivate_with_injected_script(
    project: &ProjectPath,
    editor_exe: &Path,
    active: &ActiveProfile,
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    let _script = inject_build_script(project, InjectAction::Auto, verbosity)?;
    deactivate(project, editor_exe, active, verbosity)
}

/// The log of the Unity run that deactivates a build profile.
fn deactivate_log_path(project: &ProjectPath) -> PathBuf {
    project.join("Logs").join("ucom-deactivate-profile.log")
}

/// The command that starts Unity in batch mode to deactivate the active build profile. Needs the
/// builder script in the project.
fn deactivate_command(project: &ProjectPath, editor_exe: &Path) -> Command {
    UnityCommandBuilder::new(editor_exe.to_path_buf())
        .with_project_path(project.to_path_buf())
        .with_log_file(deactivate_log_path(project))
        .batch_mode(true)
        .quit(true)
        .add_arg("-executeMethod")
        .add_arg(DEACTIVATE_FUNCTION)
        .build()
}

/// Runs Unity to deactivate `active` ([`deactivate_command`]), and checks that it is no longer
/// active.
///
/// Deactivating changes the scripting defines, so the scripts compile again; the command that
/// follows (a build or a test run) then needs a Unity run of its own, with code compiled without
/// the profile.
pub(super) fn deactivate(
    project: &ProjectPath,
    editor_exe: &Path,
    active: &ActiveProfile,
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    let command = deactivate_command(project, editor_exe);
    print_command_if_verbose(&command, verbosity);
    if !verbosity.is_quiet() {
        print_status(
            Tone::Info,
            "Deactivating",
            format_args!("build profile {active}"),
        );
    }
    let log = deactivate_log_path(project);
    remove_old_log_file(&log)?;

    let mut view = LogView::new(verbosity, BuildIn::Batch);
    let ran = wait_with_log(command, &log, &mut view);
    let summary = view.finish();
    match ran {
        Ok(()) => {}
        Err(e @ CommandError::Cancelled) => return Err(e.into()),
        Err(e) => {
            let cause = unity_failure(&log, summary.as_ref(), || e.into());
            return Err(cause.context(format!(
                "Could not deactivate the build profile {active}; see {}",
                log.normalized_display()
            )));
        }
    }

    match ActiveBuildSettings::read(project) {
        Ok(Some(settings)) if settings.build_profile.is_some() => bail!(
            "Unity did not deactivate the build profile {active}; see {}",
            log.normalized_display()
        ),
        _ => Ok(()),
    }
}
