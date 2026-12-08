use crate::cli_editor::TemplatesArguments;
use crate::commands::output::{INDENT, Mark};
use crate::style_definitions::{Styled, Tone};
use crate::unity::Version;
use crate::unity::installations::Installations;
use crate::unity::project_templates::{downloadable_templates, project_templates};
use yansi::Paint;

/// Lists the project templates for an installed Unity version.
pub fn list_project_templates(arguments: &TemplatesArguments) -> anyhow::Result<()> {
    let version = Installations::latest_installed_version(arguments.version_pattern.as_ref())?;
    print_project_templates(version)
}

/// Prints the project templates for the installed editor of `version`: those that come with it, and
/// those that ucom can download.
pub(super) fn print_project_templates(version: Version) -> anyhow::Result<()> {
    let bundled = project_templates(version)?;
    let downloadable = downloadable_templates(&bundled);
    let names = bundled.iter().map(|t| t.name());
    let names = names.chain(downloadable.iter().map(|t| t.name()));
    let width = names.map(str::len).max().unwrap_or(0);
    let print = |name: &str, details: &str| {
        println!(
            "{INDENT}{mark} {name:width$}  {details}",
            mark = Mark::Bullet,
            details = details.tone(Tone::Muted),
        );
    };

    if !bundled.is_empty() {
        println!("Project templates in Unity {}", version.bold());
        for template in &bundled {
            print(
                template.name(),
                &format!("{} {}", template.package, template.version),
            );
        }
    }
    println!(
        "Project templates to download, for Unity {}",
        version.bold()
    );
    for template in &downloadable {
        print(template.name(), &template.package());
    }
    Ok(())
}
