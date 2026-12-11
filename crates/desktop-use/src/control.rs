//! Desktop control (drive) via Atmos-managed engine (`call` over socket).

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::capture::{capture, CaptureRequest, CaptureResult};
use crate::host;
use crate::manager::DesktopUseManager;
use crate::strings::{self, scrub_vendor, ERR_ENGINE_NOT_INSTALLED};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum DriveAction {
    #[default]
    Screenshot,
    Click,
    Type,
    /// Verification probe: list windows (requires live engine + grants).
    Verify,
    /// AX tree + optional screenshot for one window (background-friendly).
    WindowState,
    /// Show/clear the target window or desktop border highlight.
    Highlight,
    /// End the drive session: clear border + end engine session cursor.
    SessionEnd,
    // Phase 1
    DoubleClick,
    RightClick,
    Drag,
    Scroll,
    Hotkey,
    PressKey,
    MoveCursor,
    ListApps,
    LaunchApp,
    KillApp,
    ClipboardRead,
    ClipboardWrite,
    GetScreenSize,
    GetCursorPosition,
    InvokeMenu,
    GetAccessibilityTree,
    // Phase 2
    BringToFront,
    SetValue,
    SetWindowFrame,
    Zoom,
    VerifyState,
    RunSteps,
    DisplayCreate,
    DisplayList,
    DisplayRemove,
}

/// Visual border chrome while Desktop Use is driving UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HighlightMode {
    /// Paint a border when the requested window or desktop is identified.
    #[default]
    Auto,
    /// Force primary-desktop border (green).
    Desktop,
    /// Clear overlay.
    Clear,
    /// Do not touch overlay for this call.
    Off,
}

impl HighlightMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "desktop" => Some(Self::Desktop),
            "clear" | "off-clear" => Some(Self::Clear),
            "off" | "none" | "disable" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Coordinate space for desktop-scope pixel actions (`scope=desktop`).
///
/// The driver maps desktop clicks from the **get_desktop_state PNG pixels**
/// (often 2× logical points on Retina). Passing logical screen points without
/// conversion lands at ~half the intended position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoordSpace {
    /// PNG / screenshot pixels from `drive screenshot` / `get_desktop_state` (engine native).
    #[default]
    Png,
    /// Logical screen points (same space as `list_windows` bounds / AX position).
    /// Converted to PNG pixels via screenshot/screen scale before the engine call.
    Points,
}

