//! The result of a build, which the builder script (`UnityBuilder.cs`) writes for every build,
//! in a new Unity process and in an open editor: waiting for it, and reporting it.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;
use serde::de::IntoDeserializer;

use super::build_log::log_errors;
use super::finish_build;
use super::plan::BuildPlan;
use super::progress::BuildSummary;
use crate::commands::project_setup::ProjectSetup;
use crate::commands::release_issue::report_version_issues;
use crate::style_definitions::Tone;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::status_line::print_status;

/// How often to look for the result file, and to check that Unity is still running.
#[derive(Debug, Clone, Copy)]
pub(super) struct PollIntervals {
    result: Duration,
    liveness: Duration,
}

impl PollIntervals {
    /// For an open editor, found in the process list; listing processes takes a moment.
    pub(super) const OPEN_EDITOR: Self = Self {
        result: Duration::from_millis(500),
        liveness: Duration::from_secs(5),
    };

    /// For a Unity process that ucom started, which it can check at once.
    pub(super) const STARTED: Self = Self {
        result: Duration::from_millis(250),
        liveness: Duration::from_millis(250),
    };
}

/// How waiting for a build's result ended.
#[derive(Debug)]
pub(super) enum Waited {
    Result(Box<BuildResult>),
    /// The user cancelled.
    Cancelled,
    /// Unity is no longer running, and wrote no result.
    Stopped,
}

/// Waits until `result_file` holds a result, or `running` reports that Unity exited without
/// writing one. Stops as soon as `cancelled` returns true.
///
/// `UnityBuilder.cs` writes the result to a temporary file and renames it into place, so a result
/// file that exists is complete. A read can still fail for a moment, for example while a virus
/// scanner holds the new file on Windows, so a failed read is retried a few times before it is
/// reported.
pub(super) fn wait_for_result(
    result_file: &Path,
    intervals: PollIntervals,
    cancelled: impl Fn() -> bool,
    mut running: impl FnMut() -> bool,
) -> anyhow::Result<Waited> {
    const MAX_READ_ATTEMPTS: u32 = 5;

    let mut failed_reads = 0;
    let mut last_liveness_check = Instant::now();

    loop {
        if result_file.exists() {
            match read_build_result(result_file) {
                Ok(result) => return Ok(Waited::Result(Box::new(result))),
                Err(e) => {
                    failed_reads += 1;
                    if failed_reads >= MAX_READ_ATTEMPTS {
                        return Err(e).with_context(|| {
                            format!(
                                "Failed to read the build result: {}",
                                result_file.normalized_display()
                            )
                        });
                    }
                }
            }
        }

        if cancelled() {
            return Ok(Waited::Cancelled);
        }

        if last_liveness_check.elapsed() >= intervals.liveness {
            last_liveness_check = Instant::now();
            // Unity may have written the result just before exiting, so check for it again.
            if !running() && !result_file.exists() {
                return Ok(Waited::Stopped);
            }
        }

        std::thread::sleep(intervals.result);
    }
}

/// Reads and parses a result file written by the builder script.
fn read_build_result(result_file: &Path) -> anyhow::Result<BuildResult> {
    let json = fs::read_to_string(result_file)?;
    Ok(serde_json::from_str(&json)?)
}

/// Reports a build's result, the same way for every way of building (`finish_build`).
/// `log_file` is the build's log, if there is one; `summary` is what was shown while Unity built.
///
/// Returns `Ok(())` if the build succeeded, `Err` otherwise.
pub(super) fn report_build_result(
    result: &BuildResult,
    plan: &BuildPlan,
    setup: &ProjectSetup,
    start_time: Instant,
    log_file: Option<&Path>,
    summary: Option<&BuildSummary>,
) -> anyhow::Result<()> {
    // The command was rejected before building, so there is no outcome to report.
    if result.status == BuildStatus::Error {
        report_version_issues(setup.unity_version);
        bail!("{}", result.message);
    }

    let succeeded = result.status == BuildStatus::Success;
    let shown = summary.map_or(&[][..], |s| &s.errors);

    if succeeded && result.platform_switched {
        print_status(
            Tone::Info,
            "Platform switched",
            format_args!(
                "{} → {} ({:.1}s)",
                result.original_platform.as_deref().unwrap_or("Unknown"),
                result.switched_to.as_deref().unwrap_or("Unknown"),
                result.platform_switch_time_seconds
            ),
        );
    }

    finish_build(plan, setup, start_time, succeeded, |tone| {
        // Only builds that ran have a report.
        if succeeded || result.build_result.is_some() {
            print_report(result, tone, log_file);
            if let Some(summary) = summary {
                summary.stage_times.print_slowest(tone);
            }
        }
    });

    match result.status {
        BuildStatus::Success => Ok(()),
        BuildStatus::Unknown => Err(unknown_status_error(result)),
        _ if result.error_code == Some(ErrorCode::PlatformSwitchFailed) => {
            Err(build_error(result, log_file, shown).context(
                "Platform switch failed. This may happen if:\n\
                 - The target platform is not installed\n\
                 - The user cancelled the operation\n\
                 - Unity encountered an error during the switch",
            ))
        }
        _ => Err(build_error(result, log_file, shown)),
    }
}

