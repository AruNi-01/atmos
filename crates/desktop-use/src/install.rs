//! Download + install pinned control-engine packages into Atmos-managed paths.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::engine_manifest::{current_platform, BinaryEntry, EngineManifest};
use crate::strings::scrub_vendor;

/// Atmos product icon for the rebranded host app (replaces vendor AppIcon).
const HOST_APP_ICON_ICNS: &[u8] = include_bytes!("../assets/host-app-icon.icns");
const DOWNLOAD_STAGING_PREFIX: &str = ".atmos-engine-download-";
const DOWNLOAD_PART: &str = "archive.part";

/// Upstream host executable filename inside the extracted `.app` (never user-facing).
pub(crate) const VENDOR_HOST_EXECUTABLE: &str = if cfg!(windows) {
    "cua-driver.exe"
} else {
    "cua-driver"
};

pub struct InstallLayout {
    pub engine_bin: PathBuf,
    pub host_app: Option<PathBuf>,
    pub runtime_dir: PathBuf,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum InstallSource {
    Archive,
    RawBinary,
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
pub(crate) struct InstallReceipt {
    pub engine_version: String,
    pub source: Option<InstallSource>,
    pub host_icon_override_sha256: Option<String>,
}

impl InstallReceipt {
    pub fn read(data_dir: &Path) -> Option<Self> {
        let mut receipt: Self =
            serde_json::from_slice(&fs::read(data_dir.join("installed.json")).ok()?).ok()?;
        receipt.engine_version = receipt.engine_version.trim().to_owned();
        (!receipt.engine_version.is_empty()).then_some(receipt)
    }
}

/// The manager holds the exclusive install lock. Only discard our named
/// partial payload and its now-empty directory, never unrelated cache entries.
pub(crate) fn discard_abandoned_downloads(data_dir: &Path) {
    let Ok(entries) = fs::read_dir(data_dir.join("cache")) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(DOWNLOAD_STAGING_PREFIX)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            let dir = entry.path();
            let _ = fs::remove_file(dir.join(DOWNLOAD_PART));
            let _ = fs::remove_dir(dir);
        }
    }
}

/// Install control engine from a local archive file (tests / offline).
pub fn install_from_archive(
    archive_path: &Path,
    entry: &BinaryEntry,
    data_dir: &Path,
    engine_bin: &Path,
    manifest: &EngineManifest,
) -> Result<InstallLayout, String> {
    fs::create_dir_all(data_dir).map_err(install_error)?;
    let staging = tempfile::tempdir_in(data_dir).map_err(install_error)?;
    let extracted = staging.path().join("runtime");
    fs::create_dir(&extracted).map_err(install_error)?;
    extract_archive(archive_path, &entry.archive_kind, &extracted)?;

    let engine_src = extracted.join(&entry.engine_inner_path);
    if !engine_src.is_file() {
        return Err(scrub_vendor(
            "control engine is missing from the pinned package",
        ));
    }
    let host_dir = data_dir.join("host");
    let host_name = format!("{}.app", manifest.host_app_name);
    let mut host_icon_override_sha256 = None;
    let host_app = if let Some(rel) = &entry.host_app_inner_path {
        let dest = host_dir.join(&host_name);
        let selected_icon = selected_host_icon()?
            .or_else(|| retained_host_icon(&dest, data_dir).map(|(icon, _)| icon));
        let icon = selected_icon.as_deref().unwrap_or(HOST_APP_ICON_ICNS);
        let staged_app = staging.path().join(&host_name);
        stage_host_app(&extracted.join(rel), &staged_app, manifest, icon)?;
        if icon != HOST_APP_ICON_ICNS {
            host_icon_override_sha256 = Some(hex::encode(Sha256::digest(icon)));
        }
        fs::create_dir_all(&host_dir).map_err(install_error)?;
        Some(dest)
    } else {
        None
    };

    let runtime_dir = data_dir.join("runtime").join(&manifest.engine_version);
    fs::create_dir_all(data_dir.join("runtime")).map_err(install_error)?;
    let mut changes = Vec::new();
    if let Some(dest) = &host_app {
        changes.push((staging.path().join(&host_name), dest.clone()));
    }
    let bin = prepare_engine(&engine_src, engine_bin)?;
    changes.push((extracted, runtime_dir.clone()));
    changes.push((bin.path().join("engine"), engine_bin.to_owned()));
    changes.push((
        prepare_receipt(
            staging.path(),
            manifest,
            InstallSource::Archive,
            host_icon_override_sha256,
        )?,
        data_dir.join("installed.json"),
    ));
    crate::host::stop_daemon(engine_bin, &crate::host::default_socket_path(data_dir))?;
    publish_install(changes, [staging, bin])?;
    #[cfg(target_os = "macos")]
    if let Some(dest) = &host_app {
        // Register only the finished bundle at the stable Settings/Finder path.
        let _ = Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
            .arg("-f").arg(dest).status();
    }
    Ok(InstallLayout {
        engine_bin: engine_bin.to_path_buf(),
        host_app,
        runtime_dir,
        version: manifest.engine_version.clone(),
    })
}

