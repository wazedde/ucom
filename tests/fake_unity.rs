//! End-to-end tests that run the real `ucom` binary against a fake Unity.
//!
//! This test program is also the fake: each test copies it into a temporary folder under the
//! Unity executable name, and `ucom` (or the test) starts it with `UCOM_FAKE_UNITY` set to the
//! behaviour wanted. Without that variable it runs the tests.
//!
//! The fake covers what ucom sees of Unity: the process name and arguments (editor detection),
//! the log file and exit code (batch builds), the command and result files (editor builds), and
//! how it reacts to Ctrl+C. It does not cover `UnityBuilder.cs` or real Unity behaviour.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Output, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, panic, thread};

/// Selects the fake's behaviour; see [`fake::run`].
const FAKE_MODE: &str = "UCOM_FAKE_UNITY";

/// The Unity version of the test projects. It must be supported by the builder script.
const UNITY_VERSION: &str = "6000.0.1f1";

/// The development build profile of `test-projects/unity6`, added by `TestEnv::add_build_profile`.
const PROFILE_PATH: &str = "Assets/Profiles/macOS Development.asset";

/// `Library/EditorUserBuildSettings.asset` with that profile active, and with none.
const SETTINGS_WITH_PROFILE: &[u8] =
    include_bytes!("../src/unity/test_data/EditorUserBuildSettings-6000.6-profile.asset");
const SETTINGS_WITHOUT_PROFILE: &[u8] =
    include_bytes!("../src/unity/test_data/EditorUserBuildSettings-6000.6.asset");

fn main() -> ExitCode {
    match env::var(FAKE_MODE) {
        Ok(mode) => fake::run(&mode),
        Err(_) => harness::run(TESTS),
    }
}

/// The tests, each run in a process of its own, several at a time (see [`harness::run`]).
const TESTS: &[(&str, fn())] = &[
    (
        "batch_build_succeeds_and_removes_the_injected_script",
        batch_build_succeeds_and_removes_the_injected_script,
    ),
    (
        "batch_build_shows_stages_or_with_verbose_the_log",
        batch_build_shows_stages_or_with_verbose_the_log,
    ),
    (
        "editor_build_succeeds_and_moves_the_log",
        editor_build_succeeds_and_moves_the_log,
    ),
    (
        "an_open_editor_gets_the_build_profile",
        an_open_editor_gets_the_build_profile,
    ),
    (
        "test_run_reports_each_test_once",
        test_run_reports_each_test_once,
    ),
    (
        "test_run_without_progress_reports_from_the_results",
        test_run_without_progress_reports_from_the_results,
    ),
    (
        "test_run_with_a_failed_tear_down_fails",
        test_run_with_a_failed_tear_down_fails,
    ),
    (
        "test_run_that_crashes_has_no_totals_for_the_last_class",
        test_run_that_crashes_has_no_totals_for_the_last_class,
    ),
    (
        "test_run_with_the_log_on_stdout_shows_the_log",
        test_run_with_the_log_on_stdout_shows_the_log,
    ),
    (
        "an_open_editor_refuses_modes_it_cannot_honour",
        an_open_editor_refuses_modes_it_cannot_honour,
    ),
    (
        "build_in_an_editor_that_stays_open_ends_with_its_result",
        build_in_an_editor_that_stays_open_ends_with_its_result,
    ),
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    (
        "editor_mode_keeps_its_log_when_the_build_log_is_that_file",
        editor_mode_keeps_its_log_when_the_build_log_is_that_file,
    ),
    (
        "build_without_a_result_reports_unitys_errors",
        build_without_a_result_reports_unitys_errors,
    ),
    (
        "failed_build_reports_the_errors_in_its_result",
        failed_build_reports_the_errors_in_its_result,
    ),
    (
        "a_platform_without_its_module_is_refused",
        a_platform_without_its_module_is_refused,
    ),
    (
        "build_with_a_profile_passes_it_to_unity",
        build_with_a_profile_passes_it_to_unity,
    ),
    (
        "a_leftover_profile_is_refused_or_deactivated_with_force",
        a_leftover_profile_is_refused_or_deactivated_with_force,
    ),
    (
        "tests_with_a_profile_or_a_leftover_profile",
        tests_with_a_profile_or_a_leftover_profile,
    ),
    (
        "open_with_a_profile_or_a_leftover_profile",
        open_with_a_profile_or_a_leftover_profile,
    ),
    (
        "new_passes_the_template_to_unity",
        new_passes_the_template_to_unity,
    ),
    (
        "new_adds_the_builder_after_unity_created_the_project",
        new_adds_the_builder_after_unity_created_the_project,
    ),
    #[cfg(unix)]
    (
        "new_uses_a_downloaded_template",
        unix::new_uses_a_downloaded_template,
    ),
    #[cfg(unix)]
    (
        "cancelled_template_download_leaves_nothing",
        unix::cancelled_template_download_leaves_nothing,
    ),
    #[cfg(unix)]
    (
        "modules_are_added_to_an_installed_editor",
        unix::modules_are_added_to_an_installed_editor,
    ),
    #[cfg(unix)]
    (
        "the_first_editor_can_be_installed",
        unix::the_first_editor_can_be_installed,
    ),
    #[cfg(unix)]
    (
        "cancelled_batch_build_removes_the_injected_script",
        unix::cancelled_batch_build_removes_the_injected_script,
    ),
    #[cfg(unix)]
    (
        "second_ctrl_c_kills_a_unity_that_ignores_it",
        unix::second_ctrl_c_kills_a_unity_that_ignores_it,
    ),
    #[cfg(unix)]
    (
        "cancelled_editor_build_removes_the_command_file",
        unix::cancelled_editor_build_removes_the_command_file,
    ),
];

//
// Tests
//

fn batch_build_succeeds_and_removes_the_injected_script() {
    let env = TestEnv::new("batch-ok");
    env.install_fake_editor();

    let output = env
        .ucom(&[
            "build",
            "webgl",
            "-p",
            &env.project_arg(),
            "-o",
            &env.path_arg("out"),
            "--log-file",
            &env.path_arg("build.log"),
        ])
        .env(FAKE_MODE, "batch")
        .output()
        .unwrap();

    assert_success(&output);
    assert_contains(&stdout(&output), "Succeeded building");
    // The fake writes its arguments to the log, which ucom must have kept at the --log-file path.
    let log = fs::read_to_string(env.root.join("build.log")).unwrap();
    assert_contains(&log, "-batchmode");
    assert_contains(&log, "UnityBuilder.Build");
    assert!(
        env.injected_scripts().is_empty(),
        "injected script left behind"
    );
}

/// A platform whose module the editor does not have is refused before Unity is started, for a
/// build, tests and opening the project; a dry run only warns.
fn a_platform_without_its_module_is_refused() {
    let env = TestEnv::new("no-module");
    env.install_fake_editor();
    let build = |extra: &[&str]| {
        let project = env.project_arg();
        let log = env.path_arg("build.log");
        let mut args = vec!["build", "android", "-p", &project, "--log-file", &log];
        args.extend(extra);
        env.ucom(&args).env(FAKE_MODE, "batch").output().unwrap()
    };

    let output = build(&[]);
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(
        &stderr(&output),
        "Android Build Support module is not installed",
    );
    assert!(!env.root.join("build.log").exists(), "Unity was started");

    let output = build(&["-n"]);
    assert_success(&output);
    assert_contains(&stderr(&output), "Android Build Support");

    let project = env.project_arg();
    let new_dir = env.path_arg("NewGame");
    for args in [
        &["test", "android", "-p", &project][..],
        &["test", "editmode", "-t", "android", "-p", &project],
        &["open", "-t", "android", "-p", &project, "--wait"],
        &[
            "new",
            "-u",
            UNITY_VERSION,
            "-t",
            "android",
            &new_dir,
            "--no-git",
        ],
    ] {
        let output = env.ucom(args).env(FAKE_MODE, "open").output().unwrap();
        assert!(!output.status.success(), "{args:?}: {}", describe(&output));
        assert_contains(
            &stderr(&output),
            "Android Build Support module is not installed",
        );
    }
}

fn batch_build_shows_stages_or_with_verbose_the_log() {
    let env = TestEnv::new("batch-output");
    env.install_fake_editor();
    let build = |extra: &[&str]| {
        let project = env.project_arg();
        let mut args = vec!["build", "webgl", "-p", &project];
        args.extend(extra);
        let output = env.ucom(&args).env(FAKE_MODE, "batch").output().unwrap();
        assert_success(&output);
        stdout(&output)
    };

    // Not a terminal, so each stage is printed on a line of its own.
    let out = build(&[]);
    assert_contains(&out, "             Compiling Scripts\n");
    assert!(!out.contains("fake unity"), "the log was printed:\n{out}");

    let out = build(&["-v"]);
    assert_contains(&out, "fake unity");
    assert_contains(&out, "\nDisplayProgressbar: Compiling Scripts\n");

    let out = build(&["-q"]);
    assert!(!out.contains("Compiling Scripts"), "{out}");
}

