use crate::cli_add::AddArguments;
use crate::cli_build::BuildArguments;
use crate::cli_cache::CacheArguments;
use crate::cli_editor::EditorArguments;
use crate::cli_info::InfoArguments;
use crate::cli_install::InstallArguments;
use crate::cli_list::ListArguments;
use crate::cli_new::NewArguments;
use crate::cli_open::OpenArguments;
use crate::cli_run::RunArguments;
use crate::cli_test::TestArguments;
use crate::cli_updates::UpdatesArguments;
use crate::utils::path_ext::PlatformConsistentPathExt;
use clap::ColorChoice;
use clap::builder::styling::{AnsiColor, Styles};
use std::path::PathBuf;

/// The Unity project a command works on, shared by the project commands.
#[derive(clap::Args, Debug)]
pub struct ProjectArg {
    /// Path to the Unity project directory. Defaults to the current directory.
    #[arg(
        short = 'p',
        long = "project",
        value_name = "DIR",
        value_hint = clap::ValueHint::DirPath,
        default_value = "."
    )]
    pub dir: PathBuf,
}

impl ProjectArg {
    /// The `-p` option for a suggested command: ` -p <dir>`, or nothing for the current directory.
    pub fn hint(&self) -> String {
        if self.dir == std::path::Path::new(".") {
            String::new()
        } else {
            format!(" -p {}", self.dir.command_arg())
        }
    }
}

/// How much ucom tells about what it does, from the `--quiet` and `--verbose` flags of the
/// commands that have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    Quiet,
    Normal,
    Verbose,
}

impl Verbosity {
    pub const fn is_quiet(self) -> bool {
        matches!(self, Self::Quiet)
    }

    pub const fn is_verbose(self) -> bool {
        matches!(self, Self::Verbose)
    }
}

/// `--quiet` and `--verbose`, for the commands that start Unity. Commands include these
/// (or only `QuietArg`) when the flags change what they do, so no command accepts a flag it ignores.
#[derive(clap::Args, Debug)]
pub struct VerbosityArgs {
    /// Hide ucom's progress and informational messages. Results and errors are still shown.
    #[arg(short = 'q', long, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Show more detail: the Unity command line that ucom runs, and Unity's own log instead of
    /// the progress of builds and test runs.
    #[arg(short = 'v', long)]
    pub verbose: bool,
}

impl VerbosityArgs {
    pub const fn verbosity(&self) -> Verbosity {
        if self.quiet {
            Verbosity::Quiet
        } else if self.verbose {
            Verbosity::Verbose
        } else {
            Verbosity::Normal
        }
    }
}

/// `--quiet` alone, for commands with nothing more to show with `--verbose`.
#[derive(clap::Args, Debug)]
pub struct QuietArg {
    /// Hide ucom's informational messages. Results and errors are still shown.
    #[arg(short = 'q', long)]
    pub quiet: bool,
}

impl QuietArg {
    pub const fn verbosity(&self) -> Verbosity {
        if self.quiet {
            Verbosity::Quiet
        } else {
            Verbosity::Normal
        }
    }
}

pub const ENV_PACKAGE_LEVEL: &str = "UCOM_PACKAGE_LEVEL";

/// Colours for clap's help and error output, as cargo uses them: green headings, cyan for what
/// you type (commands, options, values) and placeholders.
pub const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().bold())
    .usage(AnsiColor::Green.on_default().bold())
    .literal(AnsiColor::Cyan.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default())
    .context_value(AnsiColor::Cyan.on_default().bold())
    .error(AnsiColor::Red.on_default().bold())
    .valid(AnsiColor::Cyan.on_default().bold())
    .invalid(AnsiColor::Yellow.on_default().bold());

/// Unity Commander: A command-line interface for managing Unity projects.
#[derive(clap::Parser)]
#[command(author, version, about)]
#[command(arg_required_else_help = true)]
#[command(max_term_width = 120)]
#[command(styles = HELP_STYLES)]
pub struct Cli {
    /// When to use colour. 'auto' colours a terminal unless the NO_COLOR environment variable is
    /// set, and also a pipe or file when CLICOLOR_FORCE is set. 'always' and 'never' ignore both
    /// variables.
    #[arg(
        long,
        value_name = "WHEN",
        default_value = "auto",
        global = true,
        ignore_case = true
    )]
    pub color: ColorChoice,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Manage the Unity editors on this computer.
    Editor(EditorArguments),

    /// List installed or available Unity versions. Shortcut for 'ucom editor list'.
    ///
    /// Without a flag, lists the Unity versions installed on this computer.
    #[command(visible_alias = "ls")]
    List(ListArguments),

    /// Install a Unity version, or add modules to one. Shortcut for 'ucom editor install'.
    ///
    /// Opens Unity Hub to install it, after showing its size and asking for confirmation (skip
    /// with -y).
    #[command(visible_alias = "i")]
    Install(InstallArguments),

    /// Display information about a Unity project.
    ///
    /// Shows its Unity version, settings, active build target and build profile, build profiles
    /// and packages.
    Info(InfoArguments),

    /// Check for newer available Unity versions suitable for a project.
    #[command(visible_alias = "u")]
    Updates(UpdatesArguments),

    /// Create a new Unity project, optionally initializing a Git repository.
    #[command()]
    New(NewArguments),

    /// Open a Unity project in the editor.
    #[command(visible_alias = "o")]
    Open(OpenArguments),

    /// Build a Unity project for a specified target platform.
    #[command(visible_alias = "b")]
    Build(BuildArguments),

    /// Run tests within a Unity project.
    #[command(visible_alias = "t")]
    Test(TestArguments),

    /// Run the Unity editor with custom command-line arguments.
    #[command(visible_alias = "r")]
    Run(RunArguments),

    /// Add a helper script or configuration file to the project.
    Add(AddArguments),

    /// Manage the download cache for Unity release data.
    ///
    /// Cached files are refreshed after one hour. Use 'ucom list --refresh' to force a full
    /// refresh of the release data, or 'ucom cache clear' to remove all cached files.
    /// If the cache cannot be written, ucom continues without it and prints a warning.
    #[command()]
    Cache(CacheArguments),

    /// Print a shell completion script to standard output.
    ///
    /// Save it where your shell loads completions, for example:
    /// 'ucom completions zsh > ~/.zfunc/_ucom'. See the README for other shells.
    Completions {
        /// The shell to write the script for.
        #[arg(value_name = "SHELL", ignore_case = true)]
        shell: clap_complete::Shell,
    },
}
