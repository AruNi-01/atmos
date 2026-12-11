//! Pure engine tool + JSON arg builders for drive actions (unit-tested without a daemon).

use serde_json::{json, Value};

use crate::control::{DriveAction, DriveRequest};

/// Map a drive request to an engine tool name and arguments.
///
/// Screenshot / highlight / session-end are handled outside this builder
/// (capture path, overlay helper, end_session).
fn build_clipboard_call(req: &DriveRequest) -> Result<(&'static str, Value), String> {
    match req.action {
        DriveAction::ClipboardRead => {
            let mut a = json!({ "include_text": true });
            if let Some(t) = req.clipboard_type.as_ref() {
                a["types"] = json!([t]);
            }
            Ok(("clipboard_read", a))
        }
        DriveAction::ClipboardWrite => {
            // Engine clipboard_write: exactly one of text | image_path | file_path.
            // additionalProperties:false — do not send content_kind.
            let text = req
                .text
                .as_ref()
                .ok_or_else(|| "clipboard write requires --text".to_string())?;
            Ok(("clipboard_write", json!({ "text": text })))
        }
        _ => Err("not a clipboard action".into()),
    }
}

fn build_app_lifecycle_call(req: &DriveRequest) -> Result<(&'static str, Value), String> {
    match req.action {
        DriveAction::ListApps => Ok(("list_apps", json!({}))),
        DriveAction::LaunchApp => {
            let mut a = json!({});
            if let Some(b) = req.bundle_id.as_ref() {
                a["bundle_id"] = json!(b);
            } else if let Some(n) = req.app_name.as_ref() {
                a["name"] = json!(n);
            } else {
                return Err("launch requires --bundle-id or --name".into());
            }
            Ok(("launch_app", a))
        }
        DriveAction::KillApp => {
            let pid = req
                .pid
                .ok_or_else(|| "quit/kill requires --pid".to_string())?;
            Ok(("kill_app", json!({ "pid": pid })))
        }
        DriveAction::BringToFront => {
            let pid = req.pid.ok_or_else(|| "front requires --pid".to_string())?;
            let mut a = json!({ "pid": pid });
            if let Some(wid) = req.window_id {
                a["window_id"] = json!(wid);
            }
            Ok(("bring_to_front", a))
        }
        _ => Err("not an app lifecycle action".into()),
    }
}

