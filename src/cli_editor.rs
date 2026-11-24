use clap::{Args, Subcommand};

use crate::cli_install::InstallArguments;
use crate::cli_list::ListArguments;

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
    /// Opens Unity Hub to install it, after asking for confirmation (skip with -y).
    Install(InstallArguments),
}
