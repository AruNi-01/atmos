use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{resolve_data_dir, resolve_engine_bin, resolve_state_path};
use crate::engine_manifest::{current_platform, EngineManifest};
use crate::host;
use crate::install::{self, host_app_path, InstallReceipt, InstallSource};
use crate::strings::{self, scrub_vendor, ERR_ENGINE_NOT_INSTALLED};

const REPAIR_ENGINE: &str =
    "Control engine needs repair or an update. Run atmos desktop-use driver ensure.";

/// Lifecycle phase of the optional control engine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DriverPhase {
    NotInstalled,
    Downloading,
    Installed,
    Ready,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DriverStatus {
    pub phase: DriverPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    pub installed: bool,
}

impl DriverStatus {
    pub fn into_result(self) -> Result<Self, String> {
        if self.phase == DriverPhase::Failed {
            Err(self
                .error
                .unwrap_or_else(|| "The Desktop Use driver operation failed.".into()))
        } else {
            Ok(self)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptureCapability {
    pub available: bool,
    pub platform: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DesktopUseStatus {
    pub product: String,
    pub data_dir: String,
    pub capture: CaptureCapability,
    pub driver: DriverStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_app_path: Option<String>,
    /// Version pinned by the Atmos-shipped manifest (desired).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<String>,
    /// Version recorded at last successful install (`installed.json`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<String>,
    /// A managed binary exists but needs the pinned package installed or repaired.
    pub update_available: bool,
    /// User chrome prefs (operation border toggle, idle clear).
    pub prefs: crate::prefs::DesktopUsePrefs,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EnsureOutcome {
    AlreadyInstalled { path: String },
    Installed { path: String },
    Failed { error: String },
}

/// Live daemon probe — **does not** start the engine (unlike `permission_doctor`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeCheck {
    pub installed: bool,
    pub phase: DriverPhase,
    /// A process accepted a connection to this installation's endpoint.
    pub daemon_running: bool,
    /// The serving engine answered the health probe with the pinned version.
    pub daemon_responding: bool,
    /// True when installed and daemon is responding.
    pub healthy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessibility: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_recording: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    phase: DriverPhase,
    #[serde(default)]
    error: Option<String>,
    /// Download/install fraction in `0.0..=1.0` while phase is `Downloading`.
    #[serde(default)]
    progress: Option<f32>,
}

pub struct DesktopUseManager {
    data_dir: PathBuf,
    engine_bin: PathBuf,
    state_path: PathBuf,
}

struct InstallLock(fs::File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        // A concurrent fork can briefly retain a duplicate before exec. End
        // our operation's lock even if the duplicate has not yet been closed.
        let _ = self.0.unlock();
    }
}

impl Default for DesktopUseManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopUseManager {
    pub fn new() -> Self {
        let data_dir = resolve_data_dir();
        let engine_bin = resolve_engine_bin();
        let state_path = resolve_state_path();
        Self {
            data_dir,
            engine_bin,
            state_path,
        }
    }

    pub fn with_paths(data_dir: impl Into<PathBuf>, engine_bin: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let engine_bin = engine_bin.into();
        let state_path = data_dir.join("state.json");
        Self {
            data_dir,
            engine_bin,
            state_path,
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn socket_path(&self) -> PathBuf {
        host::default_socket_path(&self.data_dir)
    }

    pub fn host_app_path(&self) -> Option<PathBuf> {
        self.active_host_app(
            &EngineManifest::load().ok()?,
            InstallReceipt::read(&self.data_dir).as_ref(),
        )
    }

    fn active_host_app(
        &self,
        manifest: &EngineManifest,
        receipt: Option<&InstallReceipt>,
    ) -> Option<PathBuf> {
        // A raw install contains no macOS permission host. Keep any older signed bundle
        // on disk for the next packaged ensure, without launching its stale executable.
        if receipt?.source != Some(InstallSource::Archive) {
            return None;
        }
        host_app_path(&self.data_dir, manifest)
    }

    pub fn status(&self) -> DesktopUseStatus {
        let installed = self.engine_bin.is_file();
        let persisted = self.load_state();
        let phase = if installed {
            match persisted.as_ref().map(|s| &s.phase) {
                Some(DriverPhase::Stopped) => DriverPhase::Stopped,
                Some(DriverPhase::Failed) => DriverPhase::Failed,
                Some(DriverPhase::Downloading) => DriverPhase::Downloading,
                Some(DriverPhase::Ready) => DriverPhase::Ready,
                _ => DriverPhase::Installed,
            }
        } else {
            match persisted.as_ref().map(|s| &s.phase) {
                Some(DriverPhase::Failed) => DriverPhase::Failed,
                Some(DriverPhase::Downloading) => DriverPhase::Downloading,
                _ => DriverPhase::NotInstalled,
            }
        };

        let progress = if matches!(phase, DriverPhase::Downloading) {
            persisted
                .as_ref()
                .and_then(|s| s.progress)
                .map(|p| p.clamp(0.0, 1.0))
        } else {
            None
        };
        let mut error = persisted.and_then(|s| s.error);
        let manifest = EngineManifest::load().ok();
        let receipt = InstallReceipt::read(&self.data_dir);
        let host_app = manifest
            .as_ref()
            .and_then(|m| self.active_host_app(m, receipt.as_ref()));
        let pinned_version = manifest.as_ref().map(|m| m.engine_version.clone());
        let installed_version = receipt
            .as_ref()
            .filter(|_| installed)
            .map(|r| r.engine_version.clone());
        let engine = manifest
            .as_ref()
            .zip(receipt.as_ref())
            .and_then(|(m, r)| self.selected_engine(m, r));
        let incomplete = installed
            && pinned_version.is_some()
            && engine.is_none()
            && (installed_version.is_none() || installed_version == pinned_version);
        let update_available = installed
            && pinned_version.is_some()
            && (installed_version != pinned_version || incomplete);
        let phase =
            if incomplete && !matches!(phase, DriverPhase::Downloading | DriverPhase::Stopped) {
                error.get_or_insert_with(|| REPAIR_ENGINE.into());
                DriverPhase::Failed
            } else if matches!(phase, DriverPhase::Ready)
                && (update_available || pinned_version.is_none())
            {
                DriverPhase::Installed
            } else {
                phase
            };

        DesktopUseStatus {
            product: strings::PRODUCT_NAME.to_string(),
            data_dir: self.data_dir.display().to_string(),
            capture: capture_capability(),
            driver: DriverStatus {
                phase,
                progress,
                error: error.map(|e| scrub_vendor(&e)),
                engine_path: engine.map(|path| path.display().to_string()),
                engine_version: installed_version.clone(),
                installed,
            },
            prefs: crate::prefs::load_prefs(),
            host_app_name: manifest.as_ref().map(|m| m.host_app_name.clone()),
            host_app_path: host_app.map(|p| p.display().to_string()),
            pinned_version,
            installed_version,
            update_available,
        }
    }

    pub fn ensure_driver(&self, force: bool) -> EnsureOutcome {
        self.ensure_driver_from(force, None)
    }

    fn operation_lock(&self) -> Result<InstallLock, String> {
        fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.data_dir.join("install.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(InstallLock(lock))
    }

    /// Ensure control engine is present.
    ///
    /// Order:
    /// 1. explicit `source_path` file (raw binary copy)
    /// 2. `ATMOS_DESKTOP_USE_ENGINE_SOURCE` env (raw binary)
    /// 3. `ATMOS_DESKTOP_USE_ENGINE_ARCHIVE` or network pin download + extract
    pub fn ensure_driver_from(&self, force: bool, source_path: Option<&Path>) -> EnsureOutcome {
        let _lock = match self.operation_lock() {
            Ok(lock) => lock,
            Err(error) => return EnsureOutcome::Failed { error },
        };
        match self.try_ensure_driver(force, source_path) {
            Ok(outcome) => outcome,
            Err(error) => {
                let error = scrub_vendor(&error);
                self.save_state(DriverPhase::Failed, Some(error.clone()), None);
                EnsureOutcome::Failed { error }
            }
        }
    }

    fn try_ensure_driver(
        &self,
        force: bool,
        source: Option<&Path>,
    ) -> Result<EnsureOutcome, String> {
        install::discard_abandoned_downloads(&self.data_dir);
        let manifest = EngineManifest::load()?;
        let path = self.engine_bin.display().to_string();
        let source = source
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("ATMOS_DESKTOP_USE_ENGINE_SOURCE").map(PathBuf::from));
        let host = host_app_path(&self.data_dir, &manifest);
        let wanted = if source.is_some() {
            InstallSource::RawBinary
        } else {
            InstallSource::Archive
        };
        let existing = InstallReceipt::read(&self.data_dir)
            .filter(|r| !force && r.source == Some(wanted))
            .and_then(|receipt| {
                let engine = self.selected_engine(&manifest, &receipt)?;
                Some((receipt, engine))
            });
        if let Some((receipt, engine)) = existing {
            let host_ok = match (wanted, host.as_deref()) {
                (InstallSource::Archive, Some(app)) => {
                    install::installed_host_matches(app, &manifest, &receipt)?
                }
                _ => true,
            };
            if host_ok {
                if wanted == InstallSource::Archive {
                    host::ensure_daemon(&engine, &self.socket_path(), host.as_deref())?;
                    self.save_state(DriverPhase::Ready, None, None);
                } else {
                    self.save_state(DriverPhase::Installed, None, None);
                }
                return Ok(EnsureOutcome::AlreadyInstalled { path });
            }
        }

        self.save_state(DriverPhase::Downloading, None, Some(0.0));
        let phase = if let Some(src) = source {
            let output = std::process::Command::new(&src)
                .arg("--version")
                .output()
                .map_err(|e| format!("Could not verify control engine version: {e}"))?;
            if !output.status.success()
                || String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .last()
                    != Some(manifest.engine_version.as_str())
            {
                return Err(format!(
                    "Expected control engine version {}.",
                    manifest.engine_version
                ));
            }
            install::install_from_binary(&src, &self.data_dir, &self.engine_bin, &manifest)?;
            DriverPhase::Installed
        } else {
            let layout =
                install::download_and_install(&self.data_dir, &self.engine_bin, &manifest, |p| {
                    self.save_state(DriverPhase::Downloading, None, Some(p));
                })?;
            host::ensure_daemon(
                &self.require_engine()?,
                &self.socket_path(),
                layout.host_app.as_deref(),
            )?;
            DriverPhase::Ready
        };
        self.save_state(phase, None, None);
        Ok(EnsureOutcome::Installed { path })
    }

    pub fn stop_driver(&self) -> DriverStatus {
        let _lock = match self.operation_lock() {
            Ok(lock) => lock,
            Err(error) => return self.failed_status(error),
        };
        let _ = crate::highlight::clear_highlight_in(&self.data_dir);
        if self.engine_bin.is_file() {
            if let Err(error) = host::stop_daemon(&self.engine_bin, &self.socket_path()) {
                return self.failed_status(error);
            }
            self.save_state(DriverPhase::Stopped, None, None);
        }
        self.status().driver
    }

    fn failed_status(&self, error: String) -> DriverStatus {
        let error = scrub_vendor(&error);
        self.save_state(DriverPhase::Failed, Some(error.clone()), None);
        DriverStatus {
            phase: DriverPhase::Failed,
            error: Some(error),
            progress: None,
            ..self.status().driver
        }
    }

    /// Stop then start the control engine daemon (binary must already be installed).
    pub fn restart_driver(&self) -> Result<DriverStatus, String> {
        let _lock = self.operation_lock()?;
        let _ = crate::highlight::clear_highlight_in(&self.data_dir);
        let restart = || {
            let engine = self.require_engine()?;
            let sock = self.socket_path();
            host::stop_daemon(&engine, &sock)?;
            host::ensure_daemon(&engine, &sock, self.host_app_path().as_deref())
        };
        if let Err(error) = restart() {
            self.save_state(DriverPhase::Failed, Some(error.clone()), None);
            return Err(error);
        }
        self.save_state(DriverPhase::Ready, None, None);
        Ok(self.status().driver)
    }

    pub fn uninstall_driver(&self) -> DriverStatus {
        let _lock = match self.operation_lock() {
            Ok(lock) => lock,
            Err(error) => return self.failed_status(error),
        };
        let _ = crate::highlight::clear_highlight_in(&self.data_dir);
        if let Err(error) = host::stop_daemon(&self.engine_bin, &self.socket_path()) {
            return self.failed_status(error);
        }
        if self.engine_bin.is_file() {
            if let Err(error) = fs::remove_file(&self.engine_bin) {
                return self.failed_status(error.to_string());
            }
        }
        // Keep host app for re-grant; remove runtime cache optionally.
        self.save_state(DriverPhase::NotInstalled, None, None);
        self.status().driver
    }

    fn selected_engine(
        &self,
        manifest: &EngineManifest,
        receipt: &InstallReceipt,
    ) -> Option<PathBuf> {
        if !self.engine_bin.is_file() || receipt.engine_version != manifest.engine_version {
            return None;
        }
        match receipt.source? {
            InstallSource::RawBinary => Some(self.engine_bin.clone()),
            InstallSource::Archive => {
                let entry = manifest.find_for_platform(current_platform())?;
                if entry.host_app_inner_path.is_some() {
                    // macOS uses the canonical wire client and the branded host's executable.
                    install::resolve_host_serve_bin(&host_app_path(&self.data_dir, manifest)?)?;
                    return Some(self.engine_bin.clone());
                }
                // Windows UIA and Linux Wayland helpers must stay next to the serving binary.
                let path = self
                    .data_dir
                    .join("runtime")
                    .join(&manifest.engine_version)
                    .join(&entry.engine_inner_path);
                path.is_file().then_some(path)
            }
            InstallSource::Unknown => None,
        }
    }

    pub fn require_engine(&self) -> Result<PathBuf, String> {
        if !self.engine_bin.is_file() {
            return Err(ERR_ENGINE_NOT_INSTALLED.to_string());
        }
        let manifest = EngineManifest::load()?;
        InstallReceipt::read(&self.data_dir)
            .and_then(|receipt| self.selected_engine(&manifest, &receipt))
            .ok_or_else(|| REPAIR_ENGINE.into())
    }

    /// Probe whether the control engine daemon is actually running.
    ///
    /// Unlike [`crate::doctor::permission_doctor`], this **never** starts the daemon.
    pub fn runtime_check(&self) -> RuntimeCheck {
        let status = self.status();
        let installed = status.driver.installed;
        let phase = status.driver.phase.clone();
        if !installed {
            return RuntimeCheck {
                installed: false,
                phase,
                daemon_running: false,
                daemon_responding: false,
                healthy: false,
                accessibility: None,
                screen_recording: None,
                engine_version: None,
            };
        }

        let socket = self.socket_path();
        let daemon_running = host::is_daemon_alive(&socket);
        let mut daemon_responding = false;
        let mut accessibility = None;
        let mut screen_recording = None;

        if daemon_running {
            if let Ok(engine) = self.require_engine() {
                daemon_responding = host::daemon_responds(&engine, &socket);
                if daemon_responding {
                    // Best-effort live TCC read without ensure_daemon (socket already up).
                    if let Ok(v) = host::live_permissions_status(&engine, &socket) {
                        accessibility = v.get("accessibility").and_then(|x| x.as_bool());
                        screen_recording = v.get("screen_recording").and_then(|x| x.as_bool());
                    }
                }
            }
        }

        let healthy =
            daemon_responding && !matches!(phase, DriverPhase::Stopped | DriverPhase::Failed);

        RuntimeCheck {
            installed: true,
            phase,
            daemon_running,
            daemon_responding,
            healthy,
            accessibility,
            screen_recording,
            engine_version: status.driver.engine_version,
        }
    }

    pub fn open_permission_grant(&self) -> Result<host::PermissionGrantOutcome, String> {
        self.open_permission_grant_target(host::PermissionGrantTarget::All)
    }

    pub fn open_permission_grant_target(
        &self,
        target: host::PermissionGrantTarget,
    ) -> Result<host::PermissionGrantOutcome, String> {
        let engine = self.require_engine()?;
        host::open_host_permission_grant(
            self.host_app_path().as_deref(),
            &engine,
            &self.socket_path(),
            &self.data_dir,
            target,
        )
    }

    fn load_state(&self) -> Option<PersistedState> {
        let read =
            || serde_json::from_slice::<PersistedState>(&fs::read(&self.state_path).ok()?).ok();
        let state = read()?;
        if state.phase != DriverPhase::Downloading {
            return Some(state);
        }
        let read_lock = fs::File::open(self.data_dir.join("install.lock"))
            .map_err(fs::TryLockError::Error)
            .and_then(|file| file.try_lock_shared().map(|()| InstallLock(file)));
        let _read_lock = match read_lock {
            Ok(lock) => Some(lock),
            Err(fs::TryLockError::WouldBlock) => return Some(state),
            Err(fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(fs::TryLockError::Error(error)) => {
                return Some(PersistedState {
                    phase: DriverPhase::Failed,
                    progress: None,
                    error: Some(format!(
                        "Could not check the Desktop Use installation: {error}"
                    )),
                })
            }
        };
        // An installer may have completed between reading state and taking the
        // lock. Only an unchanged in-progress marker is an interrupted install.
        let mut current = read()?;
        if current.phase == DriverPhase::Downloading {
            current.phase = DriverPhase::Failed;
            current.progress = None;
            current.error = Some("The previous Desktop Use installation was interrupted. Run atmos desktop-use driver ensure to retry.".into());
        }
        Some(current)
    }

    fn save_state(&self, phase: DriverPhase, error: Option<String>, progress: Option<f32>) {
        let _ = fs::create_dir_all(&self.data_dir);
        let state = PersistedState {
            phase,
            error,
            progress,
        };
        if let Ok(file) = tempfile::NamedTempFile::new_in(&self.data_dir) {
            if serde_json::to_writer_pretty(file.as_file(), &state).is_ok() {
                let _ = file.persist(&self.state_path);
            }
        }
    }
}

fn capture_capability() -> CaptureCapability {
    if cfg!(target_os = "macos") {
        CaptureCapability {
            available: true,
            platform: "macos".into(),
            reason: None,
        }
    } else if cfg!(target_os = "linux") {
        CaptureCapability {
            available: false,
            platform: "linux".into(),
            reason: Some("Desktop capture is limited on Linux in this build".into()),
        }
    } else if cfg!(target_os = "windows") {
        CaptureCapability {
            available: false,
            platform: "windows".into(),
            reason: Some("Desktop capture is limited on Windows in this build".into()),
        }
    } else {
        CaptureCapability {
            available: false,
            platform: "unknown".into(),
            reason: Some(strings::ERR_CAPTURE_UNSUPPORTED.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn status_not_installed_by_default() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("bin").join("atmos-desktop-control");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let st = mgr.status();
        assert_eq!(st.product, "Desktop Use");
        assert!(!st.driver.installed);
        assert_eq!(st.driver.phase, DriverPhase::NotInstalled);
        assert_eq!(st.host_app_name.as_deref(), Some("Atmos Desktop Use"));
        assert!(!strings::contains_vendor_brand(&st.product));
    }

    #[test]
    fn interrupted_download_offers_retry_only_after_the_installer_releases_its_lock() {
        let dir = tempdir().unwrap();
        let mgr = DesktopUseManager::with_paths(dir.path(), dir.path().join("bin/engine"));
        let lock = mgr.operation_lock().unwrap();
        let inherited_descriptor = lock.0.try_clone().unwrap();
        mgr.save_state(DriverPhase::Downloading, None, Some(0.5));
        let downloading = mgr.status().driver;
        assert_eq!(downloading.phase, DriverPhase::Downloading);
        assert_eq!(downloading.progress, Some(0.5));
        drop(lock);
        let stopped = mgr.status().driver;
        assert_eq!(stopped.phase, DriverPhase::Failed);
        assert!(stopped.progress.is_none());
        assert!(stopped.error.unwrap().contains("retry"));
        drop(inherited_descriptor);
    }

    #[test]
    fn stop_and_uninstall_report_lock_errors_even_if_status_cannot_be_written() {
        let dir = tempdir().unwrap();
        let data = dir.path().join("not-a-directory");
        fs::write(&data, b"invalid installation directory").unwrap();
        let manager = DesktopUseManager::with_paths(&data, data.join("bin/engine"));
        for result in [manager.stop_driver(), manager.uninstall_driver()] {
            assert_eq!(result.phase, DriverPhase::Failed);
            assert!(result.error.is_some());
            assert!(result.into_result().is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn ensure_refreshes_a_stale_install_without_force() {
        let dir = tempdir().unwrap();
        let src_dir = tempdir().unwrap();
        let src = src_dir.path().join("fake-engine");
        write_test_engine(&src);
        let engine = dir.path().join("bin").join("atmos-desktop-control");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        fs::create_dir_all(engine.parent().unwrap()).unwrap();
        fs::write(&engine, b"older engine").unwrap();
        assert!(mgr.status().update_available);
        assert!(mgr.status().driver.engine_version.is_none());
        fs::write(
            dir.path().join("installed.json"),
            br#"{"engine_version":"0.19.2"}"#,
        )
        .unwrap();
        assert!(mgr.require_engine().is_err());
        let path = engine.display().to_string();
        assert_eq!(
            mgr.ensure_driver_from(false, Some(&src)),
            EnsureOutcome::Installed { path: path.clone() }
        );
        assert_eq!(
            mgr.ensure_driver_from(false, Some(&src)),
            EnsureOutcome::AlreadyInstalled { path }
        );
        let status = mgr.status();
        assert!(!status.update_available);
        assert_eq!(status.driver.phase, DriverPhase::Installed);
        assert_eq!(status.installed_version, status.pinned_version);
        assert_eq!(mgr.require_engine().unwrap(), engine);
    }

    #[test]
    fn update_available_when_installed_version_differs_from_pin() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("bin").join("atmos-desktop-control");
        fs::create_dir_all(engine.parent().unwrap()).unwrap();
        fs::write(&engine, b"fake").unwrap();
        fs::write(
            dir.path().join("installed.json"),
            br#"{"engine_version":"0.0.1","host_app_name":"Atmos Desktop Use"}"#,
        )
        .unwrap();
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let st = mgr.status();
        assert!(st.driver.installed);
        assert_eq!(st.installed_version.as_deref(), Some("0.0.1"));
        assert_eq!(st.pinned_version.as_deref(), Some("0.73.7"));
        assert!(st.update_available);
        assert_eq!(st.driver.phase, DriverPhase::Installed);
    }

    #[cfg(unix)]
    #[test]
    fn wrong_source_preserves_installed_binary_and_its_version() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("source");
        write_test_engine(&src);
        let engine = dir.path().join("bin/atmos-desktop-control");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        fs::create_dir_all(engine.parent().unwrap()).unwrap();
        fs::write(&engine, b"previous engine").unwrap();
        fs::write(
            dir.path().join("installed.json"),
            br#"{"engine_version":"0.19.2"}"#,
        )
        .unwrap();
        fs::write(&src, "#!/bin/sh\necho 'control engine 0.17.0'\n").unwrap();
        let outcome = mgr.ensure_driver_from(false, Some(&src));
        let EnsureOutcome::Failed { error } = outcome else {
            panic!("expected a version mismatch")
        };
        assert!(error.contains("0.73.7"));
        let status = mgr.status();
        assert_eq!(status.driver.error.as_deref(), Some(error.as_str()));
        assert_eq!(status.driver.phase, DriverPhase::Failed);
        assert_eq!(status.installed_version.as_deref(), Some("0.19.2"));
        assert!(status.update_available);
        assert_eq!(fs::read(engine).unwrap(), b"previous engine");
    }

    #[test]
    fn untagged_and_unknown_sources_report_the_recorded_pin_and_offer_repair() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("engine");
        fs::write(&engine, b"canonical binary").unwrap();
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let manifest = EngineManifest::embedded().unwrap();
        for source in [serde_json::Value::Null, serde_json::json!("unknown-format")] {
            let mut receipt = serde_json::json!({"engine_version": manifest.engine_version});
            if !source.is_null() {
                receipt["source"] = source;
            }
            fs::write(dir.path().join("installed.json"), receipt.to_string()).unwrap();
            mgr.save_state(DriverPhase::Ready, None, None);
            let status = mgr.status();
            assert_eq!(
                status.installed_version,
                Some(manifest.engine_version.clone())
            );
            assert!(status.update_available);
            assert_eq!(status.driver.phase, DriverPhase::Failed);
            assert!(status.driver.engine_path.is_none());
            assert_eq!(status.driver.error.as_deref(), Some(REPAIR_ENGINE));
            assert_eq!(mgr.require_engine().unwrap_err(), REPAIR_ENGINE);
            assert_eq!(
                mgr.stop_driver().into_result().unwrap().phase,
                DriverPhase::Stopped
            );
            assert!(mgr.status().update_available);
            assert_eq!(mgr.require_engine().unwrap_err(), REPAIR_ENGINE);
        }
        // Older CLI raw installs already used this source marker.
        let legacy_raw =
            serde_json::json!({"engine_version": manifest.engine_version, "source": "raw_binary"});
        fs::write(dir.path().join("installed.json"), legacy_raw.to_string()).unwrap();
        assert_eq!(mgr.require_engine().unwrap(), engine);
    }

    #[cfg(unix)]
    #[test]
    fn same_pin_raw_replacement_and_ordinary_package_retry_use_the_selected_engine() {
        use sha2::{Digest, Sha256};
        use std::os::unix::{
            fs::{symlink, PermissionsExt},
            net::UnixListener,
        };
        use std::process::Command;
        const FIXTURE: &str = "ATMOS_TEST_INSTALL_SOURCE_FIXTURE";
        if std::env::var_os(FIXTURE).is_none() {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            let package = root.path().join("payload");
            fs::create_dir(&package).unwrap();
            let manifest_path = root.path().join("manifest.json");
            let mut manifest = EngineManifest::embedded().unwrap();
            let driver = package.join("driver");
            let report = serde_json::json!({"driver_version": manifest.engine_version, "checks":[
                {"name":"bundle_identity", "data":{"bundle_identifier":manifest.host_bundle_id,"identity_source":"current_process"}}
            ]});
            fs::write(&driver, format!("#!/bin/sh\nif [ \"$1\" = call ]; then echo '{report}'; else cat \"$(dirname \"$0\")/helper\"; fi\n")).unwrap();
            fs::set_permissions(&driver, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(package.join("helper"), "packaged helper").unwrap();
            // The private listener becomes reachable exactly when the package is published.
            symlink(root.path().join("test.sock"), package.join("test-endpoint")).unwrap();
            let archive = root.path().join("package.tar.gz");
            assert!(Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(root.path())
                .arg("payload")
                .status()
                .unwrap()
                .success());
            manifest.binaries = vec![crate::engine_manifest::BinaryEntry {
                platform: current_platform().into(),
                url: "https://invalid.example/package.tar.gz".into(),
                sha256: hex::encode(Sha256::digest(fs::read(&archive).unwrap())),
                archive_kind: "tar_gz".into(),
                engine_inner_path: "payload/driver".into(),
                host_app_inner_path: None,
            }];
            fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact","manager::tests::same_pin_raw_replacement_and_ordinary_package_retry_use_the_selected_engine"])
                .env(FIXTURE, root.path())
                .env(crate::engine_manifest::MANIFEST_ENV, manifest_path)
                .env("ATMOS_DESKTOP_USE_ENGINE_ARCHIVE", archive)
                .env("ATMOS_DESKTOP_USE_SKIP_DOWNLOAD", "1")
                .env_remove("ATMOS_DESKTOP_USE_ENGINE_SOURCE").output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }
        let root = PathBuf::from(std::env::var_os(FIXTURE).unwrap());
        let data = root.join("install");
        let bin = data.join("bin/engine");
        let mgr = DesktopUseManager::with_paths(&data, &bin);
        let manifest = EngineManifest::load().unwrap();
        let layout = install::download_and_install(&data, &bin, &manifest, |_| {}).unwrap();
        let packaged = layout.runtime_dir.join("payload/driver");
        let run_selected = || {
            Command::new(mgr.require_engine().unwrap())
                .output()
                .unwrap()
                .stdout
        };
        assert_eq!(mgr.require_engine().unwrap(), packaged);
        assert_eq!(
            mgr.status().driver.engine_path.as_deref(),
            packaged.to_str()
        );
        assert_eq!(run_selected(), b"packaged helper");

        fs::remove_file(&packaged).unwrap();
        assert!(mgr.status().update_available);
        assert_eq!(mgr.require_engine().unwrap_err(), REPAIR_ENGINE);
        fs::copy(&bin, &packaged).unwrap();
        let raw = root.join("raw");
        write_test_engine(&raw);
        assert!(matches!(
            mgr.ensure_driver_from(true, Some(&raw)),
            EnsureOutcome::Installed { .. }
        ));
        assert_eq!(mgr.require_engine().unwrap(), bin);
        assert_eq!(mgr.status().driver.engine_path.as_deref(), bin.to_str());
        assert!(String::from_utf8(run_selected())
            .unwrap()
            .contains(&manifest.engine_version));
        assert!(packaged.is_file());

        let archive = root.join("package.tar.gz");
        let saved_archive = fs::read(&archive).unwrap();
        fs::write(&archive, b"bad checksum").unwrap();
        let EnsureOutcome::Failed { error } = mgr.ensure_driver(false) else {
            panic!("expected failed package verification")
        };
        assert!(error.contains("checksum mismatch"), "{error}");
        assert_eq!(mgr.require_engine().unwrap(), bin);
        assert_eq!(fs::read(&bin).unwrap(), fs::read(raw).unwrap());

        fs::write(&archive, saved_archive).unwrap();
        let endpoint = packaged.with_file_name("test-endpoint");
        fs::remove_file(&endpoint).unwrap();
        symlink(&endpoint, mgr.socket_path()).unwrap();
        let _listener = UnixListener::bind(root.join("test.sock")).unwrap();
        assert!(matches!(
            mgr.ensure_driver(false),
            EnsureOutcome::Installed { .. }
        ));
        assert_eq!(mgr.status().driver.phase, DriverPhase::Ready);
        assert_eq!(mgr.require_engine().unwrap(), packaged);
        assert_eq!(run_selected(), b"packaged helper");
    }

    #[test]
    fn ensure_without_network_or_fixture_fails_vendor_free() {
        if std::env::var_os("ATMOS_TEST_OFFLINE_ENSURE").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "manager::tests::ensure_without_network_or_fixture_fails_vendor_free",
                ])
                .env("ATMOS_TEST_OFFLINE_ENSURE", "1")
                .env("ATMOS_DESKTOP_USE_SKIP_DOWNLOAD", "1")
                .env_remove("ATMOS_DESKTOP_USE_ENGINE_SOURCE")
                .env_remove("ATMOS_DESKTOP_USE_ENGINE_ARCHIVE")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let dir = tempdir().unwrap();
        let engine = dir.path().join("bin").join("atmos-desktop-control");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let out = mgr.ensure_driver_from(true, None);
        match out {
            EnsureOutcome::Failed { error } => {
                assert!(!error.is_empty());
                assert!(!strings::contains_vendor_brand(&error));
            }
            other => panic!("expected failed, got {other:?}"),
        }
    }

    #[cfg(unix)]
    fn write_test_engine(src: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let pin = EngineManifest::embedded().unwrap().engine_version;
        fs::write(src, format!("#!/bin/sh\necho 'control engine {pin}'\n")).unwrap();
        fs::set_permissions(src, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn stop_and_uninstall() {
        let dir = tempdir().unwrap();
        let src_dir = tempdir().unwrap();
        let src = src_dir.path().join("fake-engine");
        write_test_engine(&src);
        let engine = dir.path().join("bin").join("atmos-desktop-control");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let _ = mgr.ensure_driver_from(false, Some(&src));
        let overlay = dir.path().join("highlight.json");
        fs::write(&overlay, b"{}").unwrap();
        let stopped = mgr.stop_driver();
        assert!(!overlay.exists());
        assert_eq!(stopped.phase, DriverPhase::Stopped);
        let un = mgr.uninstall_driver();
        assert!(!un.installed);
        assert_eq!(un.phase, DriverPhase::NotInstalled);
    }
}
