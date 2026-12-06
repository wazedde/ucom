use crate::cli::Verbosity;
use crate::cli_info::{InfoArguments, PackagesInfoLevel};
use crate::commands::output::Mark;
use crate::commands::release_issue::report_error_description;
use crate::style_definitions::{Styled, Tone};
use crate::unity::active_build_settings::ActiveBuildSettings;
use crate::unity::build_profile::BuildProfile;
use crate::unity::project::{
    PackageInfo, PackageSource, Packages, PackagesAvailability, ProjectPath, ProjectSettings,
    walk_visible_directories,
};
use crate::unity::release_api::{SortedReleases, UpdatePolicy, fetch_latest_releases};
use crate::unity::release_api_data::ReleaseData;
use crate::unity::release_api_data::ReleaseIssue;
use crate::unity::{Version, release_notes_url};
use crate::utils;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::report::{HeaderLevel, Report};
use crate::utils::warn_non_fatal;
use itertools::Itertools;
use std::fmt::{self, Display, Formatter};
use std::path::Path;
use yansi::Paint;

/// The first Unity version with the Package Manager (`Packages/manifest.json`).
const FIRST_PACKAGE_MANAGER_MAJOR: u16 = 2018;

/// Shows project information.
pub fn project_info(arguments: &InfoArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    let path = arguments.project.dir.as_path();
    if arguments.recursive {
        show_recursive_project_info(path, arguments.packages, arguments.report, verbosity)
    } else {
        show_project_info(
            path,
            arguments.packages,
            arguments.report,
            &arguments.project.hint(),
        )
    }
}

/// What the summary of `info -r` shows of a project.
struct ProjectSummary {
    name: String,
    /// The project's info, or why it could not be read.
    info: Result<VersionInfo, String>,
}

/// A project's Unity version, whether it is installed, its issue and the latest release of its
/// minor version. Without release data, there is no issue and no latest release.
struct VersionInfo {
    version: Version,
    is_installed: bool,
    issue: ReleaseIssue,
    latest: Option<LatestRelease>,
}

/// A newer release of the same minor version, its own issue, and whether it is installed.
struct LatestRelease {
    version: Version,
    issue: ReleaseIssue,
    is_installed: bool,
}

/// The release data, loaded once per run, or why it could not be loaded.
type ReleasesResult = Result<SortedReleases, String>;

fn load_releases() -> ReleasesResult {
    fetch_latest_releases(UpdatePolicy::Incremental).map_err(|e| format!("{e:#}"))
}

fn show_recursive_project_info(
    path: &Path,
    packages_level: PackagesInfoLevel,
    show_release_notes: bool,
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    let report = Report::new(show_release_notes);

    let path = utils::resolve_absolute_dir_path(&path)?;
    if !verbosity.is_quiet() {
        report.paragraph(format_args!(
            "Searching for Unity projects in: {}",
            path.normalized_display()
        ));
    }

    // Loaded when the first project is found, so a search without projects needs no download.
    let mut releases = None;
    let mut summaries = Vec::new();
    let mut directories = walk_visible_directories(path, 5);
    while let Some(entry) = directories.next() {
        let entry = match entry {
            Ok(entry) => entry,
            // An unreadable directory is skipped; the search goes on.
            Err(err) => {
                let path = err
                    .path()
                    .map(|p| format!(" {}", p.normalized_display()))
                    .unwrap_or_default();
                let reason = err
                    .io_error()
                    .map_or_else(|| err.to_string(), ToString::to_string);
                warn_non_fatal!("Cannot search{path}: {reason}");
                continue;
            }
        };
        if let Ok(project) = ProjectPath::from_dir(entry.path()) {
            report.blank_line();
            let releases = releases.get_or_insert_with(load_releases);
            let info = print_project_info(
                &project,
                releases,
                packages_level,
                &report,
                show_release_notes,
            )
            .map_err(|err| {
                report.list_item(format_args!("{la} {err}", la = "Error:".tone(Tone::Error)));
                err.to_string()
            });
            summaries.push(ProjectSummary {
                name: project_name(&project),
                info,
            });
            directories.skip_current_dir();
        }
    }

    print_summary(&summaries, &report);
    Ok(())
}