impl CoordSpace {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "png" | "pixels" | "screenshot" | "image" => Some(Self::Png),
            "points" | "point" | "logical" | "screen" => Some(Self::Points),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DriveRequest {
    pub action: DriveAction,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub from_x: Option<i32>,
    pub from_y: Option<i32>,
    pub to_x: Option<i32>,
    pub to_y: Option<i32>,
    pub x1: Option<f64>,
    pub y1: Option<f64>,
    pub x2: Option<f64>,
    pub y2: Option<f64>,
    pub text: Option<String>,
    pub keys: Option<serde_json::Value>,
    pub key: Option<String>,
    pub direction: Option<String>,
    pub amount: Option<i32>,
    pub scroll_by: Option<String>,
    pub count: Option<i32>,
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
    pub menu_path: Option<serde_json::Value>,
    pub clipboard_type: Option<String>,
    pub expect_json: Option<serde_json::Value>,
    pub out_path: Option<std::path::PathBuf>,
    pub pid: Option<i32>,
    pub window_id: Option<i64>,
    /// Engine delivery ladder: `background` (default) or `foreground`.
    pub delivery_mode: Option<String>,
    /// PNG coordinates are local to the capture. Points use logical screen coordinates.
    pub coord_space: CoordSpace,
    /// Agent session id for the engine cursor overlay. Default: `atmos-desktop-use`.
    pub session: Option<String>,
    pub element_token: Option<String>,
    pub element_index: Option<i32>,
    pub snapshot_id: Option<String>,
    /// Baseline snapshot (or "latest") for an incremental window read.
    pub since: Option<String>,
    /// Refuse input when this observed window revision is stale.
    pub ui_tree_revision: Option<u64>,
    /// Ordered native batch steps and optional final window observation.
    pub steps: Vec<serde_json::Value>,
    pub observe: Option<serde_json::Value>,
    pub display_name: Option<String>,
    pub display_id: Option<u32>,
    pub include_screenshot: bool,
    /// Cap AX walk size for heavy Electron trees (engine `max_elements`).
    pub max_elements: Option<i32>,
    /// Cap AX walk depth (engine `max_depth`).
    pub max_depth: Option<i32>,
    /// Optional case-insensitive substring filter for window-state elements.
    pub query: Option<String>,
    pub highlight: HighlightMode,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub status_label: Option<String>,
    pub agent_name: Option<String>,
}

impl DriveRequest {
    pub(crate) fn moves_only_overlay(&self) -> bool {
        self.action == DriveAction::MoveCursor
            && self.pid.is_none()
            && self.window_id.is_none()
            && self.delivery_mode.as_deref().unwrap_or("background") == "background"
            && self.coord_space == CoordSpace::Points
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DriveResult {
    pub ok: bool,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl DriveResult {
    /// Structured failure from a typed [`DriveError`].
    fn err(action: &str, error: DriveError) -> Self {
        Self {
            ok: false,
            action: action.into(),
            detail: None,
            capture: None,
            result: None,
            error: Some(error.message()),
            error_code: Some(error.code().into()),
        }
    }

    /// Structured failure with an explicit code (e.g. screenshot write paths).
    fn err_code(action: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            action: action.into(),
            detail: None,
            capture: None,
            result: None,
            error: Some(message.into()),
            error_code: Some(code.into()),
        }
    }

    /// Return one copy of the structured observation or action report.
    fn ok_result(action: &str, result: serde_json::Value) -> Self {
        Self {
            ok: true,
            action: action.into(),
            detail: None,
            capture: None,
            result: Some(result),
            error: None,
            error_code: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriveError {
    EngineNotInstalled,
    InvalidArgs(String),
    EngineFailed(String),
}

impl DriveError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EngineNotInstalled => "control_engine_not_installed",
            Self::InvalidArgs(_) => "invalid_args",
            Self::EngineFailed(_) => "control_engine_failed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::EngineNotInstalled => ERR_ENGINE_NOT_INSTALLED.to_string(),
            Self::InvalidArgs(m) => scrub_vendor(m),
            Self::EngineFailed(m) => scrub_vendor(m),
        }
    }
}

/// Execute a drive action.
///
/// Screenshot prefers the **host engine** when installed (same TCC identity as control),
/// falling back to local Capture for pre-engine installs.
///
/// **Background by default:** click/type use engine `delivery_mode=background` (no
/// persistent fronting). Prefer `element_token` from `window-state` for hidden/background
/// apps; pixel clicks still need an on-screen window. Use `foreground` only as last resort
/// (brief front → act → restore prior app).
fn action_name(action: &DriveAction) -> &'static str {
    match action {
        DriveAction::Screenshot => "screenshot",
        DriveAction::Click => "click",
        DriveAction::Type => "type",
        DriveAction::Verify => "verify",
        DriveAction::WindowState => "window_state",
        DriveAction::Highlight => "highlight",
        DriveAction::SessionEnd => "session_end",
        DriveAction::DoubleClick => "double_click",
        DriveAction::RightClick => "right_click",
        DriveAction::Drag => "drag",
        DriveAction::Scroll => "scroll",
        DriveAction::Hotkey => "hotkey",
        DriveAction::PressKey => "key",
        DriveAction::MoveCursor => "move",
        DriveAction::ListApps => "apps",
        DriveAction::LaunchApp => "launch",
        DriveAction::KillApp => "quit",
        DriveAction::ClipboardRead => "clipboard_get",
        DriveAction::ClipboardWrite => "clipboard_set",
        DriveAction::GetScreenSize => "screen",
        DriveAction::GetCursorPosition => "cursor",
        DriveAction::InvokeMenu => "menu",
        DriveAction::GetAccessibilityTree => "ax_tree",
        DriveAction::BringToFront => "front",
        DriveAction::SetValue => "set_value",
        DriveAction::SetWindowFrame => "window_frame",
        DriveAction::Zoom => "zoom",
        DriveAction::VerifyState => "verify_state",
        DriveAction::RunSteps => "run_steps",
        DriveAction::DisplayCreate => "display_create",
        DriveAction::DisplayList => "display_list",
        DriveAction::DisplayRemove => "display_remove",
    }
}

pub fn drive(manager: &DesktopUseManager, req: DriveRequest) -> DriveResult {
    let action_name = action_name(&req.action);

    #[cfg(not(target_os = "macos"))]
    if matches!(
        req.action,
        DriveAction::DisplayCreate | DriveAction::DisplayList | DriveAction::DisplayRemove
    ) {
        return DriveResult::err_code(
            action_name,
            "unsupported_platform",
            "Virtual displays require macOS.",
        );
    }

    if req.action == DriveAction::Highlight {
        return run_highlight(&req, action_name);
    }
    if req.action == DriveAction::SessionEnd {
        return run_session_end(manager, &req, action_name);
    }
    // A window handle alone needs a read-only owner lookup. All other calls
    // can validate their arguments before starting or contacting the engine.
    let prepared = if req.action == DriveAction::Screenshot
        || (req.window_id.is_some() && req.pid.is_none())
    {
        None
    } else {
        match crate::drive_tools::build_engine_call(&req) {
            Ok(call) => Some(call),
            Err(message) => return DriveResult::err(action_name, DriveError::InvalidArgs(message)),
        }
    };
    let engine = match manager.require_engine() {
        Ok(engine) => engine,
        Err(message) if message == ERR_ENGINE_NOT_INSTALLED => {
            if req.action == DriveAction::Screenshot {
                return screenshot_without_engine(&req, action_name);
            }
            return DriveResult::err(action_name, DriveError::EngineNotInstalled);
        }
        Err(message) => return DriveResult::err(action_name, DriveError::EngineFailed(message)),
    };
    if action_needs_screen_recording(&req) {
        if let Some(denied) = permissions_block_for_capture(manager, action_name) {
            return denied;
        }
    }
    match req.action {
        DriveAction::Screenshot => screenshot_via_engine(manager, &engine, &req, action_name),
        _ => run_engine(manager, &engine, &req, action_name, prepared),
    }
}

fn screenshot_without_engine(req: &DriveRequest, action_name: &str) -> DriveResult {
    let cap = capture(CaptureRequest {
        out_path: req.out_path.clone(),
        include_base64: req.out_path.is_none(),
    });
    DriveResult {
        ok: cap.ok,
        action: action_name.into(),
        detail: None,
        result: None,
        error: cap.error.clone().map(|e| {
            if e.contains("screencapture") || e.contains("could not create image") {
                format!(
                    "{e}. Grant Screen Recording to Atmos Desktop Use (Settings → Desktop Use → Grant permissions), then retry."
                )
            } else {
                e
            }
        }),
        error_code: (!cap.ok).then(|| "capture_failed".into()),
        capture: Some(cap),
    }
}

/// Pixel / desktop-state actions that require Screen Recording on the host identity.
fn action_needs_screen_recording(req: &DriveRequest) -> bool {
    req.element_token.is_none()
        && req.element_index.is_none()
        && matches!(
            req.action,
            DriveAction::Click
                | DriveAction::DoubleClick
                | DriveAction::RightClick
                | DriveAction::Drag
                | DriveAction::Screenshot
                | DriveAction::MoveCursor
        )
        && !req.moves_only_overlay()
}

/// Fail fast with a structured grant hint when the host lacks Screen Recording.
fn permissions_block_for_capture(
    manager: &DesktopUseManager,
    action_name: &str,
) -> Option<DriveResult> {
    let doctor = crate::doctor::permission_doctor(manager);
    if doctor.screen_recording == Some(true) {
        return None;
    }
    // Unknown (null) — don't block; let the engine try.
    if doctor.screen_recording.is_none() && doctor.engine_ready {
        return None;
    }
    if doctor.screen_recording != Some(false) {
        return None;
    }
    Some(DriveResult {
        ok: false,
        action: action_name.into(),
        detail: None,
        capture: None,
        result: Some(json!({
            "accessibility": doctor.accessibility,
            "screen_recording": doctor.screen_recording,
            "host_app_name": doctor.host_app_name,
            "host_app_path": doctor.host_app_path,
            "grant": "atmos desktop-use driver grant-permissions --target all",
        })),
        error: Some(scrub_vendor(
            "Screen Recording is not granted to Atmos Desktop Use — pixel click/screenshot cannot run. \
Open System Settings → Privacy & Security → Screen Recording, enable Atmos Desktop Use, then: \
atmos desktop-use driver grant-permissions --target all",
        )),
        error_code: Some("permissions_required".into()),
    })
}

fn run_session_end(
    manager: &DesktopUseManager,
    req: &DriveRequest,
    action_name: &str,
) -> DriveResult {
    let Some(sid) = session_id(req) else {
        return DriveResult::err(
            action_name,
            DriveError::InvalidArgs("session-end requires a session name".into()),
        );
    };
    // The default session owns the shared border. Its local teardown is
    // independent of the engine, including a missing or superseded install.
    let cleared =
        sid == DEFAULT_DRIVE_SESSION && crate::highlight::clear_highlight_in(manager.data_dir()).ok;
    let engine = match manager.require_engine() {
        Ok(engine) => engine,
        Err(message) => {
            let error = if message == ERR_ENGINE_NOT_INSTALLED {
                DriveError::EngineNotInstalled
            } else {
                DriveError::EngineFailed(message)
            };
            let mut failure = DriveResult::err(action_name, error);
            failure.result =
                Some(json!({"session":sid,"session_ended":false,"highlight_cleared":cleared}));
            return failure;
        }
    };
    let socket = manager.socket_path();
    let args = json!({ "session": sid });
    let end = host::ensure_daemon(&engine, &socket, manager.host_app_path().as_deref())
        .and_then(|()| call_session_tool(manager, &engine, &socket, "end_session", &args));
    match end {
        Ok(payload) => {
            if let Some(failed) = drive_failure(action_name, &payload) {
                return failed;
            }
            if let Err(error) = crate::engine_protocol::confirm_session_end(&payload, &sid) {
                return DriveResult::err(action_name, DriveError::EngineFailed(error));
            }
            DriveResult::ok_result(
                action_name,
                json!({
                    "session_ended": true, "highlight_cleared": cleared, "session": sid,
                }),
            )
        }
        Err(error) => DriveResult::err(action_name, DriveError::EngineFailed(error)),
    }
}

fn status_for_request(req: &DriveRequest, target_app: Option<&str>, action_name: &str) -> String {
    crate::highlight::build_status_label(
        req.status_label.as_deref(),
        req.agent_name.as_deref(),
        action_name,
        target_app,
    )
}

fn cursor_points_for_request(req: &DriveRequest) -> Option<(f64, f64)> {
    cursor_points_for_request_with_window(req, None)
}

/// Logical screen points for the under-arrow caption.
///
/// When `window_bounds` is known and coords are window-local PNG/points, convert
/// to screen space so the capsule sits under the agent pointer — not at a free
/// window corner.
fn cursor_points_for_request_with_window(
    req: &DriveRequest,
    window_bounds: Option<(f64, f64, f64, f64)>,
) -> Option<(f64, f64)> {
    let (x, y) = match (req.x, req.y) {
        (Some(x), Some(y)) => (x as f64, y as f64),
        _ => return None,
    };
    match (req.coord_space, window_bounds, req.window_id) {
        (CoordSpace::Points, Some((bx, by, bw, bh)), Some(_)) => {
            // Agents often pass screen-absolute points with --window-id. If the
            // point lies inside the window, use it as-is; otherwise treat as local.
            if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
                Some((x, y))
            } else {
                Some((bx + x, by + y))
            }
        }
        (CoordSpace::Points, _, _) => Some((x, y)),
        (CoordSpace::Png, Some((bx, by, _, _)), Some(_)) => {
            // Window-local PNG pixels → approximate screen points (Retina 2×).
            Some((bx + x / 2.0, by + y / 2.0))
        }
        (CoordSpace::Png, _, _) => {
            // Desktop PNG → logical points (best-effort 2× Retina).
            Some((x / 2.0, y / 2.0))
        }
    }
}

fn run_highlight(req: &DriveRequest, action_name: &str) -> DriveResult {
    use crate::highlight::{
        clear_highlight, show_desktop_highlight_styled, show_window_highlight_styled,
        HighlightStyle,
    };

    let label = status_for_request(req, None, action_name);
    // Explicit `drive highlight --mode window --x --y --width --height` uses x/y as
    // **window bounds**, not pointer position. Do not treat those as cursor anchors
    // (that recreated the free-floating capsule at the window top-left).
    let bounds_mode = matches!(
        (req.width, req.height),
        (Some(w), Some(h)) if w > 0 && h > 0
    );
    let cursor = if bounds_mode {
        None
    } else {
        cursor_points_for_request(req)
    };
    // Capsule only when we have a real pointer anchor.
    let style = HighlightStyle {
        label: cursor.as_ref().map(|_| label),
        cursor,
        blink: true,
        idle_ms: None,
        above_window_id: req.window_id,
        // Match the engine agent-cursor fill for this drive session.
        session_id: session_id(req),
        color_hex: None,
    };

    let hl = match req.highlight {
        HighlightMode::Clear | HighlightMode::Off => clear_highlight(),
        HighlightMode::Desktop => show_desktop_highlight_styled(style),
        HighlightMode::Auto => {
            if let (Some(x), Some(y), Some(w), Some(h)) = (req.x, req.y, req.width, req.height) {
                if w > 0 && h > 0 {
                    show_window_highlight_styled(x as f64, y as f64, w as f64, h as f64, style)
                } else {
                    show_desktop_highlight_styled(style)
                }
            } else {
                show_desktop_highlight_styled(style)
            }
        }
    };

    hl.into()
}

impl From<crate::highlight::HighlightResult> for DriveResult {
    fn from(hl: crate::highlight::HighlightResult) -> Self {
        Self {
            ok: hl.ok,
            action: "highlight".into(),
            detail: None,
            capture: None,
            result: serde_json::to_value(&hl).ok(),
            error: hl.error,
            error_code: (!hl.ok).then(|| "highlight_failed".into()),
        }
    }
}

/// Apply border chrome + under-arrow status for an in-progress drive action
/// (best-effort; never fails the action).
///
/// Rules:
/// - Window border only when `window_id` resolves (no full-desktop fallback that
///   paints over the user's other apps).
/// - Status capsule only when a cursor position is known (under the agent arrow).
/// - Explicit `HighlightMode::Desktop` still draws desktop chrome.
fn apply_action_highlight(
    engine: &Path,
    socket: &Path,
    req: &DriveRequest,
    action_name: &str,
) -> Option<serde_json::Value> {
    use crate::highlight::{
        app_name_for_pid, app_name_for_window_id, bounds_for_window_id, clear_highlight,
        show_desktop_highlight_styled, show_window_highlight_styled, HighlightStyle,
    };

    match req.highlight {
        HighlightMode::Off => return None,
        HighlightMode::Clear => {
            let hl = clear_highlight();
            return serde_json::to_value(hl).ok();
        }
        HighlightMode::Desktop | HighlightMode::Auto => {}
    }

    let list = host::call_tool(engine, socket, "list_windows", &json!({})).ok();
    let target_app = list.as_ref().and_then(|l| {
        if let Some(wid) = req.window_id {
            app_name_for_window_id(l, wid)
        } else if let Some(pid) = req.pid {
            app_name_for_pid(l, pid)
        } else {
            None
        }
    });
    let window_bounds = list
        .as_ref()
        .and_then(|l| req.window_id.and_then(|wid| bounds_for_window_id(l, wid)));
    let cursor = cursor_points_for_request_with_window(req, window_bounds);
    let label = status_for_request(req, target_app.as_deref(), action_name);
    // Capsule only under the agent pointer — never a free-standing status pill.
    let caption = cursor.map(|_| label.clone());
    let style = HighlightStyle {
        label: caption,
        cursor,
        blink: true,
        idle_ms: None,
        above_window_id: req.window_id,
        // Same palette as the agent pointer for this session.
        session_id: session_id(req),
        color_hex: None,
    };

    if matches!(req.highlight, HighlightMode::Desktop) {
        let hl = show_desktop_highlight_styled(HighlightStyle {
            above_window_id: None, // desktop chrome is not tied to one window stack
            ..style
        });
        return serde_json::to_value(hl).ok();
    }

    if let Some(wid) = req.window_id {
        if let Some((x, y, w, h)) = window_bounds {
            let hl = show_window_highlight_styled(
                x,
                y,
                w,
                h,
                HighlightStyle {
                    above_window_id: Some(wid),
                    ..style
                },
            );
            return serde_json::to_value(hl).ok();
        }
        // Window requested but bounds unknown — do NOT fall back to full-desktop
        // chrome (that paints over whatever app the user is working in).
        return None;
    }

    // Auto reaches here only for the action's explicit desktop target.
    serde_json::to_value(show_desktop_highlight_styled(style)).ok()
}

fn screenshot_via_engine(
    manager: &DesktopUseManager,
    engine: &Path,
    req: &DriveRequest,
    action_name: &str,
) -> DriveResult {
    let socket = manager.socket_path();
    if let Err(e) = host::ensure_daemon(engine, &socket, manager.host_app_path().as_deref()) {
        return DriveResult::err(action_name, DriveError::EngineFailed(e));
    }
    let mut args = json!({});
    inject_session(&mut args, session_id(req).as_deref());
    capture_engine_screenshot(action_name, req.out_path.as_deref(), |path| {
        host::call_tool_with_screenshot_out(engine, &socket, "get_desktop_state", &args, path)
    })
}

fn capture_engine_screenshot(
    action_name: &str,
    user_path: Option<&Path>,
    request: impl FnOnce(&Path) -> Result<serde_json::Value, String>,
) -> DriveResult {
    // The engine writes only to a fresh file. A refusal or a missing image must
    // leave an earlier screenshot at the user's destination untouched.
    let mut builder = tempfile::Builder::new();
    builder.prefix("atmos-du-shot-").suffix(".png");
    let tmp = match user_path.and_then(Path::parent) {
        Some(dir) => builder.tempfile_in(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        }),
        None => builder.tempfile(),
    };
    let write_error = |e: std::io::Error| {
        DriveResult::err_code(
            action_name,
            "screenshot_write_failed",
            scrub_vendor(&e.to_string()),
        )
    };
    let tmp = match tmp {
        Ok(file) => file,
        Err(e) => return write_error(e),
    };
    let mut result = match request(tmp.path()) {
        Ok(result) => result,
        Err(e) => return DriveResult::err(action_name, DriveError::EngineFailed(e)),
    };
    if let Some(failure) = drive_failure(action_name, &result) {
        return failure;
    }
    let bytes = match crate::engine_protocol::extract_screenshot_png(&result, Some(tmp.path())) {
        Ok(bytes) => bytes,
        Err(message) => {
            let mut failure = DriveResult::err_code(action_name, "screenshot_missing", message);
            failure.result = Some(result);
            return failure;
        }
    };
    if let Some(path) = user_path {
        // The engine may have supplied inline image data instead of the file.
        if let Err(e) = std::fs::write(tmp.path(), &bytes) {
            return write_error(e);
        }
        if let Err(e) = tmp.persist(path) {
            return write_error(e.error);
        }
    }
    let png_path = user_path.map(|path| path.display().to_string());
    let b64 = crate::engine_protocol::encode_png_base64(&bytes);
    if !result.is_object() {
        result = json!({"engine": result});
    }
    if let Some(obj) = result.as_object_mut() {
        // The native file and any inline data are normalized below.
        obj.remove("screenshot_file_path");
        obj.remove("screenshot_path");
        obj.remove("screenshot_png_b64");
    }
    result["png_base64"] = json!(b64);
    if let Some(path) = &png_path {
        result["png_path"] = json!(path);
    }
    result["click_coord_space"] = json!("png");
    result["click_coord_hint"] = json!("Use PNG pixels from this image for desktop input. --coord-space points accepts logical screen coordinates.");
    let capture = CaptureResult {
        ok: true,
        app_name: None,
        window_title: None,
        bundle_id: None,
        process_id: None,
        bounds: None,
        png_base64: Some(b64),
        png_path,
        context_markdown: "capture_via: Atmos Desktop Use host engine".into(),
        quality: "screenshot_only".into(),
        warnings: vec!["capture_via: Atmos Desktop Use host engine".into()],
        error: None,
    };
    let mut drive = DriveResult::ok_result(action_name, result);
    drive.capture = Some(capture);
    drive.detail = Some("via host engine".into());
    drive
}

