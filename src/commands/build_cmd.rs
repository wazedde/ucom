mod build_log;
mod editor;
mod plan;
mod progress;
mod result;
mod script;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, anyhow, bail};
use uuid::Uuid;

use crate::cli_build::{BuildArguments, BuildMode, InjectAction};
use crate::commands::builder_script::{ensure_builder_installed, ensure_builder_usable};
use crate::commands::project_setup::ProjectSetup;
use crate::commands::release_issue::report_version_issues;
use crate::commands::unity_command_builder::print_command_if_verbose;
use crate::style_definitions::Tone;
use crate::unity::editor_modules::{EditorModules, hub_name, module_name};
use crate::unity::editor_process::comparable_path;
use crate::unity::find_unity_editor_process;
use crate::utils::cancel;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::{
    CommandError, OnCancel, UnityProcess, build_command_line, follow_log_while, from_start,
};
use crate::utils::status_line::print_status;
use crate::utils::{fail_unless_dry_run, warn_non_fatal};

use crate::commands::build_profiles::{
    deactivate, ensure_open_editor_profile, print_deactivation, profile_suffix,
    profile_to_deactivate, requested_profile,
};
use crate::utils::remove_old_log_file;
use editor::build_via_editor;
use plan::BuildPlan;

// Shared with the other commands that start Unity.
pub(super) use build_log::unity_failure;
pub(super) use progress::{BuildIn, LogView};
use result::{BuildResult, PollIntervals, Waited, report_build_result, wait_for_result};
pub(super) use script::inject_build_script;

/// Runs the build command.
pub fn build_project(arguments: &BuildArguments) -> anyhow::Result<()> {
    let start_time = Instant::now();
    let setup = ProjectSetup::new(&arguments.project.dir)?;
    let profile = arguments
        .profile
        .as_deref()
        .map(|value| requested_profile(&setup.project, setup.unity_version, value))
        .transpose()?;
    let plan = BuildPlan::new(arguments, &setup.project, profile)?;
    let verbosity = plan.verbosity;
    fail_unless_dry_run(plan.args.dry_run, ensure_platform_installed(&plan, &setup))?;

    let editor_pid = find_unity_editor_process(&setup.project);
    if editor_pid.is_some() {
        plan.ensure_open_editor_allows_mode()?;
        fail_unless_dry_run(
            plan.args.dry_run,
            ensure_open_editor_profile(&setup, plan.profile.as_ref(), plan.args.force),
        )?;
    }

    // Every build runs the builder script. A dry run still shows what would be run.
    let builder_usable = ensure_builder_usable(setup.unity_version, &setup.project)
        .and_then(|()| ensure_builder_installed_if_needed(&plan, &setup, editor_pid.is_some()));
    fail_unless_dry_run(plan.args.dry_run, builder_usable)?;

    // If the project is open in the Unity editor, build there via IPC.
    if let Some(editor_pid) = editor_pid {
        return build_via_editor(&plan, &setup, editor_pid, start_time);
    }

    // Otherwise, build in a new Unity process. The builder script writes the build's result to a
    // file outside the project: Unity removes the project's Temp folder when it quits.
    let editor_path = setup.editor_executable()?;
    let result_file = std::env::temp_dir().join(format!("ucom-build-{}.json", Uuid::new_v4()));
    let build_command = plan.batch_command(&setup.project, &editor_path, &result_file);

    let deactivation = fail_unless_dry_run(
        plan.args.dry_run,
        profile_to_deactivate(&setup, plan.profile.as_ref(), plan.args.force),
    )?;

    if plan.args.dry_run {
        print_deactivation(deactivation.as_ref(), &setup.project, &editor_path);
        println!("{}", build_command_line(&build_command));
        return Ok(());
    }

    // Removes a temporary build script when dropped, including on Ctrl+C and early returns.
    let injected_script = inject_build_script(&setup.project, plan.args.inject, verbosity)?;
    if let Some(active) = deactivation {
        deactivate(&setup.project, &editor_path, &active, verbosity)?;
    }

    print_command_if_verbose(&build_command, verbosity);
    announce_build("Building", &plan, &setup);

    remove_old_log_file(&plan.log_path)?;
    let copies_log = plan.unity_log_path != plan.log_path;
    if copies_log {
        start_new_editor_log(&plan.unity_log_path)?;
    }

    // With --verbose, Unity's log as it is; otherwise the progress read from it.
    let mut view = LogView::new(verbosity, plan.mode.into());
    let ran = run_build(
        build_command,
        plan.mode,
        &plan.unity_log_path,
        &result_file,
        &mut view,
    );
    let summary = view.finish();
    let _ = fs::remove_file(&result_file);
    drop(injected_script);

    // Unity that keeps running writes its own log; the build log is a copy of it up to now. A
    // --log-file that names that log in another spelling is the same file, which a copy would
    // empty.
    if copies_log
        && plan.unity_log_path.exists()
        && comparable_path(&plan.unity_log_path) != comparable_path(&plan.log_path)
        && let Err(e) = fs::copy(&plan.unity_log_path, &plan.log_path)
    {
        warn_non_fatal!(
            "The build log was not written to {}: {e}",
            plan.log_path.normalized_display()
        );
    }

    let log_file = plan.log_path.exists().then_some(plan.log_path.as_path());
    match ran? {
        Ran::Result(result) => report_build_result(
            &result,
            &plan,
            &setup,
            start_time,
            log_file,
            summary.as_ref(),
        ),
        Ran::NoResult(exit) => {
            finish_build(&plan, &setup, start_time, false, |_| {});
            // Unity stopped before the builder script ended, for example because the project's
            // scripts do not compile. Its log says why, unless it failed before logging an
            // error; then its exit code and stderr are all there is. Errors printed while Unity
            // ran are only counted.
            Err(unity_failure(
                &plan.log_path,
                summary.as_ref(),
                || match exit {
                    Err(e) => e.into(),
                    Ok(()) => anyhow!("Unity exited without a build result"),
                },
            ))
        }
    }
}

