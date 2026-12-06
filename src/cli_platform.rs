//! The platforms ucom opens, builds and tests for, with what Unity calls them.

use std::fmt::{self, Display, Formatter};

use clap::ValueEnum;
use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};

use crate::cli_build::BuildScriptTarget;

/// A Unity platform, as given on the command line (`-t`, `build <PLATFORM>`, `test <PLATFORM>`).
#[derive(Debug, Copy, Clone, PartialEq, Eq, ValueEnum)]
pub enum Platform {
    /// Generic standalone target (the editor picks the platform it runs on).
    Standalone,
    /// Standalone Windows 32-bit.
    #[value(name = "win32")]
    Win32,
    /// Standalone Windows 64-bit.
    #[value(name = "win64")]
    Win64,
    /// Standalone macOS (Universal Binary).
    #[value(name = "macos")]
    MacOs,
    /// Standalone Linux 64-bit.
    #[value(name = "linux64")]
    Linux64,
    /// Apple iOS.
    #[value(name = "ios")]
    Ios,
    /// Google Android.
    #[value(name = "android")]
    Android,
    /// WebGL.
    #[value(name = "webgl")]
    WebGl,
    /// Universal Windows Platform.
    #[value(name = "winstore")]
    WindowsStore,
    /// Apple tvOS.
    #[value(name = "tvos")]
    TvOs,
}

impl Platform {
    /// Unity's name for the platform: the value of `-buildTarget`, also used in the default build
    /// directory and log file names.
    pub const fn build_target_name(self) -> &'static str {
        match self {
            Self::Standalone => "Standalone",
            Self::Win32 => "Win",
            Self::Win64 => "Win64",
            Self::MacOs => "OSXUniversal",
            Self::Linux64 => "Linux64",
            Self::Ios => "iOS",
            Self::Android => "Android",
            Self::WebGl => "WebGL",
            Self::WindowsStore => "WindowsStoreApps",
            Self::TvOs => "tvOS",
        }
    }

    /// Whether the platform is a desktop one: Windows, macOS or Linux.
    pub const fn is_desktop(self) -> bool {
        matches!(
            self,
            Self::Win32 | Self::Win64 | Self::MacOs | Self::Linux64
        )
    }

    /// The platform's name on ucom's command line (`macos`).
    pub fn cli_name(self) -> String {
        self.to_possible_value()
            .map_or_else(|| self.to_string(), |v| v.get_name().to_string())
    }

    /// The `UnityEditor.BuildTarget` ucom's build script builds for, or `None` if ucom cannot
    /// build for this platform.
    pub const fn build_script_target(self) -> Option<BuildScriptTarget> {
        match self {
            Self::Win32 => Some(BuildScriptTarget::StandaloneWindows),
            Self::Win64 => Some(BuildScriptTarget::StandaloneWindows64),
            Self::MacOs => Some(BuildScriptTarget::StandaloneOSX),
            Self::Linux64 => Some(BuildScriptTarget::StandaloneLinux64),
            Self::Ios => Some(BuildScriptTarget::iOS),
            Self::Android => Some(BuildScriptTarget::Android),
            Self::WebGl => Some(BuildScriptTarget::WebGL),
            Self::Standalone | Self::WindowsStore | Self::TvOs => None,
        }
    }

    /// The Unity Test Framework's `-testPlatform` value for tests in a player, or `None` if ucom
    /// cannot run tests on this platform.
    pub const fn test_platform(self) -> Option<&'static str> {
        match self {
            Self::Win32 => Some("StandaloneWindows"),
            Self::Win64 => Some("StandaloneWindows64"),
            Self::MacOs => Some("StandaloneOSX"),
            Self::Linux64 => Some("StandaloneLinux64"),
            Self::Ios => Some("iOS"),
            Self::Android => Some("Android"),
            Self::WebGl => Some("WebGL"),
            Self::Standalone | Self::WindowsStore | Self::TvOs => None,
        }
    }

    /// A parser for `build <PLATFORM>` that accepts, and lists in the help, only the platforms
    /// ucom can build for.
    pub fn buildable() -> impl TypedValueParser<Value = Self> {
        let values = Self::possible_values(|p| p.build_script_target().is_some(), Self::build_help);
        PossibleValuesParser::new(values).try_map(|name| Self::from_str(&name, true))
    }

    /// The help for a platform in `build`, where it differs from the general one.
    const fn build_help(self) -> Option<&'static str> {
        match self {
            Self::Ios => Some("Apple iOS (generates an Xcode project)"),
            Self::Android => Some("Google Android (generates an APK/AAB or a Gradle project)"),
            _ => None,
        }
    }

    /// The help for a platform in `test`: what running tests there means.
    const fn test_help(self) -> Option<&'static str> {
        match self {
            Self::Win32 => Some("Run tests in a standalone player for Windows 32-bit"),
            Self::Win64 => Some("Run tests in a standalone player for Windows 64-bit"),
            Self::MacOs => Some("Run tests in a standalone player for macOS"),
            Self::Linux64 => Some("Run tests in a standalone player for Linux 64-bit"),
            Self::Ios => {
                Some("Run tests on an iOS device or simulator (requires additional setup)")
            }
            Self::Android => {
                Some("Run tests on an Android device or emulator (requires additional setup)")
            }
            Self::WebGl => Some("Run tests in a WebGL player"),
            Self::Standalone | Self::WindowsStore | Self::TvOs => None,
        }
    }

    /// The command-line values of the platforms that `keep` accepts, with `help` replacing the
    /// general help where it gives one.
    fn possible_values(
        keep: fn(Self) -> bool,
        help: fn(Self) -> Option<&'static str>,
    ) -> impl Iterator<Item = PossibleValue> {
        Self::value_variants()
            .iter()
            .filter(move |&&p| keep(p))
            .filter_map(move |&p| {
                let value = p.to_possible_value()?;
                Some(match help(p) {
                    Some(text) => value.help(text),
                    None => value,
                })
            })
    }
}

