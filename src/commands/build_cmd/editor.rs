//! Building in a Unity editor that already has the project open, through command and result
//! files (editor IPC). The editor side is `EditorCommandWatcher` in `UnityBuilder.cs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::announce_build;
use super::plan::BuildPlan;
use super::progress::{BuildIn, LogView};
use super::result::{BuildResult, PollIntervals, Waited, report_build_result, wait_for_result};
use crate::cli_build::{BuildOptions, BuildScriptTarget};
use crate::commands::project_setup::ProjectSetup;
use crate::unity::ProjectPath;
use crate::unity::editor_process::{Pid, comparable_path, is_process_running};
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::remove_old_log_file;
use crate::utils::spawn_cmd::{CommandError, LogLocation, follow_log_while};
use crate::utils::warn_non_fatal;
use crate::utils::{cancel, write_atomic};

/// Builds the project in the Unity editor that already has it open, using file-based IPC.
///
/// The caller has checked that the open editor can build as the arguments ask (`--mode`), and
/// that the build script is installed, and the build profile rules (`ensure_open_editor_profile`).
/// `--inject` does not apply here. With `--force`, the editor switches to the requested profile,
/// or deactivates one that the build does not ask for. Unity arguments after
/// `--` cannot be sent to the editor, which a warning says.
pub(super) fn build_via_editor(
    plan: &BuildPlan,
    setup: &ProjectSetup,
    editor_pid: Pid,
    start_time: Instant,
) -> anyhow::Result<()> {
    if !plan.unity_args().is_empty() {
        warn_non_fatal!(
            "Ignored when building via the running Unity editor: additional Unity arguments"
        );
    }

    // The editor writes the build log next to the result, and ucom moves it to `log_path`.
    let uuid = Uuid::new_v4();
    let editor_log = editor_result_dir(&setup.project).join(format!("build-{uuid}.log"));

    let command = EditorCommand {
        command: EditorCommandKind::Build,
        uuid,
        timestamp: Utc::now(),
        platform: plan.script_target(),
        output_path: plan.output_path.clone(),
        log_path: editor_log.clone(),
        build_options: plan.options.bits(),
        development_build: plan.options.contains(BuildOptions::Development),
        force_platform_switch: plan.args.force,
        force_play_mode_exit: plan.args.force,
        wait_for_compilation: plan.args.force,
        pre_build_args: plan.args.pre_build_args.clone().unwrap_or_default(),
        build_profile: plan
            .profile
            .as_ref()
            .map(|p| p.path.clone())
            .unwrap_or_default(),
    };
    let command_json = serde_json::to_string_pretty(&command).context(
        "Failed to create the build command for the Unity editor; are all paths valid UTF-8?",
    )?;

    if plan.args.dry_run {
        println!(
            "The project is open in the Unity editor. This build command would be sent to it:"
        );
        println!("{command_json}");
        println!(
            "The editor writes the build log to the log_path above; ucom then moves it to: {}",
            plan.log_path.normalized_display()
        );
        return Ok(());
    }

    announce_build("Building via editor", plan, setup);
    let mut view = LogView::new(plan.verbosity, BuildIn::OpenEditor);
    let waited = send_editor_command(&setup.project, uuid, &command_json, editor_pid, &mut view);
    let summary = view.finish();
    let result = match waited? {
        Waited::Result(result) => result,
        Waited::Cancelled => {
            warn_non_fatal!(
                "Stopped waiting for the Unity editor. If it has started the build, it will finish it."
            );
            return Err(CommandError::Cancelled.into());
        }
        Waited::Stopped => {
            bail!("The Unity editor is no longer running; no build result was received.")
        }
    };

    let log_file = install_editor_log(&result, &editor_log, &plan.log_path).unwrap_or_else(|e| {
        warn_non_fatal!("The build log was not written: {e:#}");
        None
    });

    report_build_result(
        &result,
        plan,
        setup,
        start_time,
        log_file.as_deref(),
        summary.as_ref(),
    )
}

