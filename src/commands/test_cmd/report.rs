//! How the results of tests are shown: by class, with the time each took.

use std::collections::HashMap;
use std::fmt::{self, Display, Formatter, Write};

use crate::cli_test::ShowResults;
use crate::commands::output::{INDENT, Mark};
use crate::nunit::{SuiteFailure, TestCase, TestResult, TestStats};
use crate::style_definitions::{Styled, Tone};

/// The category Unity gives tests that have none; `--categories` accepts it too.
const UNCATEGORIZED: &str = "Uncategorized";

/// The widest column for class names; a longer name pushes its own counts to the right.
const MAX_CLASS_WIDTH: usize = 60;

/// The indentation of a message that explains a result.
const MESSAGE_INDENT: &str = "      ";

/// A finished test.
pub struct Case<'a> {
    pub result: TestResult,
    /// The full name, with the class.
    pub name: &'a str,
    /// In seconds.
    pub duration: f64,
    /// Explains a result other than passed; empty if there is none.
    pub message: &'a str,
}

/// Turns finished tests into the lines that `--results` asks for.
///
/// Tests are listed at once, under the name of their class. With [`ShowResults::Classes`] a class
/// gets a line with its totals once a test of another class starts or finishes, or on
/// [`finish_class`](Self::finish_class).
pub struct ResultPrinter {
    show_results: ShowResults,
    class_width: usize,
    class: Option<Class>,
}

/// The class whose tests are finishing.
struct Class {
    name: String,
    counts: Counts,
    /// In seconds.
    duration: f64,
    /// Whether its name was printed above its tests.
    has_heading: bool,
}

impl ResultPrinter {
    pub const fn new(show_results: ShowResults) -> Self {
        Self {
            show_results,
            class_width: 0,
            class: None,
        }
    }

    /// Aligns the class totals for the tests with these full names.
    pub fn align_for<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        self.class_width = names
            .map(|name| split_name(name).0.chars().count())
            .max()
            .unwrap_or(0)
            .min(MAX_CLASS_WIDTH);
    }

    /// Splits a full name as [`split_name`] does, but keeps a test of the last class in it, whatever
    /// its own name is. (No class has the name of a namespace.)
    fn split<'a>(&self, full_name: &'a str) -> (&'a str, &'a str) {
        self.class
            .as_ref()
            .and_then(|class| full_name.strip_prefix(&class.name)?.strip_prefix('.'))
            .map_or_else(
                || split_name(full_name),
                |test| (&full_name[..full_name.len() - test.len() - 1], test),
            )
    }

    /// Adds the totals of the last class to `out`, if the test that starts is in another class.
    pub fn start(&mut self, name: &str, out: &mut String) {
        let (class_name, _) = self.split(name);
        if self.class.as_ref().is_some_and(|c| c.name != class_name) {
            self.finish_class(out);
        }
    }

    /// Adds the lines for a finished test to `out`.
    pub fn add(&mut self, case: &Case, out: &mut String) {
        self.start(case.name, out);
        let (class_name, test_name) = self.split(case.name);
        let class = self.class.get_or_insert_with(|| Class {
            name: class_name.to_owned(),
            counts: Counts::default(),
            duration: 0.0,
            has_heading: false,
        });
        class.counts.add(case.result);
        class.duration += case.duration;

        if shows(self.show_results, case.result) {
            if !class.has_heading {
                class.has_heading = true;
                let _ = writeln!(out, "{}", class.name.bold_all());
            }
            write_case(case, test_name, out);
        }
    }

    /// Adds the totals of the last class to `out`, if `--results` asks for them.
    pub fn finish_class(&mut self, out: &mut String) {
        let Some(class) = self.class.take() else {
            return;
        };
        if self.show_results == ShowResults::Classes {
            let _ = writeln!(
                out,
                "{mark} {name:<width$}  {counts:4}  {ms:>10.2} ms",
                mark = class.counts.mark(),
                name = class.name,
                width = self.class_width,
                counts = class.counts,
                ms = class.duration * 1000.0,
            );
        }
    }
}

