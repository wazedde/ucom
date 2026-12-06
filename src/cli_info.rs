use crate::cli::ProjectArg;
use clap::{Args, ValueEnum};
use strum::Display;

use crate::cli::ENV_PACKAGE_LEVEL;

#[derive(Args)]
pub struct InfoArguments {
    #[command(flatten)]
    pub project: ProjectArg,

    /// Show every Unity project in the directory and its subdirectories, up to 5 levels deep,
    /// followed by a summary.
    #[arg(short = 'r', long)]
    pub recursive: bool,

    /// Set the level of detail for displaying package information.
    #[arg(long, default_value = "custom", env = ENV_PACKAGE_LEVEL, ignore_case = true)]
    pub packages: PackagesInfoLevel,

    /// Generate a Markdown report with available updates.
    #[arg(long)]
    pub report: bool,

    #[command(flatten)]
    pub output: crate::cli::QuietArg,
}

#[derive(Display, Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum PackagesInfoLevel {
    /// Do not display any package information.
    #[value(name = "none")]
    #[strum(serialize = "none")]
    None,

    /// Display information only for non-Unity packages (e.g., local, git, third-party).
    #[value(name = "custom")]
    #[strum(serialize = "custom")]
    Custom,

    /// Display information for non-Unity and Unity registry packages.
    #[value(name = "registry")]
    #[strum(serialize = "registry")]
    Registry,

    /// Display information for all packages, including built-in and dependencies.
    #[value(name = "all")]
    #[strum(serialize = "all")]
    All,
}