/// Writes a command file for the editor, and waits for the matching result file. Meanwhile,
/// `view` gets what the editor logs from the moment it starts the build.
///
/// After a cancellation, the command file is removed, so an editor that has not picked it up yet
/// does not start the build; a build already running in the editor cannot be stopped from here.
/// There is no timeout, so long builds are supported. Every few seconds the editor process
/// (`editor_pid`) is checked, and waiting stops once it has exited.
fn send_editor_command(
    project: &ProjectPath,
    uuid: Uuid,
    command_json: &str,
    editor_pid: Pid,
    view: &mut LogView,
) -> anyhow::Result<Waited> {
    // Covers writing the command file too, so a Ctrl+C then still removes it.
    let _cancellable = cancel::CancellableWait::start();
    let command_dir = project.join("Temp").join("ucom-commands");
    let result_dir = editor_result_dir(project);

    fs::create_dir_all(&command_dir)?;
    fs::create_dir_all(&result_dir)?;

    let file_name = format!("build-{uuid}.json");
    let command_file = command_dir.join(&file_name);
    let result_file = result_dir.join(&file_name);
    let started_file = result_dir.join(format!("build-{uuid}-started.json"));

    // A Ctrl+C up to here must not reach the editor: once the command file exists, the editor
    // can pick it up before it is removed again.
    if cancel::is_cancelled() {
        return Ok(Waited::Cancelled);
    }
    write_atomic(&command_file, command_json)?;

    let waited = follow_log_while(
        || read_started(&started_file),
        view,
        || {
            wait_for_result(
                &result_file,
                PollIntervals::OPEN_EDITOR,
                cancel::is_cancelled,
                || is_process_running(editor_pid),
            )
        },
    );

    // After a cancellation the editor may still write a result and log; its hourly cleanup
    // removes those.
    for file in [&command_file, &result_file, &started_file] {
        let _ = fs::remove_file(file);
    }
    waited
}

/// What the editor writes when it starts a build command (`StartedFile` in `UnityBuilder.cs`).
#[derive(Deserialize, Debug)]
struct StartedFile {
    /// The log file the editor writes to; empty if it writes none.
    editor_log_path: String,
    /// The length of that log when the editor started the build.
    log_start: u64,
}

/// Returns the editor's log and where the build begins in it, once the editor has started the
/// build (`started_file` exists). `None` before that, or if the editor writes no log file.
fn read_started(started_file: &Path) -> LogLocation {
    let started: StartedFile =
        serde_json::from_str(&fs::read_to_string(started_file).ok()?).ok()?;
    (!started.editor_log_path.is_empty())
        .then(|| (PathBuf::from(started.editor_log_path), started.log_start))
}

/// Returns the directory where the Unity editor writes build results and logs.
fn editor_result_dir(project: &ProjectPath) -> PathBuf {
    project.join("Temp").join("ucom-results")
}

/// Moves the build log that the editor wrote to `editor_log` into place at `log_path`.
///
/// Returns the path of the log, or `None` if the editor wrote none. As with batch builds, a log
/// from an earlier build at `log_path` is removed first, unless `log_path` is the log file the
/// editor itself writes to.
fn install_editor_log(
    result: &BuildResult,
    editor_log: &Path,
    log_path: &Path,
) -> anyhow::Result<Option<PathBuf>> {
    let outcome = (|| -> anyhow::Result<Option<PathBuf>> {
        if result
            .editor_log_path
            .as_deref()
            .is_some_and(|p| comparable_path(Path::new(p)) == comparable_path(log_path))
        {
            bail!(
                "{} is the log file of the Unity editor itself",
                log_path.normalized_display()
            );
        }

        remove_old_log_file(log_path)?;
        if !result.log_written {
            return Ok(None);
        }

        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Renaming fails when the log path is on another volume.
        if fs::rename(editor_log, log_path).is_err() {
            fs::copy(editor_log, log_path)?;
        }
        Ok(Some(log_path.to_path_buf()))
    })();

    let _ = fs::remove_file(editor_log);
    outcome
}

/// Command structure sent to Unity editor via JSON file.
///
/// Read by `CommandFile` in `UnityBuilder.cs`, which treats every field as a plain string,
/// number or boolean.
#[derive(Serialize, Debug)]
struct EditorCommand {
    command: EditorCommandKind,
    uuid: Uuid,
    timestamp: DateTime<Utc>,
    platform: BuildScriptTarget,
    output_path: PathBuf,
    log_path: PathBuf,
    build_options: i32,
    development_build: bool,
    /// Also allows switching the build profile: to `build_profile`, or deactivating one when the
    /// build asks for none.
    force_platform_switch: bool,
    force_play_mode_exit: bool,
    wait_for_compilation: bool,
    /// Set as `UCOM_PRE_BUILD_ARGS` while the build runs, as `--ucom-pre-build-args` is for batch builds.
    pre_build_args: String,
    /// The asset path of the build profile to build with; empty for none. With
    /// `force_platform_switch` the editor makes it the active one (or deactivates the active one).
    build_profile: String,
}