pub fn build_engine_call(req: &DriveRequest) -> Result<(&'static str, Value), String> {
    let delivery = req.delivery_mode.as_deref().unwrap_or("background");
    if !matches!(delivery, "background" | "foreground") {
        return Err("delivery mode must be background or foreground".into());
    }

    match req.action {
        DriveAction::Screenshot | DriveAction::Highlight | DriveAction::SessionEnd => Err(format!(
            "action {:?} is not an engine tool call",
            req.action
        )),
        DriveAction::Verify => Ok(("list_windows", json!({}))),
        DriveAction::GetScreenSize => Ok(("get_screen_size", json!({}))),
        DriveAction::GetCursorPosition => Ok(("get_cursor_position", json!({}))),
        DriveAction::GetAccessibilityTree => Ok(("get_accessibility_tree", json!({}))),
        DriveAction::ClipboardRead | DriveAction::ClipboardWrite => build_clipboard_call(req),
        DriveAction::ListApps
        | DriveAction::LaunchApp
        | DriveAction::KillApp
        | DriveAction::BringToFront => build_app_lifecycle_call(req),
        DriveAction::WindowState => {
            let pid = req
                .pid
                .ok_or_else(|| "window-state requires --pid".to_string())?;
            let wid = req
                .window_id
                .ok_or_else(|| "window-state requires --window-id".to_string())?;
            let mut a = json!({
                "pid": pid,
                "window_id": wid,
                "include_screenshot": req.include_screenshot,
                "tree_format": "both",
            });
            if let Some(since) = &req.since {
                a["since"] = json!(since);
            }
            if let Some(n) = req.max_elements {
                if n > 0 {
                    a["max_elements"] = json!(n);
                }
            }
            if let Some(n) = req.max_depth {
                if n > 0 {
                    a["max_depth"] = json!(n);
                }
            }
            if let Some(q) = req
                .query
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["query"] = json!(q);
            }
            Ok(("get_window_state", a))
        }
        DriveAction::InvokeMenu => {
            let pid = req.pid.ok_or_else(|| "menu requires --pid".to_string())?;
            let path = req
                .menu_path
                .as_ref()
                .ok_or_else(|| "menu requires --path".to_string())?;
            let mut a = json!({ "pid": pid, "path": path });
            if let Some(wid) = req.window_id {
                a["window_id"] = json!(wid);
            }
            Ok(("invoke_menu", a))
        }
        DriveAction::Hotkey
        | DriveAction::PressKey
        | DriveAction::Scroll
        | DriveAction::MoveCursor
        | DriveAction::Drag
        | DriveAction::Click
        | DriveAction::DoubleClick
        | DriveAction::RightClick
        | DriveAction::Type
        | DriveAction::SetValue => input_call(req, delivery),
        DriveAction::RunSteps => {
            if !(1..=64).contains(&req.steps.len()) || req.steps.iter().any(|s| !s.is_object()) {
                return Err("run-steps requires 1 to 64 JSON step objects".into());
            }
            let mut steps = req.steps.clone();
            for (index, step) in steps.iter_mut().enumerate() {
                normalize_batch_window(step, delivery)
                    .map_err(|e| format!("run-steps step {index}: {e}"))?;
            }
            let mut args = json!({
                "steps": steps,
                "delivery_mode": delivery,
                "foreground_fallback": false,
            });
            if let Some(observe) = &req.observe {
                if !observe.is_object() {
                    return Err("run-steps --observe must be a JSON object".into());
                }
                let mut observe = observe.clone();
                if observe.get("tree_format").is_none() {
                    observe["tree_format"] = json!("both");
                }
                args["observe"] = observe;
            }
            if req.pid.is_some() != req.window_id.is_some() {
                return Err("run-steps default window requires both --pid and --window-id".into());
            }
            inject_target(&mut args, req);
            Ok(("run_steps", args))
        }
        DriveAction::DisplayCreate | DriveAction::DisplayList | DriveAction::DisplayRemove => {
            let session = req.session.as_deref().unwrap_or_default();
            if session.trim().is_empty()
                || matches!(session, "default" | crate::DEFAULT_DRIVE_SESSION)
                || session.trim() != session
            {
                return Err("display requires an explicit, non-shared --session".into());
            }
            let mut args = match req.action {
                DriveAction::DisplayCreate => json!({ "action": "create" }),
                DriveAction::DisplayList => json!({ "action": "list" }),
                _ => json!({
                    "action": "remove",
                    "display_id": req.display_id.ok_or("display remove requires --display-id")?,
                }),
            };
            if req.action == DriveAction::DisplayCreate {
                if let Some(width) = req.width {
                    args["width"] = json!(width);
                }
                if let Some(height) = req.height {
                    args["height"] = json!(height);
                }
                if let Some(name) = &req.display_name {
                    args["name"] = json!(name);
                }
            }
            args["session"] = json!(session);
            Ok(("agent_display", args))
        }
        DriveAction::SetWindowFrame => {
            let pid = req
                .pid
                .ok_or_else(|| "window-frame requires --pid".to_string())?;
            let wid = req
                .window_id
                .ok_or_else(|| "window-frame requires --window-id".to_string())?;
            let x = req
                .x
                .ok_or_else(|| "window-frame requires --x".to_string())? as f64;
            let y = req
                .y
                .ok_or_else(|| "window-frame requires --y".to_string())? as f64;
            let width = req
                .width
                .ok_or_else(|| "window-frame requires --width".to_string())?
                as f64;
            let height = req
                .height
                .ok_or_else(|| "window-frame requires --height".to_string())?
                as f64;
            Ok((
                "set_window_frame",
                json!({
                    "pid": pid,
                    "window_id": wid,
                    "x": x,
                    "y": y,
                    "width": width,
                    "height": height,
                }),
            ))
        }
        DriveAction::Zoom => {
            let wid = req
                .window_id
                .ok_or_else(|| "zoom requires --window-id".to_string())?;
            let x1 = req.x1.ok_or_else(|| "zoom requires --x1".to_string())?;
            let y1 = req.y1.ok_or_else(|| "zoom requires --y1".to_string())?;
            let x2 = req.x2.ok_or_else(|| "zoom requires --x2".to_string())?;
            let y2 = req.y2.ok_or_else(|| "zoom requires --y2".to_string())?;
            let mut a = json!({
                "window_id": wid,
                "x1": x1,
                "y1": y1,
                "x2": x2,
                "y2": y2,
            });
            if let Some(pid) = req.pid {
                a["pid"] = json!(pid);
            }
            Ok(("zoom", a))
        }
        DriveAction::VerifyState => {
            let pid = req
                .pid
                .ok_or_else(|| "verify-state requires --pid".to_string())?;
            let wid = req
                .window_id
                .ok_or_else(|| "verify-state requires --window-id".to_string())?;
            // Minimal expect payload: existence probe; agents may pass richer JSON later.
            let expect = req
                .expect_json
                .clone()
                .unwrap_or_else(|| json!([{ "element": { "exists": true, "selector": {} } }]));
            Ok((
                "verify_state",
                json!({
                    "pid": pid,
                    "window_id": wid,
                    "expect": expect,
                }),
            ))
        }
    }
}