/// Default session id so agent cursor chrome stays visible across drive actions.
pub const DEFAULT_DRIVE_SESSION: &str = "atmos-desktop-use";

fn session_id(req: &DriveRequest) -> Option<String> {
    match req.session.as_deref() {
        Some("") => None,
        Some(s) => Some(s.to_string()),
        None => Some(DEFAULT_DRIVE_SESSION.to_string()),
    }
}

/// Declare the named lifetime (including reviving a previously ended label).
/// Window vs desktop modality belongs to each action, independently of this cursor.
fn ensure_drive_session(engine: &Path, socket: &Path, session: &str) -> Result<(), String> {
    let state = host::call_tool(
        engine,
        socket,
        "start_session",
        &json!({
            "session": session, "cursor_motion": { "idle_hide_ms": 0 },
        }),
    )?;
    if let Some(failure) = crate::engine_protocol::engine_payload_is_failure(&state) {
        return Err(failure);
    }
    Ok(())
}

fn call_session_tool(
    manager: &DesktopUseManager,
    engine: &Path,
    socket: &Path,
    tool: &str,
    args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    if tool == "agent_display"
        || (tool == "end_session" && args["session"] != DEFAULT_DRIVE_SESSION)
    {
        return crate::displays::call(
            manager.data_dir(),
            socket,
            tool,
            args,
            |endpoint, tool, args| host::call_tool(engine, endpoint, tool, args),
        );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = manager;
    host::call_tool(engine, socket, tool, args)
}

/// Convert the logical screen point using the *target capture*. A virtual
/// display may be 1:1 while the main display is Retina. A window capture may
/// also be resized independently of either display.
fn point_in_capture(
    capture: &serde_json::Value,
    window: bool,
    x: i32,
    y: i32,
) -> Result<(i32, i32, serde_json::Value), String> {
    if let Some(error) = crate::engine_protocol::engine_payload_is_failure(capture) {
        return Err(error);
    }
    if capture["screenshot_frame_valid"] == false {
        return Err("The window capture has no valid coordinate frame.".into());
    }
    let number = |value: &serde_json::Value| {
        value
            .as_f64()
            .ok_or("Missing screenshot geometry; use coordinates from a fresh PNG.")
    };
    let (left, top, width, height) = if window {
        let bounds = &capture["window_bounds"];
        (
            number(&bounds["x"])?,
            number(&bounds["y"])?,
            number(&bounds["width"])?,
            number(&bounds["height"])?,
        )
    } else {
        (
            0.,
            0.,
            number(&capture["screen_width"])?,
            number(&capture["screen_height"])?,
        )
    };
    let pixels_w = number(&capture["screenshot_width"])?;
    let pixels_h = number(&capture["screenshot_height"])?;
    if width <= 0. || height <= 0. || pixels_w <= 0. || pixels_h <= 0. {
        return Err("The capture has invalid dimensions.".into());
    }
    let local_x = f64::from(x) - left;
    let local_y = f64::from(y) - top;
    if !(0.0..width).contains(&local_x) || !(0.0..height).contains(&local_y) {
        return Err("The logical screen point lies outside the requested capture.".into());
    }
    let sx = pixels_w / width;
    let sy = pixels_h / height;
    Ok((
        (local_x * sx).floor() as i32,
        (local_y * sy).floor() as i32,
        json!({
            "scale_x": sx, "scale_y": sy, "input_kind": "screen_points",
            "output_space": if window { "window_png" } else { "desktop_png" },
        }),
    ))
}

fn convert_points(
    engine: &Path,
    socket: &Path,
    req: &DriveRequest,
    args: &mut serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    if req.coord_space != CoordSpace::Points
        || req.moves_only_overlay()
        || args.get("element_token").is_some()
        || !matches!(
            req.action,
            DriveAction::Click
                | DriveAction::DoubleClick
                | DriveAction::RightClick
                | DriveAction::MoveCursor
                | DriveAction::Type
                | DriveAction::Scroll
        )
    {
        return Ok(None);
    }
    let (Some(x), Some(y)) = (req.x, req.y) else {
        return Ok(None);
    };
    let (tool, mut capture_args) = match (req.pid, req.window_id) {
        (Some(pid), Some(wid)) => (
            "get_window_state",
            json!({
                "pid": pid, "window_id": wid, "include_screenshot": true, "include_accessibility_tree": false,
            }),
        ),
        (None, None) => ("get_desktop_state", json!({})),
        _ => return Err("Logical window coordinates need an exact window.".into()),
    };
    inject_session(&mut capture_args, session_id(req).as_deref());
    let out = tempfile::Builder::new()
        .prefix("atmos-du-scale-")
        .suffix(".png")
        .tempfile()
        .map_err(|e| e.to_string())?;
    let capture =
        host::call_tool_with_screenshot_out(engine, socket, tool, &capture_args, out.path())?;
    let (px, py, meta) = point_in_capture(&capture, req.window_id.is_some(), x, y)?;
    args["x"] = json!(px);
    args["y"] = json!(py);
    Ok(Some(meta))
}

fn inject_session(args: &mut serde_json::Value, session: Option<&str>) {
    if let (Some(s), Some(obj)) = (session, args.as_object_mut()) {
        obj.insert("session".into(), json!(s));
    }
}

/// Best-effort app name for window-state surface hints (list_windows).
fn resolve_app_name_for_window(engine: &Path, socket: &Path, req: &DriveRequest) -> Option<String> {
    let wid = req.window_id?;
    let list = host::call_tool(engine, socket, "list_windows", &json!({})).ok()?;
    crate::highlight::app_name_for_window_id(&list, wid).or_else(|| {
        req.pid
            .and_then(|p| crate::highlight::app_name_for_pid(&list, p))
    })
}

/// Attach agent-facing metadata (coord conversion, highlight, delivery notes, AX surface).
fn enrich_drive_success(
    engine: &Path,
    socket: &Path,
    req: &DriveRequest,
    mut result: serde_json::Value,
    delivery: &str,
    scale_meta: Option<serde_json::Value>,
    highlight_meta: Option<serde_json::Value>,
) -> serde_json::Value {
    if let Some(meta) = scale_meta {
        result = match result {
            serde_json::Value::Object(mut obj) => {
                obj.insert("coord_conversion".into(), meta);
                serde_json::Value::Object(obj)
            }
            other => json!({ "engine": other, "coord_conversion": meta }),
        };
    }
    if let Some(hl) = highlight_meta {
        if let Some(obj) = result.as_object_mut() {
            obj.insert("highlight".into(), hl);
        } else {
            result = json!({ "engine": result, "highlight": hl });
        }
    }
    if req.action == DriveAction::RunSteps {
        return result;
    }
    // Read-only observations already identify the window and revision.
    if !matches!(
        req.action,
        DriveAction::WindowState
            | DriveAction::DisplayCreate
            | DriveAction::DisplayList
            | DriveAction::DisplayRemove
    ) {
        if let Some(obj) = result.as_object_mut() {
            obj.entry("delivery_mode_requested")
                .or_insert_with(|| json!(delivery));
        }
    }

    // Window AX surface classification (Electron empty trees, heavy trees, …).
    if matches!(req.action, DriveAction::WindowState)
        && !crate::window_surface::is_incremental(&result)
    {
        let app_name = resolve_app_name_for_window(engine, socket, req);
        crate::window_surface::enrich_window_state(&mut result, app_name.as_deref());
    }

    // Pixel-path clicks: remind agents of the AX→pixel→foreground ladder.
    if matches!(
        req.action,
        DriveAction::Click | DriveAction::DoubleClick | DriveAction::RightClick
    ) && req.element_token.is_none()
        && req.element_index.is_none()
        && req.x.is_some()
    {
        if let Some(obj) = result.as_object_mut() {
            obj.entry("atmos_addressing")
                .or_insert_with(crate::window_surface::pixel_path_note);
        }
    }

    // Type without element/pixel focus often lands in the wrong app on
    // empty-AX surfaces — surface a short recovery ladder.
    if matches!(req.action, DriveAction::Type)
        && req.element_token.is_none()
        && req.element_index.is_none()
        && req.x.is_none()
    {
        if let Some(obj) = result.as_object_mut() {
            obj.entry("atmos_type_hint").or_insert_with(|| {
                json!({
                    "note": "Observe the target window to confirm that the focused field received the text.",
                    "next_steps": [
                        "Address a field using its window-state element token.",
                        "For custom controls, use the exact PID, window ID, and a position from that window image.",
                        "Use foreground delivery only when explicitly requested."
                    ]
                })
            });
        }
    }
    result
}

fn drive_failure(action: &str, value: &serde_json::Value) -> Option<DriveResult> {
    let failure = crate::engine_protocol::engine_payload_is_failure(value)?;
    let code = crate::engine_protocol::engine_failure_code(value)?;
    let mut result = DriveResult::err_code(action, &code, scrub_vendor(&failure));
    result.result = Some(value.clone());
    Some(result)
}

fn run_engine(
    manager: &DesktopUseManager,
    engine: &Path,
    req: &DriveRequest,
    action_name: &str,
    prepared: Option<(&'static str, serde_json::Value)>,
) -> DriveResult {
    let socket = manager.socket_path();
    let host_app = manager.host_app_path();
    if let Err(e) = host::ensure_daemon(engine, &socket, host_app.as_deref()) {
        return DriveResult::err(action_name, DriveError::EngineFailed(e));
    }

    let delivery = req.delivery_mode.as_deref().unwrap_or("background");
    let session = session_id(req);
    // Resolve missing ownership from the requested window handle, never from focus.
    let mut req_for_call = req.clone();
    if req_for_call.pid.is_none() {
        if let Some(wid) = req_for_call.window_id {
            if let Ok(list) = host::call_tool(engine, &socket, "list_windows", &json!({})) {
                if let Some(pid) = crate::highlight::pid_for_window_id(&list, wid) {
                    req_for_call.pid = Some(pid);
                }
            }
        }
    }

    let (tool, mut args) =
        match prepared.map_or_else(|| crate::drive_tools::build_engine_call(&req_for_call), Ok) {
            Ok(v) => v,
            Err(msg) => {
                return DriveResult::err(action_name, DriveError::InvalidArgs(msg));
            }
        };

    inject_session(&mut args, session.as_deref());
    if let Some(sid) = &session {
        if let Err(error) = ensure_drive_session(engine, &socket, sid) {
            return DriveResult::err(action_name, DriveError::EngineFailed(error));
        }
    }
    let scale_meta = match convert_points(engine, &socket, &req_for_call, &mut args) {
        Ok(meta) => meta,
        Err(error) => return DriveResult::err(action_name, DriveError::EngineFailed(error)),
    };
    // A mutation is sent exactly once. Refusals and partial batches are
    // reported to the caller, who can observe the window before deciding again.
    match call_session_tool(manager, engine, &socket, tool, &args) {
        Ok(v) => {
            if let Some(failed) = drive_failure(action_name, &v) {
                return failed;
            }
            // Only the native result can validate a token, revision, app
            // readiness, and the final dispatch. Refusals leave chrome untouched.
            let highlight_meta = if crate::drive_tools::wants_action_highlight(&req_for_call, &args)
            {
                apply_action_highlight(engine, &socket, &req_for_call, action_name)
            } else {
                None
            };
            let result = enrich_drive_success(
                engine,
                &socket,
                req,
                v,
                delivery,
                scale_meta,
                highlight_meta,
            );
            DriveResult::ok_result(action_name, result)
        }
        Err(e) => DriveResult::err(
            action_name,
            DriveError::EngineFailed(format!("{}: {e}", strings::ERR_ENGINE_FAILED)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::DesktopUseManager;
    use tempfile::tempdir;

    #[test]
    fn click_without_engine_structured_error() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("missing-engine");
        let mgr = DesktopUseManager::with_paths(dir.path(), &engine);
        let res = drive(
            &mgr,
            DriveRequest {
                action: DriveAction::Click,
                x: Some(1),
                y: Some(2),
                pid: Some(42),
                window_id: Some(7),
                ..Default::default()
            },
        );
        assert!(!res.ok);
        assert_eq!(
            res.error_code.as_deref(),
            Some("control_engine_not_installed")
        );
        let err = res.error.unwrap();
        assert!(!strings::contains_vendor_brand(&err));
        assert!(err.contains("desktop-use"));
    }

    #[test]
    fn drive_reports_an_outdated_engine_for_control_and_screenshot() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("old-engine");
        std::fs::write(&engine, []).unwrap();
        let mgr = DesktopUseManager::with_paths(dir.path(), engine);
        for action in [
            DriveAction::Verify,
            DriveAction::Screenshot,
            DriveAction::SessionEnd,
        ] {
            let res = drive(
                &mgr,
                DriveRequest {
                    action,
                    ..Default::default()
                },
            );
            assert!(!res.ok);
            assert!(res.error.unwrap().contains("driver ensure"));
            assert!(res.capture.is_none());
        }
    }

    #[test]
    fn session_end_clears_only_the_default_border_even_without_a_usable_engine() {
        let dir = tempdir().unwrap();
        let engine = dir.path().join("engine");
        let manager = DesktopUseManager::with_paths(dir.path(), &engine);
        let border = dir.path().join("highlight.json");
        for expected in ["control_engine_not_installed", "control_engine_failed"] {
            std::fs::write(&border, b"{}").unwrap();
            for session in [Some("other".into()), None] {
                let default = session.is_none();
                let res = drive(
                    &manager,
                    DriveRequest {
                        action: DriveAction::SessionEnd,
                        session,
                        ..Default::default()
                    },
                );
                assert_eq!(res.error_code.as_deref(), Some(expected));
                let detail = res.result.unwrap();
                assert_eq!(detail["highlight_cleared"], default);
                assert_eq!(detail["session_ended"], false);
                assert_eq!(border.is_file(), !default);
            }
            std::fs::write(&engine, []).unwrap();
        }
    }

    #[test]
    fn bad_input_and_bad_batch_are_reported_before_install_or_session_start() {
        let dir = tempdir().unwrap();
        let manager = DesktopUseManager::with_paths(dir.path(), dir.path().join("missing"));
        for req in [
            DriveRequest {
                action: DriveAction::PressKey,
                key: Some("enter".into()),
                ..Default::default()
            },
            DriveRequest {
                action: DriveAction::RunSteps,
                steps: vec![json!({"move_cursor":{"x":2,"y":3}})],
                ..Default::default()
            },
        ] {
            assert_eq!(
                drive(&manager, req).error_code.as_deref(),
                Some("invalid_args")
            );
        }
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn session_overlay_uses_logical_points_without_screen_recording_or_capture() {
        let req = DriveRequest {
            action: DriveAction::MoveCursor,
            x: Some(-140),
            y: Some(80),
            coord_space: CoordSpace::Points,
            session: Some("browser".into()),
            ..Default::default()
        };
        assert!(!action_needs_screen_recording(&req));
        let (tool, mut args) = crate::build_engine_call(&req).unwrap();
        inject_session(&mut args, session_id(&req).as_deref());
        let absent = Path::new("/unused-by-overlay-move");
        assert!(convert_points(absent, absent, &req, &mut args)
            .unwrap()
            .is_none());
        assert_eq!(tool, "move_cursor");
        assert_eq!(
            args,
            json!({"x":-140,"y":80,"session":"browser","delivery_mode":"background"})
        );
    }

    #[test]
    fn screenshot_replaces_the_old_image_only_after_a_successful_fresh_capture() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("out.png");
        let old = include_bytes!("../tests/fixtures/engine_0_19_2/tiny.png");
        std::fs::write(&path, old).unwrap();
        for (payload, code) in [
            (
                json!({"status":"refused","refusal":{"code":"capture_denied"}}),
                "capture_denied",
            ),
            (json!({"screen_width":100}), "screenshot_missing"),
        ] {
            let res = capture_engine_screenshot("screenshot", Some(&path), |tmp| {
                assert_ne!(tmp, path);
                assert_eq!(std::fs::metadata(tmp).unwrap().len(), 0);
                Ok(payload)
            });
            assert_eq!(res.error_code.as_deref(), Some(code));
            assert_eq!(std::fs::read(&path).unwrap(), old);
        }
        let res = capture_engine_screenshot("screenshot", Some(&path), |_| {
            Ok(json!({"screenshot_png_b64":crate::engine_protocol::encode_png_base64(old)}))
        });
        assert!(res.ok);
        assert_eq!(res.result.unwrap()["png_path"], path.display().to_string());
        assert_eq!(std::fs::read(&path).unwrap(), old);
    }

    #[test]
    fn a_virtual_window_uses_its_own_capture_geometry() {
        let frame = json!({"window_bounds":{"x":-1280,"y":80,"width":1280,"height":720},
            "screenshot_frame_valid":true, "screenshot_width":1280,"screenshot_height":720});
        let (x, y, _) = point_in_capture(&frame, true, -1180, 100).unwrap();
        assert_eq!((x, y), (100, 20));
        assert!(point_in_capture(&frame, true, 100, 100).is_err());
        let retina = json!({"screen_width":1512,"screen_height":982,"screenshot_width":3024,"screenshot_height":1964});
        let (x, y, _) = point_in_capture(&retina, false, 200, 150).unwrap();
        assert_eq!((x, y), (400, 300));
        assert!(point_in_capture(&json!({}), false, 20, 25).is_err());
    }

    #[test]
    fn native_refusals_and_completed_batch_steps_survive_cli_exit_one() {
        for (expected, native) in [
            (
                "stale_revision",
                json!({"refusal":{"code":"stale_revision","reason":"changed","expected":2,"current":3}}),
            ),
            (
                "expect_failed",
                json!({"ok":false,"executed":2,"failed_step":1,"steps":[{"ok":true},{"ok":false,"code":"expect_failed","phase":"expect","message":"Save failed"}]}),
            ),
        ] {
            let value =
                crate::engine_protocol::parse_call_tool_output(false, &native.to_string(), "")
                    .unwrap();
            let failed = drive_failure("action", &value).unwrap();
            assert!(!failed.ok);
            assert_eq!(failed.error_code.as_deref(), Some(expected));
            assert_eq!(failed.result, Some(native));
        }
    }
    #[test]
    fn coord_space_parse_aliases() {
        assert_eq!(CoordSpace::parse("png"), Some(CoordSpace::Png));
        assert_eq!(CoordSpace::parse("pixels"), Some(CoordSpace::Png));
        assert_eq!(CoordSpace::parse("points"), Some(CoordSpace::Points));
        assert_eq!(CoordSpace::parse("logical"), Some(CoordSpace::Points));
        assert_eq!(CoordSpace::parse("nope"), None);
    }

    #[test]
    fn session_id_defaults_and_disable() {
        let default_req = DriveRequest::default();
        assert_eq!(
            session_id(&default_req).as_deref(),
            Some(DEFAULT_DRIVE_SESSION)
        );
        let off = DriveRequest {
            session: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(session_id(&off), None);
        let custom = DriveRequest {
            session: Some("run-1".into()),
            ..Default::default()
        };
        assert_eq!(session_id(&custom).as_deref(), Some("run-1"));
    }
}