/// Download package for current platform (or fixture via ATMOS_DESKTOP_USE_ENGINE_ARCHIVE).
///
/// `on_progress` receives a fraction in `0.0..=1.0` (download ≈ 0–0.9, extract/install ≈ 0.9–1.0).
pub fn download_and_install(
    data_dir: &Path,
    engine_bin: &Path,
    manifest: &EngineManifest,
    mut on_progress: impl FnMut(f32),
) -> Result<InstallLayout, String> {
    let platform = current_platform();
    if platform == "unknown" {
        return Err(scrub_vendor(
            "Control engine is not available for this platform yet.",
        ));
    }
    let entry = manifest
        .find_for_platform(platform)
        .ok_or_else(|| {
            scrub_vendor(&format!(
                "No control engine package is pinned for platform {platform}."
            ))
        })?
        .clone();

    let cache_dir = data_dir.join("cache");
    fs::create_dir_all(&cache_dir).map_err(|e| scrub_vendor(&e.to_string()))?;
    let archive_name = entry.url.rsplit('/').next().unwrap_or("engine-package.bin");
    let archive_path = cache_dir.join(archive_name);

    let fixture = std::env::var_os("ATMOS_DESKTOP_USE_ENGINE_ARCHIVE");
    if fixture.is_some() || verify_sha256(&archive_path, &entry.sha256).is_err() {
        // A curl child can outlive its CLI process. A retry always has its
        // own destination and publishes only verified bytes to the shared cache.
        let staging = tempfile::Builder::new()
            .prefix(DOWNLOAD_STAGING_PREFIX)
            .tempdir_in(&cache_dir)
            .map_err(install_error)?;
        let next = staging.path().join(DOWNLOAD_PART);
        if let Some(source) = fixture {
            let source = PathBuf::from(source);
            if !source.is_file() {
                return Err(
                    "ATMOS_DESKTOP_USE_ENGINE_ARCHIVE is set but the archive file was not found."
                        .into(),
                );
            }
            on_progress(0.2);
            fs::copy(source, &next).map_err(install_error)?;
        } else {
            if std::env::var("ATMOS_DESKTOP_USE_SKIP_DOWNLOAD")
                .map(|v| matches!(v.as_str(), "1" | "true" | "yes"))
                .unwrap_or(false)
            {
                return Err(
                    "Control engine download is disabled (ATMOS_DESKTOP_USE_SKIP_DOWNLOAD).".into(),
                );
            }
            download_file(&entry.url, &next, |p| {
                on_progress((p * 0.9).clamp(0.0, 0.9))
            })?;
        }
        on_progress(0.91);
        verify_sha256(&next, &entry.sha256)?;
        fs::rename(next, &archive_path).map_err(install_error)?;
    }
    on_progress(0.94);
    let layout = install_from_archive(&archive_path, &entry, data_dir, engine_bin, manifest)?;
    on_progress(1.0);
    Ok(layout)
}

