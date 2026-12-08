//! What an installed editor can build for: the platform modules Unity Hub installed with it,
//! and the editor's processor architecture.

use std::fmt::{self, Display, Formatter};
use std::fs;
use std::path::Path;

use itertools::Itertools;
use serde::Deserialize;

use anyhow::bail;

use crate::cli_platform::Platform;
use crate::unity::Version;
use crate::unity::build_profile::BuildProfile;

/// The platforms an installed editor can build for and the processor it runs on.
pub struct EditorModules {
    /// The platforms, sorted by name without regard to case. Includes the platform the editor
    /// runs on, which comes with the editor.
    pub platforms: Vec<PlatformSupport>,
    /// The editor's processor architecture as Unity Hub names it, such as `Intel`, when it is
    /// not the one ucom runs on, as for an Intel editor under Rosetta on Apple silicon.
    pub foreign_architecture: Option<&'static str>,
}

/// A platform an editor can build for, with the scripting backends it can use for the platforms
/// where they are separate modules.
#[derive(Debug, PartialEq, Eq)]
pub struct PlatformSupport {
    /// The name as Unity Hub shows it, such as `Android` or `Web`.
    pub name: String,
    /// The installed backends of a desktop platform, where Mono and IL2CPP are separate
    /// modules; empty for the others, which come with the backends they can use.
    pub backends: Vec<Backend>,
}

/// A scripting backend that is a module of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Backend {
    Mono,
    Il2Cpp,
}

impl Display for Backend {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Mono => "Mono",
            Self::Il2Cpp => "IL2CPP",
        })
    }
}

impl Display for PlatformSupport {
    /// The name, then the backends in brackets, such as `macOS (Mono, IL2CPP)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if !self.backends.is_empty() {
            write!(f, " ({})", self.backends.iter().format(", "))?;
        }
        Ok(())
    }
}

impl EditorModules {
    /// Reads what the editor in `editor_dir` (the folder of one version) can build for: the
    /// modules Unity Hub's `modules.json` marks as installed, and the player folders in
    /// `PlaybackEngines`, which also cover an editor or module Hub did not install.
    pub fn read(editor_dir: &Path) -> Self {
        let mut installed = read_hub_modules(editor_dir)
            .map(|modules| hub_platforms(&modules))
            .unwrap_or_default();
        installed.extend(playback_engine_platforms(editor_dir));
        Self {
            platforms: merge_with_host(installed),
            foreign_architecture: read_architecture(editor_dir),
        }
    }

    /// Whether the editor can build for `platform`: its platform module is installed. Whether it
    /// has the scripting backend a build uses is left to Unity, which says so itself.
    pub fn can_build(&self, platform: Platform) -> bool {
        let name = hub_name(platform);
        self.platforms.iter().any(|p| p.name == name)
    }
}

/// Returns an error if the editor of `version` does not have the module for `platform`, before
/// Unity starts with it: Unity would otherwise fall back to the editor's own platform, or fail a
/// player build, without saying why. `action` is what was asked, such as `build for`. Nothing is
/// refused if the editor is not in the editor directory, which leaves nothing to read, or for a
/// dedicated server build profile, whose server module ucom does not count as the platform's.
pub fn ensure_platform_installed(
    version: Version,
    platform: Platform,
    profile: Option<&BuildProfile>,
    action: &str,
) -> anyhow::Result<()> {
    if profile.is_some_and(|p| p.dedicated_server) {
        return Ok(());
    }
    let Some(editor_dir) = version.editor_dir().ok().filter(|d| d.is_dir()) else {
        return Ok(());
    };
    if EditorModules::read(&editor_dir).can_build(platform) {
        return Ok(());
    }
    let profile = profile
        .map(|p| format!(" (build profile '{}')", p.name))
        .unwrap_or_default();
    let solution = match module_to_add(&editor_dir, platform) {
        Some(id) => format!("Add it with: ucom install {version} --module {id}"),
        None => "Add it in Unity Hub.".to_owned(),
    };
    bail!(
        "Unity {version} cannot {action} {}{profile}: the {} Build Support module is not \
         installed. {solution}",
        hub_name(platform),
        module_name(platform)
    )
}