fn an_open_editor_refuses_modes_it_cannot_honour() {
    let env = TestEnv::new("editor-modes");
    env.add_builder();
    let editor = env.start_fake_editor("editor");
    let build = |mode: &str| {
        env.ucom(&["build", "webgl", "-p", &env.project_arg(), "--mode", mode])
            .output()
            .unwrap()
    };

    // The open editor would not quit, so nothing is sent to it.
    let output = build("editor-quit");
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stderr(&output), "cannot be built with --mode editor-quit");
    assert!(
        env.ipc_files().is_empty(),
        "a command was sent: {:?}",
        env.ipc_files()
    );

    // The open editor stays open, as 'editor' asks.
    let output = build("editor");
    drop(editor);
    assert_success(&output);
    assert_contains(&stdout(&output), "via editor");
}

fn build_in_an_editor_that_stays_open_ends_with_its_result() {
    let env = TestEnv::new("editor-mode");
    env.install_fake_editor();
    let build = || {
        env.ucom(&[
            "build",
            "webgl",
            "-p",
            &env.project_arg(),
            "--mode",
            "editor",
        ])
        .env(FAKE_MODE, "batch-stay")
        .output()
        .unwrap()
    };

    // The editor stays open for later builds, which need the build script installed.
    let output = build();
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stderr(&output), "ucom add builder");

    env.add_builder();
    let output = build();
    assert_success(&output);
    assert_contains(&stdout(&output), "Succeeded building");
    assert!(
        env.injected_scripts().is_empty(),
        "injected script left behind"
    );
    // The editor writes its own log; the build log is a copy, so a later build in this editor
    // does not write to the editor's log file.
    let logs = env.project().join("Logs");
    let editor_log = fs::read_to_string(logs.join("Editor.log")).unwrap();
    assert_contains(&editor_log, "-logFile");
    let build_log = fs::read_to_string(logs.join("Build-WebGL.log")).unwrap();
    assert_eq!(build_log, editor_log);
    // ucom stopped waiting once it had the result; Unity keeps running.
    #[cfg(unix)]
    {
        assert!(env.fake_is_running(), "Unity was stopped");
        env.stop_fake();
    }
}

/// On a case-insensitive file system, `logs/editor.log` is the editor's own `Logs/Editor.log`;
/// copying that file onto itself would empty it.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn editor_mode_keeps_its_log_when_the_build_log_is_that_file() {
    let env = TestEnv::new("editor-mode-same-log");
    env.install_fake_editor();
    env.add_builder();
    let same_log = env.project().join("logs").join("editor.log");

    let output = env
        .ucom(&[
            "build",
            "webgl",
            "-p",
            &env.project_arg(),
            "--mode",
            "editor",
            "--log-file",
            &same_log.to_string_lossy(),
        ])
        .env(FAKE_MODE, "batch-stay")
        .output()
        .unwrap();

    assert_success(&output);
    let log = fs::read_to_string(env.project().join("Logs").join("Editor.log")).unwrap();
    assert_contains(&log, "fake unity");
    #[cfg(unix)]
    env.stop_fake();
}

fn build_without_a_result_reports_unitys_errors() {
    let env = TestEnv::new("no-result");
    env.install_fake_editor();

    let output = env
        .ucom(&["build", "webgl", "-p", &env.project_arg()])
        .env(FAKE_MODE, "batch-no-result")
        .output()
        .unwrap();

    assert!(!output.status.success(), "{}", describe(&output));
    // Printed while Unity ran, then counted in the error.
    assert_contains(&stdout(&output), "error CS0103: broken");
    assert_contains(&stdout(&output), "Failed building");
    assert_contains(&stderr(&output), "1 error shown above");
}

/// A failed build's error lists the errors in its result, leaving out those printed while Unity
/// built.
fn failed_build_reports_the_errors_in_its_result() {
    let env = TestEnv::new("failed");
    env.install_fake_editor();

    let output = env
        .ucom(&["build", "webgl", "-p", &env.project_arg()])
        .env(FAKE_MODE, "batch-failed")
        .output()
        .unwrap();

    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stdout(&output), "error CS0103: broken");
    assert_contains(&stdout(&output), "Failed building");
    let stderr = stderr(&output);
    assert_contains(&stderr, "Only in the build report");
    assert!(!stderr.contains("CS0103"), "{stderr}");
}

fn build_with_a_profile_passes_it_to_unity() {
    let env = TestEnv::new("profile");
    env.install_fake_editor();
    env.add_build_profile();

    let output = env
        .ucom(&[
            "build",
            "--profile",
            "macos development",
            "-p",
            &env.project_arg(),
        ])
        .env(FAKE_MODE, "batch")
        .output()
        .unwrap();

    assert_success(&output);
    assert_contains(&stdout(&output), "build profile 'macOS Development'");
    // A development profile builds into Debug, for the profile's platform.
    let log = fs::read_to_string(env.project().join("Logs/Build-OSXUniversal.log")).unwrap();
    assert_contains(&log, &format!("-activeBuildProfile {PROFILE_PATH}"));
    assert_contains(&log, &format!("--ucom-build-profile {PROFILE_PATH}"));
    assert_contains(&log, "--ucom-build-target StandaloneOSX");
    assert_contains(&log, "Builds/Debug/OSXUniversal");
    assert!(!log.contains("-buildTarget"), "{log}");
}

