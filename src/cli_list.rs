use clap::Args;
use strum::Display;

use crate::unity::VersionPattern;

#[derive(Args)]
pub struct ListArguments {
    /// List the installed versions and the available updates for each.
    #[arg(long, conflicts_with_all = ["latest", "available"])]
    pub updates: bool,

    /// List the latest available version of each major.minor release series.
    #[arg(long, conflicts_with = "available")]
    pub latest: bool,

    /// List all available Unity versions from the release data.
    #[arg(long)]
    pub available: bool,

    /// Filter versions by a version or pattern (e.g., '2022.3', '2022.3.5f1', '2022.3.*', '202*').
    ///
    /// Each given component must match as a whole number, so '2022.3.1' does not match
    /// '2022.3.10f1'. Use '*' for wildcards.
    #[arg(short = 'u', long = "unity", value_name = "VERSION")]
    pub version_filter: Option<VersionPattern>,

    /// Download the release data from the Unity API again, ignoring the cache.
    #[arg(long)]
    pub refresh: bool,
}

impl ListArguments {
    /// Which versions to list, from the flags.
    pub const fn list_type(&self) -> ListType {
        if self.updates {
            ListType::Updates
        } else if self.latest {
            ListType::Latest
        } else if self.available {
            ListType::Available
        } else {
            ListType::Installed
        }
    }
}

#[derive(Debug, Display, Copy, Clone, PartialEq, Eq)]
#[strum(serialize_all = "lowercase")]
pub enum ListType {
    /// Unity versions installed on this computer.
    Installed,
    /// Installed versions and the available updates for each.
    Updates,
    /// The latest available version of each major.minor release series.
    Latest,
    /// All available Unity versions from the release data.
    Available,
}
