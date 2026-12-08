use crate::cli_editor::TemplatesArguments;
use crate::commands::output::{INDENT, Mark};
use crate::style_definitions::{Styled, Tone};
use crate::unity::Version;
use crate::unity::installations::Installations;
use crate::unity::project_templates::project_templates;
use yansi::Paint;

/// Lists the project templates that come with an installed Unity version.
pub fn list_project_templates(arguments: &TemplatesArguments) -> anyhow::Result<()> {
    let version = Installations::latest_installed_version(arguments.version_pattern.as_ref())?;
    print_project_templates(version)
}

/// Prints the project templates that come with the installed editor of `version`.
pub(super) fn print_project_templates(version: Version) -> anyhow::Result<()> {
    let templates = project_templates(version)?;
    if templates.is_empty() {
        println!("Unity {} has no project templates", version.bold());
        return Ok(());
    }

    println!("Project templates in Unity {}", version.bold());
    let width = templates.iter().map(|t| t.name().len()).max().unwrap_or(0);
    for template in &templates {
        println!(
            "{INDENT}{mark} {name:width$}  {package}",
            mark = Mark::Bullet,
            name = template.name(),
            package = format_args!("{} {}", template.package, template.version).tone(Tone::Muted),
        );
    }
    Ok(())
}