fn a_leftover_profile_is_refused_or_deactivated_with_force() {
    let env = TestEnv::new("leftover-profile");
    env.install_fake_editor();
    env.add_build_profile();
    let settings = env.leave_profile_active();
    let build = |extra: &[&str]| {
        let project = env.project_arg();
        let mut args = vec!["build", "macos", "-p", &project];
        args.extend(extra);
        env.ucom(&args).env(FAKE_MODE, "batch").output().unwrap()
    };

    let output = build(&[]);
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stderr(&output), "'macOS Development'");
    assert_contains(&stderr(&output), "--force");
    assert!(!env.project().join("Logs/Build-OSXUniversal.log").exists());

    // A dry run shows both Unity runs.
    let output = build(&["--force", "-n"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "UnityBuilder.DeactivateBuildProfile");
    assert_contains(&stdout(&output), "UnityBuilder.Build");

    let output = build(&["--force"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "Deactivating");
    assert_contains(&stdout(&output), "Succeeded building");
    let log = fs::read_to_string(env.project().join("Logs/ucom-deactivate-profile.log")).unwrap();
    assert_contains(
        &log,
        "-executeMethod Ucom.UnityBuilder.DeactivateBuildProfile",
    );
    assert_eq!(fs::read(&settings).unwrap(), SETTINGS_WITHOUT_PROFILE);
    assert!(
        env.injected_scripts().is_empty(),
        "injected script left behind"
    );

    // With --profile there is nothing to deactivate.
    fs::write(&settings, SETTINGS_WITH_PROFILE).unwrap();
    let project = env.project_arg();
    let output = env
        .ucom(&["build", "--profile", PROFILE_PATH, "-p", &project])
        .env(FAKE_MODE, "batch")
        .output()
        .unwrap();
    assert_success(&output);
    assert!(!stdout(&output).contains("Deactivating"));
}

fn tests_with_a_profile_or_a_leftover_profile() {
    let env = TestEnv::new("test-profile");
    env.install_fake_editor();
    env.add_build_profile();
    let project = env.project_arg();
    let test = |extra: &[&str]| {
        let mut args = vec!["test", "playmode", "-p", &project];
        args.extend(extra);
        env.ucom(&args).env(FAKE_MODE, "tests").output().unwrap()
    };
    // The fake's run has a failed test, so ucom ends with exit code 2 once the tests ran.
    let output = test(&["--profile", "macOS Development"]);
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    let log = fs::read_to_string(env.project().join("Logs/ucom-tests.log")).unwrap();
    assert_contains(&log, &format!("-activeBuildProfile {PROFILE_PATH}"));
    assert!(!log.contains("-buildTarget"), "{log}");

    let settings = env.leave_profile_active();
    let output = test(&[]);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert_contains(&stderr(&output), "'macOS Development'");

    let output = test(&["--force"]);
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    assert_contains(&stdout(&output), "Deactivating");
    assert_eq!(fs::read(&settings).unwrap(), SETTINGS_WITHOUT_PROFILE);
    assert!(
        env.injected_scripts().is_empty(),
        "injected script left behind"
    );

    // An open editor has the project, so nothing is added to it and no second Unity started.
    fs::write(&settings, SETTINGS_WITH_PROFILE).unwrap();
    let editor = env.start_fake_editor("editor-silent");
    let output = test(&["--force"]);
    drop(editor);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert_contains(&stderr(&output), "open in the Unity editor");
    assert!(
        !stdout(&output).contains("Added to project"),
        "{}",
        describe(&output)
    );
    assert_eq!(fs::read(&settings).unwrap(), SETTINGS_WITH_PROFILE);
}

fn open_with_a_profile_or_a_leftover_profile() {
    let env = TestEnv::new("open-profile");
    env.install_fake_editor();
    env.add_build_profile();
    let project = env.project_arg();
    let open = |extra: &[&str]| {
        let mut args = vec!["open", "-p", &project, "--wait"];
        args.extend(extra);
        env.ucom(&args).env(FAKE_MODE, "open").output().unwrap()
    };
    let opened_with = || fs::read_to_string(env.root.join("open-args.txt")).unwrap();

    let output = open(&["--profile", "macos development"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "build profile 'macOS Development'");
    assert_contains(
        &opened_with(),
        &format!("-activeBuildProfile {PROFILE_PATH}"),
    );

    // A leftover profile: opening as it is is fine, a build target is refused without --force.
    let settings = env.leave_profile_active();
    assert_success(&open(&[]));

    let output = open(&["-t", "macos"]);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert_contains(&stderr(&output), "'macOS Development'");

    // A dry run only warns, or with --force shows both Unity runs.
    let output = open(&["-t", "macos", "-n"]);
    assert_success(&output);
    assert_contains(&stderr(&output), "'macOS Development'");
    assert!(!stdout(&output).contains("DeactivateBuildProfile"));
    let output = open(&["-t", "macos", "--force", "-n"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "UnityBuilder.DeactivateBuildProfile");
    assert_contains(&stdout(&output), "-buildTarget OSXUniversal");
    assert_eq!(fs::read(&settings).unwrap(), SETTINGS_WITH_PROFILE);

    // --force only applies with a build target.
    let output = open(&["--force"]);
    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));

    let output = open(&["-t", "macos", "--force"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "Deactivating");
    assert_eq!(fs::read(&settings).unwrap(), SETTINGS_WITHOUT_PROFILE);
    assert_contains(&opened_with(), "-buildTarget OSXUniversal");
    assert!(
        env.injected_scripts().is_empty(),
        "injected script left behind"
    );
}

fn editor_build_succeeds_and_moves_the_log() {
    let env = TestEnv::new("editor-ok");
    env.add_builder();
    let editor = env.start_fake_editor("editor");

    let output = env
        .ucom(&[
            "build",
            "webgl",
            "-p",
            &env.project_arg(),
            "-o",
            &env.path_arg("out"),
            "--log-file",
            &env.path_arg("build.log"),
        ])
        .output()
        .unwrap();
    drop(editor);

    assert_success(&output);
    assert_contains(&stdout(&output), "Succeeded building");
    assert_contains(&stdout(&output), "via editor");
    // The progress, read from what the editor logged during the build only.
    assert_contains(&stdout(&output), "Building player");
    assert!(
        !describe(&output).contains("before the build"),
        "{}",
        describe(&output)
    );
    let log = fs::read_to_string(env.root.join("build.log")).unwrap();
    assert_contains(&log, "fake editor build");
    assert!(
        env.ipc_files().is_empty(),
        "IPC files left behind: {:?}",
        env.ipc_files()
    );
}

/// A build in the open editor follows the build profile rules before anything is sent, and
/// sends the requested profile. (The fake editor does not switch profiles.)
fn an_open_editor_gets_the_build_profile() {
    let env = TestEnv::new("editor-profile");
    env.add_builder();
    env.add_build_profile();
    let settings = env.leave_profile_active();
    let editor = env.start_fake_editor("editor");
    let build = |args: &[&str]| {
        let project = env.project_arg();
        let mut all = vec!["build"];
        all.extend(args);
        all.extend(["-p", &project]);
        env.ucom(&all).output().unwrap()
    };
    let build_log = || fs::read_to_string(env.project().join("Logs/Build-OSXUniversal.log"));

    // The active profile: no --force needed.
    let output = build(&["--profile", "macos development"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "via editor");
    assert_contains(&build_log().unwrap(), &format!("profile '{PROFILE_PATH}'"));
    fs::remove_file(env.project().join("Logs/Build-OSXUniversal.log")).unwrap();

    // The leftover profile is refused before a command is sent; a dry run only warns.
    let output = build(&["macos"]);
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stderr(&output), "'macOS Development'");
    assert!(env.ipc_files().is_empty(), "{:?}", env.ipc_files());
    let output = build(&["macos", "-n"]);
    assert_success(&output);
    assert_contains(&stderr(&output), "--force");
    assert_contains(&stdout(&output), "\"build_profile\": \"\"");

    // With --force the editor gets the command, and deactivates the profile.
    let output = build(&["macos", "--force"]);
    assert_success(&output);
    assert_contains(&build_log().unwrap(), "profile ''");

    // A profile that is not the active one needs --force too.
    fs::write(&settings, SETTINGS_WITHOUT_PROFILE).unwrap();
    let output = build(&["--profile", "macos development"]);
    drop(editor);
    assert!(!output.status.success(), "{}", describe(&output));
    assert_contains(&stderr(&output), "no build profile active");
}

/// Runs `ucom test editmode` against the fake in `mode`, and checks that each test is
/// reported once and that the failed test fails the run.
fn check_test_run(label: &str, mode: &str) -> String {
    let env = TestEnv::new(label);
    env.install_fake_editor();

    let output = env
        .ucom(&["test", "editmode", "-p", &env.project_arg()])
        .env(FAKE_MODE, mode)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    let out = stdout(&output);
    for line in [
        "✗     4.087 ms  Failed: FailsOnPurpose\n      Failing on purpose\n",
        "!     0.069 ms  Skipped: IsSkipped\n",
        "✗ EditModeTests     1 passed, 1 failed, 1 skipped        7.36 ms\n",
    ] {
        assert_eq!(out.matches(line).count(), 1, "{line:?} once in:\n{out}");
    }
    assert!(
        !out.contains("EditModeTests.Passes") && !out.contains("ms  Passes"),
        "{out}"
    );
    assert_contains(
        &out,
        "Result: Error. 1 passed, 1 failed, 1 skipped in 0.10s",
    );
    let log = fs::read_to_string(env.project().join("Logs/ucom-tests.log")).unwrap();
    assert_contains(&log, "-automated");
    out
}

fn test_run_reports_each_test_once() {
    let out = check_test_run("tests", "tests");
    // Reported while the tests ran, so before the lines about the finished run.
    let failed = out.find("Failed: FailsOnPurpose").unwrap();
    assert!(failed < out.find("Finished").unwrap(), "{out}");
}

fn test_run_without_progress_reports_from_the_results() {
    let out = check_test_run("tests-silent", "tests-silent");
    let failed = out.find("Failed: FailsOnPurpose").unwrap();
    assert!(failed > out.find("Finished").unwrap(), "{out}");
}

/// A class that failed in its tear down fails the run, although Unity exits with 0.
fn test_run_with_a_failed_tear_down_fails() {
    let env = TestEnv::new("tests-tear-down");
    env.install_fake_editor();

    let output = env
        .ucom(&["test", "editmode", "-p", &env.project_arg()])
        .env(FAKE_MODE, "tests-tear-down")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    let out = stdout(&output);
    assert_contains(&out, "Failed: OneTimeTearDown\n      tear down broke\n");
    assert_contains(&out, "1 skipped, 1 class failed in 0.10s");
}

/// A run that stops early shows the tests that failed, but no totals for the unfinished class.
fn test_run_that_crashes_has_no_totals_for_the_last_class() {
    let env = TestEnv::new("tests-crash");
    env.install_fake_editor();

    for mode in ["tests-crash", "tests-exit"] {
        let output = env
            .ucom(&["test", "editmode", "-p", &env.project_arg()])
            .env(FAKE_MODE, mode)
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        let out = stdout(&output);
        assert_contains(&out, "Failed: FailsOnPurpose");
        assert!(!out.contains("1 passed"), "{mode}: {out}");
    }
}

fn test_run_with_the_log_on_stdout_shows_the_log() {
    let env = TestEnv::new("tests-stdout");
    env.install_fake_editor();

    let output = env
        .ucom(&[
            "test",
            "editmode",
            "-p",
            &env.project_arg(),
            "--results",
            "all",
            "--show-categories",
            "--show-assemblies",
            "--",
            "-logFile",
            "-",
        ])
        .env(FAKE_MODE, "tests")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2), "{}", describe(&output));
    let out = stdout(&output);
    // Unity's log, as before ucom read it for the progress.
    assert_contains(&out, "fake unity");
    // The tests come from the report, once each, and there is no log file to point to.
    assert_eq!(out.matches("Failed: FailsOnPurpose").count(), 1, "{out}");
    assert_contains(
        &out,
        "\nCategories in this run:\n  Failing           1 test\n  Uncategorized     2 tests\n\
         \nAssemblies in this run:\n  Game.Tests     3 tests\n",
    );
    // With --results all, every test.
    assert_contains(&out, "✓     3.204 ms  Passes\n");
    assert!(!out.contains(" Log "), "{out}");
    assert!(!env.project().join("Logs/ucom-tests.log").exists());
}

