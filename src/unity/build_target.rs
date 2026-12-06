//! Unity's `UnityEditor.BuildTarget` values, as stored in project files.

use std::fmt::{self, Display, Formatter};

use crate::cli_platform::Platform;

/// A `UnityEditor.BuildTarget` value, as build profiles and `Library/EditorUserBuildSettings.asset`
/// store it: a number. Values ucom does not know are kept and shown as numbers.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct UnityBuildTarget(pub i32);

/// The build targets ucom knows: number, Unity's name, and ucom's platform if it has one.
const BUILD_TARGETS: &[(i32, &str, Option<Platform>)] = &[
    (2, "StandaloneOSX", Some(Platform::MacOs)),
    (5, "StandaloneWindows", Some(Platform::Win32)),
    (9, "iOS", Some(Platform::Ios)),
    (13, "Android", Some(Platform::Android)),
    (19, "StandaloneWindows64", Some(Platform::Win64)),
    (20, "WebGL", Some(Platform::WebGl)),
    (21, "WSAPlayer", Some(Platform::WindowsStore)),
    (24, "StandaloneLinux64", Some(Platform::Linux64)),
    (31, "PS4", None),
    (33, "XboxOne", None),
    (37, "tvOS", Some(Platform::TvOs)),
    (38, "Switch", None),
    (41, "LinuxHeadlessSimulation", None),
    (42, "GameCoreXboxSeries", None),
    (43, "GameCoreXboxOne", None),
    (44, "PS5", None),
    (45, "EmbeddedLinux", None),
    (46, "QNX", None),
    (47, "VisionOS", None),
];

impl UnityBuildTarget {
    fn known(self) -> Option<&'static (i32, &'static str, Option<Platform>)> {
        BUILD_TARGETS.iter().find(|(number, ..)| *number == self.0)
    }

    /// Unity's name for the build target, if ucom knows it.
    pub fn name(self) -> Option<&'static str> {
        self.known().map(|&(_, name, _)| name)
    }

    /// The platform as ucom's command line names it, if it has one.
    pub fn platform(self) -> Option<Platform> {
        self.known().and_then(|&(.., platform)| platform)
    }

    /// The platform's name on ucom's command line (`macos`), or Unity's name (or number) for a
    /// build target ucom has no platform for.
    pub fn short_name(self) -> String {
        self.platform()
            .map_or_else(|| self.to_string(), Platform::cli_name)
    }
}

impl Display for UnityBuildTarget {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "BuildTarget {}", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::ValueEnum;

    use super::*;

    #[test]
    fn every_buildable_platform_has_its_build_target() {
        for &platform in Platform::value_variants() {
            let Some(script_target) = platform.build_script_target() else {
                continue;
            };
            let found = BUILD_TARGETS
                .iter()
                .map(|&(number, ..)| UnityBuildTarget(number))
                .find(|target| target.platform() == Some(platform))
                .unwrap_or_else(|| panic!("no build target for {platform:?}"));
            assert_eq!(found.name(), Some(script_target.as_ref()), "{platform:?}");
        }
    }

    #[test]
    fn unknown_build_targets_show_their_number() {
        assert_eq!(UnityBuildTarget(2).to_string(), "StandaloneOSX");
        assert_eq!(UnityBuildTarget(999).to_string(), "BuildTarget 999");
        assert_eq!(UnityBuildTarget(999).platform(), None);
        assert_eq!(UnityBuildTarget(999).short_name(), "BuildTarget 999");
        assert_eq!(UnityBuildTarget(44).short_name(), "PS5");
        assert_eq!(UnityBuildTarget(2).short_name(), "macos");
    }
}
