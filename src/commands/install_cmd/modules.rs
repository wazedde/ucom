//! Adding modules to an installed Unity version, which Unity Hub does, and listing them.

use std::fmt::Display;

use anyhow::{Context, anyhow, bail, ensure};
use itertools::Itertools;
use yansi::Paint;

use super::{hub_link, open_deep_link, print_link};
use crate::cli_install::InstallArguments;
use crate::commands::output::{INDENT, Mark};
use crate::style_definitions::{Styled, Tone};
use crate::unity::editor_modules::{AvailableModule, hub_modules};
use crate::unity::installations::Installations;
use crate::unity::release_api::{UpdatePolicy, fetch_latest_releases};
use crate::unity::release_api_data::ReleaseData;
use crate::unity::{ProjectPath, Version};
use crate::utils::format_size;

/// Opens Unity Hub to add the modules called `requested` to an installed version, or lists the
/// modules if there are none.
pub(super) fn add_or_list_modules(
    requested: &[String],
    arguments: &InstallArguments,
    mode: UpdatePolicy,
) -> anyhow::Result<()> {
    if let Some(value) = requested
        .iter()
        .find(|m| m.starts_with(|c: char| c.is_ascii_digit()))
    {
        bail!("'{value}' is not a module; give the version before --module");
    }
    let version = version_to_extend(arguments)?;
    let Some(available) = hub_modules(&version.editor_dir()?) else {
        bail!("Unity Hub did not install Unity {version}, so it cannot add modules to it");
    };
    if requested.is_empty() {
        list_modules(version, &available);
        return Ok(());
    }

    let (present, missing) = requested_modules(requested, &available, version)?;
    if !present.is_empty() {
        println!("Unity {} already has {}", version.bold(), names(&present));
    }
    if missing.is_empty() {
        return Ok(());
    }

    let releases = fetch_latest_releases(mode)?;
    let deep_link = module_link(releases.get_by_version(version)?, &missing)?;
    if arguments.dry_run {
        println!("Would add to Unity {} with Unity Hub:", version.bold());
        print_modules(&missing, Widths::of(&missing));
        print_link(&deep_link);
        return Ok(());
    }
    println!(
        "Opening Unity Hub to add {} to Unity {}",
        names(&missing),
        version.bold()
    );
    open_deep_link(&deep_link)
}

/// Prints the modules of an installed version that are for a platform: those it has, and those that
/// can be added.
fn list_modules(version: Version, modules: &[AvailableModule]) {
    println!("Modules of Unity {}", version.bold());
    let listed = modules.iter().filter(|m| m.listed).collect_vec();
    let widths = Widths::of(&listed);
    let (installed, missing): (Vec<_>, Vec<_>) = listed.into_iter().partition(|m| m.installed);
    for (heading, modules) in [("Installed", &installed), ("Available", &missing)] {
        if !modules.is_empty() {
            println!("\n{}", heading.bold());
            print_modules(modules, widths);
        }
    }
    if !missing.is_empty() {
        println!(
            "\nAdd a module with: {}",
            format_args!("ucom install {version} --module <NAME>").bold_all()
        );
    }
}

/// The widths of the columns in a list of modules.
#[derive(Clone, Copy)]
struct Widths {
    id: usize,
    name: usize,
}

impl Widths {
    fn of(modules: &[&AvailableModule]) -> Self {
        let widest = |text: fn(&AvailableModule) -> usize| {
            modules.iter().map(|m| text(m)).max().unwrap_or(0)
        };
        Self {
            id: widest(|m| m.id.len()),
            name: widest(|m| m.short_name().chars().count()),
        }
    }
}

/// Prints a line for each module, with its installed size, and its download size if it is not
/// installed.
fn print_modules(modules: &[&AvailableModule], widths: Widths) {
    for module in modules {
        let mut sizes = format!("{:>8}", format_size(module.installed_size));
        if !module.installed {
            sizes += &format!("  ({} download)", format_size(module.download_size));
        }
        println!(
            "{INDENT}{mark} {id:id_width$}  {name:name_width$}  {sizes}",
            mark = Mark::Bullet,
            id = module.id,
            id_width = widths.id,
            name = module.short_name(),
            name_width = widths.name,
            sizes = sizes.as_str().tone(Tone::Muted),
        );
    }
}