/// The batch planner reads window selectors before the action dispatcher
/// expands tagged targets. Name the same window for the planner and dispatcher.
fn normalize_batch_window(step: &mut Value, delivery: &str) -> Result<(), String> {
    const WINDOW_FIELDS: [&str; 4] = ["pid", "window_id", "app", "window"];
    let fields = step.as_object_mut().expect("batch step object");
    // The driver accepts {tool, args}, {tool, ...args}, and {tool_name: args}.
    let nested = if fields.contains_key("tool") {
        fields
            .get("args")
            .filter(|v| !v.is_null())
            .map(|_| "args".to_owned())
    } else {
        fields
            .keys()
            .find(|k| !matches!(k.as_str(), "wait_for" | "expect" | "timeout_ms"))
            .cloned()
    };
    let tool = fields
        .get("tool")
        .and_then(Value::as_str)
        .or(nested.as_deref());
    let cursor_move = matches!(tool, Some("move_cursor" | "hover" | "mouse_move"));
    let flat_only = matches!(
        tool,
        Some("double_click" | "right_click" | "set_value" | "set")
    );
    let args = if let Some(key) = nested {
        let Some(args) = fields.get_mut(&key).and_then(Value::as_object_mut) else {
            return Ok(()); // The driver reports malformed step shapes.
        };
        args
    } else {
        &mut *fields
    };
    let desktop = args.get("target").is_some_and(|t| t["kind"] == "desktop")
        || (args.get("scope").is_some_and(|s| s == "desktop")
            && !["pid", "window_id"].iter().any(|k| args.contains_key(*k)));
    if cursor_move && !desktop {
        // This tool accepts no flat window IDs and bare x/y mean screen points,
        // even if the caller gave the batch a default window.
        return Err("use the standalone drive move with --pid and --window-id for an exact-window cursor move; the batch cannot carry that window to checks or observation".into());
    }
    if desktop
        && args
            .get("delivery_mode")
            .and_then(Value::as_str)
            .unwrap_or(delivery)
            != "foreground"
    {
        return Err("a desktop target requires foreground delivery".into());
    }
    if let Some(target) = args.get("target").filter(|t| t["kind"] == "window") {
        if args.contains_key("scope") || WINDOW_FIELDS.iter().any(|k| args.contains_key(*k)) {
            return Err(
                "a window target cannot be combined with other window selectors or scope".into(),
            );
        }
        let pid = target["pid"]
            .as_u64()
            .filter(|pid| (1..=u32::MAX as u64).contains(pid));
        let wid = target["window_id"].as_u64().filter(|id| *id > 0);
        let (Some(pid), Some(wid), Some(3)) = (pid, wid, target.as_object().map(|t| t.len()))
        else {
            return Err("a window target requires exactly kind, a positive 32-bit pid and a positive window_id".into());
        };
        args.remove("target");
        if !flat_only {
            args.insert("scope".into(), json!("window"));
        }
        args.insert("pid".into(), json!(pid));
        args.insert("window_id".into(), json!(wid));
    }

    // wait_for runs before the driver's action changes its inherited window.
    // An explicitly scoped wait may intentionally observe a different window.
    let window: serde_json::Map<_, _> = WINDOW_FIELDS
        .iter()
        .filter_map(|k| {
            args.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| ((*k).to_owned(), v.clone()))
        })
        .collect();
    if let Some(check) = fields.get_mut("wait_for").and_then(Value::as_object_mut) {
        if !WINDOW_FIELDS
            .iter()
            .any(|k| check.get(*k).is_some_and(|v| !v.is_null()))
        {
            check.extend(window);
        }
    }
    Ok(())
}

