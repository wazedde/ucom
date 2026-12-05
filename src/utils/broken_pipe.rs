//! Ending quietly when the reader of stdout has gone, as in `ucom info -r | head`.
//!
//! Rust ignores `SIGPIPE`, so `println!` panics when stdout is a closed pipe. Restoring the
//! default `SIGPIPE` action would end ucom without running destructors (an injected build script
//! would stay in the project), so ucom lets the panic unwind instead, which runs them, keeps the
//! panic message out of stderr, and then ends as a shell expects.

use std::any::Any;
use std::process::ExitCode;

/// The start of the message `print!` and `println!` panic with when writing fails.
const PRINT_FAILED: &str = "failed printing to stdout";

/// The OS error codes for a closed pipe, as the panic message shows them.
#[cfg(unix)]
const BROKEN_PIPE_ERRORS: &[i32] = &[libc::EPIPE];
/// `ERROR_BROKEN_PIPE` and `ERROR_NO_DATA` (the pipe is being closed).
#[cfg(windows)]
const BROKEN_PIPE_ERRORS: &[i32] = &[109, 232];
#[cfg(not(any(unix, windows)))]
const BROKEN_PIPE_ERRORS: &[i32] = &[];

/// Installs a panic hook that keeps quiet about a closed stdout and reports other panics as the
/// default hook does.
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !is_broken_pipe(info.payload()) {
            default_hook(info);
        }
    }));
}

/// Returns whether a panic's payload is `print!` failing on a closed pipe.
pub fn is_broken_pipe(payload: &(dyn Any + Send)) -> bool {
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied());
    message.is_some_and(is_broken_pipe_message)
}

fn is_broken_pipe_message(message: &str) -> bool {
    message.starts_with(PRINT_FAILED)
        && BROKEN_PIPE_ERRORS
            .iter()
            .any(|code| message.contains(&format!("(os error {code})")))
}

/// Ends ucom after stdout was closed: on Unix by raising `SIGPIPE`, as a program that does not
/// ignore it would end; elsewhere with a failure exit code.
pub fn exit() -> ExitCode {
    #[cfg(unix)]
    // SAFETY: resetting SIGPIPE to its default action and raising it only ends the process.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::raise(libc::SIGPIPE);
    }
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_only_a_closed_pipe_on_stdout() {
        let code = BROKEN_PIPE_ERRORS.first().copied().unwrap_or(32);
        let closed = format!("failed printing to stdout: Broken pipe (os error {code})");
        if !BROKEN_PIPE_ERRORS.is_empty() {
            assert!(is_broken_pipe(&closed));
        }
        assert!(!is_broken_pipe(
            &"failed printing to stdout: No space left (os error 28)"
        ));
        assert!(!is_broken_pipe(&format!(
            "something else (os error {code})"
        )));
        assert!(!is_broken_pipe(&42));
    }
}