/// Returns an error if the build needs the builder script installed in the project and it is
/// not: a build in the open editor, and `--mode editor` without `--inject persistent`, which
/// leaves an editor open for later builds.
fn ensure_builder_installed_if_needed(
    plan: &BuildPlan,
    setup: &ProjectSetup,
    editor_is_open: bool,
) -> anyhow::Result<()> {
    if editor_is_open {
        ensure_builder_installed(
            &setup.project,
            "Building in the open Unity editor",
            "Or close the editor to build in a new Unity process.",
        )
    } else if plan.mode.keeps_running() && plan.args.inject != InjectAction::Persistent {
        ensure_builder_installed(
            &setup.project,
            "--mode editor leaves the Unity editor open for later builds, which",
            "Or add --inject persistent.",
        )
    } else {
        Ok(())
    }
}

/// Returns an error if the project's editor does not have the platform module the build needs,
/// before Unity is started or a command is sent to the open editor. Nothing is refused if the
/// editor is not in the editor directory, which leaves nothing to read, or for a dedicated server
/// build profile, whose server module ucom does not count as the platform's.
fn ensure_platform_installed(plan: &BuildPlan, setup: &ProjectSetup) -> anyhow::Result<()> {
    if plan.profile.as_ref().is_some_and(|p| p.dedicated_server) {
        return Ok(());
    }
    let Some(editor_dir) = setup.unity_version.editor_dir().ok().filter(|d| d.is_dir()) else {
        return Ok(());
    };
    if EditorModules::read(&editor_dir).can_build(plan.target) {
        return Ok(());
    }
    let platform = hub_name(plan.target);
    let profile = plan
        .profile
        .as_ref()
        .map(|p| format!(" (build profile '{}')", p.name))
        .unwrap_or_default();
    bail!(
        "Unity {} cannot build for {platform}{profile}: the {} Build Support module is not \
         installed. Add it in Unity Hub.",
        setup.unity_version,
        module_name(plan.target)
    )
}

/// Moves the editor log of an earlier session aside (`Editor-prev.log`), as Unity does when it
/// starts, so that only the lines of this session are read.
fn start_new_editor_log(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let previous = path.with_file_name("Editor-prev.log");
    fs::rename(path, &previous).with_context(|| {
        format!(
            "Failed to move the old editor log aside: {}",
            path.normalized_display()
        )
    })
}

/// How a build in a new Unity process ended.
enum Ran {
    /// The builder script reported the build's result.
    Result(Box<BuildResult>),
    /// Unity exited without a result; how it exited.
    NoResult(Result<(), CommandError>),
}