fn show_project_info(
    path: &Path,
    packages_level: PackagesInfoLevel,
    show_release_notes: bool,
    project_hint: &str,
) -> anyhow::Result<()> {
    let report = Report::new(show_release_notes);
    let project = ProjectPath::from_dir(path)?;
    let info = print_project_info(
        &project,
        &load_releases(),
        packages_level,
        &report,
        show_release_notes,
    )?;

    if !info.is_installed || info.latest.is_some() {
        report.blank_line();
    }
    if !info.is_installed {
        report.paragraph(format_args!(
            "Install Unity version {ve} with: {cmd}",
            ve = info.version.bold(),
            cmd = format_args!("ucom install{project_hint}").bold()
        ));
    }
    if let Some(latest) = &info.latest {
        report.paragraph(format_args!(
            "See what changed up to {ve} with: {cmd}",
            ve = latest.version.bold(),
            cmd = format_args!("ucom updates{project_hint}").bold()
        ));
    }

    Ok(())
}

fn project_name(project: &ProjectPath) -> String {
    project.file_name().map_or_else(
        || project.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn print_project_info(
    project: &ProjectPath,
    releases: &ReleasesResult,
    packages_level: PackagesInfoLevel,
    report: &Report,
    show_release_notes: bool,
) -> anyhow::Result<VersionInfo> {
    let unity_version = project.unity_version()?;
    print_project_header(project, report);

    // Without release data (offline without a cache, or a version the release API does not
    // list), the project's own info is still shown.
    let release: Result<&ReleaseData, String> = match releases {
        Ok(releases) => releases
            .get_by_version(unity_version)
            .map_err(|e| e.to_string()),
        Err(e) => Err(e.clone()),
    };
    let info = VersionInfo {
        version: unity_version,
        is_installed: unity_version.is_editor_installed()?,
        issue: release
            .as_ref()
            .map_or(ReleaseIssue::NoIssue, |r| r.issue()),
        latest: match releases {
            Ok(releases) => latest_release_of_minor(releases, unity_version)?,
            Err(_) => None,
        },
    };

    print_unity_version(&info, report);
    if let Err(err) = &release {
        report.list_item(format_args!(
            "{m}: {e}",
            m = "No release information".tone(Tone::Warning),
            e = err.tone(Tone::Warning),
        ));
    }

    match ProjectSettings::from_project(project) {
        Ok(ps) => {
            report.list_item(format_args!("Product name:  {}", ps.product_name.bold()));
            report.list_item(format_args!("Company name:  {}", ps.company_name.bold()));
            report.list_item(format_args!("Version:       {}", ps.bundle_version.bold()));
        }

        Err(err) => {
            report.list_item(format_args!(
                "{m}: {e}",
                m = "Could not read project settings".tone(Tone::Warning),
                e = err.tone(Tone::Warning),
            ));
        }
    }

    let profiles = project.build_profiles(unity_version);
    let active = print_active_build_settings(project, profiles.as_deref(), report);

    if info.issue.has_issue() {
        report_error_description(report, &info.issue);
    }

    print_build_profiles(profiles.as_deref().unwrap_or_default(), active, report);

    if packages_level != PackagesInfoLevel::None {
        print_project_packages(project, unity_version, packages_level, report)?;
    }

    if show_release_notes && let Ok(release) = release {
        let url = &release.release_notes.url;
        let body = utils::content_cache::fetch_content(url)?;

        report.blank_line();
        report.header(
            format_args!("Release notes for [{v}]({url})", v = release.version),
            HeaderLevel::H2,
        );
        report.paragraph(body);
    }
    Ok(info)
}

/// The newest release with the same major and minor version, if it is newer than `version`.
fn latest_release_of_minor(
    releases: &SortedReleases,
    version: Version,
) -> anyhow::Result<Option<LatestRelease>> {
    // Sorted oldest first, so the first match from the end is the newest.
    releases
        .iter()
        .rev()
        .find(|r| r.version.is_update_of(version))
        .map(|r| {
            Ok(LatestRelease {
                version: r.version,
                issue: r.issue(),
                is_installed: r.version.is_editor_installed()?,
            })
        })
        .transpose()
}

/// Prints the build target and build profile the project was last left with, and returns the
/// active profile if it is among `profiles` (`None` before Unity 6).
fn print_active_build_settings<'a>(
    project: &ProjectPath,
    profiles: Option<&'a [BuildProfile]>,
    report: &Report,
) -> Option<&'a BuildProfile> {
    let settings = match ActiveBuildSettings::read(project) {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            report.list_item(format_args!(
                "Build target:  {}",
                "unknown".tone(Tone::Muted)
            ));
            return None;
        }
        Err(err) => {
            report.list_item(format_args!(
                "{m}: {e:#}",
                m = "Could not read the active build target".tone(Tone::Warning),
                e = err.tone(Tone::Warning),
            ));
            return None;
        }
    };

    let target = settings.build_target;
    if target.platform().is_some() {
        report.list_item(format_args!(
            "Build target:  {} ({target})",
            target.short_name().bold()
        ));
    } else {
        report.list_item(format_args!("Build target:  {}", target.bold()));
    }

    let profiles = profiles?;
    let active = settings.active_profile(profiles);
    match (&settings.build_profile, active) {
        // Nothing to say about profiles in a project that has none.
        (None, _) if profiles.is_empty() => report,
        (None, _) => report.list_item(format_args!("Build profile: {}", "none".tone(Tone::Muted))),
        (Some(_), Some(profile)) => report.list_item(format_args!(
            "Build profile: {} ({})",
            profile.name.bold(),
            profile.path
        )),
        (Some(guid), None) => report.list_item(format_args!(
            "Build profile: {}",
            format_args!("not found in Assets (GUID {guid})").tone(Tone::Warning)
        )),
    };
    active
}

