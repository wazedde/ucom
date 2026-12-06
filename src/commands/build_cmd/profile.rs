//! Build profiles for batch builds: the profile that --profile names, and a profile left active
//! in the project, which --force deactivates in a Unity run of its own.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, bail};

use super::build_log::unity_failure;
use super::progress::{BuildIn, LogView};
use crate::cli::Verbosity;
use crate::commands::project_setup::ProjectSetup;
use crate::commands::unity_command_builder::{UnityCommandBuilder, print_command_if_verbose};
use crate::style_definitions::Tone;
use crate::unity::ProjectPath;
use crate::unity::active_build_settings::ActiveBuildSettings;
use crate::unity::build_profile::{BuildProfile, find_build_profiles, resolve_build_profile};
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::remove_old_log_file;
use crate::utils::spawn_cmd::{CommandError, wait_with_log};
use crate::utils::status_line::print_status;
use crate::utils::warn_non_fatal;

/// The method of the builder script (`UnityBuilder.cs`) that deactivates the active build profile.
const DEACTIVATE_FUNCTION: &str = "Ucom.UnityBuilder.DeactivateBuildProfile";

/// The build profile that `value` (`--profile`) names.
pub(super) fn requested_profile(setup: &ProjectSetup, value: &str) -> anyhow::Result<BuildProfile> {
    let Some(profiles) = setup.project.build_profiles(setup.unity_version) else {
        bail!(
            "Build profiles need Unity 6 or newer; the project uses Unity {}",
            setup.unity_version
        );
    };
    resolve_build_profile(&profiles, &setup.project, value).cloned()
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

/// The build profile still active in the project, if there is one. Before Unity 6 there are no
/// build profiles, so nothing is read. If the project's build settings cannot be read, warns and
/// returns `None`.
pub(super) fn leftover_profile(setup: &ProjectSetup) -> Option<ActiveProfile> {
    if !setup.unity_version.supports_build_profiles() {
        return None;
    }
    let settings = ActiveBuildSettings::read(&setup.project).unwrap_or_else(|e| {
        warn_non_fatal!("{e:#}; not checked whether a build profile is active");
        None
    })?;
    let guid = settings.build_profile?;
    let profile = find_build_profiles(&setup.project)
        .into_iter()
        .find(|p| p.guid.as_deref() == Some(guid.as_str()));
    Some(ActiveProfile { profile, guid })
}

/// The error for a build without --profile and without --force while `active` is active.
pub(super) fn leftover_profile_error(active: &ActiveProfile) -> anyhow::Error {
    anyhow!(
        "The build profile {active} is still active in the project, so it would decide the \
         build's platform and scripting defines. Build with --profile, or add --force to \
         deactivate it first."
    )
}

/// The log of the Unity run that deactivates a build profile.
fn deactivate_log_path(project: &ProjectPath) -> PathBuf {
    project.join("Logs").join("ucom-deactivate-profile.log")
}

/// The command that starts Unity in batch mode to deactivate the active build profile. Needs the
/// builder script in the project.
pub(super) fn deactivate_command(project: &ProjectPath, editor_exe: &Path) -> Command {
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
/// Deactivating changes the scripting defines, so the scripts compile again; the build then needs
/// a Unity run of its own, with editor code compiled without the profile.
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
