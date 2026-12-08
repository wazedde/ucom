//! How large a Unity editor is to download and once it is installed, from the Unity Release API.

use std::env::consts;
use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use serde::Deserialize;

use crate::unity::Version;
use crate::unity::release_api::RELEASES_API_URL;
use crate::utils::content_cache::http_agent;
use crate::utils::format_size;
use crate::utils::status_line::StatusLine;

/// How long the API may take. The sizes are not worth a longer wait.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The size of an editor without additional modules, in bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct EditorSize {
    download: u64,
    installed: u64,
    /// Which editor to choose if Unity Hub asks: the one for this computer's processor, if there
    /// is also another that runs on it.
    pub architecture_to_choose: Option<&'static str>,
}

impl EditorSize {
    /// Looks up the size of the editor of `version` for this computer. `None` if it is unknown, or
    /// the lookup fails: the size is only additional information.
    pub fn fetch(version: Version) -> Option<Self> {
        let _status = StatusLine::new("Checking", "download size...");
        let json = http_agent()
            .get(RELEASES_API_URL)
            .query("version", version.to_string())
            .query("limit", "1")
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .call()
            .ok()?
            .into_body()
            .read_to_vec()
            .ok()?;
        Self::find(&json, version, consts::OS, consts::ARCH)
    }

    /// The size in the API's answer (`json`) of the editor of `version` for an operating system and
    /// processor, as Rust names them.
    fn find(json: &[u8], version: Version, os: &str, arch: &str) -> Option<Self> {
        let platform = match os {
            "macos" => "MAC_OS",
            "windows" => "WINDOWS",
            "linux" => "LINUX",
            _ => return None,
        };
        let page: Page = serde_json::from_slice(json).ok()?;
        let release = page.results.into_iter().find(|r| r.version == version)?;
        let download_for = |architecture| {
            release
                .downloads
                .iter()
                .find(|d| d.platform == platform && d.architecture == architecture)
        };
        // Unity versions without an Arm editor run as an Intel editor on Arm.
        let arm = (arch == "aarch64").then(|| download_for("ARM64")).flatten();
        let intel = download_for("X86_64");
        let download = arm.or(intel)?;
        let has_choice = arm.is_some() && intel.is_some();
        let arm_name = if os == "macos" {
            "Apple silicon"
        } else {
            "Arm"
        };
        Some(Self {
            architecture_to_choose: has_choice.then_some(arm_name),
            download: download.download_size.bytes()?,
            installed: download.installed_size.bytes()?,
        })
    }
}

impl Display for EditorSize {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} download, {} installed",
            format_size(self.download),
            format_size(self.installed)
        )
    }
}

/// The API's answer, as far as it is about sizes.
#[derive(Deserialize)]
struct Page {
    results: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: Version,
    downloads: Vec<Download>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Download {
    platform: String,
    architecture: String,
    download_size: Size,
    installed_size: Size,
}

#[derive(Deserialize)]
struct Size {
    value: u64,
    unit: String,
}

impl Size {
    fn bytes(&self) -> Option<u64> {
        (self.unit == "BYTE" && self.value > 0).then_some(self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_size(os: &str, arch: &str, version: &str) -> Option<EditorSize> {
        let download = |platform: &str, architecture: &str, download: u64, unit: &str| {
            serde_json::json!({
                "platform": platform,
                "architecture": architecture,
                "downloadSize": { "value": download, "unit": unit },
                "installedSize": { "value": 10_160_116_000_u64, "unit": "BYTE" },
                "modules": [],
            })
        };
        let json = serde_json::json!({ "total": 1, "results": [{
            "version": "6000.6.12f1",
            "downloads": [
                download("LINUX", "X86_64", 0, "BYTE"),
                download("MAC_OS", "X86_64", 5_006_406_237, "BYTE"),
                download("MAC_OS", "ARM64", 4_876_776_497, "BYTE"),
                download("WINDOWS", "X86_64", 3_827_584_352, "BYTE"),
            ],
        }]});
        EditorSize::find(
            json.to_string().as_bytes(),
            version.parse().unwrap(),
            os,
            arch,
        )
    }

    fn find(os: &str, arch: &str, version: &str) -> Option<String> {
        find_size(os, arch, version).map(|size| size.to_string())
    }

    #[test]
    fn the_size_is_the_one_for_this_computer() {
        let find = |os, arch| find(os, arch, "6000.6.12f1");
        let size = |download: &str| Some(format!("{download} download, 10.2 GB installed"));
        assert_eq!(find("macos", "aarch64"), size("4.9 GB"));
        assert_eq!(find("macos", "x86_64"), size("5.0 GB"));
        assert_eq!(find("windows", "x86_64"), size("3.8 GB"));
        // No Arm editor.
        assert_eq!(find("windows", "aarch64"), size("3.8 GB"));
    }

    #[test]
    fn an_architecture_is_named_if_there_is_a_choice() {
        let choose =
            |os, arch| find_size(os, arch, "6000.6.12f1").and_then(|s| s.architecture_to_choose);
        assert_eq!(choose("macos", "aarch64"), Some("Apple silicon"));
        assert_eq!(choose("macos", "x86_64"), None);
        assert_eq!(choose("windows", "aarch64"), None);
    }

    #[test]
    fn an_unknown_size_is_not_shown() {
        // Without a size, for another system, and of another version.
        assert_eq!(find("linux", "x86_64", "6000.6.12f1"), None);
        assert_eq!(find("freebsd", "x86_64", "6000.6.12f1"), None);
        assert_eq!(find("macos", "aarch64", "6000.6.1f1"), None);

        let version = "6000.6.12f1".parse().unwrap();
        assert_eq!(
            EditorSize::find(b"<html>", version, "macos", "aarch64"),
            None
        );
    }
}
