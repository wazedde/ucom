use std::path::PathBuf;

use crate::cli_platform::Platform;
use crate::templates::UnityTemplateFile;
use clap::Args;

use crate::unity::VersionPattern;

#[derive(Args)]
pub struct NewArguments {
    /// Specify the Unity version to use for the new project.
    /// Accepts a full version (e.g., '2022.3.5f1') or a pattern (e.g., '2022', '2022.3', '2022.3.*').
    /// A pattern selects the latest installed version that matches it; each given component
    /// must match as a whole number. Required.
    #[arg(short = 'u', long = "unity", value_name = "VERSION", required = true)]
    pub version_pattern: VersionPattern,

    /// Path and name for the new project directory. This directory must not exist yet. Required,
    /// except to list templates.
    #[arg(
        required_unless_present = "template",
        value_name = "DIRECTORY",
        value_hint = clap::ValueHint::DirPath
    )]
    pub project_dir: Option<PathBuf>,

    /// Set the initial active build target for the new project (e.g., win64, android).
    #[arg(short = 't', long, value_name = "NAME", ignore_case = true)]
    pub target: Option<Platform>,

    /// Create the project from a Unity project template (e.g., 'universal-3d'). Without it, the
    /// project is empty. Needs Unity 6 or newer. Without a value, lists the templates and creates
    /// nothing, as 'ucom editor templates' does.
    ///
    /// A name that 'ucom editor templates' lists, the full package name of another template in
    /// Unity's package registry (e.g., 'com.unity.template.vr'), or the path of a template archive
    /// ('.tgz') or folder. A folder in the current directory needs './' in front of its name.
    ///
    /// A template that does not come with the Unity version is downloaded, and kept in ucom's cache.
    ///
    /// With '--add builder', Unity first creates the project in batch mode, then starts again
    /// to open it; arguments after '--' are only for the first run.
    #[arg(long, value_name = "NAME|PATH", num_args = 0..=1)]
    pub template: Option<Option<String>>,

    /// Add a file to the new project, as 'ucom add' does. Repeat it for more files
    /// (e.g., '--add builder --add gitignore').
    ///
    /// Git setup adds 'gitignore' (and 'gitattributes' with
    /// --lfs) without this option. With Git, 'gitattributes' needs --lfs.
    #[arg(long = "add", value_name = "FILE", value_enum, ignore_case = true)]
    pub files: Vec<UnityTemplateFile>,

    /// Initialize a Git repository, configure Git LFS, and add a Unity-specific '.gitattributes' file.
    #[arg(long = "lfs")]
    pub include_lfs: bool,

    /// Skip initializing a Git repository for the new project.
    #[arg(long, conflicts_with = "include_lfs")] // Conflict remains valid
    pub no_git: bool,

    /// Wait for the initial Unity editor process (used for project creation) to exit before returning.
    #[arg(short = 'w', long)]
    pub wait: bool,

    /// Automatically close the Unity editor immediately after the project creation process finishes.
    #[arg(long)]
    pub quit: bool,

    /// Show the command that would be executed without actually running it.
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Additional arguments to pass directly to the Unity editor executable during project creation.
    #[arg(last = true, value_name = "UNITY_ARGS")]
    pub args: Option<Vec<String>>,

    #[command(flatten)]
    pub output: crate::cli::VerbosityArgs,
}
