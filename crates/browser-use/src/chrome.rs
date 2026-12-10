//! Browser Use agent chrome — reuses Desktop Use session cursor + operation border.
//!
//! Side-effect helpers are best-effort: they never fail the page action.
//! The real click/type path stays browser CDP / host-plane (not `drive click`).

use serde_json::{json, Value};

use crate::types::BrowserAction;
use desktop_use::control::{
    drive, CoordSpace, DriveAction, DriveRequest, DriveResult, HighlightMode,
};
use desktop_use::highlight::{
    bounds_for_window_id, pid_for_window_id, show_window_highlight_styled, HighlightStyle,
};
use desktop_use::host;
use desktop_use::manager::DesktopUseManager;

/// Session id for Browser Use agent cursor palette (distinct from desktop-use default).
pub const DEFAULT_BROWSER_USE_SESSION: &str = "atmos-browser-use";

/// Whether this browser action should show Desktop Use-class chrome.
///
/// Spatial actions only: click always; type only when a ref is present.
/// prepare / state / navigate without a point do not request chrome.
pub fn wants_action_chrome(action: BrowserAction, element_ref: Option<&str>) -> bool {
    match action {
        BrowserAction::Click | BrowserAction::Pointer => true,
        BrowserAction::Type => element_ref.map(|s| !s.trim().is_empty()).unwrap_or(false),
        BrowserAction::Prepare
        | BrowserAction::State
        | BrowserAction::Navigate
        | BrowserAction::Dialog
        | BrowserAction::Download
        | BrowserAction::PressKey
        | BrowserAction::Upload
        | BrowserAction::End
        | BrowserAction::Tabs => false,
    }
}

/// Target for agent cursor / operation border (logical screen points).
#[derive(Debug, Clone)]
pub struct BrowserChromeTarget {
    pub session: Option<String>,
    pub status: String,
    /// Agent cursor screen point (logical points). Optional.
    pub cursor: Option<(f64, f64)>,
    /// Window/content bounds for operation border (x, y, w, h). Optional.
    pub window_bounds: Option<(f64, f64, f64, f64)>,
    pub window_id: Option<i64>,
    pub pid: Option<i32>,
}

fn resolve_session(session: &Option<String>) -> String {
    session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_BROWSER_USE_SESSION)
        .to_string()
}

/// Build a chrome target for a spatial browser action. Pure (no side effects).
pub fn chrome_target_for_request(
    action: BrowserAction,
    session: Option<String>,
    window_id: Option<i64>,
    pid: Option<i32>,
    window_bounds: Option<(f64, f64, f64, f64)>,
    cursor: Option<(f64, f64)>,
) -> Option<BrowserChromeTarget> {
    let status = match action {
        BrowserAction::Click | BrowserAction::Type | BrowserAction::Pointer => {
            status_for_browser_action(action).to_string()
        }
        BrowserAction::Navigate
        | BrowserAction::Prepare
        | BrowserAction::State
        | BrowserAction::Dialog
        | BrowserAction::Download
        | BrowserAction::PressKey
        | BrowserAction::Upload
        | BrowserAction::End
        | BrowserAction::Tabs => return None,
    };
    let window_bounds = window_bounds.filter(valid_bounds);
    let cursor = cursor
        .or_else(|| window_bounds.map(|(x, y, w, h)| (x + w.max(1.0) / 2.0, y + h.max(1.0) / 2.0)));
    Some(BrowserChromeTarget {
        session,
        status,
        cursor,
        window_bounds,
        window_id,
        pid,
    })
}

/// Show Desktop Use operation border + session agent cursor at the target.
/// Best-effort: never panics; returns a JSON report for tests/logs.
pub fn show_browser_action_chrome(target: &BrowserChromeTarget) -> Value {
    let session = resolve_session(&target.session);
    let mgr = DesktopUseManager::new();
    let bounds = resolve_target_bounds(target, |pid| {
        let engine = mgr.require_engine().ok()?;
        host::call_tool(
            &engine,
            &mgr.socket_path(),
            "list_windows",
            &json!({"pid":pid,"on_screen_only":true}),
        )
        .ok()
    });
    let Some((x, y, w, h)) = bounds else {
        return json!({"session": session, "status": target.status, "chrome": false});
    };
    let cursor = target.cursor.or_else(|| {
        target
            .window_bounds
            .filter(valid_bounds)
            .is_none()
            .then_some((x + w / 2.0, y + h / 2.0))
    });
    let mut report = json!({
        "session": session,
        "status": target.status,
        "chrome": true,
    });
    let hl = show_window_highlight_styled(
        x,
        y,
        w,
        h,
        HighlightStyle {
            above_window_id: target.window_id,
            session_id: Some(session.clone()),
            label: cursor.map(|_| target.status.clone()),
            cursor,
            ..HighlightStyle::default()
        },
    );
    report["highlight"] = serde_json::to_value(DriveResult::from(hl)).unwrap_or(json!(null));

    if let Some((cx, cy)) = cursor {
        let mv = drive(
            &mgr,
            DriveRequest {
                action: DriveAction::MoveCursor,
                x: Some(cx.round() as i32),
                y: Some(cy.round() as i32),
                coord_space: CoordSpace::Points,
                session: Some(session),
                highlight: HighlightMode::Off,
                ..Default::default()
            },
        );
        report["cursor"] = serde_json::to_value(&mv).unwrap_or(json!(null));
    }

    report
}

