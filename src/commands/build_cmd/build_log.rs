//! Reading build logs, and listing a build's errors.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use anyhow::anyhow;
use itertools::Itertools;

use super::progress::BuildSummary;
use crate::utils::path_ext::PlatformConsistentPathExt;

/// Returns the lines of a log file.
///
/// Invalid UTF-8, which native plugins or the OS can write in a local code page, is replaced
/// instead of ending the iteration.
fn log_lines(file: File) -> impl Iterator<Item = String> {
    BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|line| {
            let mut line = String::from_utf8(line)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            if line.ends_with('\r') {
                line.pop();
            }
            line
        })
}

/// Returns the unique error lines in the given log file.
pub(super) fn find_log_errors(log_file: &Path) -> std::io::Result<Vec<String>> {
    let file = File::open(log_file)?;
    Ok(log_lines(file)
        .filter(|l| line_contains_error(l))
        .unique()
        .collect_vec())
}

/// Whether two error lines report the same error: one contains the other, as Unity's log line
/// contains the message its build report has. An empty line is no error.
pub(super) fn same_error(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.contains(b) || b.contains(a))
}

/// Returns a build's errors as one error, or `None` if there are none: `errors` (those the
/// builder script reported), then the error lines of `log_file` that do not repeat one of them,
/// since some causes are only in the log, such as the errors of a Gradle build. Errors in
/// `shown`, already printed while Unity built, are left out; if no other error is left, the error
/// only says how many were shown, and where the log is.
pub(super) fn list_errors(
    errors: &[String],
    log_file: Option<&Path>,
    shown: &[String],
) -> Option<anyhow::Error> {
    let mut all = errors.to_vec();
    let log_errors = log_file.and_then(|log| find_log_errors(log).ok());
    for error in log_errors.into_iter().flatten() {
        if !all.iter().any(|e| same_error(e, &error)) {
            all.push(error);
        }
    }
    let errors = all
        .iter()
        .filter(|error| !shown.iter().any(|s| same_error(s, error)))
        .collect_vec();
    match errors.as_slice() {
        [] if shown.is_empty() => None,
        [] => {
            let count = match shown.len() {
                1 => "1 error".to_owned(),
                n => format!("{n} errors"),
            };
            Some(match log_file {
                Some(log) => anyhow!("{count} shown above. Log: {}", log.normalized_display()),
                None => anyhow!("{count} shown above."),
            })
        }
        [single_error] => Some(anyhow!("{single_error}")),
        _ => {
            let error_list = errors
                .iter()
                .enumerate()
                .map(|(i, error)| format!("{c}: {e}", c = i + 1, e = error))
                .join("\n");

            Some(anyhow!(error_list))
        }
    }
}

/// Returns the error for a Unity run that failed: the error lines of its log, leaving out those
/// printed while it ran (`summary`), or `fallback` if the log has none.
pub(in crate::commands) fn unity_failure(
    log_file: &Path,
    summary: Option<&BuildSummary>,
    fallback: impl FnOnce() -> anyhow::Error,
) -> anyhow::Error {
    let shown = summary.map_or(&[][..], |s| &s.errors);
    list_errors(&[], Some(log_file), shown).unwrap_or_else(fallback)
}

/// Returns true if the line is certainly a build error, to print while Unity builds. Stricter than
/// [`line_contains_error`], whose patterns also match messages a successful build can log.
pub(super) fn line_is_build_error(line: &str) -> bool {
    const BUILD_ERRORS: &[&str] = &["error CS", "Error building Player", "BuildFailedException:"];

    BUILD_ERRORS.iter().any(|pattern| line.contains(pattern))
}

/// Returns true if the given line is an error.
fn line_contains_error(line: &str) -> bool {
    const ERROR_PREFIXES: &[&str] = &[
        "error CS",
        "Fatal Error",
        "Error building Player",
        "error:",
        "BuildFailedException:",
        "System.Exception:",
    ];

    ERROR_PREFIXES.iter().any(|prefix| line.contains(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;
    use std::fs;

    #[test]
    fn find_log_errors_lists_each_error_once() {
        let dir = TempDir::new("log-errors-unique");
        let log_path = dir.path().join("Build.log");
        fs::write(
            &log_path,
            "Assets/A.cs(1,2): error CS0103: a\nSome other line\nError building Player: 1 error\nAssets/A.cs(1,2): error CS0103: a\n",
        )
        .unwrap();

        assert_eq!(
            find_log_errors(&log_path).unwrap(),
            [
                "Assets/A.cs(1,2): error CS0103: a",
                "Error building Player: 1 error"
            ]
        );
    }

    #[test]
    fn list_errors_without_a_log_only_counts_the_errors_shown() {
        let shown = ["Assets/A.cs(1,2): error CS0103: a".to_owned()];
        let errors = ["error CS0103: a".to_owned()];
        assert_eq!(
            list_errors(&errors, None, &shown).unwrap().to_string(),
            "1 error shown above."
        );
        assert!(list_errors(&[], None, &[]).is_none());
    }

    #[test]
    fn list_errors_leaves_out_the_errors_already_shown() {
        let dir = TempDir::new("log-errors-shown");
        let log_path = dir.path().join("Build.log");
        fs::write(
            &log_path,
            "Assets/A.cs(1,2): error CS0103: a\nAssets/B.cs(1,2): error CS0103: b\n",
        )
        .unwrap();
        let shown = |errors: &[&str]| {
            let errors: Vec<String> = errors.iter().map(|e| (*e).to_owned()).collect();
            list_errors(&[], Some(&log_path), &errors)
                .unwrap()
                .to_string()
        };

        // Not all shown: the rest is listed.
        assert_eq!(
            shown(&["Assets/A.cs(1,2): error CS0103: a"]),
            "Assets/B.cs(1,2): error CS0103: b"
        );
        // All shown: only the count and the log.
        let all = shown(&[
            "Assets/A.cs(1,2): error CS0103: a",
            "Assets/B.cs(1,2): error CS0103: b",
        ]);
        assert!(all.starts_with("2 errors shown above. Log: "), "{all}");
    }

    #[test]
    fn find_log_errors_reads_past_invalid_utf8() {
        let dir = TempDir::new("log-invalid-utf8");
        let log_path = dir.path().join("Build.log");
        fs::write(
            &log_path,
            b"Plugin says \xE9t\xE9\r\nAssets/A.cs(1,1): error CS1002: ; expected\r\n",
        )
        .unwrap();

        let errors = find_log_errors(&log_path).unwrap();

        assert_eq!(errors, ["Assets/A.cs(1,1): error CS1002: ; expected"]);
    }
}
