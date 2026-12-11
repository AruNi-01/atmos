//! Pinned control-engine package manifest (Atmos white-label over upstream releases).
//!
//! **Authority order (optimal product design):**
//! 1. `ATMOS_DESKTOP_USE_MANIFEST` path (Desktop App Resources inject this)
//! 2. Embedded `default.json` (CLI-only / tests / fallback when env unset)

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Embedded pin — bumped with intentional release review (APP-052).
/// Desktop production should prefer [`EngineManifest::load`] with App Resources.
pub const EMBEDDED_MANIFEST_JSON: &str = include_str!("../manifest/default.json");

/// Env var: absolute path to authoritative `engine-manifest.json` (Desktop App Resources).
pub const MANIFEST_ENV: &str = "ATMOS_DESKTOP_USE_MANIFEST";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EngineManifest {
    pub schema_version: u32,
    pub engine_version: String,
    pub upstream_tag: String,
    pub display_name: String,
    pub host_app_name: String,
    pub host_bundle_id: String,
    pub binaries: Vec<BinaryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BinaryEntry {
    pub platform: String,
    pub url: String,
    pub sha256: String,
    pub archive_kind: String,
    pub engine_inner_path: String,
    #[serde(default)]
    pub host_app_inner_path: Option<String>,
}

impl EngineManifest {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("invalid engine manifest: {e}"))
    }

    pub fn embedded() -> Result<Self, String> {
        Self::parse(EMBEDDED_MANIFEST_JSON)
    }

    /// Load from file path.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(format!(
                "engine manifest is not a regular file: {}",
                path.display()
            ));
        }
        let bytes = fs::read(path)
            .map_err(|e| format!("failed to read engine manifest {}: {e}", path.display()))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("engine manifest {} is not utf-8: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// Product authority: env path first, else embedded pin.
    pub fn load() -> Result<Self, String> {
        let Some(raw) = std::env::var_os(MANIFEST_ENV) else {
            return Self::embedded();
        };
        let path = match raw.to_str() {
            Some(s) if s.trim().is_empty() => return Self::embedded(),
            Some(s) => Path::new(s.trim()),
            None => Path::new(&raw),
        };
        Self::from_path(path)
    }

    pub fn find_for_platform(&self, platform: &str) -> Option<&BinaryEntry> {
        self.binaries.iter().find(|b| b.platform == platform)
    }
}

/// Rustc target triple for this build.
pub fn current_platform() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::process::Command;

    #[test]
    fn embedded_manifest_parses_and_has_pin() {
        let m = EngineManifest::embedded().expect("embedded");
        assert_eq!(m.schema_version, 1);
        assert_eq!(m.engine_version, "0.73.7");
        assert!(m.upstream_tag.contains("0.73.7"));
        assert_eq!(m.host_app_name, "Atmos Desktop Use");
        assert_eq!(m.host_bundle_id, "com.atmos.desktop.use");
        assert!(!m.binaries.is_empty());
        assert!(!crate::strings::contains_vendor_brand(&m.display_name));
        assert!(!crate::strings::contains_vendor_brand(&m.host_app_name));
    }

    #[test]
    fn platform_lookup() {
        let m = EngineManifest::embedded().unwrap();
        let entry = m
            .find_for_platform("aarch64-apple-darwin")
            .expect("darwin arm");
        assert!(entry.url.contains("darwin-arm64"));
        assert_eq!(entry.sha256.len(), 64);
    }

    #[test]
    fn load_resolves_environment_paths_and_rejects_nonfiles() {
        const EXPECT: &str = "ATMOS_TEST_EXPECT_MANIFEST";
        if let Ok(expected) = std::env::var(EXPECT) {
            // A regression opening a FIFO must fail the test rather than hang the suite.
            let (send, receive) = std::sync::mpsc::channel();
            std::thread::spawn(move || send.send(EngineManifest::load()).unwrap());
            let result = receive
                .recv_timeout(std::time::Duration::from_secs(3))
                .expect("manifest read blocked");
            if expected == "error" {
                assert!(result.unwrap_err().contains("regular file"));
            } else {
                assert_eq!(result.unwrap().engine_version, expected);
            }
            return;
        }
        let check = |path: Option<&OsStr>, expected: &str| {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "engine_manifest::tests::load_resolves_environment_paths_and_rejects_nonfiles",
                ])
                .env(EXPECT, expected)
                .env_remove(MANIFEST_ENV);
            if let Some(path) = path {
                child.env(MANIFEST_ENV, path);
            }
            assert!(child.status().unwrap().success());
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pin.json");
        let mut m = EngineManifest::embedded().unwrap();
        check(None, &m.engine_version);
        check(Some(OsStr::new(" \t ")), &m.engine_version);
        m.engine_version = "9.9.9-test".into();
        fs::write(&path, serde_json::to_vec(&m).unwrap()).unwrap();
        check(
            Some(OsStr::new(&format!(" \t{}\n", path.display()))),
            &m.engine_version,
        );
        check(Some(dir.path().as_os_str()), "error");
        check(Some(dir.path().join("missing").as_os_str()), "error");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let non_utf8 = dir.path().join(OsStr::from_bytes(b"pin-\xff.json"));
            match fs::rename(&path, &non_utf8) {
                Ok(()) => check(Some(non_utf8.as_os_str()), &m.engine_version),
                // APFS rejects ill-formed UTF-8 filenames; a supplied one is still explicit.
                Err(_) if cfg!(target_os = "macos") => check(Some(non_utf8.as_os_str()), "error"),
                Err(error) => panic!("could not prepare non-UTF-8 path: {error}"),
            }
            let fifo = dir.path().join("fifo");
            assert!(Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            check(Some(fifo.as_os_str()), "error");
        }
    }
}
