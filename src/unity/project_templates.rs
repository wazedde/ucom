//! The project templates that `ucom new --template` creates projects from: those that come with an
//! installed editor, and those in Unity's package registry.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::bail;
use itertools::Itertools;
use path_absolutize::Absolutize;

use crate::unity::template_registry::TemplateDownload;
use crate::unity::{Major, Version};
use crate::utils::path_ext::PlatformConsistentPathExt;

/// The oldest major Unity version that ucom creates projects from templates with.
const MIN_TEMPLATE_VERSION: Major = 6000;

/// What the package name of every Unity template starts with.
pub const PACKAGE_PREFIX: &str = "com.unity.template.";

/// The names Unity Hub gives templates whose packages are called something else, with the package
/// without [`PACKAGE_PREFIX`].
const ALIASES: &[(&str, &str)] = &[
    ("universal-3d", "urp-blank"),
    ("universal-3d", "3d-cross-platform"),
    ("universal-2d", "2d-cross-platform-2d"),
    ("hdrp", "hdrp-blank"),
    ("hdrp", "3d-high-end"),
];

/// The templates in Unity's package registry that can be given by their short name and are listed,
/// without [`PACKAGE_PREFIX`], sorted by short name. The registry has no list of them. Each has a
/// version for every Unity that ucom supports templates in ([`MIN_TEMPLATE_VERSION`]).
const DOWNLOADABLE: &[&str] = &[
    "2d",
    "3d",
    "ar-mobile",
    "fps",
    "hdrp-blank",
    "mixed-reality",
    "mobile2d",
    "platformer",
    "urp-blank",
    "vr",
    "vr-multiplayer",
];

/// A project template that comes with an editor: a package in an archive.
#[derive(Debug, PartialEq, Eq)]
pub struct ProjectTemplate {
    /// The package name, such as `com.unity.template.urp-blank`.
    pub package: String,
    /// The package version, such as `17.2.6`.
    pub version: String,
    /// The archive.
    pub path: PathBuf,
}

impl ProjectTemplate {
    /// The template in the archive at `path`, whose file name is the package name and version.
    /// `None` if it is not a Unity template.
    pub fn from_path(path: PathBuf) -> Option<Self> {
        let stem = path.file_name()?.to_str()?.strip_suffix(".tgz")?;
        // Package names have hyphens and digits too, as in `2d-cross-platform-2d-7.0.0`.
        let (dash, _) = stem
            .match_indices('-')
            .rfind(|(i, _)| stem[i + 1..].starts_with(|c: char| c.is_ascii_digit()))?;
        let (package, version) = (stem[..dash].to_owned(), stem[dash + 1..].to_owned());
        package.starts_with(PACKAGE_PREFIX).then_some(Self {
            package,
            version,
            path,
        })
    }

    /// The package name without [`PACKAGE_PREFIX`].
    fn short_package(&self) -> &str {
        self.package
            .strip_prefix(PACKAGE_PREFIX)
            .unwrap_or(&self.package)
    }

    /// The short name to give with `--template`.
    pub fn name(&self) -> &str {
        short_name(self.short_package())
    }
}

/// The short name of a template, from its package without [`PACKAGE_PREFIX`]: the name Unity Hub uses
/// if the package is called something else.
pub fn short_name(short_package: &str) -> &str {
    ALIASES
        .iter()
        .find(|(_, package)| *package == short_package)
        .map_or(short_package, |(alias, _)| alias)
}

/// Whether a `--template` value, in lower case, means the template of a package, given without
/// [`PACKAGE_PREFIX`].
fn means(value: &str, short_package: &str) -> bool {
    let name = value.strip_prefix(PACKAGE_PREFIX).unwrap_or(value);
    // Packages with the same short name are the same template in different Unity versions.
    short_name(name) == short_name(short_package)
}

