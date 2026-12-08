use crate::cli::Verbosity;
use crate::commands::unity_command_builder::print_command_if_verbose;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, bail};
use chrono::Local;
use uuid::Uuid;

use crate::cli_platform::{Platform, TestTarget};
use crate::cli_test::{ShowResults, TestArguments, TestMode};
use crate::commands::build_profiles::{
    checked_profile_to_deactivate, deactivate_with_injected_script, print_deactivation,
    profile_suffix, requested_profile,
};
use crate::commands::project_setup::ProjectSetup;
use crate::commands::unity_command_builder::UnityCommandBuilder;
use crate::nunit::{TestCase, TestRun};
use crate::style_definitions::{Styled, Tone};
use crate::unity::ProjectPath;
use crate::unity::build_profile::BuildProfile;
use crate::unity::editor_modules::ensure_platform_installed;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::{
    OnCancel, build_command_line, wait_with_log, wait_with_log_output, wait_with_stdout,
};
use crate::utils::status_line::print_status;
use crate::utils::{ReportedFailure, fail_unless_dry_run, remove_old_log_file};

mod progress;
mod report;

use progress::{LiveReport, TestProgress};
use report::{
    Case, Counts, ResultPrinter, write_assemblies, write_categories, write_suite_failure,
};

/// Unity's log of a test run, in the project, unless the Unity arguments name another.
const TEST_LOG: &str = "Logs/ucom-tests.log";

pub fn run_tests(arguments: &TestArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    let start_time = Instant::now();
    let setup = ProjectSetup::new(&arguments.project.dir)?;
    let editor_exe = setup.editor_executable()?;
    setup.project.ensure_assets_directory_exists()?;

    // The random suffix keeps two runs started in the same second apart, and makes sure the
    // file checked for after the run is this run's.
    let test_results = format!(
        "tests-{}-{}-{}.xml",
        arguments.platform,
        Local::now().format("%Y%m%d%H%M%S"),
        &Uuid::new_v4().simple().to_string()[..8]
    );

    let profile = arguments
        .profile
        .as_deref()
        .map(|value| requested_profile(&setup.project, setup.unity_version, value))
        .transpose()?;
    if let Some(profile) = &profile {
        ensure_profile_fits(arguments.platform, profile)?;
    }
    let target = match &profile {
        Some(profile) => profile.build_target.platform(),
        None => Some(arguments.build_target()),
    };
    if let Some(target) = target {
        fail_unless_dry_run(
            arguments.dry_run,
            ensure_platform_installed(
                setup.unity_version,
                target,
                profile.as_ref(),
                "run tests for",
            ),
        )?;
    }
    let deactivation = checked_profile_to_deactivate(
        &setup,
        profile.as_ref(),
        arguments.force,
        arguments.dry_run,
    )?;

    let output_path = setup.project.join(test_results);
    let log_file = arguments.log_file(&setup.project);
    let test_command =
        arguments.build_cmd(&setup.project, &editor_exe, &output_path, profile.as_ref());

    if arguments.dry_run {
        print_deactivation(deactivation.as_ref(), &setup.project, &editor_exe);
        println!("{}", build_command_line(&test_command));
        return Ok(());
    }

    if let Some(active) = deactivation {
        deactivate_with_injected_script(&setup.project, &editor_exe, &active, verbosity)?;
    }
    let description = run_description(arguments, &setup.project, profile.as_ref());

    if let Some(log_file) = &log_file {
        prepare_log_file(log_file)?;
    }
    print_command_if_verbose(&test_command, verbosity);
    let mut progress = TestProgress::new(
        arguments.platform.test_platform(),
        &description,
        arguments.show_results,
        arguments.is_filtered(),
        // Not with --verbose, which prints Unity's log instead.
        verbosity == Verbosity::Normal,
    );
    // Without a log file to read, as with `-logFile -`, Unity's output goes to the console and
    // there is no live progress; the results come from the report afterwards.
    let tests_result = match &log_file {
        // With --verbose, Unity's log as it is; the results then come from the report.
        Some(log_file) if verbosity.is_verbose() => wait_with_log_output(test_command, log_file),
        Some(log_file) => wait_with_log(test_command, log_file, &mut progress),
        None => wait_with_stdout(test_command, OnCancel::Kill),
    };
    let tests_failed = match tests_result {
        Ok(()) => false,
        Err(e) if e.exit_code() == Some(i32::from(TESTS_FAILED_EXIT_CODE)) => true,
        Err(e) => {
            progress.finish(false);
            // Returned with its type, so that `main` recognises a cancellation.
            return Err(e.into());
        }
    };
    // Without a report, the run did not complete, whatever Unity's exit code.
    let live = progress.finish(output_path.exists());

    if !output_path.exists() {
        // Stupid workaround for Unity not returning an error when project is already open.
        let see_log = log_file
            .as_ref()
            .map(|l| format!(" See the Unity log: {}", l.normalized_display()))
            .unwrap_or_default();
        bail!(
            "Unable to run tests, is another Unity instance running with this same project open?{see_log}"
        );
    }

    let test_run = TestRun::from_file(&output_path).with_context(|| {
        format!(
            "Cannot read the test results in {}",
            output_path.normalized_display()
        )
    })?;
    // Unity exits with 0 if all that failed is a `[OneTimeTearDown]`.
    let tests_failed = tests_failed || !test_run.suite_failures.is_empty();

    print_results(
        arguments,
        start_time,
        &description,
        &test_run,
        &output_path,
        log_file.as_deref(),
        live,
        tests_failed,
        verbosity,
    );

    if tests_failed {
        return Err(tests_failed_error().into());
    }
    Ok(())
}