/// Whether `--results` asks to list a test with this result.
fn shows(show_results: ShowResults, result: TestResult) -> bool {
    match show_results {
        ShowResults::All => true,
        ShowResults::Classes | ShowResults::Errors => result != TestResult::Passed,
        ShowResults::None => false,
    }
}

/// Writes the line of a test: a mark, the time, the result unless it passed, and its name; then
/// its message.
fn write_case(case: &Case, test_name: &str, out: &mut String) {
    let (mark, tone) = match case.result {
        TestResult::Passed => (Mark::Available, Tone::Success),
        TestResult::Skipped | TestResult::Inconclusive => (Mark::Warning, Tone::Warning),
        _ => (Mark::Unavailable, Tone::Error),
    };
    let _ = write!(out, "{INDENT}{mark} {:>9.3} ms  ", case.duration * 1000.0);
    let _ = if case.result == TestResult::Passed {
        writeln!(out, "{test_name}")
    } else {
        let label = format!("{}: {test_name}", case.result.as_ref());
        writeln!(out, "{}", label.tone(tone))
    };
    write_message(case.message, out);
}

/// Writes the message that explains a result, indented.
fn write_message(message: &str, out: &mut String) {
    for line in message.trim().lines() {
        let _ = writeln!(out, "{MESSAGE_INDENT}{line}");
    }
}

/// Writes the failure of a class (or another group of tests) outside its tests, if `--results`
/// asks for it.
pub fn write_suite_failure(show_results: ShowResults, failure: &SuiteFailure, out: &mut String) {
    if !shows(show_results, TestResult::Failed) {
        return;
    }
    let what = match failure.site.as_str() {
        "SetUp" => "OneTimeSetUp",
        "TearDown" => "OneTimeTearDown",
        _ => "could not run",
    };
    let label = format!("Failed: {what}");
    let _ = writeln!(out, "{}", failure.full_name.bold_all());
    let _ = writeln!(
        out,
        "{INDENT}{} {}",
        Mark::Unavailable,
        label.tone(Tone::Error)
    );
    write_message(&failure.message, out);
}

/// Writes the categories of `test_cases`, with the number of tests in each. A test can be in
/// several. The tests without one come last.
pub fn write_categories(test_cases: &[TestCase], out: &mut String) {
    let names = test_cases.iter().flat_map(|case| {
        let uncategorized = case.categories.is_empty().then_some(UNCATEGORIZED);
        case.categories
            .iter()
            .map(String::as_str)
            .chain(uncategorized)
    });
    write_groups("Categories", names, out);
}

/// Writes the assemblies of `test_cases`, with the number of tests in each.
pub fn write_assemblies(test_cases: &[TestCase], out: &mut String) {
    let names = test_cases.iter().map(|case| case.assembly.as_str());
    write_groups("Assemblies", names.filter(|name| !name.is_empty()), out);
}

/// Writes each of `names` once, with how often it occurs, sorted ignoring case. Writes nothing
/// without names.
fn write_groups<'a>(heading: &str, names: impl Iterator<Item = &'a str>, out: &mut String) {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let Some(width) = counts.keys().map(|name| name.chars().count()).max() else {
        return;
    };
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_cached_key(|&(name, _)| (name == UNCATEGORIZED, name.to_lowercase(), name));

    let heading = format!("{heading} in this run:");
    let _ = writeln!(out, "{}", heading.bold_all());
    for (name, count) in counts {
        let tests = if count == 1 { "test" } else { "tests" };
        let _ = writeln!(out, "{INDENT}{name:<width$}  {count:>4} {tests}");
    }
}

/// The number of tests with each result. Displayed without the results no test has, and with the
/// first number right-aligned in the format width.
#[derive(Default)]
pub struct Counts {
    passed: usize,
    failed: usize,
    inconclusive: usize,
    skipped: usize,
}

impl Counts {
    fn add(&mut self, result: TestResult) {
        let count = match result {
            TestResult::Passed => &mut self.passed,
            TestResult::Inconclusive => &mut self.inconclusive,
            TestResult::Skipped => &mut self.skipped,
            _ => &mut self.failed,
        };
        *count += 1;
    }

