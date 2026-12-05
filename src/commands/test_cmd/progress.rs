//! Live progress of a test run. Started with `-automated`, Unity writes a Unity Test Protocol
//! message to its log for the test plan and for each test that starts or finishes.

use std::collections::HashMap;
use std::fmt::{Display, Write};

use serde::Deserialize;
use serde::de::IgnoredAny;

use super::{CaseLine, shows};
use crate::cli_test::ShowResults;
use crate::nunit::TestResult;
use crate::utils::native_progress::{NativeProgressBar, NativeProgressState};
use crate::utils::spawn_cmd::LogSink;
use crate::utils::status_line::{StatusLine, print_line};

/// The start of a log line that holds a Unity Test Protocol message.
const UTP_PREFIX: &str = "##utp:";

/// Shows the progress of a test run while Unity writes its log: a status line with the count
/// and the running test, the terminal's progress indicator, and each finished test that
/// `--results` asks for.
pub struct TestProgress {
    platform: String,
    show_results: ShowResults,
    /// The test plan lists every test, also those a filter leaves out, so the count is only
    /// a total without filters.
    filtered: bool,
    planned: Option<usize>,
    finished: usize,
    failed: usize,
    running: Option<String>,
    /// How often each test was reported as finished, by full name.
    reported: HashMap<String, usize>,
    printed_any: bool,
    /// The percentage the progress indicator shows.
    percent_shown: Option<u8>,
    status: StatusLine,
    indicator: NativeProgressBar,
}

/// What was shown of the test run while it ran.
pub struct LiveReport {
    /// How often each test was reported as finished, whether printed or not, by full name.
    /// Two test cases can share a full name.
    pub finished: HashMap<String, usize>,
    /// Whether any test was printed.
    pub printed_any: bool,
}

impl TestProgress {
    /// Starts showing progress: `initial` on the status line until the test plan arrives.
    pub fn new(
        platform: impl Display,
        initial: impl Display,
        show_results: ShowResults,
        filtered: bool,
        show_status: bool,
    ) -> Self {
        Self {
            platform: platform.to_string(),
            show_results,
            filtered,
            planned: None,
            finished: 0,
            failed: 0,
            running: None,
            reported: HashMap::new(),
            printed_any: false,
            percent_shown: None,
            status: StatusLine::new_if(show_status, "Running", initial),
            indicator: NativeProgressBar::with_state(NativeProgressState::Indeterminate),
        }
    }

    /// Stops showing progress, and returns what was reported.
    pub fn finish(self) -> LiveReport {
        LiveReport {
            finished: self.reported,
            printed_any: self.printed_any,
        }
    }

    /// Counts `event`, and adds a finished test that `--results` asks for to `printed`.
    fn handle(&mut self, event: Event, printed: &mut String) {
        match event {
            Event::Plan { tests } => self.planned = Some(tests),
            Event::Started { name } => self.running = Some(name),
            Event::Finished(test) => {
                self.finished += 1;
                if test.result == TestResult::Failed {
                    self.failed += 1;
                }
                self.running = None;
                if shows(self.show_results, test.result) {
                    let line = CaseLine {
                        result: test.result,
                        name: &test.name,
                        duration: test.duration,
                        message: test.message.trim(),
                    };
                    let _ = writeln!(printed, "{line}");
                }
                *self.reported.entry(test.name).or_default() += 1;
            }
        }
    }

    /// The total number of tests, if known.
    fn total(&self) -> Option<usize> {
        self.planned.filter(|_| !self.filtered)
    }

    fn percent(&self) -> Option<u8> {
        let total = self.total().filter(|&t| t > 0)?;
        Some((self.finished * 100 / total).min(100) as u8)
    }

    fn status_message(&self) -> String {
        let mut msg = format!("{} tests: ", self.platform);
        let _ = match self.total() {
            Some(total) => write!(msg, "{}/{total}", self.finished),
            None => write!(msg, "{} finished", self.finished),
        };
        if self.failed > 0 {
            let _ = write!(msg, ", {} failed", self.failed);
        }
        if let Some(name) = &self.running {
            let _ = write!(msg, ": {name}");
        }
        msg
    }
}

impl LogSink for TestProgress {
    /// Handles the messages in `text`, then prints the finished tests and redraws the status
    /// line once, so that a read with many messages does not make the terminal flicker.
    fn text(&mut self, text: &str) {
        let mut printed = String::new();
        let mut changed = false;
        for event in text.lines().filter_map(parse_line) {
            self.handle(event, &mut printed);
            changed = true;
        }
        if !printed.is_empty() {
            // A blank line before the first test, as after the run.
            let blank = if self.printed_any { "" } else { "\n" };
            print_line(format_args!("{blank}{}", printed.trim_end_matches('\n')));
            self.printed_any = true;
        }
        if changed {
            self.status.update(self.status_message());
            let percent = self.percent();
            if let Some(p) = percent
                && percent != self.percent_shown
            {
                self.indicator.update(NativeProgressState::Determinate(p));
                self.percent_shown = percent;
            }
        }
    }
}

//
// Unity Test Protocol messages
//

#[derive(Debug, PartialEq)]
enum Event {
    Plan { tests: usize },
    Started { name: String },
    Finished(FinishedTest),
}

