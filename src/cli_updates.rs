use crate::cli::ProjectArg;
use clap::Args;

#[derive(Args)]
pub struct UpdatesArguments {
    #[command(flatten)]
    pub project: ProjectArg,

    /// Install the latest suitable Unity version if it's not already installed.
    #[arg(long)]
    pub install_latest: bool,

    /// Generate a Markdown report of applicable release notes.
    #[arg(long)]
    pub report: bool,
}