/// Returns an error if `profile` is for another platform than the player the tests run in.
/// Tests in the editor can run with any profile.
fn ensure_profile_fits(target: TestTarget, profile: &BuildProfile) -> anyhow::Result<()> {
    if let TestTarget::Player(player) = target
        && profile.build_target.platform() != Some(player.platform())
    {
        bail!(
            "The build profile '{}' is for {}, so it cannot run {target} tests",
            profile.name,
            profile.build_target.short_name()
        );
    }
    Ok(())
}

/// Describes a test run for the lines that announce it and report its outcome.
fn run_description(
    arguments: &TestArguments,
    project: &ProjectPath,
    profile: Option<&BuildProfile>,
) -> String {
    format!(
        "{} tests for project in {}{}",
        arguments.platform,
        project.normalized_display(),
        profile_suffix(profile)
    )
}

/// Unity's exit code when tests fail, which ucom passes on.
const TESTS_FAILED_EXIT_CODE: u8 = 2;

/// The error for a test run in which tests failed. The results have already been reported.
fn tests_failed_error() -> ReportedFailure {
    ReportedFailure::Silent {
        exit_code: TESTS_FAILED_EXIT_CODE,
        description: "One or more tests failed",
    }
}

/// Removes the log of an earlier run, so that its messages are not read as this run's progress,
/// and creates the log's folder.
fn prepare_log_file(log_file: &Path) -> anyhow::Result<()> {
    remove_old_log_file(log_file)?;
    if let Some(dir) = log_file.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)
            .with_context(|| format!("Cannot create {}", dir.normalized_display()))?;
    }
    Ok(())
}

