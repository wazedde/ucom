use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::time::Instant;
use std::{fs, io, thread};

use crate::utils::broken_pipe;
use crate::utils::cancel::{self, CancelState, CancellableWait};
use crate::utils::warn_non_fatal;

//
// Error implementation
//

/// Errors that can occur when working with a [`Command`].
#[derive(Debug)]
pub enum CommandError {
    /// The command could not be started, or waiting for it failed.
    Io(io::Error),
    /// The command ran and did not succeed. `code` is `None` when it was ended by a signal.
    Failed { code: Option<i32>, stderr: String },
    /// The user cancelled while waiting for the command.
    Cancelled,
}

impl CommandError {
    /// The exit code of a command that ran and failed. `None` if it could not be started, or
    /// was ended by a signal.
    pub fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Failed { code, .. } => *code,
            Self::Io(_) | Self::Cancelled => None,
        }
    }
}

impl Error for CommandError {
    // No source for `Io`: the message already includes the I/O error, which would otherwise be
    // printed twice in an error chain. `Cancelled` links to the failure that `main` looks for.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Cancelled => Some(&cancel::CANCELLED),
            Self::Io(_) | Self::Failed { .. } => None,
        }
    }
}

impl From<io::Error> for CommandError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl Display for CommandError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "Failed to run the command: {e}"),
            Self::Failed {
                code: Some(code),
                stderr,
            } => write!(f, "Command failed with exit code: {code} {stderr}"),
            Self::Failed { code: None, stderr } => {
                write!(f, "Command was terminated by a signal {stderr}")
            }
            Self::Cancelled => write!(f, "Cancelled"),
        }
    }
}

//
// Command spawning
//

/// Returns the full command line string.
pub fn build_command_line(cmd: &Command) -> String {
    let mut line = cmd.get_program().to_string_lossy().to_string();

    // Handle spaces in the path.
    if line.contains(char::is_whitespace) {
        if cfg!(target_os = "windows") {
            line = format!("& \"{line}\"");
        } else {
            line = format!("\"{line}\"");
        }
    }

    for arg in cmd.get_args() {
        line.push(' ');
        let arg = arg.to_string_lossy();
        // Handle spaces in arguments.
        if arg.contains(char::is_whitespace) {
            line.push('\"');
            line.push_str(&arg);
            line.push('\"');
        } else {
            line.push_str(&arg);
        }
    }
    line
}

/// What a wait does with the child process when the user cancels with Ctrl+C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnCancel {
    /// Give the child a grace period to exit, then kill it. For batch processes such as builds
    /// and test runs.
    Kill,
    /// Stop waiting and leave the child running. For an interactive editor, which may have
    /// unsaved work. (On macOS and Linux, the editor receives the same Ctrl+C itself.)
    Detach,
}

/// How often a wait checks whether the child has exited or the user cancelled.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// How long a cancelled batch process may take to exit before it is killed.
const KILL_GRACE_PERIOD: Duration = Duration::from_secs(10);

/// Receives Unity's log while Unity writes it.
pub trait LogSink {
    /// Called with the lines added to the log since the last call, each ending in a newline.
    fn text(&mut self, text: &str);

    /// Called about every 100 ms in which Unity added nothing to the log.
    fn idle(&mut self) {}
}

/// Prints the log to stdout.
pub struct EchoLog;

impl LogSink for EchoLog {
    fn text(&mut self, text: &str) {
        print!("{text}");
    }
}

/// Spawns command and outputs Unity's log to the console. Blocks until the command has finished
/// or the user cancels; a cancelled command is stopped as [`OnCancel::Kill`] describes.
pub fn wait_with_log_output(cmd: Command, log_file: &Path) -> Result<(), CommandError> {
    wait_with_log(cmd, log_file, &mut EchoLog)
}

/// Spawns command and passes Unity's log to `sink` while it runs. Blocks until the command has
/// finished or the user cancels; a cancelled command is stopped as [`OnCancel::Kill`] describes.
pub fn wait_with_log(
    cmd: Command,
    log_file: &Path,
    sink: &mut (impl LogSink + Send),
) -> Result<(), CommandError> {
    let process = UnityProcess::spawn(cmd, false)?;
    follow_log_while(from_start(log_file), sink, || process.wait(OnCancel::Kill))
}