fn new_passes_the_template_to_unity() {
    let env = TestEnv::new("new-template");
    env.install_fake_editor();
    let archive = env.add_project_template();
    let game = env.path_arg("Game");
    let new = |extra: &[&str]| env.new_project(&game, "create", extra);

    let output = env.ucom(&["editor", "templates"]).output().unwrap();
    assert_success(&output);
    assert_contains(&stdout(&output), "universal-3d");
    assert_contains(&stdout(&output), "  - universal-3d  6000.0\n");
    assert!(!stdout(&output).contains("- universal-3d\n"));

    // Without a value, --template lists the same, with or without a directory.
    let list = stdout(&output);
    let output = env
        .ucom(&["new", "-u", UNITY_VERSION, "--template"])
        .output()
        .unwrap();
    assert_success(&output);
    assert_eq!(stdout(&output), list);
    let output = new(&["--template"]);
    assert_success(&output);
    assert_eq!(stdout(&output), list);
    assert!(!Path::new(&game).exists());

    // Anything else needs the directory.
    for args in [&["--template", "universal-3d"][..], &[]] {
        let output = env
            .ucom(&["new", "-u", UNITY_VERSION])
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{}", describe(&output));
        assert_contains(&stderr(&output).to_lowercase(), "directory");
    }

    // Other installed versions, without templates: a newer one, and an older one of the series.
    for version in ["6000.0.0f1", "7000.0.0a1"] {
        let exe = env
            .root
            .join("Editors")
            .join(version)
            .join(EDITOR_EXE_SUB_PATH);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(exe, "").unwrap();
    }
    let output = env.ucom(&["editor", "templates"]).output().unwrap();
    assert_contains(&stdout(&output), "  - universal-3d  6000.0\n");
    // The newer version has to download it.
    assert_contains(
        &stdout(&output),
        "  - universal-3d  (not for 6000.0, which includes it)\n",
    );
    let output = env
        .ucom(&["editor", "templates", "-u", "6000.0.1f1"])
        .output()
        .unwrap();
    assert_eq!(stdout(&output), list);

    // Nothing is created for a template that does not exist.
    for template in ["nothere", "./nothere.tgz"] {
        let output = new(&["--template", template]);
        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        assert_contains(&stderr(&output), "nothere");
        assert!(!Path::new(&game).exists(), "{template}");
    }
    let output = new(&["--template", "nothere"]);
    assert_contains(&stderr(&output), "Available: universal-3d");
    let output = env
        .ucom(&["new", "-u", UNITY_VERSION, "--template", "MyGame"])
        .output()
        .unwrap();
    assert_contains(&stderr(&output), "'MyGame' is the --template value");

    // In any case, also for the full package name.
    for template in ["Universal-3D", "Com.Unity.Template.URP-blank"] {
        let output = new(&["--template", template, "-n"]);
        assert_success(&output);
        assert_contains(&stdout(&output), "urp-blank-17.2.6.tgz");
    }

    let output = new(&["--template", "universal-3d", "--wait"]);
    assert_success(&output);
    let runs = env.unity_runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_contains(
        &runs[0],
        &format!("-cloneFromTemplate {}", archive.display()),
    );
    assert!(!runs[0].contains("-batchmode"), "{runs:?}");
}

