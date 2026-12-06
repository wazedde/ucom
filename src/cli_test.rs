use crate::cli::ProjectArg;
use clap::{Args, ValueEnum};

use crate::cli_platform::{Platform, TestTarget};

/// The help heading of the options that select which tests run.
const TEST_FILTERS: &str = "Test Filters";

#[derive(Args)]
pub struct TestArguments {
    /// Where to run the tests: in the editor (editmode, playmode) or in a player for a platform.
    /// This also sets the default build target for the test run
    /// (e.g., 'editmode' uses 'Standalone', 'macos' uses 'OSXUniversal').
    /// Use '--target' to override the default build target.
    #[arg(value_name = "PLATFORM", value_parser = TestTarget::parser(), ignore_case = true)]
    pub platform: TestTarget,

    #[command(flatten)]
    pub project: ProjectArg,

    /// Override the active build target for the Unity process running the tests.
    ///
    /// Default is inferred from the selected test platform (e.g., Standalone for editmode/playmode).
    /// Useful for scenarios like running EditMode tests while the project's active target is set to iOS.
    #[arg(short = 't', long, value_name = "NAME", ignore_case = true)]
    pub target: Option<Platform>,

    /// Control the level of detail for displaying test results in the console.
    #[arg(
        long = "results",
        value_name = "RESULTS",
        default_value = "all",
        ignore_case = true
    )]
    pub show_results: ShowResults,

    /// How to run the Unity editor for the tests.
    #[arg(long, value_name = "MODE", default_value = "batch", ignore_case = true)]
    pub mode: TestMode,

    /// Prevent the project path from being added to the Unity Hub/Launcher's history.
    #[arg(long)]
    pub forget_project_path: bool,

    /// Filter tests to run based on categories assigned using the [Category] attribute.
    ///
    /// Provide a semicolon-separated list within quotes (e.g., 'Integration;UI').
    /// Use '!' prefix to exclude a category (e.g., '!Slow'). Combines with other filters.
    #[arg(long, value_name = "LIST", help_heading = TEST_FILTERS)]
    pub categories: Option<String>,

    /// Filter tests to run by their full names or name patterns (regex supported).
    ///
    /// Provide a semicolon-separated list within quotes (e.g., 'MyNamespace.MyTestClass.MyTestMethod').
    /// Use '!' prefix to exclude a test (e.g., '!FailingTest').
    /// Format for parameterized tests: 'ClassName\.MethodName\(Param1,Param2\)'. Combines with other filters.
    #[arg(long, value_name = "LIST", help_heading = TEST_FILTERS)]
    pub tests: Option<String>,

    /// Filter tests to run based on the assembly they belong to.
    ///
    /// Provide a semicolon-separated list of assembly names within quotes (e.g., 'MyTests.dll;AnotherAssembly').
    /// Combines with other filters.
    #[arg(long, value_name = "LIST", help_heading = TEST_FILTERS)]
    pub assemblies: Option<String>,

    /// Show the command that would be used to run Unity tests without actually executing it.
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Additional arguments to pass directly to the Unity editor executable running the tests.
    #[arg(last = true, value_name = "UNITY_ARGS")]
    pub args: Option<Vec<String>>,

    #[command(flatten)]
    pub output: crate::cli::VerbosityArgs,
}

/// How the Unity editor runs the tests.
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum TestMode {
    /// Run the editor in batch mode, without a window (default).
    Batch,
    /// Run the editor with a window and graphics. Some graphics tests need this, but dialogs can
    /// interrupt the run.
    Editor,
}

/// Controls the verbosity of test result output.
#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum ShowResults {
    /// Display a full summary of test results, including counts and logs for failures (default).
    #[value(name = "all")]
    All,
    /// Display only information about failed tests.
    #[value(name = "errors")]
    Errors,
    /// Suppress the display of test result summaries in the console output.
    #[value(name = "none")]
    None,
}