/// Starts Unity with `cmd`, and waits until the builder script has written the build's result to
/// `result_file`, passing Unity's log to `view` meanwhile.
///
/// Unity is then waited for until it has quit, unless `mode` keeps it running: ucom then stops
/// waiting once it has the result, and Ctrl+C leaves Unity running.
fn run_build(
    cmd: Command,
    mode: BuildMode,
    log_file: &Path,
    result_file: &Path,
    view: &mut LogView,
) -> anyhow::Result<Ran> {
    let mut process = UnityProcess::spawn(cmd, mode.keeps_running())?;
    let on_cancel = if mode.keeps_running() {
        OnCancel::Detach
    } else {
        OnCancel::Kill
    };

    follow_log_while(from_start(log_file), view, move || {
        let waited = wait_for_result(
            result_file,
            PollIntervals::STARTED,
            cancel::is_cancelled,
            || process.is_running(),
        );
        // Unity is waited for until it has quit (it quits right after writing the result), except
        // an editor that stays open and has given its result, or whose result cannot be read.
        let exit =
            if mode.keeps_running() && !matches!(waited, Ok(Waited::Cancelled | Waited::Stopped)) {
                Ok(())
            } else {
                process.wait(on_cancel)
            };
        // Unity also gets the terminal's Ctrl+C, and can exit before ucom sees it: that is still
        // a cancellation, not a failed build.
        if let Err(e @ CommandError::Cancelled) = exit {
            return Err(e.into());
        }
        match waited? {
            Waited::Result(result) => Ok(Ran::Result(result)),
            Waited::Cancelled => Err(CommandError::Cancelled.into()),
            Waited::Stopped => Ok(Ran::NoResult(exit)),
        }
    })
}

/// Describes a build for the lines that announce it and report its outcome.
fn build_description(plan: &BuildPlan, setup: &ProjectSetup) -> String {
    format!(
        "Unity {} {} project in {}{}",
        setup.unity_version,
        plan.target,
        setup.project.normalized_display(),
        profile_suffix(plan.profile.as_ref())
    )
}

/// Reports a finished build, in the same order for batch and editor builds: the outcome, the
/// build report (printed by `print_report`), the total time and known issues of the Unity
/// version. Then, if the build succeeded, removes the folders `--clean` asks for.
fn finish_build(
    plan: &BuildPlan,
    setup: &ProjectSetup,
    start_time: Instant,
    succeeded: bool,
    print_report: impl FnOnce(Tone),
) {
    let (label, tone) = if succeeded {
        ("Succeeded", Tone::Success)
    } else {
        ("Failed", Tone::Error)
    };
    print_status(
        tone,
        label,
        format_args!("building {}", build_description(plan, setup)),
    );
    print_report(tone);
    print_status(
        tone,
        "Total time",
        format_args!("{t:.2}s", t = start_time.elapsed().as_secs_f64()),
    );
    report_version_issues(setup.unity_version);

    if succeeded && plan.args.clean {
        clean_output_directory(&plan.output_path);
    }
}

/// Prints the line that announces a build, unless quiet.
fn announce_build(label: &str, plan: &BuildPlan, setup: &ProjectSetup) {
    if !plan.verbosity.is_quiet() {
        print_status(Tone::Info, label, build_description(plan, setup));
    }
}

/// Name endings of the folders Unity writes next to a player that must not be shipped.
const DO_NOT_SHIP_SUFFIXES: [&str; 2] = [
    "_BurstDebugInformation_DoNotShip",
    "_BackUpThisFolder_ButDontShipItWithYourGame",
];

/// Removes the folders Unity writes next to a player that must not be shipped.
///
/// Runs after a successful build has been reported, so a folder that cannot be removed is only
/// a warning.
fn clean_output_directory(path: &Path) {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) => {
            warn_non_fatal!(
                "Could not clean the output directory {}: {e}",
                path.normalized_display()
            );
            return;
        }
    };

    let to_delete = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| DO_NOT_SHIP_SUFFIXES.iter().any(|s| name.ends_with(s)))
        })
        .map(|entry| entry.path())
        .filter(|p| p.is_dir());

    for dir in to_delete {
        println!("Removing directory: {}", dir.normalized_display());
        if let Err(e) = fs::remove_dir_all(&dir) {
            warn_non_fatal!(
                "Could not remove directory {}: {e}",
                dir.normalized_display()
            );
        }
    }
}
