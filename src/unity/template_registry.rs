//! Project templates in Unity's package registry, which ucom downloads into its cache.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;

use crate::unity::{Major, Minor, Version};
use crate::utils::cancel::CancellableWait;
use crate::utils::content_cache::{fetch_content, http_agent, request_error, ucom_cache_dir};
use crate::utils::native_progress::{NativeProgressBar, NativeProgressState};
use crate::utils::spawn_cmd::ensure_not_cancelled;
use crate::utils::status_line::StatusLine;
use crate::utils::write_atomic_with;

pub const REGISTRY_URL: &str = "https://packages.unity.com";

/// How often a download is started in total. The registry regularly breaks off a download.
const ATTEMPTS: u32 = 6;
const RETRY_DELAY: Duration = Duration::from_secs(1);

/// How long a download may stand still before it counts as broken off.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

/// What the registry says about a package, as far as ucom reads it.
#[derive(Deserialize)]
struct Package {
    versions: HashMap<String, PackageVersion>,
}

#[derive(Deserialize)]
struct PackageVersion {
    /// The oldest Unity version the package is for, such as `6000.6`.
    unity: Option<String>,
    dist: Dist,
}

#[derive(Deserialize)]
struct Dist {
    tarball: String,
}

/// A template in the registry.
#[derive(Debug)]
pub struct TemplateDownload {
    /// The package name and version, such as `com.unity.template.fps 5.1.6`.
    description: String,
    url: String,
    /// Where the archive is in ucom's cache, once it is downloaded.
    pub path: PathBuf,
}

impl TemplateDownload {
    /// The newest version of the template `package` for Unity `unity_version`. Downloads what the
    /// registry says about the package, not the template itself.
    pub fn find(package: &str, unity_version: Version) -> anyhow::Result<Self> {
        // The name becomes part of a URL and a file name.
        if !package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            bail!("'{package}' is not a package name");
        }
        let json = fetch_content(&format!("{REGISTRY_URL}/{package}")).map_err(|e| {
            match e.downcast_ref::<ureq::Error>() {
                Some(ureq::Error::StatusCode(404)) => {
                    anyhow!("Unity's package registry has no template '{package}'")
                }
                _ => e,
            }
        })?;
        let found: Package = serde_json::from_str(&json)
            .with_context(|| format!("Cannot read the registry's data of '{package}'"))?;
        let (version, url) = newest_for(&found, unity_version).with_context(|| {
            format!("The template '{package}' has no version for Unity {unity_version}")
        })?;
        Ok(Self {
            description: format!("{package} {version}"),
            url: url.to_owned(),
            path: ucom_cache_dir()?.join(format!("{package}-{version}.tgz")),
        })
    }

    /// Downloads the template, unless it is in the cache already.
    pub fn fetch(&self, show_progress: bool) -> anyhow::Result<()> {
        if self.path.is_file() {
            return Ok(());
        }
        let status = StatusLine::new_if(show_progress, "Downloading", &self.description);
        let mut progress = NativeProgressBar::new();
        download(&self.url, &self.path, RETRY_DELAY, |percentage| {
            if status.is_shown() {
                status.update(format_args!("{} ({percentage}%)", self.description));
                progress.update(NativeProgressState::Determinate(percentage));
            }
        })
        .with_context(|| format!("Cannot download the template {}", self.description))
    }
}

/// The newest version of a package that is for `unity_version` or older, without previews, and the
/// URL of its archive.
fn newest_for(package: &Package, unity_version: Version) -> Option<(&str, &str)> {
    package
        .versions
        .iter()
        .filter_map(|(version, data)| {
            let unity = parse_unity(data.unity.as_deref()?)?;
            let parsed = parse_version(version)?;
            (unity <= (unity_version.major, unity_version.minor))
                .then_some((unity, parsed, version, data))
        })
        .max_by_key(|&(unity, parsed, ..)| (unity, parsed))
        .map(|(_, _, version, data)| (version.as_str(), data.dist.tarball.as_str()))
}