/// The id of the module that Unity Hub can add to the editor in `editor_dir` so that it can build
/// for `platform`: for a desktop platform the one with the Mono backend.
fn module_to_add(editor_dir: &Path, platform: Platform) -> Option<String> {
    let known = known_platform(platform);
    let id = if known.desktop() {
        format!("{}-mono", known.module)
    } else {
        known.module.to_owned()
    };
    read_hub_modules(editor_dir)?
        .iter()
        .any(|m| m.id == id && !m.selected)
        .then_some(id)
}

/// A module that Unity Hub can add to an editor.
#[derive(Debug, PartialEq, Eq)]
pub struct AvailableModule {
    pub id: String,
    /// The name as Unity Hub shows it, such as `Android Build Support`.
    pub name: String,
    pub installed: bool,
    /// Whether to list it: a platform, or a missing part of an installed one, such as the Android
    /// SDK. Not for example a language pack.
    pub listed: bool,
    /// The sizes in bytes, with the modules that are part of it: for an installed module, those
    /// that are installed too.
    pub download_size: u64,
    pub installed_size: u64,
}

impl AvailableModule {
    /// The name without `Build Support`, such as `Mac (IL2CPP)`.
    pub fn short_name(&self) -> String {
        self.name.replace(" Build Support", "")
    }
}

/// The modules of the editor in `editor_dir`. `None` if Unity Hub did not install the editor, and
/// cannot add modules to it.
pub fn hub_modules(editor_dir: &Path) -> Option<Vec<AvailableModule>> {
    let modules = read_hub_modules(editor_dir)?;
    let available = modules
        .iter()
        .map(|module| {
            let total = |size: fn(&HubModule) -> Option<u64>| {
                modules
                    .iter()
                    .filter(|m| m.is_in(module, &modules) && (m.selected || !module.selected))
                    .filter_map(size)
                    .sum()
            };
            let is_missing_part = || {
                module.visible
                    && !module.selected
                    && module.parent(&modules).is_some_and(|p| p.selected)
            };
            AvailableModule {
                id: module.id.clone(),
                name: module.name.clone(),
                installed: module.selected,
                listed: module.category == "Platforms"
                    && (module.is_top_level() || is_missing_part()),
                download_size: total(|m| m.download_size.as_ref()?.as_u64()),
                installed_size: total(|m| m.installed_size.as_ref()?.as_u64()),
            }
        })
        .collect();
    Some(available)
}

/// The platform's name in the name of the module `platform` builds with (`Mac` in `Mac Build
/// Support`).
pub fn module_name(platform: Platform) -> &'static str {
    known_platform(platform).module_name
}

/// The name Unity Hub shows for the module `platform` builds with, such as `Web` for `webgl`.
pub fn hub_name(platform: Platform) -> &'static str {
    known_platform(platform).name
}

/// A platform, and the backend if the module adds one.
type ModulePlatform = (String, Option<Backend>);

/// A platform ucom knows by its Unity Hub module and its player folder.
struct KnownPlatform {
    /// The module id; for a desktop platform, the start of its backend modules' ids, such as
    /// `mac` for `mac-mono` and `mac-il2cpp`.
    module: &'static str,
    /// The player folder in `PlaybackEngines`.
    engine: &'static str,
    /// The name as Unity Hub shows it.
    name: &'static str,
    /// The platform's name in the module's name (`Mac` in `Mac Build Support`).
    module_name: &'static str,
    /// ucom's platforms that build with the module.
    platforms: &'static [Platform],
}

impl KnownPlatform {
    /// Whether Mono and IL2CPP are separate modules.
    fn desktop(&self) -> bool {
        self.platforms.iter().any(|p| p.is_desktop())
    }
}