fn new_adds_the_builder_after_unity_created_the_project() {
    let env = TestEnv::new("new-template-builder");
    env.install_fake_editor();
    env.add_project_template();
    let new = |name: &str, mode: &str, extra: &[&str]| {
        let mut args = vec!["--template", "universal-3d", "--add", "builder", "--wait"];
        args.extend(extra);
        env.new_project(&env.path_arg(name), mode, &args)
    };
    let has_builder = |name: &str| {
        env.root
            .join(name)
            .join("Assets/Plugins/Ucom/Editor/UnityBuilder.cs")
            .exists()
    };

    // A dry run shows both Unity runs.
    let output = new("DryRun", "create", &["-n"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "-batchmode -quit -createProject");
    assert_contains(&stdout(&output), "-projectPath");
    assert!(env.unity_runs().is_empty());

    assert_success(&new("Opened", "create", &["--", "-extra"]));
    assert!(has_builder("Opened"));
    let runs = env.unity_runs();
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert_contains(&runs[0], "-batchmode -quit -createProject");
    assert!(runs[1].contains("-projectPath") && !runs[1].contains("-batchmode"));
    // The extra arguments are for creating the project.
    assert!(runs[0].contains("-extra") && !runs[1].contains("-extra"));

    assert_success(&new("Quit", "create", &["--quit"]));
    assert!(has_builder("Quit"));
    assert_eq!(env.unity_runs().len(), 3);

    // If Unity fails, the script is not added and the editor does not open.
    let output = new("Failed", "create-failed", &[]);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert_contains(&stderr(&output), "could not create the project");
    assert!(!has_builder("Failed"));
    assert_eq!(env.unity_runs().len(), 4);

    // A log from an earlier run does not explain the failure, and the directory must go.
    let log = env.path_arg("old.log");
    fs::write(&log, "Assets/A.cs(1,2): error CS0103: old\n").unwrap();
    let output = new("OldLog", "create-failed", &["--", "-logFile", &log]);
    assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
    assert!(
        !describe(&output).contains("CS0103"),
        "{}",
        describe(&output)
    );
    assert_contains(&stderr(&output), "before trying again");

    // With the log on stdout, it is shown.
    let output = new("Stdout", "create", &["--quit", "--", "-logFile", "-"]);
    assert_success(&output);
    assert_contains(&stdout(&output), "fake unity log");
    let runs = env.unity_runs();
    assert!(!runs.last().unwrap().contains("ucom-new.log"), "{runs:?}");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    /// Unix only, since it needs its own cache, which holds the registry's answer and the template
    /// so that nothing is downloaded.
    pub fn new_uses_a_downloaded_template() {
        let env = TestEnv::new("new-download");
        env.install_fake_editor();
        let archive = env.cache_dir().join("com.unity.template.fps-5.1.6.tgz");
        fs::write(&archive, "").unwrap();
        fs::write(
            env.cache_dir()
                .join("https___packages_unity_com_com_unity_template_fps"),
            r#"{"versions":{
                "5.1.6":{"unity":"6000.0","dist":{"tarball":"http://127.0.0.1:9/a"}},
                "6.0.0":{"unity":"6000.6","dist":{"tarball":"http://127.0.0.1:9/b"}}}}"#,
        )
        .unwrap();

        let output = env.ucom(&["editor", "templates"]).output().unwrap();
        assert_success(&output);
        assert_contains(&stdout(&output), "  - fps\n");

        let output = env.ucom(&["cache", "list"]).output().unwrap();
        assert_success(&output);
        assert_contains(&stdout(&output), "Project templates\n  - fps 5.1.6 ");

        let new = |extra: &[&str]| {
            let mut args = vec!["--template", "fps", "--wait"];
            args.extend(extra);
            env.new_project(&env.path_arg("Game"), "create", &args)
        };
        assert_success(&new(&[]));
        let runs = env.unity_runs();
        assert_contains(
            &runs[0],
            &format!("-cloneFromTemplate {}", archive.display()),
        );

        // Not in the cache: a dry run does not download it, and a failed download leaves nothing.
        fs::remove_file(&archive).unwrap();
        fs::remove_dir_all(env.root.join("Game")).unwrap();
        let output = new(&["-n"]);
        assert_success(&output);
        assert_contains(&stdout(&output), &archive.to_string_lossy());
        let output = new(&[]);
        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        assert_contains(&stderr(&output), "com.unity.template.fps 5.1.6");
        assert!(!env.root.join("Game").exists());
        assert_eq!(env.unity_runs().len(), 1);
    }

    pub fn cancelled_template_download_leaves_nothing() {
        let env = TestEnv::new("new-download-cancel");
        env.install_fake_editor();
        // A server that sends the template very slowly.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/fps.tgz", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n");
            while stream.write_all(b"x").is_ok() {
                thread::sleep(Duration::from_millis(50));
            }
        });
        fs::write(
            env.cache_dir()
                .join("https___packages_unity_com_com_unity_template_fps"),
            format!(
                r#"{{"versions":{{"5.1.6":{{"unity":"6000.0","dist":{{"tarball":"{url}"}}}}}}}}"#
            ),
        )
        .unwrap();
        let archives = || {
            fs::read_dir(env.cache_dir())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains("fps-5.1.6"))
                .count()
        };

        let game = env.path_arg("Game");
        let ucom = RunningUcom::spawn(
            env.ucom(&["new", &game, "-u", UNITY_VERSION, "--template", "fps"])
                .env(FAKE_MODE, "create"),
        );
        wait_until("the download to start", || archives() > 0);
        ucom.ctrl_c();
        let output = ucom.wait();

        assert_eq!(
            output.status.signal(),
            Some(libc::SIGINT),
            "{}",
            describe(&output)
        );
        assert_contains(&stderr(&output), "Cancelled");
        assert_eq!(archives(), 0, "partial download left behind");
        assert!(!Path::new(&game).exists());
        assert!(env.unity_runs().is_empty());
    }

    /// Unix only, since it needs its own release cache. Only dry runs, so that Unity Hub is not
    /// opened.
    pub fn modules_are_added_to_an_installed_editor() {
        let env = TestEnv::new("add-modules");
        env.install_fake_editor();
        env.seed_release_cache(&format!(
            r#"{{"version":"{UNITY_VERSION}","releaseDate":"2024-01-01T00:00:00Z","stream":"LTS",
            "releaseNotes":{{"type":"MD","url":""}},"shortRevision":"abc","skuFamily":"CLASSIC",
            "unityHubDeepLink":"unityhub://{UNITY_VERSION}/abc"}}"#
        ));
        let add = |args: &[&str]| {
            let project = env.project_arg();
            let mut all = vec!["install", "-n"];
            all.extend(args);
            if args[0] == "--module" {
                all.extend(["-p", &project]);
            }
            env.ucom(&all).output().unwrap()
        };

        let output = add(&["--module", "android"]);
        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        assert_contains(&stderr(&output), "Unity Hub did not install");

        fs::write(
            env.root
                .join("Editors")
                .join(UNITY_VERSION)
                .join("modules.json"),
            r#"[{"id":"android","name":"Android Build Support","selected":false,"category":"Platforms"},
                {"id":"ios","name":"iOS Build Support","selected":false,"category":"Platforms"},
                {"id":"language-ja","name":"Japanese","selected":false,"category":"Language packs"},
                {"id":"webgl","name":"Web Build Support","selected":true,"category":"Platforms"}]"#,
        )
        .unwrap();

        // The project's version, and one that matches a pattern.
        let link = format!("unityhub://{UNITY_VERSION}/abc/module=android&module=ios");
        for version in [&[][..], &["6000.0"]] {
            let modules = [
                "--module", "android", "--module", "ios", "--module", "webgl",
            ];
            let args = [version, &modules].concat();
            let output = add(&args);
            assert_success(&output);
            assert_contains(&stdout(&output), &link);
            assert_contains(&stdout(&output), "already has Web\n");
        }

        let output = add(&["6000.0", "--module"]);
        assert_success(&output);
        assert_contains(&stdout(&output), "Installed\n  - webgl ");
        assert_contains(&stdout(&output), "Available\n  - android ");
        assert!(!stdout(&output).contains("language-ja"));
        assert_contains(
            &stdout(&output),
            &format!("ucom install {UNITY_VERSION} --module <NAME>"),
        );

        let output = add(&["--module", "webgl"]);
        assert_success(&output);
        assert!(
            !stdout(&output).contains("unityhub"),
            "{}",
            describe(&output)
        );
        let output = add(&["--module", "6000.0"]);
        assert_contains(&stderr(&output), "'6000.0' is not a module");
        let output = add(&["--module", "web"]);
        assert_contains(&stderr(&output), "'web'. Available: android, ios");
        let output = add(&["6000.9", "--module", "ios"]);
        assert_eq!(output.status.code(), Some(1), "{}", describe(&output));
        assert_contains(&stderr(&output), "ucom install 6000.9");

        // A build for a platform without its module says how to add it.
        let output = env
            .ucom(&["build", "android", "-p", &env.project_arg()])
            .output()
            .unwrap();
        assert_contains(
            &stderr(&output),
            &format!("ucom install {UNITY_VERSION} --module android"),
        );
    }

    /// Unix only, since it needs its own release cache.
    pub fn the_first_editor_can_be_installed() {
        let env = TestEnv::new("first-editor");
        fs::create_dir_all(env.root.join("Editors")).unwrap();
        let link = format!("unityhub://{UNITY_VERSION}/abc");
        env.seed_release_cache(&format!(
            r#"{{"version":"{UNITY_VERSION}","releaseDate":"2024-01-01T00:00:00Z","stream":"LTS",
            "releaseNotes":{{"type":"MD","url":""}},"shortRevision":"abc","skuFamily":"CLASSIC",
            "unityHubDeepLink":"{link}"}}"#
        ));

        // A dry run, so that Unity Hub is not opened.
        let install = || {
            env.ucom(&["install", UNITY_VERSION, "-n"])
                // Nothing listens there, so the editor's size cannot be looked up.
                .env("ALL_PROXY", "http://127.0.0.1:9")
                .env_remove("NO_PROXY")
                .env_remove("no_proxy")
                .output()
                .unwrap()
        };
        let output = install();
        assert_success(&output);
        assert_contains(&stdout(&output), &link);
        assert!(
            !stdout(&output).contains("download"),
            "{}",
            describe(&output)
        );

        // The folder of an editor that was removed does not count as installed.
        fs::create_dir(env.root.join("Editors").join(UNITY_VERSION)).unwrap();
        assert_contains(&stdout(&install()), &link);

        // The default editor directory does not exist before the first editor is installed, but
        // one that is set must.
        fs::remove_dir_all(env.root.join("Editors")).unwrap();
        let output = install();
        assert!(!output.status.success(), "{}", describe(&output));
        assert_contains(&stderr(&output), "is not a directory");
    }

    pub fn cancelled_batch_build_removes_the_injected_script() {
        let env = TestEnv::new("batch-cancel");
        env.install_fake_editor();

        let ucom = RunningUcom::spawn(
            env.ucom(&["build", "webgl", "-p", &env.project_arg(), "-q"])
                .env(FAKE_MODE, "batch-wait"),
        );
        wait_until("the fake Unity to start", || {
            env.root.join("fake.pid").exists()
        });
        assert!(!env.injected_scripts().is_empty(), "no script was injected");

        ucom.ctrl_c();
        let output = ucom.wait();

        assert_eq!(
            output.status.signal(),
            Some(libc::SIGINT),
            "{}",
            describe(&output)
        );
        assert_contains(&stderr(&output), "Cancelled");
        assert!(
            env.injected_scripts().is_empty(),
            "injected script left behind"
        );
        assert!(!env.fake_is_running(), "the fake Unity is still running");
    }

    pub fn second_ctrl_c_kills_a_unity_that_ignores_it() {
        let env = TestEnv::new("batch-force");
        env.install_fake_editor();

        let ucom = RunningUcom::spawn(
            env.ucom(&["build", "webgl", "-p", &env.project_arg(), "-q"])
                .env(FAKE_MODE, "batch-ignore-ctrl-c"),
        );
        wait_until("the fake Unity to start", || {
            env.root.join("fake.pid").exists()
        });

        let start = Instant::now();
        ucom.ctrl_c();
        thread::sleep(Duration::from_millis(500));
        // The fake ignored the first Ctrl+C, so ucom is still waiting for it.
        assert!(
            env.fake_is_running(),
            "the fake Unity did not ignore Ctrl+C"
        );
        ucom.ctrl_c();
        let output = ucom.wait();

        // Without the second Ctrl+C, ucom would wait 10 s before killing the fake.
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
        assert_eq!(
            output.status.signal(),
            Some(libc::SIGINT),
            "{}",
            describe(&output)
        );
        assert!(
            env.injected_scripts().is_empty(),
            "injected script left behind"
        );
        assert!(!env.fake_is_running(), "the fake Unity is still running");
    }

    pub fn cancelled_editor_build_removes_the_command_file() {
        let env = TestEnv::new("editor-cancel");
        env.add_builder();
        // An editor that never answers, as if it were busy building.
        let mut editor = env.start_fake_editor("editor-silent");

        // ucom gets its own process group, so the Ctrl+C does not reach the editor.
        let ucom = RunningUcom::spawn(&mut env.ucom(&["build", "webgl", "-p", &env.project_arg()]));
        wait_until("the command file", || !env.ipc_files().is_empty());

        ucom.ctrl_c();
        let output = ucom.wait();

        assert_eq!(
            output.status.signal(),
            Some(libc::SIGINT),
            "{}",
            describe(&output)
        );
        assert_contains(&stderr(&output), "Stopped waiting for the Unity editor");
        assert!(
            env.ipc_files().is_empty(),
            "IPC files left behind: {:?}",
            env.ipc_files()
        );
        assert!(editor.is_running(), "the editor was stopped");
    }
}

//
// Test environment
//

/// A temporary folder with a minimal Unity project, an isolated cache, and room for a fake
/// editor installation. Removed when dropped.
struct TestEnv {
    root: PathBuf,
}