/// The commands the editor command watcher understands.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum EditorCommandKind {
    Build,
}

#[cfg(test)]
mod tests {
    use super::super::result::tests::base_result_json;
    use super::*;
    use crate::utils::test_util::TempDir;

    /// Returns a result in which the editor reports its own log file and whether it wrote the build log.
    fn result_with_log(editor_log_path: &Path, log_written: bool) -> BuildResult {
        let mut json = base_result_json();
        json["editor_log_path"] = editor_log_path.to_string_lossy().into_owned().into();
        json["log_written"] = log_written.into();
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn editor_command_serializes_as_the_builder_script_expects() {
        let uuid = Uuid::parse_str("0b5c3a3e-5f37-4c2b-9d0a-2f1f4c8e9a10").unwrap();
        let command = EditorCommand {
            command: EditorCommandKind::Build,
            uuid,
            timestamp: DateTime::parse_from_rfc3339("2026-11-14T10:37:05Z")
                .unwrap()
                .with_timezone(&Utc),
            platform: BuildScriptTarget::StandaloneOSX,
            output_path: PathBuf::from("/project/Builds/Release/OSXUniversal"),
            log_path: PathBuf::from("/project/Temp/ucom-results/build-1.log"),
            build_options: 1,
            development_build: true,
            force_platform_switch: false,
            force_play_mode_exit: false,
            wait_for_compilation: true,
            pre_build_args: "1.2.3".to_string(),
            build_profile: "Assets/Profiles/macOS Development.asset".to_string(),
        };

        let json = serde_json::to_value(&command).unwrap();

        // `CommandFile` in `UnityBuilder.cs` reads these as plain strings.
        assert_eq!(json["command"], "build");
        assert_eq!(json["uuid"], "0b5c3a3e-5f37-4c2b-9d0a-2f1f4c8e9a10");
        assert_eq!(json["timestamp"], "2026-11-14T10:37:05Z");
        assert_eq!(json["platform"], "StandaloneOSX");
        assert_eq!(json["output_path"], "/project/Builds/Release/OSXUniversal");
        assert_eq!(json["log_path"], "/project/Temp/ucom-results/build-1.log");
        assert_eq!(json["build_options"], 1);
        assert_eq!(json["development_build"], true);
        assert_eq!(json["wait_for_compilation"], true);
        assert_eq!(json["pre_build_args"], "1.2.3");
        assert_eq!(
            json["build_profile"],
            "Assets/Profiles/macOS Development.asset"
        );
    }

    #[test]
    fn install_editor_log_moves_the_log_into_place() {
        let dir = TempDir::new("install-log-move");
        let editor_log = dir.path().join("build-1234.log");
        let log_path = dir.path().join("Logs").join("Build.log");
        fs::write(&editor_log, "new log").unwrap();

        let result = result_with_log(&dir.path().join("Editor.log"), true);
        let installed = install_editor_log(&result, &editor_log, &log_path).unwrap();

        assert_eq!(installed.as_deref(), Some(log_path.as_path()));
        assert_eq!(fs::read_to_string(&log_path).unwrap(), "new log");
        assert!(!editor_log.exists());
    }

    #[test]
    fn install_editor_log_removes_stale_log_when_none_was_written() {
        let dir = TempDir::new("install-log-stale");
        let log_path = dir.path().join("Build.log");
        fs::write(&log_path, "old log").unwrap();

        let result = result_with_log(&dir.path().join("Editor.log"), false);
        let installed =
            install_editor_log(&result, &dir.path().join("build-1234.log"), &log_path).unwrap();

        assert_eq!(installed, None);
        assert!(!log_path.exists());
    }

    #[test]
    fn install_editor_log_leaves_the_editors_own_log_alone() {
        let dir = TempDir::new("install-log-editor");
        let editor_log = dir.path().join("build-1234.log");
        let editor_own_log = dir.path().join("Editor.log");
        fs::write(&editor_log, "new log").unwrap();
        fs::write(&editor_own_log, "editor log").unwrap();

        let result = result_with_log(&editor_own_log, true);

        assert!(install_editor_log(&result, &editor_log, &editor_own_log).is_err());
        assert_eq!(fs::read_to_string(&editor_own_log).unwrap(), "editor log");
        assert!(!editor_log.exists());
    }
}