const KNOWN_PLATFORMS: [KnownPlatform; 9] = [
    KnownPlatform {
        module: "android",
        engine: "AndroidPlayer",
        name: "Android",
        module_name: "Android",
        platforms: &[Platform::Android],
    },
    KnownPlatform {
        module: "ios",
        engine: "iOSSupport",
        name: "iOS",
        module_name: "iOS",
        platforms: &[Platform::Ios],
    },
    KnownPlatform {
        module: "appletv",
        engine: "AppleTVSupport",
        name: "tvOS",
        module_name: "tvOS",
        platforms: &[Platform::TvOs],
    },
    KnownPlatform {
        module: "visionos",
        engine: "VisionOSPlayer",
        name: "visionOS",
        module_name: "visionOS",
        platforms: &[],
    },
    KnownPlatform {
        module: "webgl",
        engine: "WebGLSupport",
        name: "Web",
        module_name: "Web",
        platforms: &[Platform::WebGl],
    },
    KnownPlatform {
        module: "universal-windows-platform",
        engine: "MetroSupport",
        name: "UWP",
        module_name: "Universal Windows Platform",
        platforms: &[Platform::WindowsStore],
    },
    KnownPlatform {
        module: "windows",
        engine: "WindowsStandaloneSupport",
        name: "Windows",
        module_name: "Windows",
        platforms: &[Platform::Win32, Platform::Win64],
    },
    KnownPlatform {
        module: "mac",
        engine: "MacStandaloneSupport",
        name: "macOS",
        module_name: "Mac",
        platforms: &[Platform::MacOs],
    },
    KnownPlatform {
        module: "linux",
        engine: "LinuxStandaloneSupport",
        name: "Linux",
        module_name: "Linux",
        platforms: &[Platform::Linux64],
    },
];

/// The module that ucom's `platform` builds with; for `Standalone`, the one of the platform the
/// editor runs on.
fn known_platform(platform: Platform) -> &'static KnownPlatform {
    let host = || KNOWN_PLATFORMS.iter().find(|p| p.name == HOST_PLATFORM);
    KNOWN_PLATFORMS
        .iter()
        .find(|p| p.platforms.contains(&platform))
        .or_else(host)
        .expect("the host platform is a known platform")
}

/// The backend in a module id or player variation name, such as `mac-il2cpp`.
fn backend_in(name: &str) -> Option<Backend> {
    if name.contains("il2cpp") {
        Some(Backend::Il2Cpp)
    } else if name.contains("mono") {
        Some(Backend::Mono)
    } else {
        None
    }
}

/// A module in Unity Hub's `modules.json`, as far as ucom reads it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubModule {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    category: String,
    /// Set by Unity Hub for the modules that are installed.
    #[serde(default)]
    selected: bool,
    /// The module this one is part of, such as Android for the Android SDK.
    #[serde(default)]
    parent: Option<String>,
    /// Whether Unity Hub shows it.
    #[serde(default = "default_visible")]
    visible: bool,
    /// The sizes in bytes. Any JSON value, so that an unexpected one does not fail the rest.
    #[serde(default)]
    download_size: Option<serde_json::Value>,
    #[serde(default)]
    installed_size: Option<serde_json::Value>,
}

const fn default_visible() -> bool {
    true
}

impl HubModule {
    /// Whether it is not part of another module.
    fn is_top_level(&self) -> bool {
        self.parent.as_deref().is_none_or(str::is_empty)
    }

    /// The one of `modules` that it is part of.
    fn parent<'a>(&self, modules: &'a [Self]) -> Option<&'a Self> {
        modules.iter().find(|m| self.parent.as_ref() == Some(&m.id))
    }

    /// Whether it is `module` or part of it, also by way of another of the `modules`, as the Android
    /// NDK is of Android by way of the SDK tools.
    fn is_in(&self, module: &Self, modules: &[Self]) -> bool {
        // At most as many steps as there are modules, in case they go round in circles.
        std::iter::successors(Some(self), |m| m.parent(modules))
            .take(modules.len())
            .any(|m| m.id == module.id)
    }
}

fn read_hub_modules(editor_dir: &Path) -> Option<Vec<HubModule>> {
    let json = fs::read_to_string(editor_dir.join("modules.json")).ok()?;
    serde_json::from_str(&json).ok()
}

