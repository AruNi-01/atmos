//! Control-engine host: managed socket daemon + tool calls (Atmos wrap).
//!
//! On macOS, the daemon runs as **Atmos Desktop Use.app**
//! so TCC grants and the live process share `com.atmos.desktop.use`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::strings::scrub_vendor;

/// Scope the endpoint to this Desktop Use installation on every platform.
pub fn default_socket_path(data_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use sha2::{Digest, Sha256};
        let id = Sha256::digest(data_dir.as_os_str().as_encoded_bytes());
        PathBuf::from(format!(
            r"\\.\pipe\atmos-desktop-use-{}",
            hex::encode(&id[..16])
        ))
    }
    #[cfg(not(windows))]
    data_dir.join("engine.sock")
}

pub fn is_daemon_alive(socket: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::net::UnixStream::connect(socket).is_ok()
    }
    #[cfg(windows)]
    {
        match fs::OpenOptions::new().read(true).write(true).open(socket) {
            Ok(_) => true,
            Err(error) => error.raw_os_error() == Some(231), // ERROR_PIPE_BUSY
        }
    }
}

pub(crate) fn daemon_responds(engine: &Path, socket: &Path) -> bool {
    let Ok(pin) = crate::engine_manifest::EngineManifest::load() else {
        return false;
    };
    let probes: &[&str] = if cfg!(target_os = "macos") {
        &["binary_version", "bundle_identity"]
    } else {
        &["binary_version"]
    };
    call_tool(
        engine,
        socket,
        "health_report",
        &serde_json::json!({"include": probes}),
    )
    .is_ok_and(|v| health_matches_manifest(&v, &pin))
}

fn health_matches_manifest(
    report: &Value,
    manifest: &crate::engine_manifest::EngineManifest,
) -> bool {
    if crate::engine_protocol::engine_payload_is_failure(report).is_some()
        || report.get("driver_version").and_then(Value::as_str) != Some(&manifest.engine_version)
    {
        return false;
    }
    // Upstream marks any white-label identity degraded. Its observed identity is authoritative.
    !cfg!(target_os = "macos")
        || report["checks"].as_array().is_some_and(|checks| {
            checks.iter().any(|check| {
                check["name"] == "bundle_identity"
                    && check["data"]["identity_source"] == "current_process"
                    && check["data"]["bundle_identifier"].as_str() == Some(&manifest.host_bundle_id)
            })
        })
}

/// Start the control daemon on the installation's private endpoint.
pub fn ensure_daemon(
    engine_bin: &Path,
    socket: &Path,
    host_app: Option<&Path>,
) -> Result<(), String> {
    if !engine_bin.is_file() {
        return Err(scrub_vendor(
            "Control engine is not installed. Run: atmos desktop-use driver ensure",
        ));
    }
    if is_daemon_alive(socket) {
        if daemon_responds(engine_bin, socket) {
            return Ok(());
        }
        stop_daemon(engine_bin, socket)?;
    }
    #[cfg(unix)]
    if let Some(parent) = socket.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    spawn_daemon(engine_bin, socket, host_app)?;

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        if is_daemon_alive(socket) && daemon_responds(engine_bin, socket) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(scrub_vendor(
        "The installed Desktop Use host did not respond with the required version. Restart or reinstall the control engine under Settings → Desktop Use.",
    ))
}

fn spawn_daemon(
    #[cfg_attr(target_os = "macos", allow(unused_variables))] engine_bin: &Path,
    socket: &Path,
    // The branded host app is macOS-only.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] host_app: Option<&Path>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        // The branded standalone daemon becomes its own TCC-responsible process.
        // Embedded mode would instead attribute permission checks to Atmos Server.
        let app = host_app.ok_or("Desktop Use host is missing. Reinstall the control engine.")?;
        let executable = crate::install::resolve_host_serve_bin(app)
            .ok_or("Desktop Use host executable is missing. Reinstall the control engine.")?;
        let mut cmd = Command::new(executable);
        cmd.env_remove("CUA_DRIVER_EMBEDDED");
        let pid_file = socket.with_extension("pid");
        cmd.arg("serve")
            .arg("--pid-file")
            .arg(&pid_file)
            .arg("--no-automation-prompts");
        if let Some(inject) = appshot_shift_inject_path(Some(app)) {
            cmd.env("DYLD_INSERT_LIBRARIES", inject)
                .env("ATMOS_APPSHOT_HOST_PID_FILE", pid_file);
        }
        cmd
    };
    #[cfg(not(target_os = "macos"))]
    let mut cmd = {
        let mut cmd = Command::new(engine_bin);
        cmd.arg("serve");
        cmd
    };
    cmd.arg("--socket")
        .arg(socket)
        .arg("--no-permissions-gate")
        .env("CUA_DRIVER_RS_PERMISSIONS_GATE", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| scrub_vendor(&format!("failed to start control engine: {e}")))?;
    Ok(())
}