/// Prints the project's build profiles, each with its platform; the active one in bold.
fn print_build_profiles(profiles: &[BuildProfile], active: Option<&BuildProfile>, report: &Report) {
    if profiles.is_empty() {
        return;
    }
    report.blank_line();
    report.header("Build profiles:", HeaderLevel::H2);
    let name_width = profiles
        .iter()
        .map(|p| p.name.chars().count())
        .max()
        .unwrap_or(0);
    let platforms = profiles
        .iter()
        .map(|p| p.build_target.short_name())
        .collect_vec();
    let platform_width = platforms.iter().map(String::len).max().unwrap_or(0);
    for (profile, platform) in profiles.iter().zip(&platforms) {
        let is_active = active.is_some_and(|a| a.path == profile.path);
        let notes = [
            is_active.then_some("active"),
            profile.development.then_some("development build"),
        ]
        .into_iter()
        .flatten()
        .join(", ");
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({notes})")
        };
        report.list_item(
            format_args!(
                "{name:name_width$}  {platform:platform_width$}  {path}{notes}",
                name = profile.name,
                path = profile.path,
                notes = notes.tone(Tone::Muted),
            )
            .bold_if(is_active),
        );
    }
}

/// Prints the project's Unity version, and the latest release of its minor version if that is
/// newer.
fn print_unity_version(info: &VersionInfo, report: &Report) {
    // A release issue matters more than whether the editor is installed.
    let mark = info.issue.mark_or(Mark::installed(info.is_installed));
    report.marked_item(
        format_args!(
            "Unity version: {} ({})",
            version_link(&info.version, info.issue.tone(), report),
            installed_text(info.is_installed)
        ),
        mark.bold_all(),
    );

    if let Some(latest) = &info.latest {
        report.list_item(format_args!(
            "Latest {mm}: {v} ({st}){tag}",
            mm = latest.version.to_major_minor_string(),
            v = version_link(&latest.version, latest.issue.tone_or(Tone::Update), report),
            st = installed_text(latest.is_installed),
            tag = latest.issue.issue_tag(),
        ));
    }
}