/// Prints the test results. With `--quiet`, the lines about the run, its report and its log are
/// left out; the test cases (as `--results` asks) and the result line are always printed, so a
/// failed run never ends without saying why. Test cases already printed while the tests ran
/// (`live`) are not printed again.
#[expect(clippy::too_many_arguments)]
fn print_results(
    arguments: &TestArguments,
    start_time: Instant,
    description: &str,
    test_run: &TestRun,
    output_path: &Path,
    log_file: Option<&Path>,
    live: LiveReport,
    tests_failed: bool,
    verbosity: Verbosity,
) {
    let (result, tone) = if tests_failed {
        ("Error", Tone::Error)
    } else {
        ("Ok", Tone::Success)
    };

    let quiet = verbosity.is_quiet();
    if !quiet {
        if live.printed_any {
            println!();
        }
        print_status(
            tone,
            "Finished",
            format_args!(
                "{description}; total time {t:.2}s",
                t = start_time.elapsed().as_secs_f64()
            ),
        );
        print_status(tone, "Report", output_path.to_string_lossy());
        if let Some(log_file) = log_file {
            print_status(tone, "Log", log_file.normalized_display());
        }
    }

    // Normally every test was reported while it ran. Unity reports none with a test framework
    // older than the progress messages, and could leave some out if a run is cut short. Two
    // test cases can share a full name, so each report skips one case with that name.
    let mut reported = live.finished;
    let unreported = test_run.test_cases.iter().filter(|tc| {
        if let Some(count) = reported.get_mut(&tc.full_name)
            && *count > 0
        {
            *count -= 1;
            return false;
        }
        true
    });
    let unreported: Vec<_> = unreported.collect();

    let show_results = arguments.show_results;
    let mut out = String::new();
    write_section(&mut out, |out| {
        write_test_cases(show_results, &unreported, out)
    });
    write_section(&mut out, |out| {
        for failure in &test_run.suite_failures {
            write_suite_failure(show_results, failure, out);
        }
    });
    if arguments.show_categories {
        write_section(&mut out, |out| write_categories(&test_run.test_cases, out));
    }
    if arguments.show_assemblies {
        write_section(&mut out, |out| write_assemblies(&test_run.test_cases, out));
    }
    print!("{out}");

    if !quiet {
        println!();
    }
    println!(
        "Result: {s}. {counts}{classes} in {t:.2}s",
        s = result.tone(tone).bold(),
        counts = Counts::from(&test_run.stats),
        classes = failed_classes(test_run.suite_failures.len()),
        t = test_run.stats.duration,
    );
}

impl TestArguments {
    /// The position of `flag` in the extra Unity arguments, if they hold it.
    fn unity_flag(&self, flag: &str) -> Option<usize> {
        self.args
            .as_deref()?
            .iter()
            .position(|a| a.eq_ignore_ascii_case(flag))
    }

    /// The value after `flag` in the extra Unity arguments. `None` if the flag is missing or has
    /// no value: it is last, or followed by another flag (or `-`, Unity's name for stdout).
    fn unity_arg(&self, flag: &str) -> Option<&str> {
        let i = self.unity_flag(flag)?;
        let value = self.args.as_deref()?.get(i + 1)?;
        (!value.starts_with('-')).then_some(value.as_str())
    }

    /// The log file ucom reads for the progress: [`TEST_LOG`], or the file the extra Unity
    /// arguments name with `-logFile`. `None` if their `-logFile` names no file, as `-logFile -`
    /// does to send the log to stdout.
    fn log_file(&self, project: &ProjectPath) -> Option<PathBuf> {
        if self.unity_flag("-logFile").is_none() {
            return Some(project.join(TEST_LOG));
        }
        self.unity_arg("-logFile").map(PathBuf::from)
    }

    /// Whether a filter limits the tests that run.
    fn is_filtered(&self) -> bool {
        self.categories.is_some()
            || self.tests.is_some()
            || self.assemblies.is_some()
            || [
                "-testFilter",
                "-testCategory",
                "-assemblyNames",
                "-testSettingsFile",
            ]
            .iter()
            .any(|flag| self.unity_flag(flag).is_some())
    }

    /// The platform Unity runs the tests with, without a build profile.
    fn build_target(&self) -> Platform {
        self.target.unwrap_or(self.platform.default_build_target())
    }