/// Returns the error for a result whose status this version of ucom does not know, which
/// a newer builder script can write.
fn unknown_status_error(result: &BuildResult) -> anyhow::Error {
    let error = "Unity reported a build status that ucom does not recognise";
    if result.message.is_empty() {
        anyhow!("{error}")
    } else {
        anyhow!("{error}: {}", result.message)
    }
}

/// Returns the error for a failed build: the errors from its log if there are any, otherwise the
/// result's message. Errors in `shown` were printed while Unity built.
fn build_error(result: &BuildResult, log_file: Option<&Path>, shown: &[String]) -> anyhow::Error {
    // An open editor that writes no log file of its own has no build log to copy.
    let Some(log_path) = log_file else {
        return anyhow!("{}", result.message);
    };

    log_errors(log_path, shown).unwrap_or_else(|| {
        anyhow!(
            "{}\nSee the build log: {}",
            result.message,
            log_path.normalized_display()
        )
    })
}

/// Prints the build report from a build's result.
fn print_report(result: &BuildResult, tone: Tone, log_file: Option<&Path>) {
    if let Some(build_result) = &result.build_result {
        print_status(tone, "Build result", build_result);
    }

    if let Some(platform) = &result.platform {
        print_status(tone, "Platform", platform);
    }

    print_status(tone, "Output path", &result.output_path);

    if let Some(total_size) = result.total_size {
        print_status(
            tone,
            "Size",
            format_args!("{:.1} MB", total_size as f64 / (1024.0 * 1024.0)),
        );
    }

    if let Some(total_errors) = result.total_errors {
        print_status(tone, "Errors", total_errors);
    }

    if let Some(total_warnings) = result.total_warnings {
        print_status(tone, "Warnings", total_warnings);
    }

    print_status(
        tone,
        "Build time",
        format_args!("{:.2}s", result.build_time_seconds),
    );

    if let Some(log_file) = log_file {
        print_status(tone, "Log file", log_file.normalized_display());
    }
}

/// The result of a build (`ResultFile` in `UnityBuilder.cs`).
///
/// Unity's `JsonUtility` writes every field, using `""` for unset strings and `0` for unset
/// numbers. Unknown fields are ignored, so newer builder scripts stay readable.
#[derive(Deserialize, Debug)]
pub(super) struct BuildResult {
    pub(super) status: BuildStatus,
    message: String,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    error_code: Option<ErrorCode>,
    platform_switched: bool,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    original_platform: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    switched_to: Option<String>,
    build_time_seconds: f32,
    platform_switch_time_seconds: f32,
    output_path: String,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    build_result: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    platform: Option<String>,
    total_size: Option<u64>,
    total_errors: Option<i32>,
    total_warnings: Option<i32>,
    /// For a build in an open editor: whether the editor wrote the build log to the command's
    /// `log_path`.
    pub(super) log_written: bool,
    /// For a build in an open editor: the log file the editor itself writes to, if any.
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub(super) editor_log_path: Option<String>,
}

/// The outcome of a build.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum BuildStatus {
    /// The build succeeded.
    Success,
    /// The build ran, or started to run, and failed.
    Failed,
    /// An open editor rejected the command before building, for example because it is in Play Mode.
    Error,
    /// A status from a newer builder script.
    #[serde(other)]
    Unknown,
}

/// Error codes written by `UnityBuilder.cs`.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum ErrorCode {
    InvalidArguments,
    PlatformMismatch,
    InPlayMode,
    Compiling,
    InvalidPlatform,
    PlatformSwitchFailed,
    BuildFailed,
    UnknownCommand,
    InternalError,
    /// A code from a newer builder script.
    #[serde(other)]
    Unknown,
}