/// Build native input for one exact window, snapshot token, or the primary desktop.
/// These seven tools accept a tagged target. The distinct double/right-click
/// and set-value tools accept flat window fields and retain their native AX behavior.
fn input_call(req: &DriveRequest, delivery: &str) -> Result<(&'static str, Value), String> {
    let mut args = json!({});
    let token = match (&req.element_token, req.element_index) {
        (Some(_), Some(_)) => return Err("choose an element token or an element index".into()),
        (Some(token), None) => Some(token.clone()),
        (None, Some(index)) => {
            let snapshot = req
                .snapshot_id
                .as_ref()
                .ok_or("--element-index requires --snapshot-id")?;
            if index < 0 {
                return Err("--element-index must be nonnegative".into());
            }
            Some(format!("{snapshot}:{index}"))
        }
        (None, None) => None,
    };
    let tool = match req.action {
        DriveAction::Click => {
            if let Some(count) = req.count {
                args["count"] = json!(count);
            }
            "click"
        }
        DriveAction::DoubleClick => "double_click",
        DriveAction::RightClick => "right_click",
        DriveAction::Type => {
            args["text"] = json!(req.text.as_ref().ok_or("type requires --text")?);
            "type_text"
        }
        DriveAction::PressKey => {
            args["key"] = json!(req.key.as_ref().ok_or("key requires --key")?);
            "press_key"
        }
        DriveAction::Hotkey => {
            args["keys"] = json!(req.keys.as_ref().ok_or("hotkey requires --keys")?);
            "hotkey"
        }
        DriveAction::MoveCursor => "move_cursor",
        DriveAction::Drag => {
            args["from_x"] = json!(req.from_x.ok_or("drag requires --from-x")?);
            args["from_y"] = json!(req.from_y.ok_or("drag requires --from-y")?);
            args["to_x"] = json!(req.to_x.ok_or("drag requires --to-x")?);
            args["to_y"] = json!(req.to_y.ok_or("drag requires --to-y")?);
            "drag"
        }
        DriveAction::Scroll => {
            args["direction"] = json!(req
                .direction
                .as_ref()
                .ok_or("scroll requires --direction")?);
            if let Some(amount) = req.amount {
                args["amount"] = json!(amount);
            }
            if let Some(by) = &req.scroll_by {
                args["by"] = json!(by);
            }
            "scroll"
        }
        DriveAction::SetValue => {
            args["value"] = json!(req.text.as_ref().ok_or("set-value requires --value")?);
            "set_value"
        }
        _ => unreachable!(),
    };
    let flat_window = matches!(tool, "double_click" | "right_click" | "set_value");
    let process_focus = matches!(tool, "type_text" | "press_key" | "hotkey" | "scroll")
        && req.x.is_none()
        && req.y.is_none()
        && delivery == "background";
    match (req.pid, req.window_id) {
        (Some(pid), Some(wid)) if pid > 0 && wid > 0 => {
            if flat_window {
                inject_target(&mut args, req);
            } else {
                args["target"] = json!({ "kind": "window", "pid": pid, "window_id": wid });
            }
        }
        (pid, None) if token.is_some() && pid.is_none_or(|p| p > 0) => {
            // A snapshot token carries the exact window. Retain an optional
            // caller-supplied PID so the driver detects conflicting targets.
            inject_target(&mut args, req);
        }
        (Some(pid), None) if pid > 0 && process_focus => {
            if req.ui_tree_revision.is_some() {
                return Err("--ui-tree-revision requires a window or element token".into());
            }
            args["pid"] = json!(pid);
        }
        (None, None) if req.moves_only_overlay() => {} // Native screen-point session cursor.
        (None, None) if !flat_window => {
            if delivery != "foreground" {
                if process_focus {
                    return Err(format!("background {tool} requires --pid for the focused control of that process, --pid and --window-id for a window, or --element-token"));
                }
                if tool == "move_cursor" {
                    return Err("a background cursor move without a window takes logical screen points; use --coord-space points".into());
                }
                return Err(format!("{tool} against the desktop requires --delivery-mode foreground; use --pid and --window-id for background input"));
            }
            if req.ui_tree_revision.is_some() {
                return Err("--ui-tree-revision requires a window or element token".into());
            }
            args["target"] = json!({ "kind": "desktop", "display_id": "primary" });
        }
        _ => {
            return Err(format!(
                "{tool} requires an exact --pid and --window-id or a window element token"
            ))
        }
    }
    if let Some(token) = token {
        if matches!(tool, "move_cursor" | "drag") {
            return Err(format!("{tool} takes coordinates"));
        }
        args["element_token"] = json!(token);
    } else if !matches!(tool, "set_value" | "drag") {
        match (req.x, req.y) {
            (Some(x), Some(y)) => {
                args["x"] = json!(x);
                args["y"] = json!(y);
            }
            (None, None)
                if !matches!(
                    tool,
                    "click" | "double_click" | "right_click" | "move_cursor"
                ) => {}
            _ => {
                return Err(format!(
                    "{tool} requires both --x and --y or an element token"
                ))
            }
        }
    }
    if tool != "set_value" {
        args["delivery_mode"] = json!(delivery);
    }
    if let Some(revision) = req.ui_tree_revision {
        if tool == "move_cursor" {
            return Err("move does not accept --ui-tree-revision".into());
        }
        args["ui_tree_revision"] = json!(revision);
    }
    Ok((tool, args))
}