/// The platforms of the installed top-level platform modules. Dedicated server modules are left
/// out: they build servers, not players.
fn hub_platforms(modules: &[HubModule]) -> Vec<ModulePlatform> {
    modules
        .iter()
        .filter(|m| m.selected && m.is_top_level())
        .filter(|m| !m.id.ends_with("-server"))
        .filter_map(|m| match platform_of_module(&m.id) {
            Some(platform) => Some((platform.name.to_owned(), backend_in(&m.id))),
            // A platform module ucom does not know: its name without "Build Support".
            None if m.category == "Platforms" => Some((short_module_name(&m.name), None)),
            None => None,
        })
        .collect()
}

/// The platform of a module id.
fn platform_of_module(id: &str) -> Option<&'static KnownPlatform> {
    KNOWN_PLATFORMS.iter().find(|p| {
        if p.desktop() {
            id.strip_prefix(p.module)
                .is_some_and(|rest| rest.starts_with('-'))
        } else {
            id == p.module
        }
    })
}

/// A module name without " Build Support" and what follows, such as the scripting backend.
fn short_module_name(name: &str) -> String {
    name.split_once(" Build Support")
        .map_or(name, |(platform, _)| platform)
        .trim()
        .to_owned()
}

/// The platforms of the player folders in the editor's `PlaybackEngines` folders. A desktop
/// platform counts once it has a player for a backend: its folder can also hold only dedicated
/// server players.
fn playback_engine_platforms(editor_dir: &Path) -> Vec<ModulePlatform> {
    const ENGINE_DIRS: [&str; 3] = [
        "PlaybackEngines",
        "Unity.app/Contents/PlaybackEngines",
        "Editor/Data/PlaybackEngines",
    ];
    let mut platforms = Vec::new();
    let engines = ENGINE_DIRS
        .iter()
        .filter_map(|dir| fs::read_dir(editor_dir.join(dir)).ok())
        .flatten()
        .flatten();
    for engine in engines {
        let dir_name = engine.file_name();
        let Some(platform) = KNOWN_PLATFORMS.iter().find(|p| dir_name == p.engine) else {
            continue;
        };
        if !platform.desktop() {
            platforms.push((platform.name.to_owned(), None));
            continue;
        }
        platforms.extend(
            variation_backends(&engine.path()).map(|b| (platform.name.to_owned(), Some(b))),
        );
    }
    platforms
}

/// The backends of the players in a desktop player folder, from the names of its `Variations`
/// folders, leaving out dedicated server players.
fn variation_backends(engine: &Path) -> impl Iterator<Item = Backend> {
    fs::read_dir(engine.join("Variations"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|variation| {
            let name = variation.file_name().to_string_lossy().to_lowercase();
            if name.contains("server") {
                None
            } else {
                backend_in(&name)
            }
        })
}

/// The platform the editor runs on, which comes with the editor and its Mono backend. It is listed
/// without checking its player folder; a broken install is not detected here.
const HOST_PLATFORM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "windows") {
    "Windows"
} else {
    "Linux"
};

/// Adds the platform the editor runs on, and merges the modules of each platform into one
/// entry, sorted by name without regard to case.
fn merge_with_host(mut platforms: Vec<ModulePlatform>) -> Vec<PlatformSupport> {
    platforms.push((HOST_PLATFORM.to_owned(), Some(Backend::Mono)));
    platforms
        .into_iter()
        .into_group_map()
        .into_iter()
        .map(|(name, backends)| PlatformSupport {
            name,
            backends: backends.into_iter().flatten().sorted().dedup().collect(),
        })
        .sorted_by_cached_key(|p| p.name.to_lowercase())
        .collect()
}

/// The part of Unity Hub's `metadata.hub.json` that ucom reads.
#[derive(Deserialize)]
struct HubMetadata {
    architecture: Option<String>,
}

/// The editor's architecture from Unity Hub's metadata, if it is not the one ucom runs on.
fn read_architecture(editor_dir: &Path) -> Option<&'static str> {
    let json = fs::read_to_string(editor_dir.join("metadata.hub.json")).ok()?;
    let metadata: HubMetadata = serde_json::from_str(&json).ok()?;
    foreign_architecture(metadata.architecture.as_deref()?, std::env::consts::ARCH)
}