    fn build_cmd(
        &self,
        project: &ProjectPath,
        editor_exe: &Path,
        output_dir: &Path,
        profile: Option<&BuildProfile>,
    ) -> Command {
        // Build the command using the builder pattern. `-automated` makes Unity log the test
        // plan and each test as it starts and finishes, which ucom shows as progress.
        let mut builder = UnityCommandBuilder::new(editor_exe.to_path_buf())
            .with_project_path(project.to_path_buf())
            .add_arg("-runTests")
            .add_arg("-automated")
            .add_arg("-testPlatform")
            .add_arg(self.platform.test_platform())
            .batch_mode(self.mode == TestMode::Batch);

        builder = builder.with_profile_or_target(profile, self.build_target());

        // Add forget project path flag if needed
        if self.forget_project_path {
            builder = builder.add_arg("-forgetProjectPath");
        }

        // Add test filters. Each value is passed as one argument without a shell, so it must not
        // be quoted: Unity would take the quotes as part of the filter and match nothing.
        if let Some(s) = &self.categories {
            builder = builder.add_arg("-testCategory").add_arg(s);
        }

        if let Some(s) = &self.tests {
            builder = builder.add_arg("-testFilter").add_arg(s);
        }

        if let Some(s) = &self.assemblies {
            builder = builder.add_arg("-assemblyNames").add_arg(s);
        }

        // Add test results path
        builder = builder.add_arg("-testResults").add_arg(output_dir);

        // A `-logFile` among the extra arguments is the user's choice.
        if self.unity_flag("-logFile").is_none() {
            builder = builder.with_log_file(project.join(TEST_LOG));
        }

        // Add any additional arguments
        if let Some(a) = self.args.as_ref() {
            builder = builder.add_args(a);
        }

        builder.build()
    }
}

/// The end of the counts in the result line, for classes that failed outside their tests.
fn failed_classes(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => ", 1 class failed".to_owned(),
        _ => format!(", {count} classes failed"),
    }
}

/// Adds what `write` writes to `out`, after a blank line; nothing if it writes nothing.
fn write_section(out: &mut String, write: impl FnOnce(&mut String)) {
    let start = out.len();
    write(out);
    if out.len() > start {
        out.insert(start, '\n');
    }
}

/// Writes the results of `test_cases` that `show_results` asks for.
fn write_test_cases(show_results: ShowResults, test_cases: &[&TestCase], out: &mut String) {
    let mut printer = ResultPrinter::new(show_results);
    printer.align_for(test_cases.iter().map(|tc| tc.full_name.as_str()));
    for test_case in test_cases {
        let case = Case {
            result: test_case.result,
            name: &test_case.full_name,
            duration: test_case.duration,
            message: result_message(test_case),
        };
        printer.add(&case, out);
    }
    printer.finish_class(out);
}