fn valid_bounds((x, y, w, h): &(f64, f64, f64, f64)) -> bool {
    x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0
}

fn resolve_target_bounds(
    target: &BrowserChromeTarget,
    list_windows: impl FnOnce(i32) -> Option<Value>,
) -> Option<(f64, f64, f64, f64)> {
    if let Some(bounds) = target.window_bounds.filter(valid_bounds) {
        return Some(bounds);
    }
    let pid = target.pid.filter(|pid| *pid > 0)?;
    let id = target.window_id.filter(|id| *id > 0)?;
    let list = list_windows(pid)?;
    if pid_for_window_id(&list, id) != Some(pid) {
        return None;
    }
    bounds_for_window_id(&list, id).filter(valid_bounds)
}

/// Status label for browser chrome.
pub fn status_for_browser_action(action: BrowserAction) -> &'static str {
    match action {
        BrowserAction::Click => "Click sent",
        BrowserAction::Type => "Text input sent",
        BrowserAction::Navigate => "Navigating",
        BrowserAction::Prepare => "Preparing browser",
        BrowserAction::State => "Reading page state",
        BrowserAction::Pointer => "Pointer action completed",
        BrowserAction::Dialog => "Page dialog",
        BrowserAction::Download => "Downloading file",
        BrowserAction::PressKey => "Pressing key",
        BrowserAction::Upload => "Uploading file",
        BrowserAction::End => "Ending browser session",
        BrowserAction::Tabs => "Updating browser tabs",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BrowserAction;

    #[test]
    fn chrome_only_for_spatial_actions() {
        assert!(wants_action_chrome(BrowserAction::Click, None));
        assert!(wants_action_chrome(BrowserAction::Click, Some("e0")));
        assert!(!wants_action_chrome(BrowserAction::Type, None));
        assert!(!wants_action_chrome(BrowserAction::Type, Some("")));
        assert!(wants_action_chrome(BrowserAction::Type, Some("e3")));
        assert!(!wants_action_chrome(BrowserAction::Prepare, Some("e0")));
        assert!(!wants_action_chrome(BrowserAction::State, Some("e0")));
        assert!(!wants_action_chrome(BrowserAction::Navigate, None));
        assert!(wants_action_chrome(BrowserAction::Pointer, Some("p1:0")));
        assert!(!wants_action_chrome(BrowserAction::Dialog, None));
    }

    #[test]
    fn chrome_target_builder_skips_prepare_state() {
        assert!(
            chrome_target_for_request(BrowserAction::Prepare, None, None, None, None, None)
                .is_none()
        );
        assert!(
            chrome_target_for_request(BrowserAction::State, None, None, None, None, None).is_none()
        );
        let t = chrome_target_for_request(
            BrowserAction::Click,
            Some("s1".into()),
            Some(9),
            None,
            Some((10.0, 20.0, 100.0, 50.0)),
            None,
        )
        .expect("click target");
        assert_eq!(t.session.as_deref(), Some("s1"));
        assert_eq!(t.window_id, Some(9));
        // Center fallback when cursor not given
        assert_eq!(t.cursor, Some((60.0, 45.0)));
    }

    #[test]
    fn completed_chrome_uses_only_the_matching_live_windows_bounds() {
        let mut target =
            chrome_target_for_request(BrowserAction::Click, None, Some(12), Some(41), None, None)
                .unwrap();
        assert_eq!(target.status, "Click sent");
        assert_eq!(
            status_for_browser_action(BrowserAction::Type),
            "Text input sent"
        );
        assert_eq!(
            status_for_browser_action(BrowserAction::Pointer),
            "Pointer action completed"
        );
        let list = |pid| {
            assert_eq!(pid, 41);
            Some(json!({"windows":[
                {"pid":41,"window_id":17,"bounds":{"x":0,"y":0,"width":100,"height":100}},
                {"pid":41,"window_id":12,"bounds":{"x":-60,"y":8,"width":250,"height":120}},
                {"pid":55,"window_id":13,"bounds":{"x":0,"y":0,"width":900,"height":600}}
            ]}))
        };
        assert_eq!(
            resolve_target_bounds(&target, list),
            Some((-60.0, 8.0, 250.0, 120.0))
        );
        target.window_id = Some(13);
        assert!(resolve_target_bounds(&target, list).is_none());
        target.window_id = Some(14);
        assert!(resolve_target_bounds(&target, list).is_none());
        target.window_id = None;
        assert!(resolve_target_bounds(&target, |_| panic!("no unscoped lookup")).is_none());
        assert_eq!(show_browser_action_chrome(&target)["chrome"], false);
    }

    #[test]
    fn show_chrome_returns_report_without_panicking() {
        // Best-effort: even without engine/helper this must not panic.
        let report = show_browser_action_chrome(&BrowserChromeTarget {
            session: Some("test-session".into()),
            status: "Click sent".into(),
            cursor: Some((100.0, 200.0)),
            window_bounds: Some((50.0, 50.0, 200.0, 100.0)),
            window_id: None,
            pid: None,
        });
        assert_eq!(report["chrome"], true);
        assert_eq!(report["session"], "test-session");
        assert_eq!(report["status"], "Click sent");
        assert!(report.get("highlight").is_some());
    }
}
