use clap::Args;

use crate::cli::ProjectArg;
use crate::unity::VersionPattern;

#[derive(Args)]
pub struct InstallArguments {
    /// Version to install (e.g., '2021.1.0f1'), or a pattern (e.g., '2023.1', '2022.3.*') to
    /// install the latest matching version. Without it, installs the project's Unity version.
    ///
    /// Each given component must match as a whole number, so '2022.3.1' does not match
    /// '2022.3.10f1'. Use '*' for wildcards.
    #[arg(value_name = "VERSION", conflicts_with_all = ["latest", "dir"])]
    pub version: Option<VersionPattern>,

    /// Install the latest Unity version suitable for the project, as 'ucom updates' shows it:
    /// the newest release in the project's major.minor series.
    #[arg(long)]
    pub latest: bool,

    #[command(flatten)]
    pub project: ProjectArg,

    /// Install without asking for confirmation. Needed when not running in a terminal.
    #[arg(short = 'y', long)]
    pub yes: bool,

    /// Show what would be installed, without installing.
    #[arg(short = 'n', long)]
    pub dry_run: bool,
}
