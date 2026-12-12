//! The Chrome for Testing build the agent's browser runs on macOS and Linux, pinned with its size and
//! SHA-256 in `app/scripts/chrome-for-testing-pin.json`. Nothing else is ever downloaded or run.

use std::collections::HashMap;
use std::path::{Component, Path};

use serde::Deserialize;
use tauri::Url;

const PIN: &str = include_str!("../../../scripts/chrome-for-testing-pin.json");
const HOST: &str = "storage.googleapis.com";
const PATH_PREFIX: &str = "/chrome-for-testing-public/";

/// One platform's archive, checked before it is handed out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedArtifact {
    pub version: String,
    pub platform: String,
    pub url: String,
    pub size: u64,
    /// The unpacked build's size on disk, as the pinned archive's entries add up.
    pub unpacked_size: u64,
    pub sha256: String,
    /// The browser executable, relative to the folder the archive unpacks into.
    pub binary: String,
}

#[derive(Deserialize)]
struct PinFile {
    version: String,
    platforms: HashMap<String, PlatformPin>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlatformPin {
    url: String,
    size: u64,
    unpacked_size: u64,
    sha256: String,
    binary: String,
}

/// The pin's platform key for this build: Apple silicon Macs and x86_64 Linux only.
pub fn current_platform_key() -> Option<&'static str> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("mac-arm64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux64")
    } else {
        None
    }
}

pub fn pinned_for(key: &str) -> Option<PinnedArtifact> {
    parse(PIN, key)
}

fn parse(text: &str, key: &str) -> Option<PinnedArtifact> {
    let file: PinFile = serde_json::from_str(text).ok()?;
    let entry = file.platforms.get(key)?;
    let valid = !file.version.trim().is_empty()
        && is_sha256(&entry.sha256)
        && entry.size > 0
        && entry.unpacked_size > 0
        && allowed_url(&entry.url)
        && is_inner_path(&entry.binary);
    valid.then(|| PinnedArtifact {
        version: file.version.clone(),
        platform: key.to_owned(),
        url: entry.url.clone(),
        size: entry.size,
        unpacked_size: entry.unpacked_size,
        sha256: entry.sha256.clone(),
        binary: entry.binary.clone(),
    })
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A relative path that stays inside the folder it is joined to.
fn is_inner_path(text: &str) -> bool {
    !text.is_empty()
        && Path::new(text)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Only Google's Chrome for Testing bucket over https, with no credentials, port or path tricks. Every
/// redirect hop of the download is held to this too.
pub fn allowed_url(url: &str) -> bool {
    if url.contains("..") || url.contains('\\') || url.contains('@') {
        return false;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some(HOST)
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.path().starts_with(PATH_PREFIX)
        && parsed.path().len() > PATH_PREFIX.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{
        "version": "1.2.3",
        "platforms": {
            "linux64": {
                "url": "https://storage.googleapis.com/chrome-for-testing-public/1.2.3/linux64/chrome-linux64.zip",
                "size": 10,
                "unpackedSize": 30,
                "sha256": "90a50ae501264dcba9ebacf3986475a8ca4fc42c455d06e431da85bea4cca423",
                "binary": "chrome-linux64/chrome"
            }
        }
    }"#;

    #[test]
    fn the_shipped_pin_holds_both_platforms() {
        for key in ["mac-arm64", "linux64"] {
            let pin = pinned_for(key).expect(key);
            assert_eq!(pin.platform, key);
            assert!(pin.url.ends_with(&format!("/{key}/chrome-{key}.zip")));
            assert!(pin.url.contains(&pin.version));
            assert!(
                pin.unpacked_size > pin.size,
                "{key} unpacks larger than it downloads"
            );
        }
        assert_eq!(pinned_for("win64"), None);
    }

    #[test]
    fn only_apple_silicon_and_x86_64_linux_have_a_platform() {
        let expected = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some("mac-arm64")
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some("linux64")
        } else {
            None
        };
        assert_eq!(current_platform_key(), expected);
    }

    #[test]
    fn a_well_formed_pin_parses() {
        let pin = parse(GOOD, "linux64").unwrap();
        assert_eq!(pin.version, "1.2.3");
        assert_eq!(pin.size, 10);
        assert_eq!(pin.unpacked_size, 30);
        assert_eq!(pin.binary, "chrome-linux64/chrome");
    }

    #[test]
    fn a_pin_with_any_bad_field_is_refused() {
        let broken = [
            GOOD.replace("\"1.2.3\",", "\" \","),
            GOOD.replace("\"size\": 10", "\"size\": 0"),
            GOOD.replace("\"unpackedSize\": 30", "\"unpackedSize\": 0"),
            GOOD.replace("90a50ae5", "90A50AE5"),
            GOOD.replace("cca423", "cca42"),
            GOOD.replace("cca423", "cca42g"),
            GOOD.replace("https://storage", "http://storage"),
            GOOD.replace("storage.googleapis.com", "evil.example.com"),
            GOOD.replace("chrome-linux64/chrome\"", "../chrome\""),
            GOOD.replace("chrome-linux64/chrome\"", "/usr/bin/chrome\""),
            GOOD.replace("chrome-linux64/chrome\"", "\""),
        ];
        for text in &broken {
            assert_eq!(parse(text, "linux64"), None, "{text}");
        }
    }

    #[test]
    fn only_the_chrome_for_testing_bucket_over_https_is_allowed() {
        assert!(allowed_url(
            "https://storage.googleapis.com/chrome-for-testing-public/1/linux64/chrome-linux64.zip"
        ));
        for url in [
            "http://storage.googleapis.com/chrome-for-testing-public/1/a.zip",
            "https://storage.googleapis.com.evil.com/chrome-for-testing-public/1/a.zip",
            "https://evil.com/chrome-for-testing-public/1/a.zip",
            "https://user:pass@storage.googleapis.com/chrome-for-testing-public/1/a.zip",
            "https://storage.googleapis.com@evil.com/chrome-for-testing-public/1/a.zip",
            "https://storage.googleapis.com:8443/chrome-for-testing-public/1/a.zip",
            "https://storage.googleapis.com/chrome-for-testing-public/../other/a.zip",
            "https://storage.googleapis.com/chrome-for-testing-public/%2e%2e/other/a.zip",
            "https://storage.googleapis.com/other-bucket/a.zip",
            "https://storage.googleapis.com/chrome-for-testing-public/",
            "file:///chrome-for-testing-public/a.zip",
            "not a url",
        ] {
            assert!(!allowed_url(url), "{url}");
        }
    }
}
