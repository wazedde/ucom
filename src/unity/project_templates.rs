//! The project templates that come with an installed editor, which `ucom new --template` creates
//! projects from.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::bail;
use itertools::Itertools;
use path_absolutize::Absolutize;

use crate::unity::{Major, Version};
use crate::utils::path_ext::PlatformConsistentPathExt;

/// The oldest major Unity version that ucom creates projects from templates with.
const MIN_TEMPLATE_VERSION: Major = 6000;

/// What the package name of every Unity template starts with.
const PACKAGE_PREFIX: &str = "com.unity.template.";

/// The names Unity Hub gives templates whose packages are called something else, with the package
/// without [`PACKAGE_PREFIX`].
const ALIASES: &[(&str, &str)] = &[
    ("universal-3d", "urp-blank"),
    ("universal-2d", "2d-cross-platform-2d"),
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
    fn from_path(path: PathBuf) -> Option<Self> {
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

    /// The short name to give with `--template`: the name Unity Hub uses if the package is called
    /// something else.
    pub fn name(&self) -> &str {
        let package = self.short_package();
        ALIASES
            .iter()
            .find(|(_, aliased)| *aliased == package)
            .map_or(package, |(alias, _)| alias)
    }

    fn is_called(&self, name: &str) -> bool {
        [self.name(), self.short_package(), &self.package]
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
    }
}

/// Returns an error if ucom does not support project templates in Unity `version`. An older Unity
/// might ignore the template and create an empty project.
fn ensure_templates_supported(version: Version) -> anyhow::Result<()> {
    if version.major < MIN_TEMPLATE_VERSION {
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

/// The archive or folder of the template that `value` (`--template`) means, for a project in Unity
/// `version`: a path, or the name of a template that comes with the editor.
pub fn resolve_project_template(value: &str, version: Version) -> anyhow::Result<PathBuf> {
    ensure_templates_supported(version)?;
    if is_path(value) {
        let path = Path::new(value).absolutize()?;
        if !path.exists() {
            bail!(
                "Project template does not exist: {}",
                path.normalized_display()
            );
        }
        return Ok(path.into_owned());
    }
    let templates = bundled_templates(&version.editor_dir()?);
    if let Some(template) = templates.iter().find(|t| t.is_called(value)) {
        return Ok(template.path.clone());
    }
    let available = if templates.is_empty() {
        "none".to_owned()
    } else {
        templates.iter().map(ProjectTemplate::name).join(", ")
    };
    bail!("Unity {version} has no template '{value}'. Available: {available}")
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
        assert!(urp.is_called("Universal-3D"));
        assert!(urp.is_called("urp-blank"));
        assert!(urp.is_called("com.unity.template.urp-blank"));
        assert!(!urp.is_called("3d"));

        for file in [
            "com.unity.template.2d-cross-platform-2d-7.0.0.tgz",
            "com.unity.template.universal-2d-1.1.4.tgz",
        ] {
            assert_eq!(template(file).unwrap().name(), "universal-2d");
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
