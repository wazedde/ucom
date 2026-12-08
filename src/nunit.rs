use std::path::Path;

use chrono::{DateTime, Utc};
use strum::{AsRefStr, Display};

mod elements;
#[cfg(test)]
mod tests;

/// Represents a parsed NUnit test run.
#[derive(Debug, PartialEq)]
pub struct TestRun {
    pub stats: TestStats,
    pub test_cases: Vec<TestCase>,
    /// The failures outside test cases, such as in `[OneTimeTearDown]`.
    pub suite_failures: Vec<SuiteFailure>,
}

impl TestRun {
    /// Parses the given XML string into a `TestRun`.
    pub fn from_file(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let xml = std::fs::read_to_string(path)?;
        let test_run = xml.parse::<elements::TestRun>()?;
        let test_cases = test_run.collect_test_cases();
        let suite_failures = test_run.collect_suite_failures();
        let stats = test_run.stats();
        Ok(Self {
            stats,
            test_cases,
            suite_failures,
        })
    }
}

/// Represents the result of a test.
#[derive(Display, AsRefStr, Copy, Clone, Debug, PartialEq, Eq)]
pub enum TestResult {
    Passed,
    Failed,
    Inconclusive,
    Skipped,

    /// The result could not be parsed.
    Invalid,
}

impl From<&str> for TestResult {
    /// Converts a string to a `TestResult`.
    fn from(s: &str) -> Self {
        match s {
            "Passed" => Self::Passed,
            "Failed" | "Failed(Child)" => Self::Failed,
            "Inconclusive" => Self::Inconclusive,
            "Skipped" => Self::Skipped,
            _ => Self::Invalid,
        }
    }
}

/// Represents the statistics of a test run.
#[derive(Debug, Clone, PartialEq)]
pub struct TestStats {
    pub id: i32,
    pub test_case_count: i32,
    pub result: TestResult,
    pub total: i32,
    pub passed: i32,
    pub failed: i32,
    pub inconclusive: i32,
    pub skipped: i32,
    pub asserts: i32,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub duration: f64,
}

/// A failure of a test suite itself, usually a class, that its test cases do not report.
#[derive(Debug, Clone, PartialEq)]
pub struct SuiteFailure {
    pub full_name: String,
    /// Where it failed, such as `TearDown` for `[OneTimeTearDown]`.
    pub site: String,
    pub message: String,
}

/// Represents a test case.
#[derive(Debug, Clone, PartialEq)]
pub struct TestCase {
    pub id: i32,
    pub name: String,
    pub full_name: String,
    pub run_state: String,
    pub result: TestResult,
    pub duration: f64,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub text: String,
    pub failure_message: String,
    pub failure_stack_trace: String,
    pub failure_text: String,
    /// Why the test was skipped or ignored, for example the message of `[Ignore]`.
    pub skip_reason: String,
    /// The categories of the test and of the suites it is in, such as its class; each once.
    pub categories: Vec<String>,
    /// The name of the test's assembly, without `.dll`; empty if the report does not say.
    pub assembly: String,
}