pub fn host_app_path(data_dir: &Path, manifest: &EngineManifest) -> Option<PathBuf> {
    manifest
        .find_for_platform(current_platform())?
        .host_app_inner_path
        .as_ref()?;
    let p = data_dir
        .join("host")
        .join(format!("{}.app", manifest.host_app_name));
    p.is_dir().then_some(p)
}

fn install_error(error: io::Error) -> String {
    scrub_vendor(&error.to_string())
}

/// Move each staged item into place on its own filesystem. Keep the previous
/// files until the receipt is published, including for same-version reinstalls.
fn publish_install(
    changes: Vec<(PathBuf, PathBuf)>,
    mut dirs: [tempfile::TempDir; 2],
) -> Result<(), String> {
    let mut moved = Vec::new();
    let mut publish = || -> io::Result<()> {
        for (next, dest) in &changes {
            if dest.try_exists()? {
                let parent = next.parent().expect("staged file has a directory");
                let backup = parent.join(format!("previous-{}", moved.len()));
                fs::rename(dest, &backup)?;
                moved.push((backup, dest.clone()));
            }
            fs::rename(next, dest)?;
            moved.push((dest.clone(), next.clone()));
        }
        Ok(())
    };
    if let Err(error) = publish() {
        for (from, to) in moved.into_iter().rev() {
            if let Err(restore) = fs::rename(&from, &to) {
                for dir in &mut dirs {
                    dir.disable_cleanup(true);
                }
                return Err(format!(
                    "Install failed ({error}); previous files retained in {} and {}: {restore}",
                    dirs[0].path().display(),
                    dirs[1].path().display()
                ));
            }
        }
        return Err(install_error(error));
    }
    Ok(())
}

fn prepare_receipt(
    staging: &Path,
    manifest: &EngineManifest,
    source: InstallSource,
    host_icon_override_sha256: Option<String>,
) -> Result<PathBuf, String> {
    let meta = serde_json::json!({
        "engine_version": manifest.engine_version,
        "source": source,
        "host_icon_override_sha256": host_icon_override_sha256,
        "host_app_name": manifest.host_app_name,
        "host_bundle_id": manifest.host_bundle_id,
        "installed_at": chrono_lite_now(),
    });
    let path = staging.join("receipt.json");
    let file = fs::File::create(&path).map_err(install_error)?;
    serde_json::to_writer_pretty(file, &meta).map_err(|e| e.to_string())?;
    Ok(path)
}

fn prepare_engine(src: &Path, dest: &Path) -> Result<tempfile::TempDir, String> {
    let parent = dest.parent().ok_or("missing engine install directory")?;
    fs::create_dir_all(parent).map_err(install_error)?;
    let staging = tempfile::tempdir_in(parent).map_err(install_error)?;
    let path = staging.path().join("engine");
    fs::copy(src, &path).map_err(install_error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(install_error)?;
    }
    Ok(staging)
}

pub(crate) fn install_from_binary(
    src: &Path,
    data_dir: &Path,
    engine: &Path,
    manifest: &EngineManifest,
) -> Result<(), String> {
    let bin = prepare_engine(src, engine)?;
    let data = tempfile::tempdir_in(data_dir).map_err(install_error)?;
    // The raw client does not replace the signed host kept for later package installs.
    let host_icon_override_sha256 = host_app_path(data_dir, manifest)
        .and_then(|host| retained_host_icon(&host, data_dir))
        .map(|(_, digest)| digest);
    let changes = vec![
        (bin.path().join("engine"), engine.to_owned()),
        (
            prepare_receipt(
                data.path(),
                manifest,
                InstallSource::RawBinary,
                host_icon_override_sha256,
            )?,
            data_dir.join("installed.json"),
        ),
    ];
    crate::host::stop_daemon(engine, &crate::host::default_socket_path(data_dir))?;
    publish_install(changes, [data, bin])
}

