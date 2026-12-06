use crate::cli::ProjectArg;
use clap::Args;

use crate::templates::UnityTemplateFile;

#[derive(Args)]
pub struct AddArguments {
    /// Select the helper script or configuration file template to add.
    #[arg(value_enum, ignore_case = true)]
    pub template: UnityTemplateFile,

    #[command(flatten)]
    pub project: ProjectArg,

    /// Overwrite the target file if it already exists in the project directory.
    /// For builder-menu, this also overwrites the builder script it requires.
    #[arg(short = 'f', long, conflicts_with = "print")]
    pub force: bool,

    /// Print the content of the selected template file to standard output instead of writing it to the project.
    #[arg(long, conflicts_with = "dir")]
    pub print: bool,

    #[command(flatten)]
    pub output: crate::cli::QuietArg,
}