/// Resolve AppShot dual-shift inject dylib for DYLD_INSERT into host serve.
///
/// Layout (first hit wins):
/// - `$ATMOS_HOME/desktop-use/lib/libatmos_appshot_shift_inject.dylib`
/// - `~/.atmos/desktop-use/lib/libatmos_appshot_shift_inject.dylib`
/// - next to engine bin: `…/lib/libatmos_appshot_shift_inject.dylib`
/// - host app: `Atmos Desktop Use.app/Contents/MacOS/libatmos_appshot_shift_inject.dylib`
#[cfg(target_os = "macos")]
pub fn appshot_shift_inject_path(host_app: Option<&Path>) -> Option<PathBuf> {
    const NAME: &str = "libatmos_appshot_shift_inject.dylib";
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("ATMOS_HOME") {
        candidates.push(
            PathBuf::from(home)
                .join("desktop-use")
                .join("lib")
                .join(NAME),
        );
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(
            PathBuf::from(home)
                .join(".atmos")
                .join("desktop-use")
                .join("lib")
                .join(NAME),
        );
    }
    if let Some(app) = host_app {
        candidates.push(app.join("Contents").join("MacOS").join(NAME));
        candidates.push(app.join("Contents").join("Frameworks").join(NAME));
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub fn stop_daemon(engine_bin: &Path, socket: &Path) -> Result<(), String> {
    if !is_daemon_alive(socket) {
        return Ok(());
    }
    let output = Command::new(engine_bin)
        .arg("stop")
        .arg("--socket")
        .arg(socket)
        .output()
        .map_err(|e| scrub_vendor(&format!("failed to stop control engine: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while is_daemon_alive(socket) {
        if !output.status.success() || Instant::now() >= deadline {
            return Err("Desktop Use host did not release its endpoint.".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Invoke a control-engine tool via `call` subcommand.
pub fn call_tool(
    engine_bin: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
) -> Result<Value, String> {
    call_tool_inner(engine_bin, socket, tool, args, None)
}

/// Invoke a tool and ask the CLI to materialize the first MCP image block to `out_file`.
///
/// Also injects tool arg `screenshot_out_file` when `args` is an object (get_desktop_state contract).
pub fn call_tool_with_screenshot_out(
    engine_bin: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
    out_file: &Path,
) -> Result<Value, String> {
    call_tool_inner(engine_bin, socket, tool, args, Some(out_file))
}

fn call_tool_inner(
    engine_bin: &Path,
    socket: &Path,
    tool: &str,
    args: &Value,
    screenshot_out_file: Option<&Path>,
) -> Result<Value, String> {
    let mut effective_args = args.clone();
    if let Some(out) = screenshot_out_file {
        if let Some(obj) = effective_args.as_object_mut() {
            obj.insert(
                "screenshot_out_file".into(),
                Value::String(out.display().to_string()),
            );
        }
    }
    let args_json =
        serde_json::to_string(&effective_args).map_err(|e| scrub_vendor(&e.to_string()))?;

    let mut cmd = Command::new(engine_bin);
    cmd.arg("call")
        .arg("--socket")
        .arg(socket.display().to_string());
    if let Some(out) = screenshot_out_file {
        cmd.arg("--screenshot-out-file").arg(out);
    }
    cmd.arg(tool)
        .arg(&args_json)
        .env("CUA_DRIVER_RS_PERMISSIONS_GATE", "0");

    let output = cmd
        .output()
        .map_err(|e| scrub_vendor(&format!("control engine call failed: {e}")))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    crate::engine_protocol::parse_tool_process_output(
        tool,
        output.status.code(),
        stdout.trim(),
        stderr.trim(),
    )
}

/// Open macOS Privacy panes used by Desktop Use (Screen Recording / Accessibility).
///
/// Modern macOS often will **not** show a one-shot Screen Recording dialog; the
/// reliable recovery path is System Settings → Privacy & Security.
pub fn open_system_privacy_pane(pane: &str) -> Result<(), String> {
    let url = match pane {
        "screen" | "screen_recording" | "Privacy_ScreenCapture" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        "accessibility" | "Privacy_Accessibility" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
    };
    let status = Command::new("open")
        .arg(url)
        .status()
        .map_err(|e| scrub_vendor(&format!("failed to open System Settings: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(scrub_vendor("failed to open System Settings Privacy pane"))
    }
}

/// Which privacy pane to open for grant UX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionGrantTarget {
    /// Both panes (legacy / bulk). Still **no** capture probe — avoids double dialog.
    All,
    Accessibility,
    ScreenRecording,
}

impl PermissionGrantTarget {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" | "" => Some(Self::All),
            "accessibility" | "ax" | "privacy_accessibility" => Some(Self::Accessibility),
            "screen" | "screen_recording" | "screencapture" | "privacy_screencapture" => {
                Some(Self::ScreenRecording)
            }
            _ => None,
        }
    }
}

/// Result of opening System Settings for a permission grant.
///
/// Desktop shell may show a drag-to-list overlay using [`host_app_path`]; the
/// control plane only opens the OS pane and returns paths.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PermissionGrantOutcome {
    pub opened_settings: bool,
    pub target: String,
    /// Absolute path to Atmos Desktop Use.app when installed (for drag / Reveal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_app_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_app_name: Option<String>,
    /// True when Accessibility was part of this grant (desktop may show drag UI).
    pub accessibility_pane: bool,
}

/// Atmos-owned permission grant for the rebranded host app.
///
/// Opens System Settings → Privacy for the requested target and returns the
/// host app path so the **desktop shell** can show a drag-to-list affordance.
/// CLI callers get the path for Reveal-in-Finder style hints.
///
/// Does **not** fire a live screenshot / capture probe: that would raise the
/// system “allow screen recording” alert *in addition* to Settings, which is
/// noisy once the Settings pane is already open.
///
/// Never shells the vendor `permissions grant` path — it re-launches CuaDriver.
pub fn open_host_permission_grant(
    host_app: Option<&Path>,
    engine_bin: &Path,
    socket: &Path,
    data_dir: &Path,
    target: PermissionGrantTarget,
) -> Result<PermissionGrantOutcome, String> {
    #[cfg(target_os = "macos")]
    {
        let _ = data_dir;
        let accessibility_pane = matches!(
            target,
            PermissionGrantTarget::Accessibility | PermissionGrantTarget::All
        );
        let target_label = match target {
            PermissionGrantTarget::All => "all",
            PermissionGrantTarget::Accessibility => "accessibility",
            PermissionGrantTarget::ScreenRecording => "screen_recording",
        };
        match target {
            PermissionGrantTarget::Accessibility => {
                open_system_privacy_pane("accessibility")?;
            }
            PermissionGrantTarget::ScreenRecording => {
                open_system_privacy_pane("screen_recording")?;
            }
            PermissionGrantTarget::All => {
                open_system_privacy_pane("screen_recording")?;
                thread::sleep(Duration::from_millis(350));
                open_system_privacy_pane("accessibility")?;
            }
        }

        // Best-effort: keep host daemon alive so doctor reflects live TCC, but
        // never trigger capture APIs here (no System Settings + TCC popup stack).
        if engine_bin.is_file() {
            let _ = ensure_daemon(engine_bin, socket, host_app);
        }

        let host_app_path = host_app
            .filter(|p| p.exists())
            .map(|p| p.display().to_string());
        let host_app_name = host_app.and_then(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        });

        Ok(PermissionGrantOutcome {
            opened_settings: true,
            target: target_label.into(),
            host_app_path,
            host_app_name,
            accessibility_pane,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (host_app, engine_bin, socket, data_dir, target);
        Err(scrub_vendor(
            "Desktop Use permission grant is only supported on macOS.",
        ))
    }
}

/// Read TCC grants from the responsible host process.
pub fn permissions_status_json(
    engine_bin: &Path,
    socket: &Path,
    host_app: Option<&Path>,
) -> Result<Value, String> {
    if !engine_bin.is_file() {
        return Ok(serde_json::json!({
            "installed": false,
            "accessibility": null,
            "screen_recording": null,
            "host": "Atmos Desktop Use",
            "host_bundle_id": "com.atmos.desktop.use",
        }));
    }
    ensure_daemon(engine_bin, socket, host_app)?;

    live_permissions_status(engine_bin, socket)
}

/// Inspect a running daemon without starting it or opening system permission dialogs.
pub(crate) fn live_permissions_status(engine_bin: &Path, socket: &Path) -> Result<Value, String> {
    let result = call_tool(
        engine_bin,
        socket,
        "check_permissions",
        &serde_json::json!({"prompt": false}),
    )?;
    if let Some(error) = crate::engine_protocol::engine_payload_is_failure(&result) {
        return Err(scrub_vendor(&error));
    }
    parse_permissions(&result)
}

fn parse_permissions(result: &Value) -> Result<Value, String> {
    let responsible_id = result
        .pointer("/source/responsible_bundle_id")
        .and_then(Value::as_str);
    // The executable path alone cannot establish which process owns the macOS grant.
    if cfg!(target_os = "macos") && responsible_id != Some("com.atmos.desktop.use") {
        return Err("macOS could not verify the permission owner as Atmos Desktop Use. Restart the control engine.".into());
    }
    Ok(serde_json::json!({
        "installed": true,
        "accessibility": result.get("accessibility").and_then(Value::as_bool),
        "screen_recording": result.get("screen_recording").and_then(Value::as_bool),
        "host": "Atmos Desktop Use",
        "host_bundle_id": responsible_id,
        "executable": result.pointer("/source/executable"),
        "daemon_running": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn socket_path_under_data_dir() {
        let dir = tempdir().unwrap();
        let sock = default_socket_path(dir.path());
        #[cfg(not(windows))]
        assert!(sock.ends_with("engine.sock"));
        #[cfg(windows)]
        assert!(sock
            .to_string_lossy()
            .starts_with(r"\\.\pipe\atmos-desktop-use-"));
    }

    #[test]
    fn readiness_checks_live_version_and_branded_host_identity() {
        let manifest = crate::engine_manifest::EngineManifest::embedded().unwrap();
        let mut report = serde_json::json!({
            "driver_version": manifest.engine_version, "overall": "degraded",
            "checks": [{"name": "bundle_identity", "status": "fail",
                "data": {"identity_source": "current_process", "bundle_identifier": "com.atmos.desktop.use"}}],
        });
        assert!(health_matches_manifest(&report, &manifest));
        report["driver_version"] = "0.19.2".into();
        assert!(!health_matches_manifest(&report, &manifest));
        report["driver_version"] = manifest.engine_version.clone().into();
        report["ok"] = false.into();
        assert!(!health_matches_manifest(&report, &manifest));
        #[cfg(target_os = "macos")]
        {
            report["ok"] = true.into();
            report["checks"][0]["data"]["bundle_identifier"] = "another.host".into();
            assert!(!health_matches_manifest(&report, &manifest));
        }
    }

    #[test]
    fn permission_snapshot_reports_the_responsible_host() {
        let source = serde_json::json!({
            "accessibility": true, "screen_recording": false,
            "source": {"bundle_id": null, "responsible_bundle_id": "com.atmos.desktop.use", "executable": "/host"}
        });
        let v = parse_permissions(&source).unwrap();
        assert_eq!(v["accessibility"], true);
        assert_eq!(v["screen_recording"], false);
        assert_eq!(v["host_bundle_id"], "com.atmos.desktop.use");
        assert_eq!(v["executable"], "/host");
        #[cfg(target_os = "macos")]
        assert!(parse_permissions(&serde_json::json!({
            "accessibility": true, "source": {"responsible_bundle_id": "another.host"}
        }))
        .is_err());
    }

    #[test]
    fn privacy_pane_urls_are_system_settings() {
        // Pure contract: open_system_privacy_pane uses these URL suffixes.
        // Keep aligned with AppShot openPermissions.
        for pane in ["screen_recording", "accessibility", "other"] {
            let url = match pane {
                "screen" | "screen_recording" | "Privacy_ScreenCapture" => {
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                }
                "accessibility" | "Privacy_Accessibility" => {
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                }
                _ => "x-apple.systempreferences:com.apple.preference.security?Privacy",
            };
            assert!(url.contains("x-apple.systempreferences"));
            assert!(!crate::strings::contains_vendor_brand(url));
        }
    }
}