/// A Unity process that writes its log to a file. Its output is discarded, except stderr, which
/// is kept for the error message. While it lives, Ctrl+C is cooperative (a [`CancellableWait`]).
pub struct UnityProcess {
    child: Child,
    stderr_reader: Option<thread::JoinHandle<String>>,
    _cancellable: CancellableWait,
}

impl UnityProcess {
    /// Starts `cmd`, unless the user has already cancelled.
    ///
    /// A Unity that `outlives_ucom` (an editor left open) gets nothing from ucom that ends with
    /// it: no stderr pipe, whose writes would fail once ucom has exited, and on Unix a process
    /// group of its own, so that a Ctrl+C for ucom does not reach it.
    pub fn spawn(mut cmd: Command, outlives_ucom: bool) -> Result<Self, CommandError> {
        let cancellable = CancellableWait::start();
        ensure_not_cancelled()?;
        cmd.stdout(Stdio::null());
        if outlives_ucom {
            cmd.stderr(Stdio::null());
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        } else {
            // Read on a thread, so that a full pipe never blocks Unity.
            cmd.stderr(Stdio::piped());
        }
        let mut child = cmd.spawn()?;
        let stderr_reader = child.stderr.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            })
        });
        Ok(Self {
            child,
            stderr_reader,
            _cancellable: cancellable,
        })
    }

    /// Whether the process is still running.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits until the process exits or the user cancels; `on_cancel` decides what happens to
    /// the process then. An exit code other than 0 is an error.
    pub fn wait(mut self, on_cancel: OnCancel) -> Result<(), CommandError> {
        let status = wait_for_child(&mut self.child, on_cancel, KILL_GRACE_PERIOD, cancel::state)?;
        // Processes started by Unity can keep the stderr pipe open after Unity exits, so this
        // wait can be cancelled too.
        let stderr = match self.stderr_reader.take() {
            Some(reader) => {
                while !reader.is_finished() {
                    ensure_not_cancelled()?;
                    thread::sleep(POLL_INTERVAL);
                }
                reader.join().unwrap_or_default()
            }
            None => String::new(),
        };
        check_exit_status(status, stderr)
    }
}

/// Where a log is read from: the file and the byte to start at, or `None` while that is not
/// known yet.
pub type LogLocation = Option<(PathBuf, u64)>;

/// Locates `log_file` from its start.
pub fn from_start(log_file: &Path) -> impl FnMut() -> LogLocation + Send + use<> {
    let log_file = log_file.to_path_buf();
    move || Some((log_file.clone(), 0))
}

/// Runs `wait`, and meanwhile passes the text Unity adds to its log to `sink`: the log that
/// `locate` returns once it knows it, from the byte it gives. Until then, `sink` only idles.
/// Once `wait` returns, the rest of the log is read and passed on too.
///
/// The log is only shown, so what `wait` returns is the outcome. A failure to read the log is a
/// warning, if `wait` succeeded; otherwise its error says what went wrong.
pub fn follow_log_while<T, E>(
    locate: impl FnMut() -> LogLocation + Send,
    sink: &mut (impl LogSink + Send),
    wait: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    // Ctrl+C stays cooperative until the rest of the log has been read, also after `wait` has
    // returned (and with it, for example, the guard of a Unity process).
    let _cancellable = CancellableWait::start();
    let stop_monitoring = AtomicBool::new(false);

    let (outcome, monitored) = thread::scope(|scope| {
        let log_monitor = scope
            .spawn(|| monitor_log_file(locate, Duration::from_millis(100), &stop_monitoring, sink));

        let outcome = wait();
        stop_monitoring.store(true, Ordering::Release);

        // Wait for the log monitor thread to finish.
        let monitored = match log_monitor.join() {
            Ok(result) => result,
            // Stdout was closed, as in `ucom build webgl | head`: the log can no longer be
            // shown, which needs no warning.
            Err(payload) if broken_pipe::is_broken_pipe(&*payload) => Ok(()),
            Err(e) => Err(io::Error::other(format!(
                "Log reader thread panicked: {e:?}"
            ))),
        };
        (outcome, monitored)
    });

    if let (Ok(_), Err(e)) = (&outcome, monitored) {
        warn_non_fatal!("Stopped reading the Unity log: {e}");
    }
    outcome
}