/// The message that explains a result other than passed: the failure message, or why the
/// test was skipped. Empty if there is none.
fn result_message(test_case: &TestCase) -> &str {
    [&test_case.failure_message, &test_case.skip_reason]
        .into_iter()
        .map(|m| m.trim())
        .find(|m| !m.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command as CliCommand};
    use crate::utils::test_util::temp_project;
    use clap::Parser;

    fn test_arguments(extra: &[&str]) -> TestArguments {
        let cli = Cli::try_parse_from(["ucom", "test", "editmode"].iter().chain(extra)).unwrap();
        let Some(CliCommand::Test(arguments)) = cli.command else {
            unreachable!("parsed a test command")
        };
        arguments
    }

    /// The Unity command line for `arguments`, with `profile`.
    fn unity_args(
        arguments: &TestArguments,
        project: &ProjectPath,
        profile: Option<&BuildProfile>,
    ) -> Vec<String> {
        arguments
            .build_cmd(
                project,
                Path::new("Unity"),
                Path::new("results.xml"),
                profile,
            )
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// The log file ucom reads, relative to the project, and the `-logFile` values in the Unity
    /// command line, for `ucom test editmode <extra>`.
    fn log_files(extra: &[&str]) -> (Option<PathBuf>, Vec<String>) {
        let (_dir, project) = temp_project("test-log");
        let arguments = test_arguments(extra);
        let log_file = arguments.log_file(&project).map(|l| {
            l.strip_prefix(&*project)
                .map(Path::to_path_buf)
                .unwrap_or(l)
        });
        let args = unity_args(&arguments, &project, None);
        let values = args
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "-logFile")
            .filter_map(|(i, _)| args.get(i + 1).cloned())
            .collect();
        (log_file, values)
    }

    #[test]
    fn the_test_log_goes_to_the_project_logs_by_default() {
        let (log_file, values) = log_files(&[]);
        assert_eq!(log_file, Some(PathBuf::from(TEST_LOG)));
        assert_eq!(values.len(), 1);
        assert!(values[0].ends_with("ucom-tests.log"), "{values:?}");
    }

    #[test]
    fn a_log_file_in_the_unity_arguments_is_read_instead() {
        let (log_file, values) = log_files(&["--", "-logFile", "my.log"]);
        assert_eq!(log_file, Some(PathBuf::from("my.log")));
        assert_eq!(values, ["my.log"]);
    }

    #[test]
    fn a_log_file_flag_without_a_file_leaves_nothing_to_read() {
        for extra in [
            &["--", "-logFile", "-"][..],
            &["--", "-logFile"],
            &["--", "-logFile", "-quit"],
        ] {
            let (log_file, values) = log_files(extra);
            assert_eq!(log_file, None, "{extra:?}");
            // Only the user's own -logFile is passed.
            assert!(values.len() <= 1, "{extra:?}: {values:?}");
        }
    }

    #[test]
    fn filters_in_the_unity_arguments_count_as_filters() {
        assert!(!test_arguments(&[]).is_filtered());
        assert!(test_arguments(&["--tests", "A"]).is_filtered());
        assert!(test_arguments(&["--", "-testSettingsFile", "s.json"]).is_filtered());
        assert!(test_arguments(&["--", "-testfilter", "A"]).is_filtered());
    }

    /// The value after `flag` in the Unity command line for `ucom test editmode <extra>`.
    fn unity_arg_after(extra: &[&str], flag: &str) -> Option<String> {
        let (_dir, project) = temp_project("test-args");
        let args = unity_args(&test_arguments(extra), &project, None);
        let i = args.iter().position(|a| a == flag)?;
        args.get(i + 1).cloned()
    }

    #[test]
    fn test_filters_are_passed_to_unity_without_quotes() {
        let after = |option: &str, flag| unity_arg_after(&[option, "!Slow;UI"], flag);
        assert_eq!(
            after("--categories", "-testCategory").as_deref(),
            Some("!Slow;UI")
        );
        assert_eq!(after("--tests", "-testFilter").as_deref(), Some("!Slow;UI"));
        assert_eq!(
            after("--assemblies", "-assemblyNames").as_deref(),
            Some("!Slow;UI")
        );
    }

    #[test]
    fn a_profile_replaces_the_build_target() {
        let (_dir, project) = temp_project("test-profile");
        let profile = BuildProfile::for_tests(2, true);
        let args = unity_args(&test_arguments(&[]), &project, Some(&profile));
        let i = args
            .iter()
            .position(|a| a == "-activeBuildProfile")
            .unwrap();
        assert_eq!(args[i + 1], profile.path);
        assert!(!args.iter().any(|a| a == "-buildTarget"), "{args:?}");
    }

    #[test]
    fn a_profile_must_match_the_player_platform() {
        use crate::cli_platform::{Platform, TestPlayer};
        let player = |p| TestTarget::Player(TestPlayer::new(p).unwrap());

        assert!(
            ensure_profile_fits(TestTarget::EditMode, &BuildProfile::for_tests(13, true)).is_ok()
        );
        assert!(
            ensure_profile_fits(TestTarget::PlayMode, &BuildProfile::for_tests(13, true)).is_ok()
        );
        assert!(
            ensure_profile_fits(player(Platform::MacOs), &BuildProfile::for_tests(2, true)).is_ok()
        );
        let error =
            ensure_profile_fits(player(Platform::Android), &BuildProfile::for_tests(2, true))
                .unwrap_err()
                .to_string();
        assert!(
            error.contains("'macOS Development' is for macos"),
            "{error}"
        );
    }

    #[test]
    fn a_profile_and_a_target_conflict() {
        let argv = ["ucom", "test", "editmode", "--profile", "x", "-t", "ios"];
        assert!(Cli::try_parse_from(argv).is_err());
    }

    #[test]
    fn failed_tests_are_reported_with_unitys_exit_code() {
        let error = anyhow::Error::from(tests_failed_error()).context("Cannot run tests");
        // Exit code 2 is part of ucom's command line contract, so it is spelled out here.
        assert!(matches!(
            ReportedFailure::find(&error),
            Some(ReportedFailure::Silent { exit_code: 2, .. })
        ));
    }
}
