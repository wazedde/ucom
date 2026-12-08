use crate::cli_install::InstallArguments;
use crate::style_definitions::{Styled, Tone};
use crate::unity::editor_size::EditorSize;
use crate::unity::release_api::{UpdatePolicy, fetch_latest_releases};
use crate::unity::release_api_data::ReleaseData;
use crate::unity::{ProjectPath, Version, VersionPattern, find_available_updates};
use crate::utils::prompt::{can_ask, confirm};
use anyhow::{anyhow, bail, ensure};
use yansi::Paint;

/// Installs the Unity version the arguments select: a given version or pattern, the project's
/// version, or with `--latest` the newest release in the project's major.minor series.
pub fn install(arguments: &InstallArguments, mode: UpdatePolicy) -> anyhow::Result<()> {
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

    let deep_link = release.unity_hub_deep_link.as_str();
    ensure!(
        !deep_link.is_empty(),
        "No Unity Hub deep link available for version {version}"
    );

    if arguments.dry_run {
        println!(
            "Would open Unity Hub with deep link {l} to install version {v}{size}",
            l = deep_link.tone(Tone::Link),
            v = version.bold(),
            size = size_suffix(version)
        );
        return Ok(());
    }

    if !arguments.yes {
        // Not looked up if `confirm` is going to fail.
        let size = if can_ask() {
            size_suffix(version)
        } else {
            String::new()
        };
        if !confirm(&format!("Install Unity {version} with Unity Hub?{size}"))? {
            println!("Unity {version} was not installed");
            return Ok(());
        }
    }

    println!(
        "Opening Unity Hub with deep link {l} to install version {v}",
        l = deep_link.tone(Tone::Link),
        v = version.bold()
    );
    open_deep_link(deep_link)
}

/// The size of the editor of `version` in brackets, after a space. Empty if it is unknown.
fn size_suffix(version: Version) -> String {
    EditorSize::fetch(version)
        .map(|size| format!(" ({size})"))
        .unwrap_or_default()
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
            .args(["/C", "start", deep_link])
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