fn parse_unity(text: &str) -> Option<(Major, Minor)> {
    let (major, minor) = text.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The numbers of a package version. `None` for a preview, such as `1.0.4-preview`.
fn parse_version(text: &str) -> Option<[u32; 3]> {
    let numbers: Option<Vec<u32>> = text.split('.').map(|n| n.parse().ok()).collect();
    numbers?.try_into().ok()
}

/// Why an attempt to download failed.
enum DownloadError {
    /// The connection failed or broke off, which another attempt may solve.
    Connection(anyhow::Error),
    /// Another attempt does not help.
    Fatal(anyhow::Error),
}

impl DownloadError {
    /// The error for a failed request to `url`, or for a response that broke off.
    fn new(error: ureq::Error, url: &str) -> Self {
        let may_pass = matches!(
            error,
            ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed
        );
        let error = request_error(error, "Download failed", url);
        if may_pass {
            Self::Connection(error)
        } else {
            Self::Fatal(error)
        }
    }
}

/// Downloads `url` to `path`, and starts again if the connection breaks off. `path` only ever holds
/// the whole file. Calls `on_progress` with the percentage downloaded, if it is known.
fn download(
    url: &str,
    path: &Path,
    retry_delay: Duration,
    mut on_progress: impl FnMut(u8),
) -> anyhow::Result<()> {
    // Ctrl+C returns from here, so that the partial file is removed.
    let _cancellable = CancellableWait::start();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut attempt = 1;
    loop {
        let result = download_once(url, path, &mut on_progress);
        ensure_not_cancelled()?;
        match result {
            Ok(()) => return Ok(()),
            Err(DownloadError::Connection(_)) if attempt < ATTEMPTS => {
                attempt += 1;
                thread::sleep(retry_delay);
            }
            Err(DownloadError::Connection(e) | DownloadError::Fatal(e)) => return Err(e),
        }
    }
}

/// One attempt of [`download`].
fn download_once(
    url: &str,
    path: &Path,
    on_progress: &mut impl FnMut(u8),
) -> Result<(), DownloadError> {
    let mut body = http_agent()
        .get(url)
        // The archive as it is, not decompressed on the way.
        .header("Accept-Encoding", "identity")
        .config()
        // A large template on a slow connection may take long, as long as data keeps coming.
        .timeout_recv_body(None)
        .timeout_per_read(Some(STALL_TIMEOUT))
        .build()
        .call()
        .map_err(|e| DownloadError::new(e, url))?
        .into_body();
    let total = body.content_length();
    let mut reader = body.as_reader();
    // Kept apart from the errors of writing the file.
    let mut read_error = None;
    let written = write_atomic_with(path, |file| {
        let mut buffer = vec![0; 64 * 1024];
        let mut done = 0;
        loop {
            ensure_not_cancelled()?;
            let count = match reader.read(&mut buffer) {
                Ok(0) if total.is_some_and(|t| t != done) => Err(ErrorKind::UnexpectedEof.into()),
                result => result,
            };
            let count = match count {
                Ok(0) => return Ok(()),
                Ok(count) => count,
                Err(e) => {
                    read_error = Some(e);
                    bail!("The download broke off");
                }
            };
            file.write_all(&buffer[..count])?;
            done += count as u64;
            if let Some(total) = total.filter(|&t| t > 0) {
                on_progress(u8::try_from(done.min(total) * 100 / total).unwrap_or(100));
            }
        }
    });
    match read_error {
        Some(e) => Err(DownloadError::new(e.into(), url)),
        None => written.map_err(DownloadError::Fatal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::test_util::TempDir;
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn newest(versions: &[(&str, Option<&str>)], unity: &str) -> Option<String> {
        let versions: serde_json::Map<_, _> = versions
            .iter()
            .map(|&(version, unity)| {
                let url = format!("https://example.com/{version}.tgz");
                (
                    version.to_owned(),
                    serde_json::json!({ "unity": unity, "dist": { "tarball": url } }),
                )
            })
            .collect();
        let package = serde_json::from_value(serde_json::json!({ "versions": versions })).unwrap();
        newest_for(&package, unity.parse().unwrap()).map(|(version, url)| {
            assert_eq!(url, format!("https://example.com/{version}.tgz"));
            version.to_owned()
        })
    }

    #[test]
    fn the_newest_version_for_the_editor_is_found() {
        let versions = [
            ("17.3.1", Some("6000.7")),
            ("17.2.5", Some("6000.6")),
            ("17.2.10", Some("6000.6")),
            ("17.2.11-preview", Some("6000.6")),
            ("17.0.2", Some("2023.3")),
            ("99.0.0", None),
        ];
        let find = |unity| newest(&versions, unity);
        assert_eq!(find("6000.6.11f1").as_deref(), Some("17.2.10"));
        assert_eq!(find("6000.7.0b1").as_deref(), Some("17.3.1"));
        assert_eq!(find("7000.0.0a1").as_deref(), Some("17.3.1"));
        assert_eq!(find("6000.0.1f1").as_deref(), Some("17.0.2"));
        assert_eq!(find("2022.3.1f1"), None);
    }

    #[test]
    fn a_package_name_cannot_be_a_path() {
        let error =
            TemplateDownload::find("com.unity.template.a/../b", "6000.6.1f1".parse().unwrap());
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("not a package name")
        );
    }

    /// Serves `responses`, one for each connection, and returns the URL.
    fn serve(responses: Vec<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file.tgz", listener.local_addr().unwrap());
        thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let request = BufReader::new(stream.try_clone().unwrap());
                let _ = request
                    .lines()
                    .find(|l| l.as_ref().is_ok_and(String::is_empty));
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        url
    }

    /// A response that promises `length` bytes and sends `body`.
    fn response(length: usize, body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
    }

    #[test]
    fn a_download_that_breaks_off_is_started_again() {
        let dir = TempDir::new("download");
        let path = dir.path().join("cache/file.tgz");
        let url = serve(vec![
            response(10, "0123"),
            // Closed without an answer.
            String::new(),
            response(10, "0123456789"),
        ]);
        let mut last = 0;
        download(&url, &path, Duration::ZERO, |p| last = p).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "0123456789");
        assert_eq!(last, 100);
    }

    #[test]
    fn a_failed_download_leaves_no_file() {
        let dir = TempDir::new("download-failed");
        let path = dir.path().join("file.tgz");
        let url = serve(vec![response(10, "0123"); ATTEMPTS as usize]);
        let error = download(&url, &path, Duration::ZERO, |_| ()).unwrap_err();
        assert!(format!("{error:#}").contains("interrupted"), "{error:#}");
        assert!(!format!("{error:#}").contains("write"), "{error:#}");

        // An error status is not tried again: the server answers only once.
        let url = serve(vec![
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        ]);
        let error = download(&url, &path, Duration::ZERO, |_| ()).unwrap_err();
        assert!(format!("{error:#}").contains("403"), "{error:#}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