const fn installed_text(is_installed: bool) -> &'static str {
    if is_installed {
        "installed"
    } else {
        "not installed"
    }
}

/// A version in bold and in `tone`, linked to its release notes.
fn version_link<'a>(version: &'a Version, tone: Tone, report: &Report) -> impl Display + 'a {
    report.link(version.tone(tone).bold(), release_notes_url(*version))
}

/// Prints the line that starts a project's info: a rule with the project's directory name and the
/// full path below it, or a header in Markdown.
fn print_project_header(project: &ProjectPath, report: &Report) {
    if report.is_markdown() {
        report.section(format_args!(
            "Project info for: {}",
            project.normalized_display()
        ));
    } else {
        report.section(project_name(project));
        report.paragraph(project.normalized_display());
    }
}

/// Prints the summary of `info -r`: the counts, then one line per project.
fn print_summary(summaries: &[ProjectSummary], report: &Report) {
    if summaries.is_empty() {
        report.blank_line();
        report.paragraph("No Unity projects found.");
        return;
    }

    let infos = summaries
        .iter()
        .filter_map(|s| s.info.as_ref().ok())
        .collect_vec();
    let count = |f: fn(&VersionInfo) -> bool| infos.iter().filter(|i| f(i)).count();
    let counts = [
        (count(|i| i.is_installed), "installed"),
        (count(|i| !i.is_installed), "not installed"),
        (count(|i| i.latest.is_some()), "with a newer patch release"),
        (
            count(|i| i.issue.is_error()),
            "with a serious release issue",
        ),
        (
            count(|i| i.issue.is_warning()),
            "with a known release issue",
        ),
        (summaries.len() - infos.len(), "could not be read"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, label)| format!("{n} {label}"))
    .join(", ");

    report.blank_line();
    report.section("Summary");
    report.paragraph(format_args!(
        "{n} {projects}: {counts}",
        n = summaries.len(),
        projects = if summaries.len() == 1 {
            "project"
        } else {
            "projects"
        },
    ));
    report.blank_line();

    let name_width = summaries
        .iter()
        .map(|s| s.name.chars().count())
        .max()
        .unwrap_or(0);
    let version_width = infos
        .iter()
        .map(|i| i.version.format_len())
        .max()
        .unwrap_or(0);
    let update_width = infos
        .iter()
        .filter_map(|i| i.latest.as_ref())
        .map(|l| UpdateColumn::ARROW.len() + l.version.format_len())
        .max()
        .unwrap_or(0);

    for summary in summaries {
        let name = &summary.name;
        match &summary.info {
            Ok(info) => {
                // Columns are padded only when something follows, so lines end without spaces.
                let has_tag = info.issue.has_issue();
                let version_width = if has_tag || info.latest.is_some() {
                    version_width
                } else {
                    0
                };
                let update_width = if has_tag { update_width } else { 0 };
                report.marked_item(
                    format_args!(
                        "{name:<name_width$}  {v:<version_width$}{u:<update_width$}{tag}",
                        v = info.version.tone(info.issue.tone()),
                        u = UpdateColumn(info.latest.as_ref()),
                        tag = info.issue.issue_tag(),
                    ),
                    info.issue.mark_or(Mark::installed(info.is_installed)),
                );
            }
            Err(err) => {
                report.marked_item(
                    format_args!("{name:<name_width$}  {}", err.tone(Tone::Error)),
                    Mark::NoInfo,
                );
            }
        }
    }
}

