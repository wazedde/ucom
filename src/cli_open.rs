use crate::cli::ProjectArg;
use clap::Args;

use crate::cli_platform::Platform;
use crate::unity::VersionPattern;

#[derive(Args)]
pub struct OpenArguments {
    #[command(flatten)]
    pub project: ProjectArg,

    /// Upgrade the project to a newer Unity version before opening.
    /// If no version is specified, uses the latest installed version matching the project's major.minor.
    /// A version pattern (e.g., '2022', '2022.3', '2022.3.*') selects the latest installed version that matches it.
    #[arg(long = "upgrade", value_name = "VERSION", num_args = 0..=1, require_equals = true, default_missing_value = None)]
    pub upgrade_version: Option<Option<VersionPattern>>, // Outer Option: present?, Inner Option: value provided?

    /// Set the active build target.
    ///
    /// A build profile that is still active in the project would decide the platform and
    /// scripting defines instead; ucom refuses to open the project then, unless --force.
    #[arg(short = 't', long, value_name = "NAME", ignore_case = true)]
    pub target: Option<Platform>,

    /// Open the project with a build profile (Unity 6 and newer) active: its platform and
    /// scripting defines. Instead of --target.
    ///
    /// A profile name or asset file name without '.asset' (case ignored), or the asset's path.
    /// The profile stays active, as when it is chosen in the editor's Build Profiles window.
    #[arg(long, value_name = "NAME|PATH", conflicts_with = "target")]
    pub profile: Option<String>,

    /// With --target, deactivate a build profile left active in the project first.
    ///
    /// ucom runs Unity once to deactivate it, with the builder script ('UnityBuilder.cs') added
    /// for that run if the project does not have it, then opens the project.
    #[arg(short = 'f', long, requires = "target")]
    pub force: bool,

    /// Wait for the Unity editor process to exit before the command returns.
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// Automatically close the Unity editor after the project load completes.
    #[arg(long)]
    pub quit: bool,

    /// Show the command that would be executed without actually running it.
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Additional arguments to pass directly to the Unity editor executable.
    #[arg(last = true, value_name = "UNITY_ARGS")]
    pub args: Option<Vec<String>>,

    #[command(flatten)]
    pub output: crate::cli::VerbosityArgs,
}
