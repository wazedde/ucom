use std::collections::BTreeMap;

use itertools::Itertools;
use yansi::Paint;

use crate::cli_editor::TemplatesArguments;
use crate::commands::output::{INDENT, Mark};
use crate::style_definitions::{Styled, Tone};
use crate::unity::installations::Installations;
use crate::unity::project_templates::{
    downloadable_templates, project_templates, supports_templates,
};
use crate::unity::{Version, VersionPattern};

/// Lists the project templates, and the installed Unity versions that come with them.
pub fn list_project_templates(arguments: &TemplatesArguments) -> anyhow::Result<()> {
    let installed = Installations::find_installations(arguments.version_pattern.as_ref())?.versions;
    let supported = installed.iter().copied().filter(|&v| supports_templates(v));
    let versions = newest_of_each_series(supported);
    if versions.is_empty() {
        // Says which version is too old.
        return print_project_templates(&[*installed.last()]);
    }
    print_project_templates(&versions)
}

/// The newest version of each major.minor series, oldest first. `versions` are sorted.
fn newest_of_each_series(versions: impl Iterator<Item = Version>) -> Vec<Version> {
    versions
        .map(|v| ((v.major, v.minor), v))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// Prints the project templates for the installed editors of `versions`: those that come with
/// Unity, with the versions, and those that ucom can download.
pub(super) fn print_project_templates(versions: &[Version]) -> anyhow::Result<()> {
    let editors = versions
        .iter()
        .map(|&version| Ok((version_label(version)?, project_templates(version)?)))
        .collect::<anyhow::Result<Vec<_>>>()?;

    let mut included = BTreeMap::<&str, Vec<&str>>::new();
    for (label, templates) in &editors {
        // An editor can come with two templates of the same name.
        for name in templates.iter().map(|t| t.name()).unique() {
            included.entry(name).or_default().push(label);
        }
    }
    // Without those that come with every one of the editors.
    let downloadable = downloadable_templates().filter(|t| {
        included
            .get(t.name())
            .is_none_or(|labels| labels.len() < editors.len())
    });

    if !included.is_empty() {
        println!("{}", "Included with Unity".bold());
        let width = included.keys().map(|n| n.len()).max().unwrap_or(0);
        for (name, labels) in &included {
            println!(
                "{INDENT}{mark} {name:width$}  {versions}",
                mark = Mark::Bullet,
                versions = labels.iter().format(", ")
            );
        }
        println!();
    }
    println!("{}", "Downloaded when used".bold());
    for template in downloadable {
        let name = template.name();
        print!("{INDENT}{} {name}", Mark::Bullet);
        if let Some(labels) = included.get(name) {
            let include = if labels.len() == 1 {
                "includes"
            } else {
                "include"
            };
            let note = format!(
                "(not for {}, which {include} it)",
                labels.iter().format(", ")
            );
            print!("  {}", note.tone(Tone::Muted));
        }
        println!();
    }
    println!();
    println!(
        "Create a project with: {}",
        "ucom new <DIRECTORY> -u <VERSION> --template <NAME>".bold()
    );
    Ok(())
}

/// How to give an installed version with `-u`: its major.minor series, such as `6000.6`, if it is
/// the newest installed version of it, which `ucom new` then uses.
fn version_label(version: Version) -> anyhow::Result<String> {
    let newest =
        Installations::latest_installed_version(Some(&VersionPattern::series_of(version)))?;
    Ok(if version == newest {
        version.to_major_minor_string()
    } else {
        version.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_version_of_a_series_is_listed() {
        let version = |v: &str| v.parse::<Version>().unwrap();
        let versions = ["6000.3.30f1", "6000.6.11f1", "6000.6.12f1", "7000.0.0a1"].map(version);
        assert_eq!(
            newest_of_each_series(versions.into_iter()),
            ["6000.3.30f1", "6000.6.12f1", "7000.0.0a1"].map(version)
        );
    }
}
