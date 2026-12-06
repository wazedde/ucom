//! The project's active build target and build profile, from
//! `Library/EditorUserBuildSettings.asset`.

use std::path::Path;

use anyhow::{Context, anyhow};

use crate::unity::build_profile::BuildProfile;
use crate::unity::build_target::UnityBuildTarget;
use crate::unity::serialized_file::{SerializedFile, Unsupported, Value};

/// Where Unity keeps the editor's build settings, relative to the project.
pub const EDITOR_USER_BUILD_SETTINGS: &str = "Library/EditorUserBuildSettings.asset";

/// The class id of `EditorUserBuildSettings`.
const EDITOR_USER_BUILD_SETTINGS_CLASS: i32 = 1051;

/// The build target and build profile the project was last left with, as Unity saved them.
#[derive(Debug, PartialEq, Eq)]
pub struct ActiveBuildSettings {
    pub build_target: UnityBuildTarget,
    /// The GUID of the active build profile asset (as in its `.meta` file), or `None` if the
    /// project uses the build target without a profile (always before Unity 6).
    pub build_profile: Option<String>,
}

impl ActiveBuildSettings {
    /// Reads the settings of `project`, or `None` if they are not known: Unity has not saved them
    /// yet, or saved them in a form ucom does not read (before Unity 5.5).
    pub fn read(project: &Path) -> anyhow::Result<Option<Self>> {
        let data = match std::fs::read(project.join(EDITOR_USER_BUILD_SETTINGS)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            data => data,
        };
        match data
            .map_err(anyhow::Error::from)
            .and_then(|data| Self::parse(&data))
        {
            Ok(settings) => Ok(Some(settings)),
            Err(err) if err.is::<Unsupported>() => Ok(None),
            Err(err) => Err(err.context(format!("Could not read {EDITOR_USER_BUILD_SETTINGS}"))),
        }
    }

    /// The active build profile among `profiles`, if there is one and it is among them.
    pub fn active_profile<'a>(&self, profiles: &'a [BuildProfile]) -> Option<&'a BuildProfile> {
        let guid = self.build_profile.as_deref()?;
        profiles.iter().find(|p| p.guid.as_deref() == Some(guid))
    }

    fn parse(data: &[u8]) -> anyhow::Result<Self> {
        let file = SerializedFile::parse(data)?;
        let settings = file
            .object(EDITOR_USER_BUILD_SETTINGS_CLASS)
            .context("no EditorUserBuildSettings in the file")?;

        let build_target = match settings.field("m_ActiveBuildTarget") {
            Some(&Value::Int(target)) => UnityBuildTarget(i32::try_from(target)?),
            _ => return Err(anyhow!("no active build target in the file")),
        };

        let build_profile = match settings.field("m_ActiveBuildProfile") {
            Some(reference) => file.referenced_guid(reference)?.map(str::to_string),
            None => None,
        };

        Ok(Self {
            build_target,
            build_profile,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;

    #[test]
    fn unity_2017_has_a_build_target_and_no_profile() {
        // Format 17: type tree nodes without a reference type hash, no type dependencies.
        let data = include_bytes!("test_data/EditorUserBuildSettings-2017.4.asset");
        assert_eq!(
            ActiveBuildSettings::parse(data).unwrap(),
            ActiveBuildSettings {
                build_target: UnityBuildTarget(2),
                build_profile: None,
            }
        );
    }

    #[test]
    fn older_formats_are_unknown_not_an_error() {
        let mut data = include_bytes!("test_data/EditorUserBuildSettings-2017.4.asset").to_vec();
        data[8..12].copy_from_slice(&16u32.to_be_bytes());
        let dir = TempDir::new("active-build-settings-old");
        let path = dir.path().join(EDITOR_USER_BUILD_SETTINGS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        assert_eq!(ActiveBuildSettings::read(dir.path()).unwrap(), None);
    }

    #[test]
    fn unity_2021_has_a_build_target_and_no_profile() {
        let data = include_bytes!("test_data/EditorUserBuildSettings-2021.3.asset");
        assert_eq!(
            ActiveBuildSettings::parse(data).unwrap(),
            ActiveBuildSettings {
                build_target: UnityBuildTarget(2),
                build_profile: None,
            }
        );
    }

    #[test]
    fn unity_6_without_an_active_profile() {
        let data = include_bytes!("test_data/EditorUserBuildSettings-6000.6.asset");
        assert_eq!(
            ActiveBuildSettings::parse(data).unwrap(),
            ActiveBuildSettings {
                build_target: UnityBuildTarget(2),
                build_profile: None,
            }
        );
    }

    #[test]
    fn unity_6_with_an_active_profile() {
        // The 'macOS Development' profile of test-projects/unity6.
        let data = include_bytes!("test_data/EditorUserBuildSettings-6000.6-profile.asset");
        assert_eq!(
            ActiveBuildSettings::parse(data).unwrap(),
            ActiveBuildSettings {
                build_target: UnityBuildTarget(2),
                build_profile: Some("41ec2f6aab2e64c41ab83d56e1621811".to_string()),
            }
        );
    }

    #[test]
    fn a_project_without_library_has_no_settings() {
        let dir = TempDir::new("active-build-settings");
        assert_eq!(ActiveBuildSettings::read(dir.path()).unwrap(), None);
    }

    #[test]
    fn an_unreadable_file_is_an_error() {
        let dir = TempDir::new("active-build-settings-bad");
        let path = dir.path().join(EDITOR_USER_BUILD_SETTINGS);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not a serialized file").unwrap();
        assert!(ActiveBuildSettings::read(dir.path()).is_err());
    }
}