/// The update column of the summary: an arrow and the newer version, toned by its own issue, or
/// nothing. Honours the width.
struct UpdateColumn<'a>(Option<&'a LatestRelease>);

impl UpdateColumn<'_> {
    const ARROW: &'static str = "  -> ";
}

impl Display for UpdateColumn<'_> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let width = f.width().unwrap_or(0);
        match self.0 {
            Some(latest) => write!(
                f,
                "{}{:<w$}",
                Self::ARROW,
                latest.version.tone(latest.issue.tone_or(Tone::Update)),
                w = width.saturating_sub(Self::ARROW.len())
            ),
            None => write!(f, "{:width$}", ""),
        }
    }
}

/// Show packages used by the project.
fn print_project_packages(
    project: &ProjectPath,
    unity_version: Version,
    package_level: PackagesInfoLevel,
    report: &Report,
) -> anyhow::Result<()> {
    let availability = Packages::from_project(project)?;

    let warning = match availability {
        // Projects from before the Package Manager have no manifest.
        PackagesAvailability::NoManifest if unity_version.major < FIRST_PACKAGE_MANAGER_MAJOR => {
            return Ok(());
        }
        PackagesAvailability::NoManifest => {
            "No `manifest.json` file found, no packages info available."
        }
        PackagesAvailability::LockFileDisabled => {
            "Packages lock file is disabled in `manifest.json`, no packages info available."
        }
        PackagesAvailability::NoLockFile => {
            "No `packages-lock.json` file found, no packages info available."
        }
        PackagesAvailability::Packages(packages) => {
            let mut packages = packages
                .dependencies
                .iter()
                .filter(|(name, package)| package_level.is_allowed(name, package))
                .sorted_by(|(n1, pi1), (n2, pi2)| (pi1.source, n1).cmp(&(pi2.source, n2)))
                .peekable();

            if packages.peek().is_none() {
                return Ok(());
            }

            report.blank_line();
            report.header(
                format_args!(
                    "Packages: {package_level} (L=local, E=embedded, G=git, T=tarball, R=registry, B=builtin)",
                ),
                HeaderLevel::H2,
            );

            for (name, package) in packages {
                let line = format!(
                    "{ps} {name} ({pv})",
                    ps = package.source.as_ref().map_or("?", |s| s.to_short_str()),
                    pv = package.version,
                );
                if package.is_unpinned_git() {
                    report.list_item(format_args!(
                        "{} {}",
                        line.tone(Tone::Warning),
                        "unpinned".tone(Tone::Warning)
                    ));
                } else {
                    report.list_item(line);
                }
            }
            return Ok(());
        }
    };

    report.blank_line();
    report.list_item(warning.tone(Tone::Warning));
    Ok(())
}

impl PackageInfo {
    /// A git package without a revision (`#tag`, `#branch` or `#commit`): Unity fetches the
    /// default branch's newest commit when it resolves packages again.
    fn is_unpinned_git(&self) -> bool {
        self.source == Some(PackageSource::Git) && !self.version.contains('#')
    }
}

impl PackagesInfoLevel {
    /// Evaluates if the `PackageInfo` is allowed by the info level.
    fn is_allowed(self, name: &str, package: &PackageInfo) -> bool {
        match self {
            Self::None => false,

            Self::Custom => {
                package.depth == 0
                    && package.source.is_some_and(|ps| {
                        ps < PackageSource::Registry
                            || (ps == PackageSource::Registry
                                && package
                                    .url
                                    .as_ref()
                                    .is_some_and(|u| u != "https://packages.unity.com"))
                    })
            }

            Self::Registry => {
                package.depth == 0
                    && package.source.is_some_and(|ps| {
                        ps < PackageSource::Builtin || name.starts_with("com.unity.feature.")
                    })
            }

            Self::All => true,
        }
    }
}