fn inject_target(a: &mut Value, req: &DriveRequest) {
    if let Some(obj) = a.as_object_mut() {
        if let Some(pid) = req.pid {
            obj.insert("pid".into(), json!(pid));
        }
        if let Some(wid) = req.window_id {
            obj.insert("window_id".into(), json!(wid));
        }
    }
}

/// Whether default highlight chrome applies.
pub fn wants_action_highlight(req: &DriveRequest, args: &Value) -> bool {
    use crate::control::HighlightMode;
    if req.highlight == HighlightMode::Off
        || (req.highlight == HighlightMode::Auto
            && req.window_id.is_none()
            && args.pointer("/target/kind").and_then(Value::as_str) != Some("desktop"))
    {
        return false;
    }
    !matches!(
        req.action,
        DriveAction::Verify
            | DriveAction::ListApps
            | DriveAction::DisplayCreate
            | DriveAction::DisplayList
            | DriveAction::DisplayRemove
            | DriveAction::RunSteps
            | DriveAction::GetScreenSize
            | DriveAction::GetCursorPosition
            | DriveAction::ClipboardRead
            | DriveAction::SessionEnd
            | DriveAction::Screenshot
            | DriveAction::Highlight
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::DriveRequest;

    #[test]
    fn desktop_click_requires_explicit_foreground() {
        let mut req = DriveRequest {
            action: DriveAction::Click,
            x: Some(10),
            y: Some(20),
            ..Default::default()
        };
        assert!(build_engine_call(&req).is_err());
        req.delivery_mode = Some("foreground".into());
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "click");
        assert_eq!(
            args["target"],
            json!({"kind":"desktop","display_id":"primary"})
        );
        assert!(args.get("scope").is_none());
        assert_eq!(args["x"], 10);
        assert_eq!(args["delivery_mode"], "foreground");
    }

    #[test]
    fn background_non_pixel_input_can_address_a_process_focused_control() {
        for action in [
            DriveAction::Type,
            DriveAction::PressKey,
            DriveAction::Hotkey,
            DriveAction::Scroll,
        ] {
            let mut req = DriveRequest {
                action,
                pid: Some(871),
                text: Some("fixture".into()),
                key: Some("return".into()),
                keys: Some(json!(["shift", "tab"])),
                direction: Some("down".into()),
                ..Default::default()
            };
            let (_, args) = build_engine_call(&req).unwrap();
            assert_eq!(args["pid"], 871);
            assert_eq!(args["delivery_mode"], "background");
            assert!(
                args.get("target").is_none()
                    && args.get("window_id").is_none()
                    && args.get("scope").is_none()
            );
            req.ui_tree_revision = Some(7);
            assert!(build_engine_call(&req).unwrap_err().contains("revision"));
            req.ui_tree_revision = None;
            req.x = Some(2);
            req.y = Some(5);
            assert!(build_engine_call(&req).is_err());
            req.x = None;
            req.y = None;
            req.pid = None;
            assert!(build_engine_call(&req).unwrap_err().contains("--pid"));
        }
    }

    #[test]
    fn click_element_token() {
        let req = DriveRequest {
            action: DriveAction::Click,
            element_token: Some("tok".into()),
            pid: Some(1),
            window_id: Some(2),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "click");
        assert_eq!(args["element_token"], "tok");
        assert!(args.get("scope").is_none());
    }

    #[test]
    fn type_with_pixel_focus_xy() {
        let req = DriveRequest {
            action: DriveAction::Type,
            text: Some("hello".into()),
            x: Some(120),
            y: Some(40),
            pid: Some(9),
            window_id: Some(99),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "type_text");
        assert_eq!(args["text"], "hello");
        assert_eq!(args["x"], 120);
        assert_eq!(args["y"], 40);
        assert_eq!(
            args["target"],
            json!({"kind":"window","pid":9,"window_id":99})
        );
        assert!(args.get("pid").is_none());
    }

    #[test]
    fn type_element_token_skips_xy() {
        let req = DriveRequest {
            action: DriveAction::Type,
            text: Some("hello".into()),
            x: Some(1),
            y: Some(2),
            element_token: Some("tok".into()),
            pid: Some(1),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "type_text");
        assert_eq!(args["element_token"], "tok");
        assert!(args.get("x").is_none());
        assert!(args.get("y").is_none());
    }

    #[test]
    fn click_element_index_requires_snapshot_and_window() {
        let missing_snap = DriveRequest {
            action: DriveAction::Click,
            element_index: Some(3),
            window_id: Some(9),
            pid: Some(1),
            ..Default::default()
        };
        assert!(build_engine_call(&missing_snap).is_err());

        let ok = DriveRequest {
            action: DriveAction::Click,
            element_index: Some(3),
            snapshot_id: Some("snap".into()),
            window_id: Some(9),
            pid: Some(1),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&ok).unwrap();
        assert_eq!(tool, "click");
        assert_eq!(args["element_token"], "snap:3");
        assert!(args.get("element_index").is_none());
        assert_eq!(args["target"]["window_id"], 9);
    }

    #[test]
    fn window_state_bounds_and_query() {
        let req = DriveRequest {
            action: DriveAction::WindowState,
            pid: Some(7),
            window_id: Some(8),
            max_elements: Some(200),
            max_depth: Some(12),
            query: Some("Submit".into()),
            since: Some("latest".into()),
            include_screenshot: true,
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "get_window_state");
        assert_eq!(args["max_elements"], 200);
        assert_eq!(args["max_depth"], 12);
        assert_eq!(args["query"], "Submit");
        assert_eq!(args["tree_format"], "both");
        assert_eq!(args["since"], "latest");
        assert_eq!(args["include_screenshot"], true);
    }

    #[test]
    fn double_and_right_click_require_pid_no_desktop_scope() {
        let missing = DriveRequest {
            action: DriveAction::DoubleClick,
            x: Some(1),
            y: Some(2),
            ..Default::default()
        };
        assert!(build_engine_call(&missing).is_err());

        let d = DriveRequest {
            action: DriveAction::DoubleClick,
            x: Some(1),
            y: Some(2),
            pid: Some(42),
            window_id: Some(10),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&d).unwrap();
        assert_eq!(tool, "double_click");
        assert_eq!(args["pid"], 42);
        assert!(args.get("scope").is_none());

        let r = DriveRequest {
            action: DriveAction::RightClick,
            x: Some(1),
            y: Some(2),
            pid: Some(7),
            window_id: Some(10),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&r).unwrap();
        assert_eq!(tool, "right_click");
        assert_eq!(args["pid"], 7);
    }

    #[test]
    fn clipboard_write_text_only_no_content_kind() {
        let req = DriveRequest {
            action: DriveAction::ClipboardWrite,
            text: Some("hello".into()),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "clipboard_write");
        assert_eq!(args["text"], "hello");
        assert!(args.get("content_kind").is_none());
        for k in args.as_object().unwrap().keys() {
            assert!(
                matches!(k.as_str(), "text" | "image_path" | "file_path" | "session"),
                "unexpected field {k}"
            );
        }
    }

    #[test]
    fn drag_scroll_hotkey_launch() {
        let drag = DriveRequest {
            action: DriveAction::Drag,
            from_x: Some(0),
            from_y: Some(0),
            to_x: Some(5),
            to_y: Some(5),
            pid: Some(9),
            window_id: Some(10),
            ..Default::default()
        };
        let (t, a) = build_engine_call(&drag).unwrap();
        assert_eq!(t, "drag");
        assert_eq!(a["to_x"], 5);

        let scroll = DriveRequest {
            action: DriveAction::Scroll,
            direction: Some("down".into()),
            amount: Some(3),
            pid: Some(1),
            window_id: Some(10),
            ..Default::default()
        };
        assert_eq!(build_engine_call(&scroll).unwrap().0, "scroll");

        let hk = DriveRequest {
            action: DriveAction::Hotkey,
            keys: Some(json!(["cmd", "c"])),
            pid: Some(1),
            window_id: Some(10),
            ..Default::default()
        };
        assert_eq!(build_engine_call(&hk).unwrap().0, "hotkey");

        let launch = DriveRequest {
            action: DriveAction::LaunchApp,
            bundle_id: Some("com.apple.Safari".into()),
            ..Default::default()
        };
        let (t, a) = build_engine_call(&launch).unwrap();
        assert_eq!(t, "launch_app");
        assert_eq!(a["bundle_id"], "com.apple.Safari");
    }

    #[test]
    fn guarded_inputs_reference_the_observed_window_revision() {
        for action in [
            DriveAction::Click,
            DriveAction::DoubleClick,
            DriveAction::RightClick,
            DriveAction::Drag,
            DriveAction::Scroll,
            DriveAction::Type,
            DriveAction::Hotkey,
            DriveAction::PressKey,
            DriveAction::SetValue,
        ] {
            let req = DriveRequest {
                action: action.clone(),
                pid: Some(42),
                window_id: Some(7),
                ui_tree_revision: Some(3),
                x: Some(1),
                y: Some(2),
                from_x: Some(0),
                from_y: Some(0),
                to_x: Some(4),
                to_y: Some(4),
                text: Some("text".into()),
                key: Some("return".into()),
                keys: Some(json!(["cmd", "s"])),
                direction: Some("down".into()),
                ..Default::default()
            };
            let (_, args) = build_engine_call(&req).unwrap();
            assert_eq!(args["ui_tree_revision"], 3, "{action:?}");
            if matches!(
                action,
                DriveAction::SetValue | DriveAction::DoubleClick | DriveAction::RightClick
            ) {
                assert_eq!(args["window_id"], 7);
                assert!(args.get("target").is_none());
            } else {
                assert_eq!(
                    args["target"],
                    json!({"kind":"window","pid":42,"window_id":7})
                );
                assert!(args.get("pid").is_none());
            }
        }
    }

    #[test]
    fn batch_keeps_checks_and_observation_together_without_fallback() {
        let steps = vec![
            json!({"click":{"role":"button","name":"Save"},"wait_for":{"name":"Save"},"expect":{"text":"Saved"}}),
        ];
        let mut req = DriveRequest {
            action: DriveAction::RunSteps,
            steps: steps.clone(),
            pid: Some(20),
            window_id: Some(33),
            observe: Some(json!({"since":"latest"})),
            ..Default::default()
        };
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "run_steps");
        assert_eq!(
            args,
            json!({"steps":steps,"pid":20,"window_id":33,
            "observe":{"since":"latest","tree_format":"both"},"delivery_mode":"background","foreground_fallback":false})
        );
        req.observe = Some(json!([]));
        assert!(build_engine_call(&req).is_err());
        req.observe = None;
        req.steps = vec![json!({}); 65];
        assert!(build_engine_call(&req).is_err());
    }

    #[test]
    fn step_window_scopes_wait_action_and_inherited_observation() {
        let target = json!({"kind":"window","pid":31,"window_id":47});
        let steps = vec![
            json!({"tool":"click","args":{"target":target,"role":"button","name":"Save"},
                "wait_for":{"name":"Save"},"expect":{"name":"Done"}}),
            json!({"tool":"press_key","target":target,"key":"return",
                "wait_for":{"name":"Prepare","pid":17,"window_id":18}}),
            json!({"double_click":{"target":target,"x":2,"y":3}}),
        ];
        for (pid, window_id) in [(None, None), (Some(11), Some(12))] {
            let req = DriveRequest {
                action: DriveAction::RunSteps,
                steps: steps.clone(),
                pid,
                window_id,
                observe: Some(json!({})),
                ..Default::default()
            };
            let args = build_engine_call(&req).unwrap().1;
            let actual = args["steps"].as_array().unwrap();
            for action in [&actual[0]["args"], &actual[1], &actual[2]["double_click"]] {
                assert_eq!(
                    (action["pid"].as_u64(), action["window_id"].as_u64()),
                    (Some(31), Some(47))
                );
                assert!(action.get("target").is_none());
            }
            assert_eq!(actual[0]["args"]["scope"], "window");
            assert!(actual[2]["double_click"].get("scope").is_none());
            assert_eq!(
                actual[0]["wait_for"],
                json!({"name":"Save","pid":31,"window_id":47})
            );
            assert_eq!(actual[0]["expect"], json!({"name":"Done"}));
            assert_eq!(actual[1]["wait_for"], steps[1]["wait_for"]);
            assert_eq!(args["observe"], json!({"tree_format":"both"}));
            assert_eq!(args["pid"], json!(pid));
        }
    }

    #[test]
    fn batch_refuses_ambiguous_and_ungrounded_targets_before_dispatch() {
        let window = json!({"kind":"window","pid":2,"window_id":3});
        for step in [
            json!({"click":{"target":window,"scope":"desktop","x":1,"y":2}}),
            json!({"click":{"target":window,"pid":2,"x":1,"y":2}}),
            json!({"click":{"target":{"kind":"window","pid":2,"window_id":3,"app":"other"}}}),
            json!({"move_cursor":{"target":window,"x":4,"y":5}}),
            json!({"tool":"move_cursor","args":{"x":4,"y":5}}),
            json!({"type_text":{"target":{"kind":"desktop","display_id":"primary"},"text":"x"}}),
        ] {
            let req = DriveRequest {
                action: DriveAction::RunSteps,
                steps: vec![step],
                pid: Some(9),
                window_id: Some(10),
                ..Default::default()
            };
            assert!(build_engine_call(&req).unwrap_err().contains("step 0"));
        }
        let step = json!({"move_cursor":{"target":{"kind":"desktop","display_id":"primary"},
            "delivery_mode":"foreground","x":4,"y":5}});
        let req = DriveRequest {
            action: DriveAction::RunSteps,
            steps: vec![step.clone()],
            ..Default::default()
        };
        assert_eq!(build_engine_call(&req).unwrap().1["steps"][0], step);
    }

    #[test]
    fn automatic_border_requires_a_grounded_window_or_an_explicit_desktop() {
        let mut req = DriveRequest {
            action: DriveAction::Click,
            element_token: Some("s1:2".into()),
            ..Default::default()
        };
        assert!(!wants_action_highlight(
            &req,
            &build_engine_call(&req).unwrap().1
        ));
        req.element_token = None;
        req.x = Some(1);
        req.y = Some(2);
        req.delivery_mode = Some("foreground".into());
        assert!(wants_action_highlight(
            &req,
            &build_engine_call(&req).unwrap().1
        ));
        req.pid = Some(2);
        req.window_id = Some(3);
        assert!(wants_action_highlight(
            &req,
            &build_engine_call(&req).unwrap().1
        ));
    }

    #[test]
    fn display_uses_a_persistent_task_session() {
        let mut req = DriveRequest {
            action: DriveAction::DisplayCreate,
            width: Some(1280),
            height: Some(720),
            display_name: Some("Task".into()),
            ..Default::default()
        };
        for session in [
            None,
            Some(""),
            Some("default"),
            Some(crate::DEFAULT_DRIVE_SESSION),
        ] {
            req.session = session.map(str::to_owned);
            assert!(build_engine_call(&req).is_err());
        }
        req.session = Some("calendar".into());
        let (tool, args) = build_engine_call(&req).unwrap();
        assert_eq!(tool, "agent_display");
        assert_eq!(
            args,
            json!({"action":"create","session":"calendar","width":1280,"height":720,"name":"Task"})
        );
        req.action = DriveAction::DisplayRemove;
        assert!(build_engine_call(&req).is_err());
        req.display_id = Some(49);
        assert_eq!(
            build_engine_call(&req).unwrap().1,
            json!({"action":"remove","session":"calendar","display_id":49})
        );
    }

    #[test]
    fn phase2_front_set_value_frame() {
        let front = DriveRequest {
            action: DriveAction::BringToFront,
            pid: Some(3),
            window_id: Some(4),
            ..Default::default()
        };
        assert_eq!(build_engine_call(&front).unwrap().0, "bring_to_front");

        let sv = DriveRequest {
            action: DriveAction::SetValue,
            text: Some("hi".into()),
            element_token: Some("e".into()),
            pid: Some(1),
            ..Default::default()
        };
        let (t, a) = build_engine_call(&sv).unwrap();
        assert_eq!(t, "set_value");
        assert_eq!(a["value"], "hi");

        let frame = DriveRequest {
            action: DriveAction::SetWindowFrame,
            pid: Some(1),
            window_id: Some(2),
            x: Some(0),
            y: Some(0),
            width: Some(100),
            height: Some(200),
            ..Default::default()
        };
        assert_eq!(build_engine_call(&frame).unwrap().0, "set_window_frame");
    }
}