fn extract_archive(archive: &Path, kind: &str, dest: &Path) -> Result<(), String> {
    match kind {
        "tar_gz" => {
            let file = File::open(archive).map_err(|e| scrub_vendor(&e.to_string()))?;
            let dec = GzDecoder::new(file);
            let mut ar = Archive::new(dec);
            ar.unpack(dest).map_err(|e| scrub_vendor(&e.to_string()))?;
            Ok(())
        }
        "zip" => {
            // Windows ships libarchive's tar.exe, which can extract zip archives.
            let status = Command::new("tar")
                .arg("-xf")
                .arg(archive)
                .arg("-C")
                .arg(dest)
                .status()
                .map_err(|e| scrub_vendor(&format!("archive extraction failed: {e}")))?;
            if !status.success() {
                return Err(scrub_vendor("failed to extract engine package (zip)"));
            }
            Ok(())
        }
        other => Err(scrub_vendor(&format!("unsupported archive kind: {other}"))),
    }
}

fn file_sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    let got = file_sha256(path).map_err(install_error)?;
    if !got.eq_ignore_ascii_case(expected_hex) {
        return Err(scrub_vendor(&format!(
            "package checksum mismatch (expected {expected_hex}, got {got})"
        )));
    }
    Ok(())
}

fn content_length(url: &str) -> Option<u64> {
    let output = Command::new("curl")
        .args(["-sI", "-L", "--max-time", "20", "--retry", "2"])
        .arg(url)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let headers = String::from_utf8_lossy(&output.stdout);
    let mut last: Option<u64> = None;
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            if let Ok(n) = rest.trim().parse::<u64>() {
                last = Some(n);
            }
        }
    }
    last.filter(|n| *n > 0)
}

/// Download with optional byte-progress via destination file growth (curl).
fn download_file(url: &str, dest: &Path, mut on_progress: impl FnMut(f32)) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| scrub_vendor(&e.to_string()))?;
    }
    let total = content_length(url);
    on_progress(0.0);

    let mut child = Command::new("curl")
        .args(["-fL", "--retry", "3", "--connect-timeout", "30", "-o"])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| scrub_vendor(&format!("download failed: {e}")))?;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let _ = fs::remove_file(dest);
                    return Err(scrub_vendor(
                        "Failed to download control engine package. Check network and retry ensure.",
                    ));
                }
                on_progress(1.0);
                return Ok(());
            }
            Ok(None) => {
                if let (Some(total_bytes), Ok(meta)) = (total, fs::metadata(dest)) {
                    let p = (meta.len() as f64 / total_bytes as f64).clamp(0.0, 0.99) as f32;
                    on_progress(p);
                }
                thread::sleep(Duration::from_millis(250));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = fs::remove_file(dest);
                return Err(scrub_vendor(&format!("download failed: {e}")));
            }
        }
    }
}

/// Only the product-named executable can serve as the macOS permission owner.
pub fn resolve_host_serve_bin(app: &Path) -> Option<PathBuf> {
    let path = app.join("Contents/MacOS").join(app.file_stem()?);
    path.is_file().then_some(path)
}

fn selected_host_icon() -> Result<Option<Vec<u8>>, String> {
    let Some(path) = std::env::var_os("ATMOS_DESKTOP_USE_HOST_ICON") else {
        return Ok(None);
    };
    let icon = fs::read(path).map_err(install_error)?;
    if !icon.starts_with(b"icns") || icon.len() < 16 {
        return Err("The packaged Desktop Use host icon is invalid.".into());
    }
    Ok(Some(icon))
}