/// A template in Unity's package registry.
pub struct DownloadableTemplate(&'static str);

impl DownloadableTemplate {
    /// The short name to give with `--template`.
    pub fn name(&self) -> &str {
        short_name(self.0)
    }

    /// The package name.
    pub fn package(&self) -> String {
        format!("{PACKAGE_PREFIX}{}", self.0)
    }
}

/// The listed templates in Unity's package registry, sorted by name.
pub fn downloadable_templates() -> impl Iterator<Item = DownloadableTemplate> {
    DOWNLOADABLE
        .iter()
        .map(|package| DownloadableTemplate(package))
}

/// Where the template for a new project is.
#[derive(Debug)]
pub enum TemplateSource {
    /// An archive or folder on this computer.
    Local(PathBuf),
    /// In Unity's package registry.
    Registry(TemplateDownload),
}

impl TemplateSource {
    /// The archive or folder for Unity. A template from the registry is only there after
    /// [`Self::fetch`].
    pub fn path(&self) -> &Path {
        match self {
            Self::Local(path) => path,
            Self::Registry(download) => &download.path,
        }
    }

    /// Downloads the template if it is not on this computer.
    pub fn fetch(&self, show_progress: bool) -> anyhow::Result<()> {
        match self {
            Self::Local(_) => Ok(()),
            Self::Registry(download) => download.fetch(show_progress),
        }
    }
}

/// Whether ucom supports project templates in Unity `version`.
pub fn supports_templates(version: Version) -> bool {
    version.major >= MIN_TEMPLATE_VERSION
}

/// Returns an error if ucom does not support project templates in Unity `version`. An older Unity
/// might ignore the template and create an empty project.
fn ensure_templates_supported(version: Version) -> anyhow::Result<()> {
    if !supports_templates(version) {
        bail!(
            "Project templates require Unity {MIN_TEMPLATE_VERSION} or newer, not Unity {version}"
        );
    }
    Ok(())
}

/// The project templates that come with the installed editor of `version`, sorted by name.
pub fn project_templates(version: Version) -> anyhow::Result<Vec<ProjectTemplate>> {
    ensure_templates_supported(version)?;
    Ok(bundled_templates(&version.editor_dir()?))
}

/// The project templates that come with the editor in `editor_dir` (the folder of one version),
/// sorted by name.
fn bundled_templates(editor_dir: &Path) -> Vec<ProjectTemplate> {
    const TEMPLATE_DIRS: [&str; 2] = [
        "Unity.app/Contents/Resources/PackageManager/ProjectTemplates",
        "Editor/Data/Resources/PackageManager/ProjectTemplates",
    ];
    TEMPLATE_DIRS
        .iter()
        .filter_map(|dir| fs::read_dir(editor_dir.join(dir)).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| ProjectTemplate::from_path(entry.path()))
        .sorted_by(|a, b| a.name().cmp(b.name()))
        .collect()
}

/// The template that `value` (`--template`) means, for a project in Unity `version`: a path, or the
/// name of a template that comes with the editor or is in Unity's package registry.
pub fn resolve_project_template(value: &str, version: Version) -> anyhow::Result<TemplateSource> {
    ensure_templates_supported(version)?;
    if is_path(value) {
        let path = Path::new(value).absolutize()?;
        if !path.exists() {
            bail!(
                "Project template does not exist: {}",
                path.normalized_display()
            );
        }
        return Ok(TemplateSource::Local(path.into_owned()));
    }

    let name = value.to_ascii_lowercase();
    let bundled = bundled_templates(&version.editor_dir()?);
    if let Some(template) = bundled.iter().find(|t| means(&name, t.short_package())) {
        return Ok(TemplateSource::Local(template.path.clone()));
    }
    if let Some(package) = registry_package(&name) {
        return TemplateDownload::find(&package, version).map(TemplateSource::Registry);
    }

    let downloadable = downloadable_templates()
        .filter(|t| bundled.iter().all(|b| b.name() != t.name()))
        .collect_vec();
    let available = bundled
        .iter()
        .map(ProjectTemplate::name)
        .chain(downloadable.iter().map(DownloadableTemplate::name))
        .join(", ");
    bail!("Unity {version} has no template '{value}'. Available: {available}")
}

/// The package in Unity's package registry that a `--template` value, in lower case, means: a listed
/// template, or any other by its full package name.
fn registry_package(value: &str) -> Option<String> {
    DOWNLOADABLE
        .iter()
        .find(|package| means(value, package))
        .map(|package| DownloadableTemplate(package).package())
        .or_else(|| value.starts_with(PACKAGE_PREFIX).then(|| value.to_owned()))
}

/// Whether a `--template` value is a path rather than a name.
fn is_path(value: &str) -> bool {
    matches!(value, "." | "..")
        || value.contains(['/', '\\'])
        || Path::new(value)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tgz"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;

    fn template(file_name: &str) -> Option<ProjectTemplate> {
        ProjectTemplate::from_path(PathBuf::from(file_name))
    }

    #[test]
    fn the_file_name_gives_the_package_and_version() {
        for (file, package, version) in [
            ("com.unity.template.3d-8.1.3.tgz", "3d", "8.1.3"),
            (
                "com.unity.template.urp-blank-17.2.6.tgz",
                "urp-blank",
                "17.2.6",
            ),
            (
                "com.unity.template.2d-cross-platform-2d-7.0.0.tgz",
                "2d-cross-platform-2d",
                "7.0.0",
            ),
            (
                "com.unity.template.2d-1.0.1-preview.tgz",
                "2d",
                "1.0.1-preview",
            ),
        ] {
            let template = template(file).unwrap();
            assert_eq!(template.short_package(), package);
            assert_eq!(template.version, version);
        }
    }

    #[test]
    fn other_files_are_not_templates() {
        assert_eq!(template("libcache"), None);
        assert_eq!(template("com.unity.template.3d.tgz"), None);
        assert_eq!(template("com.unity.timeline-1.0.0.tgz"), None);
    }

    #[test]
    fn a_template_goes_by_hubs_name_and_its_package_name() {
        let urp = template("com.unity.template.urp-blank-17.2.6.tgz").unwrap();
        assert_eq!(urp.name(), "universal-3d");
        assert!(means("universal-3d", urp.short_package()));
        assert!(means("urp-blank", urp.short_package()));
        assert!(means("urp-blank", "3d-cross-platform"));
        assert!(means("com.unity.template.urp-blank", urp.short_package()));
        assert!(!means("3d", urp.short_package()));

        // Packages differ between Unity versions; the names do not.
        for (file, name) in [
            (
                "com.unity.template.2d-cross-platform-2d-7.0.0.tgz",
                "universal-2d",
            ),
            ("com.unity.template.universal-2d-1.1.4.tgz", "universal-2d"),
            (
                "com.unity.template.3d-cross-platform-17.0.14.tgz",
                "universal-3d",
            ),
            ("com.unity.template.3d-high-end-17.0.7.tgz", "hdrp"),
        ] {
            assert_eq!(template(file).unwrap().name(), name);
        }
    }

    #[test]
    fn templates_need_unity_6() {
        let check = |version: &str| ensure_templates_supported(version.parse().unwrap());
        assert!(check("6000.0.0f1").is_ok());
        assert!(check("7000.0.0a1").is_ok());
        let error = check("2023.2.1f1").unwrap_err().to_string();
        assert!(
            error.contains("6000 or newer, not Unity 2023.2.1f1"),
            "{error}"
        );

        // Also for a path, before looking whether it exists.
        let error = resolve_project_template("./nothere.tgz", "2021.3.45f2".parse().unwrap());
        assert!(error.unwrap_err().to_string().contains("6000 or newer"));
    }

    #[test]
    fn registry_templates_go_by_short_or_full_name() {
        let package = registry_package;
        let hdrp = Some("com.unity.template.hdrp-blank".to_owned());
        assert_eq!(package("hdrp"), hdrp);
        assert_eq!(package("hdrp-blank"), hdrp);
        assert_eq!(package("com.unity.template.hdrp-blank"), hdrp);
        assert_eq!(
            package("com.unity.template.other"),
            Some("com.unity.template.other".to_owned())
        );
        assert_eq!(package("other"), None);
    }

    #[test]
    fn downloadable_templates_are_sorted_by_name() {
        let names = downloadable_templates().map(|t| t.name().to_owned());
        assert!(names.is_sorted());
    }

    #[test]
    fn bundled_templates_are_sorted_by_name() {
        let editor = TempDir::new("templates");
        assert_eq!(bundled_templates(editor.path()), []);

        let dir = editor
            .path()
            .join("Editor/Data/Resources/PackageManager/ProjectTemplates");
        fs::create_dir_all(dir.join("libcache")).unwrap();
        for file in [
            "com.unity.template.urp-blank-17.2.6.tgz",
            "com.unity.template.3d-8.1.3.tgz",
        ] {
            fs::write(dir.join(file), "").unwrap();
        }
        let templates = bundled_templates(editor.path());
        let names: Vec<_> = templates.iter().map(ProjectTemplate::name).collect();
        assert_eq!(names, ["3d", "universal-3d"]);
    }

    #[test]
    fn a_value_with_a_separator_or_archive_extension_is_a_path() {
        assert!(is_path("."));
        assert!(is_path(".."));
        assert!(is_path("./mine"));
        assert!(is_path(r"C:\templates\mine"));
        assert!(is_path("mine.tgz"));
        assert!(!is_path("universal-3d"));
        assert!(!is_path("com.unity.template.urp-blank"));
    }
}
