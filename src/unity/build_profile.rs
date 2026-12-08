//! Unity 6 build profiles: the `BuildProfile` assets in a project.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::bail;
use itertools::Itertools;
use walkdir::WalkDir;

use crate::cli_platform::Platform;
use crate::unity::build_target::UnityBuildTarget;
use crate::unity::project::{is_ignored_by_unity, yaml_value};
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::warn_non_fatal;

/// The script reference that marks an asset as a `BuildProfile` (a built-in class).
const BUILD_PROFILE_SCRIPT: &str =
    "m_Script: {fileID: 15003, guid: 0000000000000000e000000000000000, type: 0}";

/// How much of an asset is read to tell whether it is a build profile. The script reference is
/// near the start.
const HEADER_LEN: u64 = 1024;

/// A build profile asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildProfile {
    /// The asset's path relative to the project, with `/` separators, as Unity names assets
    /// (`Assets/Settings/Build Profiles/iOS.asset`).
    pub path: String,
    /// The name Unity shows.
    pub name: String,
    /// The asset's GUID, from its `.meta` file, if it has one.
    pub guid: Option<String>,
    pub build_target: UnityBuildTarget,
    /// Whether the profile makes development builds, if its platform settings say.
    pub development: bool,
    /// Whether the profile builds a dedicated server (a desktop platform's server subtarget).
    pub dedicated_server: bool,
}

#[cfg(test)]
impl BuildProfile {
    /// The development profile of `test-projects/unity6`, with the given build target number and
    /// development setting.
    pub fn for_tests(build_target: i32, development: bool) -> Self {
        Self {
            path: "Assets/Profiles/macOS Development.asset".to_string(),
            name: "macOS Development".to_string(),
            guid: Some("41ec2f6aab2e64c41ab83d56e1621811".to_string()),
            build_target: UnityBuildTarget(build_target),
            development,
            dedicated_server: false,
        }
    }
}

/// Finds the build profiles anywhere in the project's `Assets`, sorted by path ignoring case.
///
/// Folders Unity ignores (hidden ones, and those ending in `~`) are skipped; symbolic links are
/// followed, as Unity follows them. Profiles saved in binary form (Asset Serialization Mode 'Force
/// Binary') are not found. A file that cannot be read is skipped with a warning.
pub fn find_build_profiles(project: &Path) -> Vec<BuildProfile> {
    let assets = project.join("Assets");
    if !assets.is_dir() {
        return Vec::new();
    }
    WalkDir::new(&assets)
        .follow_links(true)
        .into_iter()
        .filter_entry(|e| !is_ignored_by_unity(e))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "asset"))
        .filter_map(|e| {
            let relative = e.path().strip_prefix(project).ok()?;
            read_build_profile(e.path(), relative).unwrap_or_else(|err| {
                warn_non_fatal!("Could not read {}: {err}", relative.normalized_display());
                None
            })
        })
        .sorted_by_cached_key(|p| p.path.to_lowercase())
        .collect()
}

/// Reads the build profile at `path`, or `None` if the asset is not one.
fn read_build_profile(path: &Path, relative: &Path) -> anyhow::Result<Option<BuildProfile>> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    (&mut file).take(HEADER_LEN).read_to_end(&mut bytes)?;
    let script = BUILD_PROFILE_SCRIPT.as_bytes();
    if !bytes.windows(script.len()).any(|w| w == script) {
        return Ok(None);
    }
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned());
    let mut meta = path.as_os_str().to_owned();
    meta.push(".meta");
    let guid = std::fs::read_to_string(PathBuf::from(meta))
        .ok()
        .and_then(|meta| yaml_value(&meta, "guid"));
    Ok(parse_build_profile(&text, asset_path(relative), guid))
}

/// `relative` as Unity names assets: with `/` separators on every platform.
fn asset_path(relative: &Path) -> String {
    relative.iter().map(|part| part.to_string_lossy()).join("/")
}

/// The build profile in `text`, or `None` if it has no name or build target.
fn parse_build_profile(text: &str, path: String, guid: Option<String>) -> Option<BuildProfile> {
    let name = yaml_value(text, "m_Name")?;
    let build_target = yaml_value(text, "m_BuildTarget")?.parse().ok()?;
    // In the platform's own settings, further down the file.
    let development = yaml_value(text, "m_Development").is_some_and(|value| value == "1");
    let build_target = UnityBuildTarget(build_target);
    // `StandaloneBuildSubtarget.Server`; other platforms use the number for something else.
    let desktop = build_target.platform().is_some_and(Platform::is_desktop);
    let dedicated_server = desktop && yaml_value(text, "m_Subtarget").is_some_and(|v| v == "1");
    Some(BuildProfile {
        path,
        name,
        guid,
        build_target,
        development,
        dedicated_server,
    })
}