/// A plain CLI ensure can reuse an icon selected by Desktop on an earlier install.
fn retained_host_icon(host: &Path, data_dir: &Path) -> Option<(Vec<u8>, String)> {
    let receipt = InstallReceipt::read(data_dir)?;
    if !matches!(
        receipt.source,
        Some(InstallSource::Archive | InstallSource::RawBinary)
    ) {
        return None;
    }
    let digest = receipt.host_icon_override_sha256?;
    let bytes = fs::read(host.join("Contents/Resources/AppIcon.icns")).ok()?;
    (hex::encode(Sha256::digest(&bytes)) == digest).then_some((bytes, digest))
}

fn plist_value(plist: &Path, key: &str) -> Option<String> {
    let output = Command::new("plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(plist)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn signature_valid(app: &Path) -> Result<bool, String> {
    Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app)
        .output()
        .map(|out| out.status.success())
        .map_err(install_error)
}

pub(crate) fn installed_host_matches(
    app: &Path,
    manifest: &EngineManifest,
    receipt: &InstallReceipt,
) -> Result<bool, String> {
    host_matches(
        app,
        manifest,
        selected_host_icon()?.as_deref(),
        receipt.host_icon_override_sha256.as_deref(),
    )
}

fn host_matches(
    app: &Path,
    manifest: &EngineManifest,
    selected_icon: Option<&[u8]>,
    saved_icon_sha256: Option<&str>,
) -> Result<bool, String> {
    let expected_icon = selected_icon
        .map(|bytes| hex::encode(Sha256::digest(bytes)))
        .or_else(|| saved_icon_sha256.map(str::to_owned))
        .unwrap_or_else(|| hex::encode(Sha256::digest(HOST_APP_ICON_ICNS)));
    let plist = app.join("Contents/Info.plist");
    let resources = app.join("Contents/Resources/AppIcon.icns");
    if resolve_host_serve_bin(app).is_none()
        || !resources.is_file()
        || file_sha256(&resources).ok().as_ref() != Some(&expected_icon)
        || plist_value(&plist, "CFBundleIconName").is_some()
    {
        return Ok(false);
    }
    for (key, wanted) in [
        ("CFBundleIdentifier", manifest.host_bundle_id.as_str()),
        ("CFBundleExecutable", manifest.host_app_name.as_str()),
        ("CFBundleDisplayName", manifest.host_app_name.as_str()),
        ("CFBundleName", manifest.host_app_name.as_str()),
        ("CFBundleIconFile", "AppIcon"),
    ] {
        if plist_value(&plist, key).as_deref() != Some(wanted) {
            return Ok(false);
        }
    }
    signature_valid(app)
}

