use std::path::PathBuf;

use crate::cli_build::OpenTarget;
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

    /// Path and name for the new project directory. This directory must not exist yet. Required.
    #[arg(
        required = true,
        value_name = "DIRECTORY",
        value_hint = clap::ValueHint::DirPath
    )]
    pub project_dir: PathBuf,

    /// Set the initial active build target for the new project (e.g., win64, android).
    #[arg(short = 't', long, value_name = "NAME")]
    pub target: Option<OpenTarget>,

    /// Add a template file to the new project, as 'ucom add' does. Repeat it for more files
    /// (e.g., '--add builder-menu --add gitignore').
    ///
    /// 'builder-menu' also adds 'builder'. Git setup adds 'gitignore' (and 'gitattributes' with
    /// --lfs) without this option. With Git, 'gitattributes' needs --lfs.
    #[arg(long = "add", value_name = "TEMPLATE", value_enum)]
    pub templates: Vec<UnityTemplateFile>,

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

    /// Suppress informational messages from ucom during project creation.
    #[arg(short = 'q', long)]
    pub quiet: bool,

    /// Show the command that would be executed without actually running it.
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Additional arguments to pass directly to the Unity editor executable during project creation.
    #[arg(last = true, value_name = "UNITY_ARGS")]
    pub args: Option<Vec<String>>,
}
