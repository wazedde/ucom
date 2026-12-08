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

    /// Install a Unity version.
    ///
    /// Opens Unity Hub to install it, after showing its size and asking for confirmation (skip
    /// with -y).
    Install(InstallArguments),

    /// List the project templates for an installed Unity version, for 'ucom new --template'.
    ///
    /// Shows those that come with the Unity version and those that ucom can download. Needs Unity 6 or newer.
    Templates(TemplatesArguments),
}

#[derive(Args)]
pub struct TemplatesArguments {
    /// The Unity version whose templates to list, or a pattern (e.g., '6000.6') for the latest
    /// installed version that matches it. Without it, the latest installed version.
    #[arg(short = 'u', long = "unity", value_name = "VERSION")]
    pub version_pattern: Option<VersionPattern>,
}