/// The installed version to add modules to: the latest that matches the given version or pattern,
/// or the project's.
fn version_to_extend(arguments: &InstallArguments) -> anyhow::Result<Version> {
    let install_first = |what: &dyn Display| {
        format!(
            "Modules can only be added to an installed Unity version. Choose them in Unity Hub \
             when you install it with: ucom install {what}"
        )
    };
    if let Some(pattern) = &arguments.version {
        return Installations::latest_installed_version(Some(pattern))
            .with_context(|| install_first(pattern));
    }
    let version = ProjectPath::from_dir(&arguments.project.dir)?.unity_version()?;
    ensure!(version.is_editor_installed()?, install_first(&version));
    Ok(version)
}

/// The modules with the given names, each once, split into those that are installed and those that
/// are not.
fn requested_modules<'a>(
    requested: &[String],
    available: &'a [AvailableModule],
    version: Version,
) -> anyhow::Result<(Vec<&'a AvailableModule>, Vec<&'a AvailableModule>)> {
    let modules: Vec<_> = requested
        .iter()
        .map(|name| {
            available
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case(name))
                .ok_or_else(|| {
                    let ids = available
                        .iter()
                        .filter(|m| m.listed && !m.installed)
                        .map(|m| &m.id);
                    anyhow!(
                        "Unity {version} has no module '{name}'. Available: {}",
                        ids.format(", ")
                    )
                })
        })
        .try_collect()?;
    Ok(modules
        .into_iter()
        .unique_by(|m| &m.id)
        .partition(|m| m.installed))
}

/// The names of modules for a message.
fn names(modules: &[&AvailableModule]) -> String {
    modules.iter().map(|m| m.short_name()).join(", ")
}

/// The link that opens Unity Hub with `modules` selected for an installed `release`. Unity's
/// editor uses the same link to install a missing module.
fn module_link(release: &ReleaseData, modules: &[&AvailableModule]) -> anyhow::Result<String> {
    let link = hub_link(release)?;
    let modules = modules.iter().map(|m| format!("module={}", m.id)).join("&");
    Ok(format!("{link}/{modules}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::release_json;

    fn module(id: &str, installed: bool) -> AvailableModule {
        AvailableModule {
            id: id.to_owned(),
            name: format!("{} Build Support", id.to_uppercase()),
            installed,
            listed: true,
            download_size: 0,
            installed_size: 0,
        }
    }

    fn requested(requested: &[&str]) -> anyhow::Result<(String, String)> {
        let available = [
            module("android", true),
            module("ios", false),
            module("webgl", false),
        ];
        let requested: Vec<_> = requested.iter().map(|&m| m.to_owned()).collect();
        requested_modules(&requested, &available, "6000.6.12f1".parse().unwrap())
            .map(|(present, missing)| (names(&present), names(&missing)))
    }

    #[test]
    fn modules_are_split_by_whether_they_are_installed() {
        let (present, missing) = requested(&["webgl", "android", "iOS", "webgl"]).unwrap();
        assert_eq!(present, "ANDROID");
        assert_eq!(missing, "WEBGL, IOS");
    }

    #[test]
    fn an_unknown_module_lists_those_that_can_be_added() {
        let error = requested(&["ios", "web"]).unwrap_err().to_string();
        assert!(error.contains("'web'. Available: ios, webgl"), "{error}");
    }

    #[test]
    fn the_link_names_each_module() {
        let mut release: ReleaseData = serde_json::from_value(release_json("6000.6.12f1")).unwrap();
        let (ios, webgl) = (module("ios", false), module("webgl", false));
        assert_eq!(
            module_link(&release, &[&ios, &webgl]).unwrap(),
            "unityhub://x/module=ios&module=webgl"
        );
        release.unity_hub_deep_link = String::new();
        assert!(module_link(&release, &[&ios]).is_err());
    }
}