impl Display for Platform {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.build_target_name())
    }
}

impl AsRef<str> for Platform {
    fn as_ref(&self) -> &str {
        self.build_target_name()
    }
}

/// Where `ucom test` runs the tests: in the editor, or in a player built for a platform.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum TestTarget {
    EditMode,
    PlayMode,
    Player(TestPlayer),
}

/// A platform that supports tests in a player. Only `TestPlayer::new` creates one, so its
/// `-testPlatform` name is always known.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct TestPlayer {
    platform: Platform,
    test_platform: &'static str,
}

impl TestPlayer {
    /// The player for `platform`, or `None` if ucom cannot run tests on it.
    pub const fn new(platform: Platform) -> Option<Self> {
        match platform.test_platform() {
            Some(test_platform) => Some(Self {
                platform,
                test_platform,
            }),
            None => None,
        }
    }

    pub const fn platform(self) -> Platform {
        self.platform
    }
}

impl TestTarget {
    /// A parser for `test <PLATFORM>`: `editmode`, `playmode` and the platforms that support tests.
    pub fn parser() -> impl TypedValueParser<Value = Self> {
        let modes = [
            PossibleValue::new("editmode").help("Run tests directly within the Unity editor"),
            PossibleValue::new("playmode").help("Run tests in Play Mode within the Unity editor"),
        ];
        let players =
            Platform::possible_values(|p| p.test_platform().is_some(), Platform::test_help);
        PossibleValuesParser::new(modes.into_iter().chain(players)).try_map(|name| {
            match name.to_ascii_lowercase().as_str() {
                "editmode" => Ok(Self::EditMode),
                "playmode" => Ok(Self::PlayMode),
                platform => Platform::from_str(platform, true)
                    .ok()
                    .and_then(TestPlayer::new)
                    .map(Self::Player)
                    .ok_or_else(|| format!("ucom cannot run tests on '{platform}'")),
            }
        })
    }

    /// The Unity Test Framework's `-testPlatform` value.
    pub const fn test_platform(self) -> &'static str {
        match self {
            Self::EditMode => "EditMode",
            Self::PlayMode => "PlayMode",
            Self::Player(player) => player.test_platform,
        }
    }

    /// The build target the editor uses for the tests unless `--target` is given.
    pub const fn default_build_target(self) -> Platform {
        match self {
            Self::EditMode | Self::PlayMode => Platform::Standalone,
            Self::Player(player) => player.platform(),
        }
    }
}

impl Display for TestTarget {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.test_platform())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_platforms_with_tests_make_a_test_player() {
        assert!(TestPlayer::new(Platform::Android).is_some());
        assert!(TestPlayer::new(Platform::TvOs).is_none());
        assert!(TestPlayer::new(Platform::Standalone).is_none());
    }

    #[test]
    fn every_buildable_platform_supports_tests() {
        for &platform in Platform::value_variants() {
            assert_eq!(
                platform.build_script_target().is_some(),
                platform.test_platform().is_some(),
                "{platform:?}"
            );
        }
    }
}