/// All bundle resources and executables must reach their final contents before signing.
fn stage_host_app(
    src: &Path,
    dest: &Path,
    manifest: &EngineManifest,
    icon: &[u8],
) -> Result<(), String> {
    copy_dir_recursive(src, dest).map_err(install_error)?;
    let macos = dest.join("Contents/MacOS");
    let vendor = macos.join(VENDOR_HOST_EXECUTABLE);
    let branded = macos.join(&manifest.host_app_name);
    let plist = dest.join("Contents/Info.plist");
    if !plist.is_file() || !vendor.is_file() {
        return Err("Control engine host bundle is incomplete.".into());
    }
    fs::rename(&vendor, &branded).map_err(install_error)?;
    let resources = dest.join("Contents/Resources");
    fs::create_dir_all(&resources).map_err(install_error)?;
    fs::write(resources.join("AppIcon.icns"), icon).map_err(install_error)?;
    for (key, value) in [
        ("CFBundleIdentifier", manifest.host_bundle_id.as_str()),
        ("CFBundleExecutable", manifest.host_app_name.as_str()),
        ("CFBundleDisplayName", manifest.host_app_name.as_str()),
        ("CFBundleName", manifest.host_app_name.as_str()),
        ("CFBundleIconFile", "AppIcon"),
        ("NSScreenCaptureUsageDescription", "Atmos Desktop Use captures the screen so agents can see and help with the interface you ask them to control."),
        ("NSAppleEventsUsageDescription", "Atmos Desktop Use uses Automation only when a requested action needs to communicate with another app."),
    ] {
        // For dictionary keys, plutil -replace both inserts missing keys and replaces existing values.
        let out = Command::new("plutil")
            .args(["-replace", key, "-string", value])
            .arg(&plist)
            .output()
            .map_err(install_error)?;
        if !out.status.success() {
            return Err(format!("Could not set {key} in the Desktop Use host."));
        }
    }
    if plist_value(&plist, "CFBundleIconName").is_some() {
        let out = Command::new("plutil")
            .args(["-remove", "CFBundleIconName"])
            .arg(&plist)
            .output()
            .map_err(install_error)?;
        if !out.status.success() {
            return Err("Could not select the Desktop Use host icon.".into());
        }
    }
    let signed = Command::new("codesign")
        .args(["--force", "--deep", "-s", "-"])
        .arg(dest)
        .output()
        .map_err(install_error)?;
    if !signed.status.success() || !host_matches(dest, manifest, Some(icon), None)? {
        return Err("Could not sign and verify the Desktop Use host.".into());
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for ent in fs::read_dir(src)? {
        let ent = ent?;
        let ty = ent.file_type()?;
        let from = ent.path();
        let to = dest.join(ent.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if ty.is_file() {
            fs::copy(&from, &to)?;
            #[cfg(unix)]
            {
                let meta = fs::metadata(&from)?;
                fs::set_permissions(&to, meta.permissions())?;
            }
        }
    }
    Ok(())
}

fn chrono_lite_now() -> String {
    // Avoid chrono dep; RFC3339-ish UTC via system date if available.
    // `-u` is required so the trailing `Z` is truthful (not local wall time).
    Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_manifest::EngineManifest;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn host_app_icon_asset_is_nonempty_icns() {
        assert!(HOST_APP_ICON_ICNS.len() > 1000);
        // icns magic
        assert_eq!(&HOST_APP_ICON_ICNS[0..4], b"icns");
    }

    #[test]
    fn cache_cleanup_only_removes_abandoned_installer_downloads() {
        let data = tempdir().unwrap();
        let cache = data.path().join("cache");
        let abandoned = cache.join(format!("{DOWNLOAD_STAGING_PREFIX}first"));
        fs::create_dir_all(&abandoned).unwrap();
        fs::write(abandoned.join(DOWNLOAD_PART), b"incomplete").unwrap();
        let unknown = cache.join("user-data");
        fs::create_dir(&unknown).unwrap();
        fs::write(unknown.join(DOWNLOAD_PART), b"keep").unwrap();
        fs::write(cache.join("previous-release.tar.gz"), b"keep").unwrap();
        discard_abandoned_downloads(data.path());
        assert!(!abandoned.exists());
        assert!(unknown.join(DOWNLOAD_PART).is_file());
        assert!(cache.join("previous-release.tar.gz").is_file());
    }

    #[test]
    fn raw_replacements_preserve_only_the_verified_host_icon_for_the_next_package() {
        let mut manifest = EngineManifest::embedded().unwrap();
        manifest.binaries.truncate(1);
        manifest.binaries[0].platform = current_platform().into();
        manifest.binaries[0].host_app_inner_path = Some("fixture.app".into());
        let icon = b"icns-selected-by-desktop".as_slice();
        let custom = Some(icon);
        let changed = Some(b"icns-unrecorded-image".as_slice());
        let digest = hex::encode(Sha256::digest(icon));
        for (before_raw, before_package) in [
            (custom, custom),
            (custom, changed),
            (custom, None),
            (changed, custom),
            (None, custom),
        ] {
            let data = tempdir().unwrap();
            let app = data
                .path()
                .join("host")
                .join(format!("{}.app", manifest.host_app_name));
            let path = app.join("Contents/Resources/AppIcon.icns");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let write_icon = |bytes: Option<&[u8]>| match bytes {
                Some(bytes) => fs::write(&path, bytes).unwrap(),
                None if path.exists() => fs::remove_file(&path).unwrap(),
                None => (),
            };
            write_icon(before_raw);
            fs::write(data.path().join("installed.json"), serde_json::json!({
                "engine_version":manifest.engine_version, "source":"archive", "host_icon_override_sha256":digest,
            }).to_string()).unwrap();
            let raw = data.path().join("raw");
            let bin = data.path().join("bin/engine");
            fs::write(&raw, b"raw client").unwrap();
            for _ in 0..2 {
                install_from_binary(&raw, data.path(), &bin, &manifest).unwrap();
                let receipt = InstallReceipt::read(data.path()).unwrap();
                assert_eq!(receipt.source, Some(InstallSource::RawBinary));
                assert_eq!(
                    receipt.host_icon_override_sha256.as_deref(),
                    (before_raw == custom).then_some(digest.as_str())
                );
            }
            write_icon(before_package);
            let retained = retained_host_icon(&app, data.path()).map(|(bytes, _)| bytes);
            assert_eq!(
                retained.as_deref(),
                if before_raw == custom && before_package == custom {
                    custom
                } else {
                    None
                }
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn signs_after_icon_and_plist_changes_and_never_edits_a_live_bundle() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("Driver.app");
        let macos = src.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::copy("/bin/echo", macos.join(VENDOR_HOST_EXECUTABLE)).unwrap();
        fs::write(src.join("Contents/Info.plist"), br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleExecutable</key><string>cua-driver</string><key>CFBundleIconName</key><string>CatalogIcon</string>
</dict></plist>"#).unwrap();
        let manifest = EngineManifest::embedded().unwrap();
        for catalog in [false, true] {
            if catalog {
                let resources = src.join("Contents/Resources");
                fs::create_dir_all(&resources).unwrap();
                fs::write(resources.join("Assets.car"), b"catalog fixture").unwrap();
            }
            let stage = tempfile::tempdir_in(dir.path()).unwrap();
            let app = stage.path().join("Atmos Desktop Use.app");
            let icon: &[u8] = if catalog {
                HOST_APP_ICON_ICNS
            } else {
                b"icns-test-fixture"
            };
            stage_host_app(&src, &app, &manifest, icon).unwrap();
            let plist = app.join("Contents/Info.plist");
            for key in [
                "NSScreenCaptureUsageDescription",
                "NSAppleEventsUsageDescription",
            ] {
                assert!(plist_value(&plist, key)
                    .unwrap()
                    .starts_with("Atmos Desktop Use "));
            }
            let signature = || {
                let out = Command::new("codesign")
                    .args(["-d", "--verbose=4"])
                    .arg(&app)
                    .output()
                    .unwrap();
                String::from_utf8(out.stderr)
                    .unwrap()
                    .lines()
                    .find(|s| s.starts_with("CDHash="))
                    .unwrap()
                    .to_owned()
            };
            let before = signature();
            let digest = hex::encode(Sha256::digest(icon));
            assert!(host_matches(&app, &manifest, Some(icon), None).unwrap());
            // A shell ensure accepts a prior custom choice only when the receipt records it.
            assert_eq!(host_matches(&app, &manifest, None, None).unwrap(), catalog);
            assert!(host_matches(&app, &manifest, None, Some(&digest)).unwrap());
            assert!(!host_matches(&app, &manifest, Some(b"other icon"), Some(&digest)).unwrap());
            fs::write(stage.path().join("installed.json"), serde_json::json!({
                "engine_version": manifest.engine_version, "source": "archive", "host_icon_override_sha256": digest,
            }).to_string()).unwrap();
            assert_eq!(
                retained_host_icon(&app, stage.path())
                    .map(|(bytes, _)| bytes)
                    .as_deref(),
                Some(icon)
            );
            assert_eq!(signature(), before);
            assert!(signature_valid(&app).unwrap());
            fs::write(
                app.join("Contents/Resources/AppIcon.icns"),
                b"damaged signature",
            )
            .unwrap();
            assert!(!host_matches(&app, &manifest, None, Some(&digest)).unwrap());
            assert!(retained_host_icon(&app, stage.path()).is_none());
        }
    }

    #[test]
    fn publishing_rolls_back_all_replaced_files_on_late_failure() {
        let dir = tempdir().unwrap();
        let staging = tempfile::tempdir_in(dir.path()).unwrap();
        let binaries = tempfile::tempdir_in(dir.path()).unwrap();
        let host = dir.path().join("host.app");
        fs::create_dir(&host).unwrap();
        fs::write(host.join("original"), b"prior").unwrap();
        let next_host = staging.path().join("host.app");
        fs::create_dir(&next_host).unwrap();
        let bin = dir.path().join("engine");
        fs::write(&bin, b"old").unwrap();
        let next_bin = binaries.path().join("engine");
        fs::write(&next_bin, b"new").unwrap();
        let receipt = dir.path().join("installed.json");
        fs::write(&receipt, b"old receipt").unwrap();
        let missing = staging.path().join("missing");
        assert!(publish_install(
            vec![
                (next_host, host.clone()),
                (next_bin, bin.clone()),
                (missing, receipt.clone())
            ],
            [staging, binaries]
        )
        .is_err());
        assert!(host.join("original").is_file());
        assert_eq!(fs::read(bin).unwrap(), b"old");
        assert_eq!(fs::read(receipt).unwrap(), b"old receipt");
    }

    #[test]
    fn install_from_local_tarball_fixture() {
        let dir = tempdir().unwrap();
        let data = dir.path().join("data");
        let engine_bin = data.join("bin").join("atmos-desktop-control");

        // Build a tiny tar.gz with fake engine binary.
        let staging = dir.path().join("stage/cua-driver-rs-0.73.7-darwin-arm64");
        fs::create_dir_all(&staging).unwrap();
        let mut f = File::create(staging.join("cua-driver")).unwrap();
        f.write_all(b"#!/bin/sh\necho fixture-engine\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                staging.join("cua-driver"),
                fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }

        let tar_path = dir.path().join("pkg.tar.gz");
        // tar czf
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&tar_path)
            .arg("-C")
            .arg(dir.path().join("stage"))
            .arg("cua-driver-rs-0.73.7-darwin-arm64")
            .status()
            .unwrap();
        assert!(status.success());

        let mut hasher = Sha256::new();
        let bytes = fs::read(&tar_path).unwrap();
        hasher.update(&bytes);
        let sha = hex::encode(hasher.finalize());

        let manifest = EngineManifest::embedded().unwrap();
        let mut entry = BinaryEntry {
            platform: "test".into(),
            url: "file://fixture".into(),
            sha256: sha,
            archive_kind: "tar_gz".into(),
            engine_inner_path: "cua-driver-rs-0.73.7-darwin-arm64/cua-driver".into(),
            host_app_inner_path: None,
        };

        let layout = install_from_archive(&tar_path, &entry, &data, &engine_bin, &manifest)
            .expect("install");
        assert!(layout.engine_bin.is_file());
        assert_eq!(
            fs::read(&layout.engine_bin).unwrap(),
            b"#!/bin/sh\necho fixture-engine\n"
        );
        let receipt = data.join("installed.json");
        let previous_receipt = fs::read(&receipt).unwrap();
        entry.host_app_inner_path = Some("missing.app".into());
        assert!(install_from_archive(&tar_path, &entry, &data, &engine_bin, &manifest).is_err());
        assert_eq!(fs::read(receipt).unwrap(), previous_receipt);
        assert_eq!(
            fs::read(engine_bin).unwrap(),
            b"#!/bin/sh\necho fixture-engine\n"
        );
    }
}