/// Deserializes an optional value from a string, treating `""` as `None`.
///
/// Unity's `JsonUtility` writes unset string fields as empty strings instead of `null`.
fn empty_string_as_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        Some(s) if !s.is_empty() => {
            T::deserialize(IntoDeserializer::<D::Error>::into_deserializer(s)).map(Some)
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;
    /// Returns the fields every result from the editor has.
    pub(in crate::commands::build_cmd) fn base_result_json() -> serde_json::Value {
        serde_json::json!({
            "uuid": "1234",
            "status": "success",
            "message": "ok",
            "platform_switched": false,
            "build_time_seconds": 1.0,
            "platform_switch_time_seconds": 0.0,
            "output_path": "/tmp/out",
            "log_written": false,
        })
    }

    /// Returns a failed build result, as `UnityBuilder.cs` writes it.
    fn failed_result() -> BuildResult {
        let mut json = base_result_json();
        json["status"] = "failed".into();
        json["message"] = "Build failed.".into();
        json["error_code"] = "BUILD_FAILED".into();
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn build_result_treats_empty_strings_as_none() {
        // Shaped like the output of Unity's `JsonUtility` for a build without a platform switch.
        let json = r#"{
            "uuid": "1234",
            "status": "success",
            "message": "ok",
            "error_code": "",
            "platform_switched": false,
            "original_platform": "StandaloneOSX",
            "switched_to": "",
            "build_time_seconds": 1.5,
            "platform_switch_time_seconds": 0.0,
            "output_path": "/tmp/out",
            "build_result": "Succeeded",
            "platform": "StandaloneOSX",
            "total_size": 0,
            "total_errors": 0,
            "total_warnings": 0,
            "log_written": true,
            "editor_log_path": ""
        }"#;

        let result: BuildResult = serde_json::from_str(json).unwrap();

        assert_eq!(result.editor_log_path, None);
        assert_eq!(result.error_code, None);
        assert_eq!(result.switched_to, None);
        assert_eq!(result.original_platform.as_deref(), Some("StandaloneOSX"));
        assert_eq!(result.build_result.as_deref(), Some("Succeeded"));
        assert!(result.log_written);
    }

    #[test]
    fn build_result_reads_rejected_command() {
        // Written by `WriteErrorResult` in `UnityBuilder.cs`: only a few fields are set.
        let json = r#"{
            "uuid": "1234",
            "status": "error",
            "message": "Unity editor is in Play Mode. Use --force to exit play mode.",
            "error_code": "IN_PLAY_MODE",
            "platform_switched": false,
            "original_platform": "",
            "switched_to": "",
            "build_time_seconds": 0.0,
            "platform_switch_time_seconds": 0.0,
            "output_path": "",
            "build_result": "",
            "platform": "",
            "total_size": 0,
            "total_errors": 0,
            "total_warnings": 0,
            "log_written": false,
            "editor_log_path": ""
        }"#;

        let result: BuildResult = serde_json::from_str(json).unwrap();

        assert_eq!(result.status, BuildStatus::Error);
        assert_eq!(result.error_code, Some(ErrorCode::InPlayMode));
        assert_eq!(result.build_result, None);
    }

    #[test]
    fn build_result_maps_unrecognised_status_and_code_to_unknown() {
        let mut json = base_result_json();
        json["status"] = "cancelled".into();
        json["error_code"] = "SOMETHING_NEW".into();

        let result: BuildResult = serde_json::from_value(json).unwrap();

        assert_eq!(result.status, BuildStatus::Unknown);
        assert_eq!(result.error_code, Some(ErrorCode::Unknown));
    }

    #[test]
    fn build_result_accepts_missing_and_null_optional_fields() {
        let mut json = base_result_json();
        json["switched_to"] = serde_json::Value::Null;

        let result: BuildResult = serde_json::from_value(json).unwrap();

        assert_eq!(result.original_platform, None);
        assert_eq!(result.switched_to, None);
        assert_eq!(result.platform, None);
        assert!(!result.log_written);
    }

    #[test]
    fn build_error_uses_errors_from_log() {
        let dir = TempDir::new("editor-error-log");
        let log_path = dir.path().join("Build.log");
        fs::write(
            &log_path,
            "Compiling\nAssets/A.cs(5,31): error CS0029: Cannot convert\nError building Player because scripts had compiler errors\n",
        )
        .unwrap();

        let error = build_error(&failed_result(), Some(&log_path), &[]).to_string();

        assert!(error.contains("1: Assets/A.cs(5,31): error CS0029: Cannot convert"));
        assert!(error.contains("2: Error building Player"));
    }

    #[test]
    fn build_error_falls_back_to_message_when_log_has_no_errors() {
        let dir = TempDir::new("editor-error-no-errors");
        let log_path = dir.path().join("Build.log");
        fs::write(&log_path, "Build Finished, Result: Failure.\n").unwrap();

        let error = build_error(&failed_result(), Some(&log_path), &[]).to_string();

        assert!(error.starts_with("Build failed."));
        assert!(error.contains("Build.log"));
    }

    #[test]
    fn unknown_status_error_includes_the_message_if_there_is_one() {
        let mut json = base_result_json();
        json["status"] = "cancelled".into();
        json["message"] = "Cancelled by the user".into();
        let result: BuildResult = serde_json::from_value(json.clone()).unwrap();
        assert!(
            unknown_status_error(&result)
                .to_string()
                .ends_with("does not recognise: Cancelled by the user")
        );

        json["message"] = "".into();
        let result: BuildResult = serde_json::from_value(json).unwrap();
        assert!(
            unknown_status_error(&result)
                .to_string()
                .ends_with("does not recognise")
        );
    }

    #[test]
    fn build_error_uses_message_without_log() {
        let error = build_error(&failed_result(), None, &[]).to_string();
        assert_eq!(error, "Build failed.");
    }

    /// Intervals that make `wait_for_result` check the editor on every poll.
    const FAST: PollIntervals = PollIntervals {
        result: Duration::from_millis(1),
        liveness: Duration::ZERO,
    };

    fn result_json() -> String {
        base_result_json().to_string()
    }

    #[test]
    fn wait_for_result_returns_a_result_that_is_already_there() {
        let dir = TempDir::new("wait-present");
        let file = dir.path().join("build.json");
        fs::write(&file, result_json()).unwrap();

        let result = wait_for_result(
            &file,
            FAST,
            || false,
            || panic!("editor should not be checked"),
        );

        assert!(matches!(result.unwrap(), Waited::Result(r) if r.status == BuildStatus::Success));
    }

    #[test]
    fn wait_for_result_waits_while_unity_runs() {
        let dir = TempDir::new("wait-running");
        let file = dir.path().join("build.json");
        let mut checks = 0;

        // The result appears after a few liveness checks.
        let result = wait_for_result(
            &file,
            FAST,
            || false,
            || {
                checks += 1;
                if checks == 3 {
                    fs::write(&file, result_json()).unwrap();
                }
                true
            },
        );

        assert!(matches!(result.unwrap(), Waited::Result(_)));
        assert_eq!(checks, 3);
    }

    #[test]
    fn wait_for_result_stops_when_unity_exits_without_a_result() {
        let dir = TempDir::new("wait-exited");
        let file = dir.path().join("build.json");

        let waited = wait_for_result(&file, FAST, || false, || false).unwrap();

        assert!(matches!(waited, Waited::Stopped));
    }

    #[test]
    fn wait_for_result_accepts_a_result_written_just_before_unity_exits() {
        let dir = TempDir::new("wait-exit-after-write");
        let file = dir.path().join("build.json");

        let result = wait_for_result(
            &file,
            FAST,
            || false,
            || {
                fs::write(&file, result_json()).unwrap();
                false
            },
        );

        assert!(matches!(result.unwrap(), Waited::Result(_)));
    }

    #[test]
    fn wait_for_result_stops_when_cancelled() {
        let dir = TempDir::new("wait-cancelled");
        let file = dir.path().join("build.json");

        let result = wait_for_result(&file, FAST, || true, || true);

        assert!(matches!(result.unwrap(), Waited::Cancelled));
    }

    #[test]
    fn wait_for_result_prefers_a_result_that_is_there_when_cancelled() {
        let dir = TempDir::new("wait-cancelled-present");
        let file = dir.path().join("build.json");
        fs::write(&file, result_json()).unwrap();

        let result = wait_for_result(&file, FAST, || true, || true);

        assert!(matches!(result.unwrap(), Waited::Result(_)));
    }

    #[test]
    fn wait_for_result_retries_a_result_that_cannot_be_read_yet() {
        let dir = TempDir::new("wait-retry");
        let file = dir.path().join("build.json");
        fs::write(&file, "{ not json").unwrap();

        // The file becomes readable before the retries run out.
        let result = wait_for_result(
            &file,
            FAST,
            || false,
            || {
                fs::write(&file, result_json()).unwrap();
                true
            },
        );

        assert!(matches!(result.unwrap(), Waited::Result(_)));
    }

    #[test]
    fn wait_for_result_gives_up_on_a_result_that_stays_unreadable() {
        let dir = TempDir::new("wait-unreadable");
        let file = dir.path().join("build.json");
        fs::write(&file, "{ not json").unwrap();

        let error = wait_for_result(&file, FAST, || false, || true).unwrap_err();

        assert!(
            error
                .to_string()
                .starts_with("Failed to read the build result")
        );
    }
}