impl TestEnv {
    fn new(label: &str) -> Self {
        let root = env::temp_dir().join(format!("ucom-fake-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let env = Self { root };

        let version_file = env.project().join("ProjectSettings/ProjectVersion.txt");
        fs::create_dir_all(version_file.parent().unwrap()).unwrap();
        fs::write(&version_file, format!("m_EditorVersion: {UNITY_VERSION}\n")).unwrap();
        fs::create_dir_all(env.project().join("Assets")).unwrap();
        env.seed_release_cache("");
        env
    }

    fn project(&self) -> PathBuf {
        self.root.join("Project")
    }

    fn project_arg(&self) -> String {
        self.project().to_string_lossy().into_owned()
    }

    fn path_arg(&self, name: &str) -> String {
        self.root.join(name).to_string_lossy().into_owned()
    }

    /// A `ucom` command with this environment's cache and editor directory.
    fn ucom(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ucom"));
        cmd.args(args)
            .env("UCOM_EDITOR_DIR", self.root.join("Editors"))
            .env("HOME", self.root.join("home"))
            .env("XDG_CACHE_HOME", self.root.join("home/.cache"))
            .env("UCOM_FAKE_DIR", &self.root)
            .env_remove(FAKE_MODE)
            .env("NO_COLOR", "1");
        cmd
    }

    /// This environment's cache directory, except on Windows.
    fn cache_dir(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root.join("home/Library/Caches/ucom")
        } else {
            self.root.join("home/.cache/ucom")
        }
    }

    /// Writes a fresh release data cache with `releases` (JSON objects, or nothing), so that ucom
    /// does not download anything.
    /// On Windows the cache directory cannot be redirected, so ucom uses the real one there.
    fn seed_release_cache(&self, releases: &str) {
        let cache = self.cache_dir();
        fs::create_dir_all(&cache).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        fs::write(
            cache.join("releases_dataset.json"),
            format!(r#"{{"lastUpdate":"{now}","lastFullUpdate":"{now}","suggestedVersion":null,"releases":[{releases}]}}"#),
        )
        .unwrap();
    }

    /// Installs this program as the Unity editor in the editor directory, for batch builds, with
    /// the player folders of the Web and desktop platform modules (not Android).
    fn install_fake_editor(&self) {
        let editor_dir = self.root.join("Editors").join(UNITY_VERSION);
        copy_self_to(&editor_dir.join(EDITOR_EXE_SUB_PATH));
        for engine in [
            "WebGLSupport",
            "MacStandaloneSupport/Variations/mono",
            "WindowsStandaloneSupport/Variations/mono",
            "LinuxStandaloneSupport/Variations/mono",
        ] {
            fs::create_dir_all(editor_dir.join("PlaybackEngines").join(engine)).unwrap();
        }
    }

    /// Adds the template Universal 3D to the fake editor, and returns its archive.
    fn add_project_template(&self) -> PathBuf {
        let dir = self
            .root
            .join("Editors")
            .join(UNITY_VERSION)
            .join("Editor/Data/Resources/PackageManager/ProjectTemplates");
        fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("com.unity.template.urp-blank-17.2.6.tgz");
        fs::write(&archive, "").unwrap();
        archive
    }

    /// Runs `ucom new` without Git for the project `dir`, with the fake Unity in `mode`.
    fn new_project(&self, dir: &str, mode: &str, extra: &[&str]) -> Output {
        let mut args = vec!["new", dir, "-u", UNITY_VERSION, "--no-git"];
        args.extend(extra);
        self.ucom(&args).env(FAKE_MODE, mode).output().unwrap()
    }

    /// The arguments of each run of the fake Unity in a `create` mode.
    fn unity_runs(&self) -> Vec<String> {
        fs::read_to_string(self.root.join("create-args.txt"))
            .map(|text| text.lines().map(ToOwned::to_owned).collect())
            .unwrap_or_default()
    }

    /// Adds the development build profile of `test-projects/unity6` at [`PROFILE_PATH`].
    fn add_build_profile(&self) {
        let path = self.project().join(PROFILE_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            include_str!("../test-projects/unity6/Assets/Profiles/macOS Development.asset"),
        )
        .unwrap();
        let mut meta = path.into_os_string();
        meta.push(".meta");
        fs::write(
            meta,
            include_str!("../test-projects/unity6/Assets/Profiles/macOS Development.asset.meta"),
        )
        .unwrap();
    }

    /// Writes `Library/EditorUserBuildSettings.asset` with the profile of [`add_build_profile`]
    /// active, and returns its path.
    fn leave_profile_active(&self) -> PathBuf {
        let settings = self.project().join("Library/EditorUserBuildSettings.asset");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(&settings, SETTINGS_WITH_PROFILE).unwrap();
        settings
    }

    /// Installs the builder script, which editor builds require.
    fn add_builder(&self) {
        let output = self
            .ucom(&["add", "builder", "-p", &self.project_arg()])
            .output()
            .unwrap();
        assert_success(&output);
    }

    /// Starts this program as an open editor with the project, in the given fake mode.
    fn start_fake_editor(&self, mode: &str) -> FakeEditor {
        let exe = self.root.join("OpenEditor").join(EDITOR_EXE_NAME);
        copy_self_to(&exe);
        let child = Command::new(&exe)
            .args(["-projectPath", &self.project_arg()])
            .args(["-logFile", &self.path_arg("editor.log")])
            .env(FAKE_MODE, mode)
            .env("UCOM_FAKE_DIR", &self.root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Give the process time to appear in the process list.
        thread::sleep(Duration::from_millis(300));
        FakeEditor(child)
    }

    /// The temporary build script folders in the project's `Assets` folder.
    fn injected_scripts(&self) -> Vec<PathBuf> {
        files_in(&self.project().join("Assets"))
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Ucom-")
            })
            .collect()
    }

    /// The files in the project's editor command and result folders.
    fn ipc_files(&self) -> Vec<PathBuf> {
        let temp = self.project().join("Temp");
        let mut files = files_in(&temp.join("ucom-commands"));
        files.extend(files_in(&temp.join("ucom-results")));
        files
    }

    /// The PID of the batch fake, from `fake.pid`.
    #[cfg(unix)]
    fn fake_pid(&self) -> i32 {
        fs::read_to_string(self.root.join("fake.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// Whether the batch fake whose PID is in `fake.pid` is still running.
    #[cfg(unix)]
    fn fake_is_running(&self) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(self.fake_pid(), 0) == 0 }
    }

    /// Stops the batch fake whose PID is in `fake.pid`.
    #[cfg(unix)]
    fn stop_fake(&self) {
        // SAFETY: signals a process this test started; no memory is involved.
        unsafe { libc::kill(self.fake_pid(), libc::SIGKILL) };
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A fake editor started by a test. Killed when dropped.
struct FakeEditor(Child);

impl FakeEditor {
    #[cfg(unix)]
    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for FakeEditor {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "macos")]
const EDITOR_EXE_SUB_PATH: &str = "Unity.app/Contents/MacOS/Unity";
#[cfg(target_os = "windows")]
const EDITOR_EXE_SUB_PATH: &str = r"Editor\Unity.exe";
#[cfg(target_os = "linux")]
const EDITOR_EXE_SUB_PATH: &str = "Editor/Unity";

const EDITOR_EXE_NAME: &str = if cfg!(windows) { "Unity.exe" } else { "Unity" };

fn copy_self_to(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(env::current_exe().unwrap(), path).unwrap();
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    match fs::read_dir(dir) {
        Ok(entries) => entries.map(|e| e.unwrap().path()).collect(),
        Err(_) => Vec::new(),
    }
}

//
// Assertions and process helpers
//

const TIMEOUT: Duration = Duration::from_secs(30);

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn describe(output: &Output) -> String {
    format!(
        "status: {}\n--- stdout\n{}\n--- stderr\n{}",
        output.status,
        stdout(output),
        stderr(output)
    )
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "ucom failed\n{}", describe(output));
}

fn assert_contains(text: &str, expected: &str) {
    assert!(text.contains(expected), "expected {expected:?} in:\n{text}");
}

/// A ucom process started by a test, in a process group of its own (as a terminal would run
/// it). Its output is read while it runs, so it never blocks on a full pipe. If the test fails
/// before waiting for it, the whole group is killed, including any fake Unity it started.
#[cfg(unix)]
struct RunningUcom {
    child: Option<Child>,
    stdout: Option<thread::JoinHandle<Vec<u8>>>,
    stderr: Option<thread::JoinHandle<Vec<u8>>>,
}

#[cfg(unix)]
impl RunningUcom {
    fn spawn(cmd: &mut Command) -> Self {
        use std::io::Read;
        use std::os::unix::process::CommandExt;

        let mut child = cmd
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let read_all = |mut pipe: Box<dyn Read + Send>| {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                bytes
            })
        };
        let stdout = child.stdout.take().map(|p| read_all(Box::new(p)));
        let stderr = child.stderr.take().map(|p| read_all(Box::new(p)));
        Self {
            child: Some(child),
            stdout,
            stderr,
        }
    }

    /// Sends Ctrl+C to ucom's process group, as a terminal would.
    fn ctrl_c(&self) {
        signal_group(self.child.as_ref().unwrap(), libc::SIGINT);
    }

    /// Waits for ucom to exit, at most [`TIMEOUT`], and returns its output.
    fn wait(mut self) -> Output {
        let mut child = self.child.take().unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > TIMEOUT {
                self.child = Some(child);
                panic!("ucom did not exit within {TIMEOUT:?}");
            }
            thread::sleep(Duration::from_millis(50));
        };
        // A process ucom started may still hold the pipes; it is part of the group.
        signal_group(&child, libc::SIGKILL);
        let read = |handle: Option<thread::JoinHandle<Vec<u8>>>| {
            handle.map(|h| h.join().unwrap()).unwrap_or_default()
        };
        Output {
            status,
            stdout: read(self.stdout.take()),
            stderr: read(self.stderr.take()),
        }
    }
}

/// Sends `signal` to the process group that `child` leads.
#[cfg(unix)]
fn signal_group(child: &Child, signal: i32) {
    let group = i32::try_from(child.id()).unwrap();
    // SAFETY: signals a process group this test created; no memory is involved.
    unsafe { libc::kill(-group, signal) };
}

#[cfg(unix)]
impl Drop for RunningUcom {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            signal_group(&child, libc::SIGKILL);
            let _ = child.wait();
        }
    }
}

#[cfg(unix)]
fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

//
// The fake Unity
//

mod fake {
    use super::*;