/// Finds the profile that `value` names: an asset path (ending in `.asset` or containing a path
/// separator), relative to the project or to the current directory, or a profile name or file name
/// without `.asset`. Case is ignored.
pub fn resolve_build_profile<'a>(
    profiles: &'a [BuildProfile],
    project: &Path,
    value: &str,
) -> anyhow::Result<&'a BuildProfile> {
    let is_path = value.to_lowercase().ends_with(".asset") || value.contains(['/', '\\']);
    let matches: Vec<&BuildProfile> = if is_path {
        let path = project_relative(project, value);
        profiles
            .iter()
            .filter(|p| p.path.eq_ignore_ascii_case(&path))
            .collect()
    } else {
        profiles
            .iter()
            .filter(|p| {
                p.name.eq_ignore_ascii_case(value) || file_stem(&p.path).eq_ignore_ascii_case(value)
            })
            .collect()
    };

    match matches.as_slice() {
        [profile] => Ok(profile),
        [] if profiles.is_empty() => bail!("The project has no build profiles"),
        [] => bail!(
            "No build profile '{value}' in the project. Build profiles:\n{}",
            list(profiles.iter())
        ),
        several => bail!(
            "Several build profiles match '{value}'; give the path of one:\n{}",
            list(several.iter().copied())
        ),
    }
}

/// `value` as an asset path relative to the project, with `/` separators. A path that exists from
/// the current directory is made relative to the project; anything else is taken as relative to the
/// project already.
fn project_relative(project: &Path, value: &str) -> String {
    let from_current_dir = std::fs::canonicalize(value).ok().and_then(|path| {
        let project = std::fs::canonicalize(project).ok()?;
        path.strip_prefix(project).ok().map(Path::to_path_buf)
    });
    let path = from_current_dir.unwrap_or_else(|| PathBuf::from(value));
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".asset").unwrap_or(name)
}

