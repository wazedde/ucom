use crate::cli::Verbosity;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Command;

use crate::unity::build_profile::BuildProfile;
use crate::utils::spawn_cmd;

/// Builder pattern for constructing Unity editor commands.
///
/// This abstraction consolidates the repeated pattern of building Unity command-line invocations
/// across multiple commands (build, test, open, run, new).
///
/// # Example
///
/// ```ignore
/// let cmd = UnityCommandBuilder::new(editor_path)
///     .with_project_path(project_path)
///     .with_build_target("WebGL")
///     .batch_mode(true)
///     .quit(true)
///     .build();
/// ```
pub struct UnityCommandBuilder {
    editor_path: PathBuf,
    project_path: Option<PathBuf>,
    build_target: Option<String>,
    build_profile: Option<String>,
    batch_mode: bool,
    no_graphics: bool,
    quit: bool,
    log_file: Option<PathBuf>,
    additional_args: Vec<OsString>,
}

impl UnityCommandBuilder {
    /// Create a new Unity command builder with the editor executable path.
    ///
    /// For commands that don't operate on a project (like `run`), you can omit the project path
    /// and add arguments directly.
    pub fn new(editor_path: PathBuf) -> Self {
        Self {
            editor_path,
            project_path: None,
            build_target: None,
            build_profile: None,
            batch_mode: false,
            no_graphics: false,
            quit: false,
            log_file: None,
            additional_args: Vec::new(),
        }
    }

    /// Set the project path. This will add `-projectPath <path>` to the command.
    pub fn with_project_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.project_path = Some(path.into());
        self
    }

    /// Set the build target. This will add `-buildTarget <target>` to the command.
    pub fn with_build_target(mut self, target: impl AsRef<str>) -> Self {
        self.build_target = Some(target.as_ref().to_string());
        self
    }

    /// Set the active build profile, an asset path. This will add `-activeBuildProfile <path>` to
    /// the command.
    pub fn with_build_profile(mut self, path: impl AsRef<str>) -> Self {
        self.build_profile = Some(path.as_ref().to_string());
        self
    }

    /// Set the build profile if there is one, otherwise the build target. A profile sets the
    /// platform too; Unity makes it active before the scripts compile.
    pub fn with_profile_or_target(
        self,
        profile: Option<&BuildProfile>,
        target: impl AsRef<str>,
    ) -> Self {
        match profile {
            Some(profile) => self.with_build_profile(&profile.path),
            None => self.with_build_target(target),
        }
    }

    /// Enable batch mode. This will add `-batchmode` to the command.
    pub fn batch_mode(mut self, enabled: bool) -> Self {
        self.batch_mode = enabled;
        self
    }

    /// Enable no-graphics mode. This will add `-nographics` to the command.
    pub fn no_graphics(mut self, enabled: bool) -> Self {
        self.no_graphics = enabled;
        self
    }

    /// Enable quit flag. This will add `-quit` to the command.
    pub fn quit(mut self, enabled: bool) -> Self {
        self.quit = enabled;
        self
    }

    /// Set the log file path. This will add `-logFile <path>` to the command.
    pub fn with_log_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.log_file = Some(path.into());
        self
    }

    /// Add a single argument to the command.
    pub fn add_arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.additional_args.push(arg.as_ref().to_os_string());
        self
    }

    /// Add multiple arguments to the command.
    pub fn add_args(mut self, args: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.additional_args
            .extend(args.into_iter().map(Into::into));
        self
    }

    /// Build the final Command with all configured options.
    pub fn build(self) -> Command {
        let mut cmd = Command::new(&self.editor_path);

        if let Some(project_path) = self.project_path {
            cmd.arg("-projectPath").arg(project_path);
        }

        if let Some(target) = self.build_target {
            cmd.args(["-buildTarget", &target]);
        }

        if let Some(profile) = self.build_profile {
            cmd.args(["-activeBuildProfile", &profile]);
        }

        if let Some(log_file) = self.log_file {
            cmd.arg("-logFile").arg(log_file);
        }

        if self.batch_mode {
            cmd.arg("-batchmode");
        }

        if self.no_graphics {
            cmd.arg("-nographics");
        }

        if self.quit {
            cmd.arg("-quit");
        }

        cmd.args(self.additional_args);

        cmd
    }
}

/// The position of `flag` in Unity arguments from the command line, if they hold it.
pub fn unity_flag(args: &[String], flag: &str) -> Option<usize> {
    args.iter().position(|a| a.eq_ignore_ascii_case(flag))
}

/// The value after `flag` in Unity arguments from the command line. `None` if the flag is missing
/// or has no value: it is last, or followed by another flag (or `-`, Unity's name for stdout).
fn unity_arg<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let value = args.get(unity_flag(args, flag)? + 1)?;
    (!value.starts_with('-')).then_some(value.as_str())
}

/// The log file ucom reads: the file that the Unity arguments from the command line name with
/// `-logFile`, or `default` without that flag. `None` if their `-logFile` names no file, as
/// `-logFile -` does to send the log to stdout.
pub fn log_file_to_read(args: &[String], default: PathBuf) -> Option<PathBuf> {
    if unity_flag(args, "-logFile").is_none() {
        return Some(default);
    }
    unity_arg(args, "-logFile").map(PathBuf::from)
}

/// Prints the command line of a Unity command with `--verbose`.
pub fn print_command_if_verbose(cmd: &Command, verbosity: Verbosity) {
    if verbosity.is_verbose() {
        println!("Running: {}", spawn_cmd::build_command_line(cmd));
    }
}

/// Runs a Unity command, printing its command line with `--verbose`, and waits for it to exit
/// if `wait`.
pub fn execute_unity_command(cmd: Command, wait: bool, verbosity: Verbosity) -> anyhow::Result<()> {
    print_command_if_verbose(&cmd, verbosity);

    if wait {
        // An interactive editor may have unsaved work, so Ctrl+C only stops waiting for it.
        spawn_cmd::wait_with_stdout(cmd, spawn_cmd::OnCancel::Detach)?;
    } else {
        spawn_cmd::spawn_and_forget(cmd)?;
    }
    Ok(())
}