/// The name of `architecture` (as Unity Hub writes it) if it is not `host` (as Rust names it).
fn foreign_architecture(architecture: &str, host: &str) -> Option<&'static str> {
    let (name, rust_name) = match architecture {
        "x86_64" => ("Intel", "x86_64"),
        "arm64" => ("Arm", "aarch64"),
        _ => return None,
    };
    (rust_name != host).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;

    /// The platforms of the editor in `editor_dir` as text, without the host platform, which
    /// depends on the computer the tests run on.
    fn platforms(editor_dir: &Path) -> Vec<String> {
        EditorModules::read(editor_dir)
            .platforms
            .iter()
            .filter(|p| p.name != HOST_PLATFORM)
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn hub_modules_give_one_entry_per_platform_with_its_backends() {
        let dir = TempDir::new("hub-modules");
        fs::write(
            dir.path().join("modules.json"),
            r#"[
                {"id": "android", "name": "Android Build Support", "category": "Platforms", "selected": true},
                {"id": "android-open-jdk", "name": "OpenJDK", "category": "Platforms", "selected": true, "parent": "android"},
                {"id": "ios", "name": "iOS Build Support", "category": "Platforms", "selected": false},
                {"id": "webgl", "name": "Web Build Support", "category": "Platforms", "selected": true},
                {"id": "unknown-il2cpp", "name": "NewOS Build Support (IL2CPP)", "category": "Platforms", "selected": true},
                {"id": "linux-il2cpp", "name": "Linux Build Support (IL2CPP)", "category": "Platforms", "selected": true},
                {"id": "linux-mono", "name": "Linux Build Support (Mono)", "category": "Platforms", "selected": true},
                {"id": "windows-il2cpp", "name": "Windows Build Support (IL2CPP)", "category": "Platforms", "selected": true},
                {"id": "windows-server", "name": "Windows Dedicated Server Build Support", "category": "Platforms", "selected": true},
                {"id": "mac-server", "name": "Mac Dedicated Server Build Support", "category": "Platforms", "selected": true},
                {"id": "documentation", "name": "Documentation", "category": "Documentation", "selected": true}
            ]"#,
        )
        .unwrap();

        let mut expected = vec![
            "Android",
            "Linux (Mono, IL2CPP)",
            "NewOS",
            "Web",
            "Windows (IL2CPP)",
        ];
        // The host platform's entry is left out, also when a module adds to it.
        expected.retain(|p| !p.starts_with(HOST_PLATFORM));
        assert_eq!(platforms(dir.path()), expected);
    }

    #[test]
    fn the_host_platform_comes_with_mono() {
        let dir = TempDir::new("no-modules");
        let modules = EditorModules::read(dir.path());
        assert_eq!(
            modules.platforms,
            [PlatformSupport {
                name: HOST_PLATFORM.to_owned(),
                backends: vec![Backend::Mono],
            }]
        );
    }

    #[test]
    fn the_player_folders_add_to_the_hub_modules() {
        let dir = TempDir::new("playback-engines");
        fs::write(
            dir.path().join("modules.json"),
            r#"[{"id": "webgl", "name": "Web Build Support", "category": "Platforms", "selected": true}]"#,
        )
        .unwrap();
        let engines = dir.path().join("PlaybackEngines");
        for engine in [
            "AndroidPlayer/Variations/il2cpp",
            "iOSSupport",
            "LinuxStandaloneSupport/Variations/linux64_player_development_il2cpp",
            "WindowsStandaloneSupport/Variations/win64_server_development_mono",
            "SomethingElse",
        ] {
            fs::create_dir_all(engines.join(engine)).unwrap();
        }

        // Windows has only a dedicated server player, so it is not listed.
        let mut expected = vec!["Android", "iOS", "Linux (IL2CPP)", "Web"];
        expected.retain(|p| !p.starts_with(HOST_PLATFORM));
        assert_eq!(platforms(dir.path()), expected);
    }

    #[test]
    fn building_needs_the_platform_module() {
        let dir = TempDir::new("can-build");
        let engines = dir.path().join("PlaybackEngines");
        fs::create_dir_all(engines.join("WebGLSupport")).unwrap();
        fs::create_dir_all(
            engines.join("WindowsStandaloneSupport/Variations/win64_server_development_mono"),
        )
        .unwrap();
        let modules = EditorModules::read(dir.path());

        assert!(modules.can_build(Platform::WebGl));
        assert!(!modules.can_build(Platform::Android));
        // The platform the editor runs on comes with it.
        assert!(modules.can_build(Platform::Standalone));
        if HOST_PLATFORM != "Windows" {
            // A dedicated server player does not build players.
            assert!(!modules.can_build(Platform::Win64));
        }
    }

    #[test]
    fn a_missing_module_can_be_added_if_hub_has_it() {
        let dir = TempDir::new("module-to-add");
        assert_eq!(hub_modules(dir.path()), None);
        assert_eq!(module_to_add(dir.path(), Platform::WebGl), None);

        fs::write(
            dir.path().join("modules.json"),
            r#"[{"id":"webgl","selected":false,"parent":""},
                {"id":"android","selected":true},
                {"id":"windows-mono","selected":false}]"#,
        )
        .unwrap();
        let add = |platform| module_to_add(dir.path(), platform);
        assert_eq!(add(Platform::WebGl).as_deref(), Some("webgl"));
        assert_eq!(add(Platform::Win64).as_deref(), Some("windows-mono"));
        assert_eq!(add(Platform::Android), None);
        assert_eq!(add(Platform::Ios), None);
    }

    #[test]
    fn modules_are_listed_with_the_size_of_their_parts() {
        let read = |android: bool, sdk: bool| {
            let dir = TempDir::new("module-parts");
            let json = format!(
                r#"[{{"id":"android","name":"Android Build Support","selected":{android},
                     "category":"Platforms","downloadSize":100,"installedSize":1000}},
                    {{"id":"sdk","selected":{sdk},"category":"Platforms","parent":"android",
                     "downloadSize":20,"installedSize":200}},
                    {{"id":"ndk","selected":{sdk},"category":"Platforms","parent":"sdk",
                     "visible":false,"downloadSize":3,"installedSize":null}},
                    {{"id":"language-ja","selected":false,"category":"Language packs"}}]"#
            );
            fs::write(dir.path().join("modules.json"), json).unwrap();
            hub_modules(dir.path()).unwrap()
        };
        let listed = |modules: &[AvailableModule]| {
            let listed = modules.iter().filter(|m| m.listed);
            listed
                .map(|m| (m.id.clone(), m.download_size))
                .collect_vec()
        };
        let entry = |id: &str, size| (id.to_owned(), size);

        let modules = read(false, false);
        assert_eq!(listed(&modules), [entry("android", 123)]);
        assert_eq!(modules[0].installed_size, 1200);
        assert_eq!(modules[0].short_name(), "Android");
        assert_eq!(listed(&read(true, true)), [entry("android", 123)]);
        // A missing part does not count, and can be added.
        assert_eq!(
            listed(&read(true, false)),
            [entry("android", 100), entry("sdk", 23)]
        );
    }

    #[test]
    fn every_platform_but_standalone_has_its_own_module() {
        use clap::ValueEnum;

        for &platform in Platform::value_variants() {
            let own = KNOWN_PLATFORMS
                .iter()
                .any(|p| p.platforms.contains(&platform));
            assert_eq!(own, platform != Platform::Standalone, "{platform:?}");
        }
        assert_eq!(hub_name(Platform::Standalone), HOST_PLATFORM);
        assert_eq!(module_name(Platform::MacOs), "Mac");
        assert_eq!(module_name(Platform::WebGl), "Web");
    }

    #[test]
    fn only_a_foreign_architecture_is_named() {
        assert_eq!(foreign_architecture("x86_64", "aarch64"), Some("Intel"));
        assert_eq!(foreign_architecture("arm64", "aarch64"), None);
        assert_eq!(foreign_architecture("arm64", "x86_64"), Some("Arm"));
        assert_eq!(foreign_architecture("riscv", "x86_64"), None);
    }
}
