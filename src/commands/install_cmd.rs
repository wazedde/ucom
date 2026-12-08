mod modules;

use modules::add_or_list_modules;

use crate::cli_install::InstallArguments;
use crate::style_definitions::{Styled, Tone};
use crate::unity::editor_size::EditorSize;
use crate::unity::release_api::{UpdatePolicy, fetch_latest_releases};
use crate::unity::release_api_data::ReleaseData;
use crate::unity::{ProjectPath, VersionPattern, find_available_updates};
use crate::utils::prompt::{can_ask, confirm};
use anyhow::{anyhow, bail, ensure};
use yansi::Paint;

/// Adds or lists modules with `--module`; otherwise installs the Unity version the arguments
/// select: a given version or pattern, the project's version, or with `--latest` the newest release
/// in the project's major.minor series.
pub fn install(arguments: &InstallArguments, mode: UpdatePolicy) -> anyhow::Result<()> {
    if let Some(modules) = &arguments.modules {
        return add_or_list_modules(modules, arguments, mode);
    }
    if let Some(pattern) = &arguments.version {
        let releases = fetch_latest_releases(mode)?;
        let release = latest_matching(releases.iter(), pattern)?;
        return install_release(release, arguments);
    }

    let version = ProjectPath::from_dir(&arguments.project.dir)?.unity_version()?;
    if arguments.latest {
        let updates = find_available_updates(version, mode)?;
        let release = updates
            .newer_releases
            .iter()
            .last()
            .unwrap_or(&updates.current_release);
        install_release(release, arguments)
    } else {
        let releases = fetch_latest_releases(mode)?;
        install_release(releases.get_by_version(version)?, arguments)
    }
}

fn latest_matching<'a>(
    releases: impl Iterator<Item = &'a ReleaseData>,
    pattern: &VersionPattern,
) -> anyhow::Result<&'a ReleaseData> {
    releases
        .filter(|rd| pattern.matches(rd.version))
        .max_by_key(|rd| rd.version)
        .ok_or_else(|| anyhow!("No version found that matches `{pattern}`"))
}

/// Installs a release through a Unity Hub deep link, after asking unless `--yes`. A version
/// that is already installed is reported, not an error.
fn install_release(release: &ReleaseData, arguments: &InstallArguments) -> anyhow::Result<()> {
    let version = release.version;
    if version.is_editor_installed()? {
        println!("Unity {} is already installed", version.bold());
        return Ok(());
    }

    let deep_link = hub_link(release)?;

    if arguments.dry_run {
        println!(
            "Would install Unity {}{} with Unity Hub",
            version.bold(),
            size_suffix(EditorSize::fetch(version).as_ref())
        );
        print_link(deep_link);
        return Ok(());
    }

    let mut size = None;
    if !arguments.yes {
        // Not looked up if `confirm` is going to fail.
        size = can_ask().then(|| EditorSize::fetch(version)).flatten();
        let question = format!(
            "Install Unity {version} with Unity Hub?{}",
            size_suffix(size.as_ref())
        );
        if !confirm(&question)? {
            println!("Unity {version} was not installed");
            return Ok(());
        }
    }

    println!("Opening Unity Hub to install Unity {}", version.bold());
    if let Some(architecture) = size.and_then(|s| s.architecture_to_choose) {
        println!("If Unity Hub asks, choose {}", architecture.bold());
    }
    open_deep_link(deep_link)
}

/// The size of an editor in brackets, after a space. Empty if it is unknown.
fn size_suffix(size: Option<&EditorSize>) -> String {
    size.map(|size| format!(" ({size})")).unwrap_or_default()
}

/// The link that opens Unity Hub to install a release.
fn hub_link(release: &ReleaseData) -> anyhow::Result<&str> {
    let link = release.unity_hub_deep_link.as_str();
    ensure!(
        !link.is_empty(),
        "No Unity Hub deep link available for version {}",
        release.version
    );
    Ok(link)
}

/// For a dry run: prints the link that would open Unity Hub.
fn print_link(deep_link: &str) {
    println!("Link: {}", deep_link.tone(Tone::Link));
}

fn open_deep_link(deep_link: &str) -> anyhow::Result<()> {
    if cfg!(target_os = "linux") {
        // Unity Hub inherits the terminal's file descriptors and writes GPU
        // initialisation noise (e.g. VA-API errors) to stderr asynchronously,
        // even after ucom has already exited. Redirect both streams to /dev/null
        // so that output never bleeds into the terminal.
        std::process::Command::new("xdg-open")
            .args([deep_link])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        return Ok(());
    }

    let status = if cfg!(target_os = "windows") {
        std::process::Command::new("cmd")
            // `&` would end the command.
            .args(["/C", "start", &deep_link.replace('&', "^&")])
            .status()?
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .args([deep_link])
            .status()?
    } else {
        bail!("Unsupported OS for Unity Hub deep linking");
    };

    ensure!(status.success(), "Failed to open Unity Hub deep link");

    Ok(())
}
