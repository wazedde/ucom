use clap::{Args, Subcommand};

use crate::cli_install::InstallArguments;
use crate::cli_list::ListArguments;
use crate::unity::VersionPattern;

#[derive(Args)]
pub struct EditorArguments {
    #[command(subcommand)]
    pub command: EditorCommand,
}

#[derive(Subcommand)]
pub enum EditorCommand {
    /// List installed or available Unity versions.
    ///
    /// Without a flag, lists the Unity versions installed on this computer.
    #[command(visible_alias = "ls")]
    List(ListArguments),

    /// Install a Unity version, or add modules to one.
    ///
    /// Opens Unity Hub to install it, after showing its size and asking for confirmation (skip
    /// with -y).
    Install(InstallArguments),

    /// List the project templates for 'ucom new --template'.
    ///
    /// Shows the templates that come with Unity, with the installed versions that have them, and
    /// those that ucom can download. Looks at the newest installed version of each major.minor
    /// release series. Needs Unity 6 or newer.
    Templates(TemplatesArguments),
}

#[derive(Args)]
pub struct TemplatesArguments {
    /// Show only the templates for this Unity version, or for a pattern (e.g., '6000.6'): the newest
    /// installed version that matches it of each major.minor release series.
    #[arg(short = 'u', long = "unity", value_name = "VERSION")]
    pub version_pattern: Option<VersionPattern>,
}
