use crate::cli_open::OpenArguments;
use crate::commands::build_profiles::{
    checked_profile_to_deactivate, deactivate_with_injected_script, print_deactivation,
    profile_suffix, requested_profile,
};
use crate::commands::project_setup::ProjectSetup;
use crate::commands::release_issue::report_version_issues;
use crate::commands::unity_command_builder::{UnityCommandBuilder, execute_unity_command};
use crate::unity::VersionPattern;
use crate::unity::editor_modules::ensure_platform_installed;
use crate::unity::installations::Installations;
use crate::utils::fail_unless_dry_run;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::build_command_line;

/// Opens the given Unity project in the Unity Editor.
pub fn open_project(arguments: OpenArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    let setup = ProjectSetup::new(&arguments.project.dir)?;
    let project = &setup.project;
    let project_unity_version = setup.unity_version;

    let open_unity_version = match &arguments.upgrade_version {
        // If a specific version is given, use that.
        Some(Some(pattern)) => Installations::latest_installed_version(Some(pattern)),
        // Otherwise, use the latest version in the project's `major.minor` series.
        Some(None) => Installations::latest_installed_version(Some(&VersionPattern::series_of(
            project_unity_version,
        ))),
        // Otherwise, use the current version.
        None => Ok(project_unity_version),
    }?;

    let editor_exe = open_unity_version.editor_executable_path()?;

    project.ensure_assets_directory_exists()?;

    let profile = arguments
        .profile
        .as_deref()
        .map(|value| requested_profile(project, open_unity_version, value))
        .transpose()?;
    let target = match &profile {
        Some(profile) => profile.build_target.platform(),
        None => arguments.target,
    };
    if let Some(target) = target {
        fail_unless_dry_run(
            arguments.dry_run,
            ensure_platform_installed(
                open_unity_version,
                target,
                profile.as_ref(),
                "open the project for",
            ),
        )?;
    }

    // Without --target the project opens as it is, with the profile that is active, if any.
    // (--profile and --target conflict.)
    let deactivation = if arguments.target.is_some() {
        checked_profile_to_deactivate(&setup, None, arguments.force, arguments.dry_run)?
    } else {
        None
    };
    // Deactivated with the project's own Unity version, before an upgrade; if that is no longer
    // installed, with the version that opens the project, which then upgrades it already.
    let deactivate_exe = setup
        .editor_executable()
        .unwrap_or_else(|_| editor_exe.clone());

    // Build the command to execute.
    let mut builder = UnityCommandBuilder::new(editor_exe)
        .with_project_path(project.to_path_buf())
        .quit(arguments.quit)
        .add_args(arguments.args.unwrap_or_default());

    if let Some(profile) = &profile {
        builder = builder.with_build_profile(&profile.path);
    } else if let Some(target) = arguments.target {
        builder = builder.with_build_target(target);
    }

    let cmd = builder.build();

    if arguments.dry_run {
        print_deactivation(deactivation.as_ref(), project, &deactivate_exe);
        println!("{}", build_command_line(&cmd));
        return Ok(());
    }

    if let Some(active) = deactivation {
        deactivate_with_injected_script(project, &deactivate_exe, &active, verbosity)?;
    }

    if !verbosity.is_quiet() {
        println!(
            "Open Unity {v} project in: {p}{profile}",
            v = open_unity_version,
            p = project.normalized_display(),
            profile = profile_suffix(profile.as_ref())
        );
        report_version_issues(open_unity_version);
    }

    execute_unity_command(cmd, arguments.wait, verbosity)
}
