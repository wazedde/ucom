use anyhow::bail;

use crate::cli::Verbosity;
use crate::cli_add::AddArguments;
use crate::commands::builder_script::ensure_builder_supports;
use crate::commands::output::INDENT;
use crate::commands::project_files::{add_file_to_project, template_destination};
use crate::templates::UnityTemplateFile;
use crate::unity::project::ProjectPath;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::warn_non_fatal;

pub fn add_to_project(args: &AddArguments, verbosity: Verbosity) -> anyhow::Result<()> {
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

    if args.template == UnityTemplateFile::BuilderMenu {
        // The build menu requires the builder script to be added as well. With `--force` it is
        // replaced too, so the menu never runs against an older builder.
        let builder_script = UnityTemplateFile::Builder.as_asset();
        let local_path = &destination_dir.join(builder_script.filename);
        if project.join(local_path).exists() && !args.force {
            warn_non_fatal!(
                "{INDENT}Already exists:   {}",
                local_path.normalized_display()
            );
        } else {
            add_file_to_project(
                &project,
                &destination_dir,
                UnityTemplateFile::Builder,
                verbosity,
            )?;
        }
    }

    add_file_to_project(project, destination_dir, args.template, verbosity)
}