    fn mark(&self) -> Mark {
        if self.failed > 0 {
            Mark::Unavailable
        } else if self.inconclusive + self.skipped > 0 {
            Mark::Warning
        } else {
            Mark::Available
        }
    }
}

impl From<&TestStats> for Counts {
    fn from(stats: &TestStats) -> Self {
        let count = |n: i32| usize::try_from(n).unwrap_or(0);
        Self {
            passed: count(stats.passed),
            failed: count(stats.failed),
            inconclusive: count(stats.inconclusive),
            skipped: count(stats.skipped),
        }
    }
}

impl Display for Counts {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let mut width = f.width().unwrap_or(0);
        let mut separator = "";
        for (count, label) in [
            (self.passed, "passed"),
            (self.failed, "failed"),
            (self.inconclusive, "inconclusive"),
            (self.skipped, "skipped"),
        ] {
            if count > 0 {
                write!(f, "{separator}{count:>width$} {label}")?;
                separator = ", ";
                width = 0;
            }
        }
        if separator.is_empty() {
            f.write_str("0 tests")?;
        }
        Ok(())
    }
}

/// Splits the full name of a test into its class and its own name, at the last `.` outside
/// arguments: `Ns.Class(1.5).Test("a.b")` is `Ns.Class(1.5)` and `Test("a.b")`.
///
/// A test's own name can be any text (`TestName`). So a `.` after a space does not count, nor one
/// that no identifier follows, as in `Ns.Class.Scales by 1.5` and `Ns.Class.Scales_1.5x`.
fn split_name(full_name: &str) -> (&str, &str) {
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    let mut split = None;
    for (i, c) in full_name.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' if depth > 0 => quote = Some(c),
            '(' | '<' => depth += 1,
            ')' | '>' => depth = depth.saturating_sub(1),
            c if depth == 0 && c.is_whitespace() => break,
            '.' if depth == 0 && starts_identifier(&full_name[i + 1..]) => split = Some(i),
            _ => {}
        }
    }
    split.map_or((full_name, full_name), |i| {
        (&full_name[..i], &full_name[i + 1..])
    })
}