    /// Runs as a fake Unity. Modes:
    ///
    /// - `batch`: writes its arguments to the `-logFile` log, a successful result to
    ///   `--ucom-result-file`, and exits.
    /// - `batch-stay`: like `batch`, then keeps running, as an editor with a window.
    /// - `batch-no-result`: writes a compile error to the log and exits with 1, without a result,
    ///   as Unity does when the project's scripts do not compile.
    /// - `batch-wait`: writes the log, then runs until Ctrl+C ends it.
    /// - `batch-ignore-ctrl-c`: like `batch-wait`, but ignores Ctrl+C (Unix only).
    /// - `editor`: an open editor that answers build commands with a successful result. Writes
    ///   an error to its `-logFile` log when it starts, and build lines when it builds.
    /// - `editor-silent`: an open editor that never answers.
    /// - `open`: an editor opened with `ucom open`: writes its arguments to `open-args.txt` in the
    ///   test folder, and exits.
    /// - `create`: started by `ucom new`: adds its arguments as a line to `create-args.txt` in the
    ///   test folder, replaces `Assets` if it creates a project from a template, and exits.
    /// - `create-failed`: like `create`, but exits with 1, leaving an empty project directory.
    /// - `tests`: a test run with one failed, one skipped and one passed test. Writes the test
    ///   progress messages to the log and the results to `-testResults`, and exits with 2.
    /// - `tests-crash`: like `tests`, but exits with 1 after the last test, without results.
    /// - `tests-tear-down`: like `tests`, but the class also failed in its tear down, and it exits
    ///   with 0, as Unity does when no test failed.
    /// - `tests-exit`: like `tests-crash`, but exits with 0.
    /// - `tests-silent`: like `tests`, without progress messages, as an old test framework.
    ///
    /// Started to deactivate the build profile, any mode writes settings without one instead.
    ///
    /// With `-logFile -`, the log goes to stdout, as Unity's does.
    ///
    /// Every mode stops by itself after 60 s, so a failed test leaves nothing running.
    pub fn run(mode: &str) -> ExitCode {
        let args: Vec<String> = env::args().collect();
        let arg_after = |flag: &str| {
            args.iter()
                .position(|a| a.eq_ignore_ascii_case(flag))
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        // Tests wait for this file before sending Ctrl+C, so it is written once the fake is set
        // up, not earlier.
        let announce_started = || {
            if let Ok(dir) = env::var("UCOM_FAKE_DIR") {
                let _ = fs::write(
                    Path::new(&dir).join("fake.pid"),
                    std::process::id().to_string(),
                );
            }
        };

        // Writes the arguments and `text` to the `-logFile` log, if there is one.
        let write_log = |text: String| {
            if let Some(log) = arg_after("-logFile") {
                // Unity creates the log's folder.
                if let Some(dir) = Path::new(&log).parent() {
                    let _ = fs::create_dir_all(dir);
                }
                let _ = fs::write(&log, format!("fake unity {}\n{text}", args.join(" ")));
            }
        };

        // In any mode, as Unity runs the builder script before the build or the tests.
        if args
            .iter()
            .any(|a| a == "Ucom.UnityBuilder.DeactivateBuildProfile")
        {
            let project = PathBuf::from(arg_after("-projectPath").expect("no -projectPath"));
            write_log(String::new());
            fs::write(
                project.join("Library/EditorUserBuildSettings.asset"),
                SETTINGS_WITHOUT_PROFILE,
            )
            .unwrap();
            return ExitCode::SUCCESS;
        }

        match mode {
            "batch"
            | "batch-failed"
            | "batch-stay"
            | "batch-no-result"
            | "batch-wait"
            | "batch-ignore-ctrl-c" => {
                #[cfg(unix)]
                if mode == "batch-ignore-ctrl-c" {
                    // SAFETY: changes this process's own signal disposition only.
                    unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
                }
                let mut text = String::from("DisplayProgressbar: Compiling Scripts\n");
                if matches!(mode, "batch-no-result" | "batch-failed") {
                    text.push_str("Assets/A.cs(1,2): error CS0103: broken\n");
                }
                write_log(text);
                if mode == "batch-no-result" {
                    return ExitCode::FAILURE;
                }
                if matches!(mode, "batch" | "batch-failed" | "batch-stay") {
                    let result_file = arg_after("--ucom-result-file").expect("no result file");
                    let output = arg_after("--ucom-build-output").unwrap_or_default();
                    let platform = arg_after("--ucom-build-target").unwrap_or_default();
                    // A report error that Unity logged, and one it did not.
                    let errors: &[&str] = if mode == "batch-failed" {
                        &["error CS0103: broken", "Only in the build report"]
                    } else {
                        &[]
                    };
                    write_result(Path::new(&result_file), "", &output, &platform, errors);
                }
                announce_started();
                match mode {
                    "batch" => ExitCode::SUCCESS,
                    "batch-failed" => ExitCode::FAILURE,
                    _ => {
                        thread::sleep(Duration::from_secs(60));
                        ExitCode::SUCCESS
                    }
                }
            }
            "open" => {
                // An editor that is opened and closed again; the test reads its arguments.
                let dir = env::var("UCOM_FAKE_DIR").expect("no UCOM_FAKE_DIR");
                fs::write(Path::new(&dir).join("open-args.txt"), args.join(" ")).unwrap();
                ExitCode::SUCCESS
            }
            "create" | "create-failed" => {
                let dir = env::var("UCOM_FAKE_DIR").expect("no UCOM_FAKE_DIR");
                let mut runs = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(Path::new(&dir).join("create-args.txt"))
                    .unwrap();
                writeln!(runs, "{}", args[1..].join(" ")).unwrap();
                if arg_after("-logFile").as_deref() == Some("-") {
                    println!("fake unity log");
                }
                let project = arg_after("-createProject");
                if let Some(project) = &project {
                    fs::create_dir_all(project).unwrap();
                }
                if mode == "create-failed" {
                    return ExitCode::FAILURE;
                }
                if arg_after("-cloneFromTemplate").is_some() {
                    let project = project.expect("no -createProject");
                    let assets = Path::new(&project).join("Assets");
                    let _ = fs::remove_dir_all(&assets);
                    fs::create_dir_all(assets.join("Scenes")).unwrap();
                }
                ExitCode::SUCCESS
            }
            "tests" | "tests-crash" | "tests-exit" | "tests-tear-down" | "tests-silent" => {
                let mut log = format!("fake unity {}\n", args.join(" "));
                if mode != "tests-silent" {
                    log.push_str(UTP_LOG);
                }
                match arg_after("-logFile").expect("no -logFile").as_str() {
                    "-" => print!("{log}"),
                    path => fs::write(path, log).unwrap(),
                }
                match mode {
                    "tests-crash" => return ExitCode::FAILURE,
                    "tests-exit" => return ExitCode::SUCCESS,
                    _ => {}
                }
                let results = arg_after("-testResults").expect("no -testResults");
                if mode == "tests-tear-down" {
                    let failure = "<failure><message>tear down broke</message></failure>";
                    let xml = RESULTS
                        .replace(r#"site="Child""#, r#"site="TearDown""#)
                        .replacen("</test-suite>", &format!("{failure}</test-suite>"), 1);
                    fs::write(results, xml).unwrap();
                    return ExitCode::SUCCESS;
                }
                fs::write(results, RESULTS).unwrap();
                ExitCode::from(2)
            }
            "editor" | "editor-silent" => {
                let project = PathBuf::from(arg_after("-projectPath").expect("no -projectPath"));
                let log = arg_after("-logFile").map(PathBuf::from);
                if let Some(log) = &log {
                    // Logged before any build, so not part of one.
                    fs::write(log, "Assets/Old.cs(1,1): error CS0001: before the build\n").unwrap();
                }
                announce_started();
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(60) {
                    if mode == "editor" {
                        answer_commands(&project, log.as_deref());
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("unknown fake mode {mode}");
                ExitCode::FAILURE
            }
        }
    }

    /// What Unity 2021.3 logs for the tests in [`RESULTS`] when started with `-automated`.
    const UTP_LOG: &str = r#"
##utp:{"type":"TestPlan","time":1,"version":2,"phase":"Immediate","processId":1,"tests":["EditModeTests.FailsOnPurpose","EditModeTests.IsSkipped","EditModeTests.Passes"]}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"Begin","processId":1,"name":"EditModeTests.FailsOnPurpose","state":0}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"End","processId":1,"name":"EditModeTests.FailsOnPurpose","state":5,"message":"Failing on purpose","duration":4,"durationMicroseconds":4087,"stackTrace":"","fileName":"","lineNumber":19}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"Begin","processId":1,"name":"EditModeTests.IsSkipped","state":0}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"End","processId":1,"name":"EditModeTests.IsSkipped","state":3,"message":"Always skipped","duration":0,"durationMicroseconds":69,"stackTrace":"","fileName":"","lineNumber":15}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"Begin","processId":1,"name":"EditModeTests.Passes","state":0}
##utp:{"type":"TestStatus","time":1,"version":2,"phase":"End","processId":1,"name":"EditModeTests.Passes","state":4,"message":"","duration":3,"durationMicroseconds":3204,"stackTrace":"","fileName":"","lineNumber":11}
"#;

    /// The results of a test run with one failed, one skipped and one passed test.
    const RESULTS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<test-run id="2" testcasecount="3" result="Failed(Child)" total="3" passed="1" failed="1" inconclusive="0" skipped="1" asserts="0" engine-version="3.5.0.0" clr-version="4.0.30319.42000" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.1026401">
  <test-suite type="Assembly" id="1012" name="Game.Tests.dll" fullname="/Game.Tests.dll" runstate="Runnable" testcasecount="3" result="Failed" site="Child" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.096621" total="3" passed="1" failed="1" inconclusive="0" skipped="1" asserts="0">
  <test-suite type="TestFixture" id="1008" name="EditModeTests" fullname="EditModeTests" classname="EditModeTests" runstate="Runnable" testcasecount="3" result="Failed" site="Child" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.096621" total="3" passed="1" failed="1" inconclusive="0" skipped="1" asserts="0">
    <properties />
    <test-case id="1011" name="FailsOnPurpose" fullname="EditModeTests.FailsOnPurpose" methodname="FailsOnPurpose" classname="EditModeTests" runstate="Runnable" seed="1" result="Failed" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.004087" asserts="0">
      <properties><property name="Category" value="Failing" /></properties>
      <failure>
        <message><![CDATA[Failing on purpose]]></message>
      </failure>
    </test-case>
    <test-case id="1010" name="IsSkipped" fullname="EditModeTests.IsSkipped" methodname="IsSkipped" classname="EditModeTests" runstate="Ignored" seed="1" result="Skipped" label="Ignored" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.000069" asserts="0">
      <properties>
        <property name="_SKIPREASON" value="Always skipped" />
      </properties>
      <reason>
        <message><![CDATA[Always skipped]]></message>
      </reason>
    </test-case>
    <test-case id="1009" name="Passes" fullname="EditModeTests.Passes" methodname="Passes" classname="EditModeTests" runstate="Runnable" seed="1" result="Passed" start-time="2026-12-05 09:15:42Z" end-time="2026-12-05 09:15:42Z" duration="0.003204" asserts="0">
      <properties />
    </test-case>
  </test-suite>
  </test-suite>
</test-run>
"#;

    /// Answers each build command file in the project with a successful result, as
    /// `UnityBuilder.cs` does: the log at the command's `log_path`, then the result file. The
    /// build's lines are also added to the editor's own log, `editor_log`.
    fn answer_commands(project: &Path, editor_log: Option<&Path>) {
        let commands = project.join("Temp/ucom-commands");
        let results = project.join("Temp/ucom-results");
        for path in files_in(&commands) {
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(command) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let uuid = command["uuid"].as_str().unwrap();
            let log_path = command["log_path"].as_str().unwrap();
            let output_path = command["output_path"].as_str().unwrap();
            let platform = command["platform"].as_str().unwrap();
            let profile = command["build_profile"].as_str().unwrap();

            // As UnityBuilder.cs: the build has started, and is logged from here on.
            let (log_file, log_start) = match editor_log {
                Some(log) => (
                    log.to_string_lossy().into_owned(),
                    fs::metadata(log).unwrap().len(),
                ),
                None => (String::new(), 0),
            };
            let started = serde_json::json!({
                "uuid": uuid,
                "editor_log_path": log_file,
                "log_start": log_start,
            });
            fs::create_dir_all(&results).unwrap();
            let started_file = results.join(format!("build-{uuid}-started.json"));
            let tmp = started_file.with_extension("json.tmp");
            fs::write(&tmp, started.to_string()).unwrap();
            fs::rename(&tmp, &started_file).unwrap();

            let build_lines = "BuildPlayer: start building target 20\n[ 1/1  0s] CopyFiles out\n";
            if let Some(editor_log) = editor_log {
                let mut file = fs::OpenOptions::new()
                    .append(true)
                    .open(editor_log)
                    .unwrap();
                file.write_all(build_lines.as_bytes()).unwrap();
            }
            fs::write(
                log_path,
                format!("fake editor build, profile '{profile}'\n{build_lines}"),
            )
            .unwrap();
            fs::create_dir_all(&results).unwrap();
            let result_file = results.join(format!("build-{uuid}.json"));
            write_result(&result_file, uuid, output_path, platform, &[]);
            let _ = fs::remove_file(&path);
        }
    }

    /// Writes a result to `path` as `UnityBuilder.cs` does: to a temporary file that is renamed
    /// into place. The build failed if there are `errors`.
    fn write_result(path: &Path, uuid: &str, output_path: &str, platform: &str, errors: &[&str]) {
        let failed = !errors.is_empty();
        let result = serde_json::json!({
            "uuid": uuid,
            "status": if failed { "failed" } else { "success" },
            "message": if failed { "Build failed." } else { "Build succeeded" },
            "errors": errors,
            "build_time_seconds": 0.1,
            "output_path": output_path,
            "build_result": if failed { "Failed" } else { "Succeeded" },
            "platform": platform,
            "total_errors": 0,
            "total_warnings": 0,
            "log_written": true,
        });
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, result.to_string()).unwrap();
        fs::rename(&tmp, path).unwrap();
    }
}

//
// A minimal test runner, since this program also has to run as the fake.
//

mod harness {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// libtest options that take a separate value, which must not be read as a filter.
    const OPTIONS_WITH_VALUE: &[&str] = &[
        "--skip",
        "--format",
        "--color",
        "--logfile",
        "--shuffle-seed",
        "-Z",
    ];

    /// Runs the tests selected by the arguments, like the standard harness: name filters
    /// (substring, or the whole name with `--exact`), `--skip <pattern>` and `--test-threads <n>`.
    /// Other libtest options are accepted and ignored.
    ///
    /// A single test runs in this process; several run in parallel, see [`run_parallel`].
    pub fn run(tests: &[(&str, fn())]) -> ExitCode {
        let args: Vec<String> = env::args().skip(1).collect();
        if args.iter().any(|a| a == "--list") {
            return ExitCode::SUCCESS;
        }
        let exact = args.iter().any(|a| a == "--exact");
        let mut filters = Vec::new();
        let mut skips = Vec::new();
        let mut threads = thread::available_parallelism().map_or(1, usize::from);
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            if arg == "--skip" {
                skips.extend(rest.next());
            } else if arg == "--test-threads" {
                threads = parse_threads(rest.next().map_or("", String::as_str));
            } else if let Some(value) = arg.strip_prefix("--test-threads=") {
                threads = parse_threads(value);
            } else if OPTIONS_WITH_VALUE.contains(&arg.as_str()) {
                rest.next();
            } else if !arg.starts_with('-') {
                filters.push(arg);
            }
        }
        let matches = |name: &str, pattern: &str| {
            if exact {
                name == pattern
            } else {
                name.contains(pattern)
            }
        };
        let selected: Vec<_> = tests
            .iter()
            .filter(|(name, _)| filters.is_empty() || filters.iter().any(|f| matches(name, f)))
            .filter(|(name, _)| !skips.iter().any(|s| matches(name, s)))
            .collect();

        println!("\nrunning {} tests", selected.len());
        let failed = if let [(name, test)] = selected[..] {
            let passed = panic::catch_unwind(test).is_ok();
            println!("test {name} ... {}", outcome(passed));
            if passed { Vec::new() } else { vec![*name] }
        } else {
            let names: Vec<_> = selected.iter().map(|(name, _)| *name).collect();
            run_parallel(&names, threads)
        };

        if !failed.is_empty() && selected.len() > 1 {
            println!("\nfailures:");
            for name in &failed {
                println!("    {name}");
            }
        }
        let result = outcome(failed.is_empty());
        println!(
            "\ntest result: {result}. {} passed; {} failed\n",
            selected.len() - failed.len(),
            failed.len()
        );
        if failed.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    /// Runs each test in a process of its own, at most `threads` at a time, and returns the names
    /// of those that failed. A test's output is printed only if it fails.
    ///
    /// Processes rather than threads, because a test copies an executable and then starts it: on
    /// Linux that fails ("text file busy") if another thread starts a process during the copy.
    fn run_parallel<'a>(names: &[&'a str], threads: usize) -> Vec<&'a str> {
        let exe = env::current_exe().unwrap();
        let next = AtomicUsize::new(0);
        let failed = Mutex::new(Vec::new());
        thread::scope(|scope| {
            for _ in 0..threads.min(names.len()) {
                scope.spawn(|| {
                    while let Some(&name) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let output = Command::new(&exe).args(["--exact", name]).output().unwrap();
                        let passed = output.status.success();
                        // Held while printing, so that the output of two tests is not mixed.
                        let mut failed = failed.lock().unwrap();
                        println!("test {name} ... {}", outcome(passed));
                        if !passed {
                            println!("{}", describe(&output));
                            failed.push(name);
                        }
                    }
                });
            }
        });
        failed.into_inner().unwrap()
    }

    fn outcome(passed: bool) -> &'static str {
        if passed { "ok" } else { "FAILED" }
    }

    fn parse_threads(value: &str) -> usize {
        match value.parse() {
            Ok(threads) if threads > 0 => threads,
            _ => panic!("--test-threads needs a number above 0, not {value:?}"),
        }
    }
}
