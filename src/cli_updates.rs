use crate::cli::ProjectArg;
use clap::Args;

#[derive(Args)]
pub struct UpdatesArguments {
    #[command(flatten)]
    pub project: ProjectArg,

    /// Generate a Markdown report of applicable release notes.
    #[arg(long)]
    pub report: bool,
}
