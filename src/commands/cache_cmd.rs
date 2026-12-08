use std::fs;
use std::io::{self, ErrorKind, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use itertools::Itertools;
use regex::Regex;
use yansi::Paint;

use crate::cli_cache::{CacheArguments, CacheCommand};
use crate::commands::output::{INDENT, Mark};
use crate::style_definitions::{Styled, Tone};
use crate::unity::Version;
use crate::unity::project_templates::{PACKAGE_PREFIX, ProjectTemplate, short_name};
use crate::unity::release_api::RELEASES_FILENAME;
use crate::unity::template_registry::REGISTRY_URL;
use crate::utils::content_cache::{delete_cache_directory, sanitize_filename, ucom_cache_dir};
use crate::utils::format_size;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::report::terminal_width;
use crate::utils::status_line::cut_middle;

/// Clears or lists the download cache.
pub fn manage_cache(arguments: &CacheArguments) -> anyhow::Result<()> {
    let cache_dir = ucom_cache_dir()?;
    match arguments.command {
        CacheCommand::Clear => {
            delete_cache_directory(&cache_dir)?;
            println!("Cleared cache at: {}", cache_dir.normalized_display());
        }
        CacheCommand::List => list_cache(&cache_dir)?,
    }
    Ok(())
}

/// Prints the cached files, grouped by what they hold.
fn list_cache(cache_dir: &Path) -> anyhow::Result<()> {
    if !cache_dir.exists() {
        println!("No cache found at: {}", cache_dir.normalized_display());
        return Ok(());
    }
    let mut files = read_cache(cache_dir).with_context(|| {
        format!(
            "Cannot read the cache directory: {}",
            cache_dir.normalized_display()
        )
    })?;
    files.sort_by(|a, b| a.content.cmp(&b.content));

    let total = files.iter().map(|f| f.size).sum();
    println!(
        "{}",
        format_args!(
            "Cache: {} ({})",
            cache_dir.normalized_display(),
            format_size(total)
        )
        .bold_all()
    );

    let size_width = files.iter().map(|f| f.size_text.len()).max().unwrap_or(0);
    let age_width = files.iter().map(|f| f.age.len()).max().unwrap_or(0);
    let names = files.iter().map(|f| f.content.name());
    let mut name_width = names.map(|n| n.chars().count()).max().unwrap_or(0);
    if io::stdout().is_terminal() {
        // Besides the name: the indent, the mark and a space, and two spaces before each column.
        let others = INDENT.len() + 2 + 2 + size_width + 2 + age_width;
        name_width = name_width.min(terminal_width().saturating_sub(others));
    }

    let groups = files.iter().chunk_by(|f| f.content.heading());
    for (heading, files) in &groups {
        println!();
        println!("{}", heading.bold());
        for file in files {
            println!(
                "{INDENT}{mark} {name:name_width$}  {size:>size_width$}  {age}",
                mark = Mark::Bullet,
                name = cut_middle(&file.content.name(), name_width),
                size = file.size_text,
                age = file.age.as_str().tone(Tone::Muted),
            );
        }
    }
    Ok(())
}

/// The files in the cache directory.
fn read_cache(cache_dir: &Path) -> io::Result<Vec<CachedFile>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(cache_dir)? {
        let entry = entry?;
        let metadata = match entry.metadata() {
            // Another ucom has just renamed or removed it.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            result => result?,
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok());
        files.push(CachedFile {
            content: Content::of(&entry.file_name().to_string_lossy()),
            size: metadata.len(),
            size_text: format_size(metadata.len()),
            age: format_age(age.unwrap_or_default()),
        });
    }
    Ok(files)
}

struct CachedFile {
    content: Content,
    size: u64,
    /// The size as it is shown.
    size_text: String,
    /// The time since the file was downloaded, or found to be still up to date, as it is shown.
    age: String,
}

/// What a cached file holds, in the order in which they are listed.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Content {
    /// The list of Unity releases.
    Releases,
    /// The release notes of a Unity version, the newest first.
    ReleaseNotes(std::cmp::Reverse<Version>),
    /// A project template, with its name and version.
    Template(String),
    /// What the package registry says about the project template with this name.
    TemplateInfo(String),
    /// Anything else, with its file name.
    Other(String),
}