#[derive(Debug, PartialEq)]
struct FinishedTest {
    name: String,
    result: TestResult,
    /// In seconds.
    duration: f64,
    message: String,
}

/// A Unity Test Protocol message, as far as ucom reads it.
#[derive(Deserialize)]
struct Message {
    #[serde(rename = "type")]
    kind: String,
    phase: Option<String>,
    name: Option<String>,
    state: Option<u8>,
    message: Option<String>,
    /// In milliseconds.
    duration: Option<u64>,
    #[serde(rename = "durationMicroseconds")]
    duration_microseconds: Option<u64>,
    /// Only counted, so the names are not kept.
    tests: Option<Vec<IgnoredAny>>,
}

/// Reads a log line. Returns `None` for lines that are not a message ucom uses.
fn parse_line(line: &str) -> Option<Event> {
    let json = line.trim_end().strip_prefix(UTP_PREFIX)?;
    let msg: Message = serde_json::from_str(json).ok()?;
    match (msg.kind.as_str(), msg.phase.as_deref()) {
        ("TestPlan", _) => Some(Event::Plan {
            tests: msg.tests.map_or(0, |t| t.len()),
        }),
        ("TestStatus", Some("Begin")) => Some(Event::Started { name: msg.name? }),
        ("TestStatus", Some("End")) => {
            let duration = match (msg.duration_microseconds, msg.duration) {
                (Some(us), _) => us as f64 / 1_000_000.0,
                (None, Some(ms)) => ms as f64 / 1_000.0,
                (None, None) => 0.0,
            };
            Some(Event::Finished(FinishedTest {
                name: msg.name?,
                result: result_of_state(msg.state?),
                duration,
                message: msg.message.unwrap_or_default(),
            }))
        }
        _ => None,
    }
}

/// The result for a Unity Test Protocol test state.
fn result_of_state(state: u8) -> TestResult {
    match state {
        0 => TestResult::Inconclusive,
        2 | 3 => TestResult::Skipped,
        4 => TestResult::Passed,
        5 | 6 => TestResult::Failed,
        _ => TestResult::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_test_plan() {
        let line = r#"##utp:{"type":"TestPlan","time":1,"version":2,"phase":"Immediate","processId":1,"tests":["A.One","A.Two"]}"#;
        assert_eq!(parse_line(line), Some(Event::Plan { tests: 2 }));
    }

    #[test]
    fn reads_a_started_test() {
        let line = r#"##utp:{"type":"TestStatus","time":1,"version":2,"phase":"Begin","processId":1,"name":"A.One","state":0}"#;
        assert_eq!(
            parse_line(line),
            Some(Event::Started {
                name: "A.One".into()
            })
        );
    }

    #[test]
    fn reads_a_finished_test_with_a_windows_line_end() {
        let line = "##utp:{\"type\":\"TestStatus\",\"phase\":\"End\",\"name\":\"A.One\",\"state\":5,\"message\":\"Boom\",\"duration\":4,\"durationMicroseconds\":4087}\r";
        assert_eq!(
            parse_line(line),
            Some(Event::Finished(FinishedTest {
                name: "A.One".into(),
                result: TestResult::Failed,
                duration: 0.004087,
                message: "Boom".into(),
            }))
        );
    }

    #[test]
    fn ignores_other_lines_and_messages() {
        assert_eq!(parse_line("Saving results to: x.xml"), None);
        assert_eq!(parse_line("##utp:not json"), None);
        assert_eq!(
            parse_line(r#"##utp:{"type":"MemoryLeaks","phase":"Immediate","allocatedMemory":1}"#),
            None
        );
    }

    #[test]
    fn ignored_and_error_states_count_as_skipped_and_failed() {
        assert_eq!(result_of_state(3), TestResult::Skipped);
        assert_eq!(result_of_state(6), TestResult::Failed);
    }

    fn progress(filtered: bool) -> TestProgress {
        TestProgress::new("EditMode", "", ShowResults::None, filtered, false)
    }

    #[test]
    fn counts_the_messages_in_the_log() {
        let mut p = progress(false);
        p.text("##utp:{\"type\":\"TestPlan\",\"tests\":[\"A\",\"B\"]}\nother line\n");
        p.text("##utp:{\"type\":\"TestStatus\",\"phase\":\"End\",\"name\":\"A\",\"state\":4}\n");
        assert_eq!(p.status_message(), "EditMode tests: 1/2");
        assert_eq!(p.percent(), Some(50));
        assert_eq!(p.finish().finished.get("A"), Some(&1));
    }

    #[test]
    fn a_filtered_run_has_no_total() {
        let mut p = progress(true);
        p.handle(Event::Plan { tests: 10 }, &mut String::new());
        p.handle(
            Event::Finished(FinishedTest {
                name: "A".into(),
                result: TestResult::Failed,
                duration: 0.0,
                message: String::new(),
            }),
            &mut String::new(),
        );
        p.handle(Event::Started { name: "B".into() }, &mut String::new());
        assert_eq!(
            p.status_message(),
            "EditMode tests: 1 finished, 1 failed: B"
        );
        assert_eq!(p.percent(), None);
    }
}