fn list<'a>(profiles: impl Iterator<Item = &'a BuildProfile>) -> String {
    profiles
        .map(|p| format!("  {} ({})", p.name, p.path))
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;

    const RELEASE: &str = "Assets/Settings/Build Profiles/macOS Release.asset";
    const DEVELOPMENT: &str = "Assets/Profiles/macOS Development.asset";

    fn unity6_project() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("test-projects/unity6")
    }

    #[test]
    fn profiles_are_found_anywhere_in_assets() {
        let profiles = find_build_profiles(&unity6_project());
        assert_eq!(
            profiles,
            [
                BuildProfile {
                    path: DEVELOPMENT.to_string(),
                    name: "macOS Development".to_string(),
                    guid: Some("41ec2f6aab2e64c41ab83d56e1621811".to_string()),
                    build_target: UnityBuildTarget(2),
                    development: true,
                    dedicated_server: false,
                },
                BuildProfile {
                    path: RELEASE.to_string(),
                    name: "macOS Release".to_string(),
                    guid: Some("9c8d76ba3b8ca4559b3e2b5103ca5983".to_string()),
                    build_target: UnityBuildTarget(2),
                    development: false,
                    dedicated_server: false,
                },
            ]
        );
    }

    #[test]
    fn asset_paths_have_forward_slashes() {
        let relative: PathBuf = ["Assets", "Profiles", "iOS.asset"].iter().collect();
        assert_eq!(asset_path(&relative), "Assets/Profiles/iOS.asset");
    }

    #[test]
    fn other_assets_and_ignored_folders_are_skipped() {
        let dir = TempDir::new("build-profiles");
        let profile = std::fs::read(unity6_project().join(RELEASE)).unwrap();
        for folder in ["Assets/.hidden", "Assets/Samples~"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("p.asset"), &profile).unwrap();
        }
        std::fs::write(
            dir.path().join("Assets/Other.asset"),
            "%YAML 1.1\nMonoBehaviour:\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Assets/Binary.asset"),
            [0xff, 0xfe, 0x00, 0x01],
        )
        .unwrap();
        assert_eq!(find_build_profiles(dir.path()), []);
    }

    #[test]
    fn a_project_without_assets_has_no_profiles() {
        let dir = TempDir::new("build-profiles-empty");
        assert_eq!(find_build_profiles(dir.path()), []);
    }

    #[test]
    fn a_character_across_the_header_end_does_not_hide_a_profile() {
        // A two-byte character at bytes 1023 and 1024: the first 1024 bytes are not valid UTF-8 on
        // their own.
        let dir = TempDir::new("build-profiles-utf8");
        let profile = std::fs::read_to_string(unity6_project().join(RELEASE)).unwrap();
        let (head, tail) = profile.split_once("  m_Name:").unwrap();
        let mut bytes = head.as_bytes().to_vec();
        bytes.push(b'#');
        bytes.resize(HEADER_LEN as usize - 1, b' ');
        bytes.extend_from_slice("é\n  m_Name:".as_bytes());
        bytes.extend_from_slice(tail.as_bytes());
        std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
        std::fs::write(dir.path().join("Assets/Release.asset"), &bytes).unwrap();

        let profiles = find_build_profiles(dir.path());
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "macOS Release");
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_assets_are_skipped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("build-profiles-unreadable");
        std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
        std::fs::copy(
            unity6_project().join(RELEASE),
            dir.path().join("Assets/Release.asset"),
        )
        .unwrap();
        let locked = dir.path().join("Assets/Locked.asset");
        std::fs::write(&locked, "%YAML 1.1\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let profiles = find_build_profiles(dir.path());
        assert_eq!(profiles.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn profiles_in_linked_folders_are_found() {
        let dir = TempDir::new("build-profiles-link");
        let shared = dir.path().join("Shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::copy(unity6_project().join(RELEASE), shared.join("Release.asset")).unwrap();
        std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
        std::os::unix::fs::symlink(&shared, dir.path().join("Assets/Shared")).unwrap();

        let profiles = find_build_profiles(dir.path());
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].path, "Assets/Shared/Release.asset");
    }

    #[test]
    fn quoted_names_are_unquoted() {
        let text = "  m_Name: 'iOS: Store'\n  m_BuildTarget: 9\n";
        let profile = parse_build_profile(text, "Assets/p.asset".to_string(), None).unwrap();
        assert_eq!(profile.name, "iOS: Store");
        assert_eq!(profile.build_target, UnityBuildTarget(9));
        assert!(!profile.development);
        assert!(!profile.dedicated_server);
    }

    #[test]
    fn the_server_subtarget_of_a_desktop_platform_is_a_dedicated_server() {
        let parse = |target: i32, subtarget: i32| {
            let text =
                format!("  m_Name: P\n  m_BuildTarget: {target}\n  m_Subtarget: {subtarget}\n");
            parse_build_profile(&text, "Assets/p.asset".to_string(), None).unwrap()
        };
        // 24: StandaloneLinux64; 1: Server, 2: Player.
        assert!(parse(24, 1).dedicated_server);
        assert!(!parse(24, 2).dedicated_server);
        // 13: Android, where the subtarget is the texture compression.
        assert!(!parse(13, 1).dedicated_server);
    }

    #[test]
    fn profiles_are_resolved_by_name_file_name_or_path() {
        let project = unity6_project();
        let profiles = find_build_profiles(&project);
        for value in [
            "macOS Development",
            "macos development",
            DEVELOPMENT,
            "assets/profiles/macos development.asset",
            "./Assets/Profiles/macOS Development.asset",
        ] {
            let profile = resolve_build_profile(&profiles, &project, value).unwrap();
            assert_eq!(profile.path, DEVELOPMENT, "{value}");
        }
    }

    #[test]
    fn unknown_and_ambiguous_profiles_are_errors() {
        let project = unity6_project();
        let mut profiles = find_build_profiles(&project);

        let err = resolve_build_profile(&profiles, &project, "Android").unwrap_err();
        assert!(err.to_string().contains("macOS Release"), "{err}");

        profiles[1].name = "macOS Development".to_string();
        let err = resolve_build_profile(&profiles, &project, "macOS Development").unwrap_err();
        assert!(err.to_string().contains("Several"), "{err}");

        let err = resolve_build_profile(&[], &project, "x").unwrap_err();
        assert_eq!(err.to_string(), "The project has no build profiles");
    }
}