fn starts_identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines for these tests (name, result, milliseconds, message), without colours.
    fn report(show_results: ShowResults, cases: &[(&str, TestResult, f64, &str)]) -> String {
        let mut printer = ResultPrinter::new(show_results);
        printer.align_for(cases.iter().map(|c| c.0));
        let mut out = String::new();
        for &(name, result, ms, message) in cases {
            let case = Case {
                result,
                name,
                duration: ms / 1000.0,
                message,
            };
            printer.add(&case, &mut out);
        }
        printer.finish_class(&mut out);
        without_colours(&out)
    }

    fn without_colours(text: &str) -> String {
        let mut parts = text.split('\x1b');
        let mut plain = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            plain.push_str(part.split_once('m').map_or(part, |(_, rest)| rest));
        }
        plain
    }

    const CASES: &[(&str, TestResult, f64, &str)] = &[
        ("N.Short.A", TestResult::Passed, 0.412, ""),
        ("N.Short.B", TestResult::Passed, 1204.551, ""),
        ("N.LongerName.C", TestResult::Passed, 0.038, ""),
        ("N.LongerName.D", TestResult::Failed, 4.087, "Boom\nBang\n"),
        ("N.LongerName.E", TestResult::Skipped, 0.0, "Later"),
    ];

    #[test]
    fn classes_show_totals_and_the_tests_that_did_not_pass() {
        assert_eq!(
            report(ShowResults::Classes, CASES),
            "\
✓ N.Short          2 passed     1204.96 ms
N.LongerName
  ✗     4.087 ms  Failed: D
      Boom
      Bang
  !     0.000 ms  Skipped: E
      Later
✗ N.LongerName     1 passed, 1 failed, 1 skipped        4.12 ms
"
        );
    }

    #[test]
    fn all_lists_every_test_with_its_time() {
        assert_eq!(
            report(ShowResults::All, &CASES[..3]),
            "\
N.Short
  ✓     0.412 ms  A
  ✓  1204.551 ms  B
N.LongerName
  ✓     0.038 ms  C
"
        );
    }

    #[test]
    fn errors_leaves_out_passed_tests_and_none_everything() {
        let errors = report(ShowResults::Errors, CASES);
        assert!(errors.starts_with("N.LongerName\n"), "{errors}");
        assert!(!errors.contains("passed"), "{errors}");
        assert_eq!(report(ShowResults::None, CASES), "");
    }

    #[test]
    fn a_class_without_failures_but_with_skipped_tests_has_a_warning_mark() {
        let out = report(ShowResults::Classes, &CASES[4..]);
        assert!(out.contains("\n! N.LongerName     1 skipped"), "{out}");
    }

    #[test]
    fn a_class_gets_its_totals_when_a_test_of_another_class_starts() {
        let mut printer = ResultPrinter::new(ShowResults::Classes);
        let mut out = String::new();
        let case = Case {
            result: TestResult::Passed,
            name: "N.A.One",
            duration: 0.0,
            message: "",
        };
        printer.add(&case, &mut out);
        printer.start("N.A.Two", &mut out);
        assert_eq!(out, "");
        printer.start("N.B.One", &mut out);
        assert!(without_colours(&out).starts_with("✓ N.A "), "{out}");
    }

    #[test]
    fn a_test_with_a_dot_in_its_name_stays_in_the_last_class() {
        let cases = ["N.C.A", "N.C.Loads_config.json", "N.C.Z"];
        let out = report(
            ShowResults::Classes,
            &cases.map(|name| (name, TestResult::Passed, 0.0, "")),
        );
        assert_eq!(out.lines().count(), 1, "{out}");
        assert!(out.starts_with("✓ N.C "), "{out}");
        assert!(out.contains("3 passed"), "{out}");
    }

    #[test]
    fn a_failed_tear_down_is_shown_with_its_class() {
        let failure = SuiteFailure {
            full_name: "N.A".to_owned(),
            site: "TearDown".to_owned(),
            message: "Boom".to_owned(),
        };
        let mut out = String::new();
        write_suite_failure(ShowResults::None, &failure, &mut out);
        assert_eq!(out, "");
        write_suite_failure(ShowResults::Classes, &failure, &mut out);
        assert_eq!(
            without_colours(&out),
            "N.A\n  ✗ Failed: OneTimeTearDown\n      Boom\n"
        );
    }

    #[test]
    fn groups_are_listed_by_name_with_uncategorized_last() {
        let mut out = String::new();
        let names = ["UI", UNCATEGORIZED, "slow", "UI", "Uses"];
        write_groups("Categories", names.into_iter(), &mut out);
        assert_eq!(
            without_colours(&out),
            "\
Categories in this run:
  slow              1 test
  UI                2 tests
  Uses              1 test
  Uncategorized     1 test
"
        );
        out.clear();
        write_groups("Categories", std::iter::empty(), &mut out);
        assert_eq!(out, "");
    }

    #[test]
    fn counts_leave_out_zeros() {
        let counts = Counts {
            passed: 2,
            skipped: 1,
            ..Counts::default()
        };
        assert_eq!(counts.to_string(), "2 passed, 1 skipped");
        assert_eq!(Counts::default().to_string(), "0 tests");
    }

    #[test]
    fn names_are_split_outside_arguments() {
        for (full_name, class, test) in [
            ("N.Class.Test", "N.Class", "Test"),
            ("N.Outer+Inner.Test", "N.Outer+Inner", "Test"),
            ("N.Class.Test(1.5)", "N.Class", "Test(1.5)"),
            (
                r#"C(1.5).Test("a).b\"c.d")"#,
                "C(1.5)",
                r#"Test("a).b\"c.d")"#,
            ),
            ("C.Test('(',0.5f)", "C", "Test('(',0.5f)"),
            (
                "N.Class<System.Int32>.Test",
                "N.Class<System.Int32>",
                "Test",
            ),
            (
                "N.C.Scales by 1.5 times. Yes.no",
                "N.C",
                "Scales by 1.5 times. Yes.no",
            ),
            ("N.C.Scales_2.5x", "N.C", "Scales_2.5x"),
            ("N.C.Waits...", "N.C", "Waits..."),
            ("Test", "Test", "Test"),
        ] {
            assert_eq!(split_name(full_name), (class, test));
        }
    }
}
