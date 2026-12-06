use anyhow::bail;

use crate::cli_add::AddArguments;
use crate::commands::builder_script::ensure_builder_supports;
use crate::commands::project_files::{add_file_to_project, template_destination};
use crate::unity::project::ProjectPath;
use crate::utils::path_ext::PlatformConsistentPathExt;

pub fn add_to_project(args: &AddArguments) -> anyhow::Result<()> {
    let verbosity = args.output.verbosity();
    if args.print {
        println!("{}", args.template.as_asset().content);
        return Ok(());
    }

    let project = ProjectPath::from_dir(&args.project.dir)?;

    if args.template.is_builder_script() {
        ensure_builder_supports(project.unity_version()?)?;
    }
    let destination_dir = template_destination(args.template);

    let full_path = project
        .join(&destination_dir)
        .join(args.template.as_asset().filename);

    if full_path.exists() && !args.force {
        bail!(
            "File already exists, add '--force' to overwrite: {}",
            full_path.normalized_display()
        )
    }

    add_file_to_project(project, destination_dir, args.template, verbosity)
}