/// Spawns command and immediately returns without any output.
///
/// Output is discarded via the null device rather than unread pipes, so the
/// child never writes into a closed pipe after the handles are dropped.
pub fn spawn_and_forget(mut cmd: Command) -> Result<(), CommandError> {
    cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

/// Spawns command and outputs to the console. Blocks until the command has finished or the user
/// cancels; `on_cancel` decides what happens to the command then.
pub fn wait_with_stdout(mut cmd: Command, on_cancel: OnCancel) -> Result<(), CommandError> {
    let _cancellable = CancellableWait::start();
    ensure_not_cancelled()?;
    let mut child = cmd
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()?;

    let status = wait_for_child(&mut child, on_cancel, KILL_GRACE_PERIOD, cancel::state)?;
    // Stderr went to the console, so there is nothing to add to the error.
    check_exit_status(status, String::new())
}

/// Returns [`CommandError::Cancelled`] if the user has already cancelled, for example while the
/// caller prepared the command, so that no process is started.
pub fn ensure_not_cancelled() -> Result<(), CommandError> {
    if cancel::is_cancelled() {
        Err(CommandError::Cancelled)
    } else {
        Ok(())
    }
}

/// Returns an error if the process did not exit successfully.
fn check_exit_status(status: ExitStatus, stderr: String) -> Result<(), CommandError> {
    if status.success() {
        Ok(())
    } else {
        Err(CommandError::Failed {
            code: status.code(),
            stderr,
        })
    }
}

/// Waits until `child` exits, or `cancel_state` reports that the user cancelled.
///
/// On cancellation, returns [`CommandError::Cancelled`]. With [`OnCancel::Kill`], the child first
/// gets `grace` to exit, then is killed; a forced cancel (a second Ctrl+C) kills it at once.
fn wait_for_child(
    child: &mut Child,
    on_cancel: OnCancel,
    grace: Duration,
    cancel_state: impl Fn() -> CancelState,
) -> Result<ExitStatus, CommandError> {
    loop {
        if let Some(status) = child.try_wait()? {
            // A terminal sends Ctrl+C to the child too, which then often exits on its own
            // before this loop sees the cancellation. That still counts as cancelled.
            return if cancel_state().is_cancelled() {
                Err(CommandError::Cancelled)
            } else {
                Ok(status)
            };
        }
        if cancel_state().is_cancelled() {
            break;
        }
        thread::sleep(POLL_INTERVAL);
    }

    if on_cancel == OnCancel::Kill {
        stop_child(child, grace, &cancel_state)?;
    }
    Err(CommandError::Cancelled)
}

/// Gives a cancelled child `grace` to exit, then kills it and waits until it is gone.
fn stop_child(
    child: &mut Child,
    grace: Duration,
    cancel_state: &impl Fn() -> CancelState,
) -> io::Result<()> {
    let deadline = Instant::now() + grace;
    let mut notified = false;

    while child.try_wait()?.is_none() {
        if cancel_state() == CancelState::Forced || Instant::now() >= deadline {
            // Fails only if the child exited in the meantime, which `wait` then reports.
            let _ = child.kill();
            child.wait()?;
            return Ok(());
        }
        if !notified {
            notified = true;
            cancel::print_notice(
                "Cancelling: waiting for Unity to exit. Press Ctrl+C again to stop it now.",
            );
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

/// Reads the log that `locate` returns until `stop_logging` is set, and passes its text to
/// `sink`.
fn monitor_log_file(
    mut locate: impl FnMut() -> LogLocation,
    update_interval: Duration,
    stop_logging: &AtomicBool,
    sink: &mut impl LogSink,
) -> io::Result<()> {
    // Wait until it is known where the log is.
    let (log_file, start) = loop {
        let unity_done = stop_logging.load(Ordering::Acquire);
        if let Some(location) = locate() {
            break location;
        }
        if unity_done {
            return Ok(());
        }
        sink.idle();
        thread::sleep(update_interval);
    };
    let log_file = log_file.as_path();

    // Wait until the file exists. Whether Unity has exited is read before looking for the file,
    // so a file Unity created just before exiting is still read.
    loop {
        let unity_exited = stop_logging.load(Ordering::Acquire);
        if log_file.exists() {
            break;
        }
        if unity_exited {
            // Unity has exited without creating the file, so there is nothing to wait for.
            return Ok(());
        }
        sink.idle();
        thread::sleep(update_interval);
    }

    let mut file = fs::File::open(log_file)?;
    // A log that has become shorter than `start` was replaced or truncated: read it from the
    // beginning, as the builder script does when it copies the log.
    let start = if file.metadata()?.len() < start {
        0
    } else {
        start
    };
    file.seek(SeekFrom::Start(start))?;
    let mut reader = io::BufReader::new(file);
    // The buffer can get quite large, pre-allocate a reasonable amount of memory.
    let mut buffer = Vec::with_capacity(128 * 1024);

    loop {
        // Don't stop as soon as Unity has exited: read the last of the log first.
        let should_stop = stop_logging.load(Ordering::Acquire);

        match reader.read_to_end(&mut buffer) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => {}
        }

        let mut text = take_log_text(&mut buffer, should_stop);
        if !text.is_empty() {
            if !text.ends_with('\n') {
                // The log ended without a newline.
                text.push('\n');
            }
            sink.text(&text);
        } else {
            sink.idle();
        }

        if should_stop {
            break;
        }
        thread::sleep(update_interval);
    }

    Ok(())
}

/// Takes the whole lines read so far from `buffer`, or all of it when `at_end` says no more bytes
/// will come. Unity's log is UTF-8, but a plugin can write other bytes; those become `U+FFFD`.
/// A newline never occurs inside a UTF-8 character, so a whole line has only whole characters.
fn take_log_text(buffer: &mut Vec<u8>, at_end: bool) -> String {
    let complete = if at_end {
        buffer.len()
    } else {
        buffer
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |newline| newline + 1)
    };
    let text = String::from_utf8_lossy(&buffer[..complete]).into_owned();
    buffer.drain(..complete);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_text_waits_for_the_rest_of_a_line() {
        let mut buffer = b"one\ncaf\xC3".to_vec();
        assert_eq!(take_log_text(&mut buffer, false), "one\n");
        assert_eq!(buffer, b"caf\xC3");

        buffer.extend_from_slice(b"\xA9\n");
        assert_eq!(take_log_text(&mut buffer, false), "caf\u{e9}\n");
        assert!(buffer.is_empty());
    }

    #[test]
    fn log_text_replaces_bytes_that_are_not_utf8() {
        // A Latin-1 'é', as a plugin might write it.
        let mut buffer = b"caf\xE9 au lait\n".to_vec();
        assert_eq!(take_log_text(&mut buffer, false), "caf\u{FFFD} au lait\n");

        // At the end, the rest is taken as it is, also without a newline.
        let mut buffer = b"caf\xE9".to_vec();
        assert_eq!(take_log_text(&mut buffer, false), "");
        assert_eq!(take_log_text(&mut buffer, true), "caf\u{FFFD}");
    }

    /// Collects the text it gets.
    struct Collect(String);

    impl LogSink for Collect {
        fn text(&mut self, text: &str) {
            self.0.push_str(text);
        }
    }

    #[test]
    fn a_log_shorter_than_its_start_is_read_from_the_beginning() {
        let dir = crate::utils::test_util::TempDir::new("log-shorter");
        let log = dir.path().join("Editor.log");
        fs::write(&log, "new session\n").unwrap();

        let mut sink = Collect(String::new());
        let location = Some((log.clone(), 1000));
        follow_log_while(move || location.clone(), &mut sink, || Ok::<_, ()>(())).unwrap();

        assert_eq!(sink.0, "new session\n");
    }

    #[test]
    fn a_log_is_read_from_its_start() {
        let dir = crate::utils::test_util::TempDir::new("log-start");
        let log = dir.path().join("Editor.log");
        fs::write(&log, "before\nduring\n").unwrap();

        let mut sink = Collect(String::new());
        let location = Some((log.clone(), "before\n".len() as u64));
        follow_log_while(move || location.clone(), &mut sink, || Ok::<_, ()>(())).unwrap();

        assert_eq!(sink.0, "during\n");
    }

    #[test]
    fn a_spawn_error_has_no_exit_code() {
        // Error code 2 is "file not found" on Unix and Windows, and must not be mistaken for a
        // process that exited with code 2.
        let error = CommandError::from(io::Error::from_raw_os_error(2));
        assert_eq!(error.exit_code(), None);
    }

    #[test]
    fn a_failed_process_keeps_its_exit_code() {
        let cmd = if cfg!(windows) {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "exit 2"]);
            cmd
        } else {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "exit 2"]);
            cmd
        };
        let error = wait_with_stdout(cmd, OnCancel::Kill).unwrap_err();
        assert_eq!(error.exit_code(), Some(2));
    }

    /// Starts a process that runs for `seconds` unless it is stopped.
    fn spawn_sleeping(seconds: u32) -> Child {
        let mut cmd = if cfg!(windows) {
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", &format!("Start-Sleep {seconds}")]);
            cmd
        } else {
            let mut cmd = Command::new("sleep");
            cmd.arg(seconds.to_string());
            cmd
        };
        cmd.stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn wait_for_child_returns_the_status_when_not_cancelled() {
        let mut child = spawn_sleeping(0);
        let status = wait_for_child(&mut child, OnCancel::Kill, LONG, || CancelState::Running);
        assert!(status.unwrap().success());
    }

    #[test]
    fn a_detached_child_keeps_running_after_cancel() {
        let mut child = spawn_sleeping(60);
        let result = wait_for_child(&mut child, OnCancel::Detach, LONG, || {
            CancelState::Requested
        });

        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_cancelled_child_is_killed_after_the_grace_period() {
        let mut child = spawn_sleeping(60);
        let start = Instant::now();
        let result = wait_for_child(
            &mut child,
            OnCancel::Kill,
            Duration::from_millis(200),
            || CancelState::Requested,
        );

        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert!(child.try_wait().unwrap().is_some());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_forced_cancel_kills_without_waiting_for_the_grace_period() {
        let mut child = spawn_sleeping(60);
        let start = Instant::now();
        let result = wait_for_child(&mut child, OnCancel::Kill, LONG, || CancelState::Forced);

        assert!(matches!(result, Err(CommandError::Cancelled)));
        assert!(child.try_wait().unwrap().is_some());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_cancelled_child_that_exits_in_the_grace_period_is_not_killed() {
        let mut child = spawn_sleeping(1);
        let result = wait_for_child(&mut child, OnCancel::Kill, LONG, || CancelState::Requested);

        assert!(matches!(result, Err(CommandError::Cancelled)));
        // A killed process has no exit code.
        assert!(child.try_wait().unwrap().unwrap().success());
    }

    #[test]
    fn a_child_that_exits_on_the_same_ctrl_c_counts_as_cancelled() {
        let mut child = spawn_sleeping(0);
        child.wait().unwrap();
        let result = wait_for_child(&mut child, OnCancel::Kill, LONG, || CancelState::Requested);
        assert!(matches!(result, Err(CommandError::Cancelled)));
    }

    #[test]
    fn a_cancellation_leads_main_to_the_cancel_exit_code() {
        let error = anyhow::Error::from(CommandError::Cancelled).context("Cannot build");
        assert!(matches!(
            crate::utils::ReportedFailure::find(&error),
            Some(crate::utils::ReportedFailure::Interrupted)
        ));
    }
}