impl Content {
    /// What the file with this name holds. Files that are downloaded from a URL are named after it.
    fn of(file_name: &str) -> Self {
        static RELEASE_NOTES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^https___storage_googleapis_com_.*_assets_(\d+)_(\d+)_(\d+[a-z]\d+)_")
                .expect("valid regex")
        });
        static TEMPLATE_INFO_PREFIX: LazyLock<String> =
            LazyLock::new(|| sanitize_filename(&format!("{REGISTRY_URL}/{PACKAGE_PREFIX}")));

        // What is left of a file that was not written to the end.
        if Path::new(file_name).extension().is_some_and(|e| e == "tmp") {
            return Self::Other(file_name.to_owned());
        }
        if file_name == RELEASES_FILENAME {
            return Self::Releases;
        }
        if let Some(template) = ProjectTemplate::from_path(PathBuf::from(file_name)) {
            return Self::Template(format!("{} {}", template.name(), template.version));
        }
        if let Some(package) = file_name.strip_prefix(TEMPLATE_INFO_PREFIX.as_str()) {
            return Self::TemplateInfo(short_name(&package.replace('_', "-")).to_owned());
        }
        let version = RELEASE_NOTES.captures(file_name).and_then(|c| {
            let (_, [major, minor, patch]) = c.extract();
            format!("{major}.{minor}.{patch}").parse().ok()
        });
        match version {
            Some(version) => Self::ReleaseNotes(std::cmp::Reverse(version)),
            None => Self::Other(file_name.to_owned()),
        }
    }

    const fn heading(&self) -> &'static str {
        match self {
            Self::Releases => "Release data",
            Self::ReleaseNotes(_) => "Release notes",
            Self::Template(_) => "Project templates",
            Self::TemplateInfo(_) => "Available template versions",
            Self::Other(_) => "Other files",
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Releases => "Unity releases".to_owned(),
            Self::ReleaseNotes(version) => format!("Unity {}", version.0),
            Self::Template(name) | Self::TemplateInfo(name) | Self::Other(name) => name.clone(),
        }
    }
}

/// An age in its largest unit, such as `3 days ago`.
fn format_age(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    let (count, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_described_by_what_they_hold() {
        for (file, heading, name) in [
            ("releases_dataset.json", "Release data", "Unity releases"),
            (
                "https___storage_googleapis_com_live_platform_resources_prd_templates_assets_2021_3_45f2_ee61085744_2021_3_45f2_ee61085744_md",
                "Release notes",
                "Unity 2021.3.45f2",
            ),
            (
                "https___storage_googleapis_com_live_platform_resources_prd_templates_assets_6000_0_1f1_new1_ab61085744_6000_0_1f1_new1_ab61085744_md",
                "Release notes",
                "Unity 6000.0.1f1",
            ),
            (
                "com.unity.template.hdrp-blank-17.2.5.tgz",
                "Project templates",
                "hdrp 17.2.5",
            ),
            (
                "https___packages_unity_com_com_unity_template_vr_multiplayer",
                "Available template versions",
                "vr-multiplayer",
            ),
            ("unknown.txt", "Other files", "unknown.txt"),
        ] {
            let content = Content::of(file);
            assert_eq!(content.heading(), heading, "{file}");
            assert_eq!(content.name(), name, "{file}");

            let unfinished = format!("{file}.0b9f.tmp");
            assert_eq!(Content::of(&unfinished), Content::Other(unfinished));
        }
    }

    #[test]
    fn newer_release_notes_come_first() {
        let notes = |version: &str| {
            Content::of(&format!(
                "https___storage_googleapis_com_x_assets_{version}_ab_md"
            ))
        };
        assert!(notes("6000_6_12f1") < notes("6000_6_9f1"));
        assert!(notes("6000_6_9f1") < notes("2021_3_45f2"));
    }

    #[test]
    fn ages_are_in_their_largest_unit() {
        let age = |seconds| format_age(Duration::from_secs(seconds));
        assert_eq!(age(59), "just now");
        assert_eq!(age(60), "1 minute ago");
        assert_eq!(age(59 * 60), "59 minutes ago");
        assert_eq!(age(60 * 60), "1 hour ago");
        assert_eq!(age(50 * 60 * 60), "2 days ago");
    }
}
