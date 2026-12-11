//! External (system Chrome/Chromium) path via managed Desktop Use control engine.

use serde_json::{json, Value};

use super::BrowserBackend;
use crate::errors::{
    fail_with_recovery, map_engine_failure, recovery_for, BROWSER_AMBIGUOUS_TARGET,
    BROWSER_INVALID_ARGS, BROWSER_PROFILE_GRANT_REQUIRED, BROWSER_SETUP_REQUIRED,
    BROWSER_UNSUPPORTED,
};
use crate::types::{
    action_name, BrowserAction, BrowserBackendKind, BrowserError, BrowserRequest, BrowserResult,
    DEFAULT_SNAPSHOT_FORMAT,
};
use desktop_use::host;
use desktop_use::manager::DesktopUseManager;

#[derive(Debug, Default)]
pub struct ExternalBackend;

fn session_id(req: &BrowserRequest) -> String {
    crate::binding::engine_session_id(req.binding_id.as_deref(), req.session.as_deref())
}

fn is_existing_profile(strategy: Option<&str>) -> bool {
    strategy
        .map(str::trim)
        .is_some_and(|s| s.contains("existing"))
}

/// Map a browser request to the managed engine tool and arguments.
pub fn build_tool_call(req: &BrowserRequest) -> Result<(&'static str, Value), String> {
    let session = session_id(req);

    match req.action {
        BrowserAction::Prepare => {
            let mut a = json!({"session": session});
            if let Some(pid) = req.pid {
                a["pid"] = json!(pid);
            }
            if let Some(wid) = req.window_id {
                a["window_id"] = json!(wid);
            }
            let strategy = req
                .profile_strategy
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            match strategy {
                Some(s) if s.contains("existing") => {
                    if req.pid.is_none() || req.window_id.is_none() {
                        return Err("prepare with existing_profile requires --pid and --window-id".into());
                    }
                    a["strategy"] = json!({ "kind": "existing_profile" });
                }
                Some(s) if s.contains("isolated_named") || s == "named" => {
                    let name = req
                        .profile_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("atmos");
                    a["profile"] = json!({ "mode": "isolated_named", "name": name });
                    a["allow_launch"] = json!(true);
                }
                Some(s) if s.contains("isolated") || s == "new" => {
                    a["profile"] = json!({ "mode": "isolated_new" });
                    a["allow_launch"] = json!(true);
                }
                Some(unknown) => {
                    return Err(format!(
                        "unknown --strategy {unknown:?} (use isolated_new | isolated_named | existing_profile)"
                    ));
                }
                None => {
                    // Optimal default: driver-owned isolated profile (never mutates user Chrome).
                    a["profile"] = json!({ "mode": "isolated_new" });
                    a["allow_launch"] = json!(true);
                }
            }
            Ok(("browser_prepare", a))
        }
        BrowserAction::State => {
            match (req.pid, req.window_id, req.target_id.as_deref(), req.tab_id.as_deref()) {
                (Some(pid), Some(wid), None, None) => Ok((
                    "get_browser_state",
                    json!({"session":session, "pid":pid, "window_id":wid}),
                )),
                (None, None, Some(target), Some(tab)) => Ok((
                    "get_browser_state",
                    snapshot_args(req, &session, target, tab)?,
                )),
                _ => Err("state requires either --pid and --window-id or --target-id and --tab-id".into()),
            }
        }
        BrowserAction::Click => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "click requires --target-id (from browser-use state)".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "click requires --tab-id".to_string())?;
            let has_ref = req
                .element_ref
                .as_ref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let has_xy = req.x.is_some() && req.y.is_some();
            if !has_ref && !has_xy {
                return Err("click requires --ref or both --x and --y (viewport CSS px)".into());
            }
            let mut a = json!({
                "session": session,
                "target_id": target,
                "tab_id": tab,
            });
            if has_ref {
                a["ref"] = json!(req.element_ref.as_ref().unwrap().trim());
            }
            if has_xy {
                a["x"] = json!(req.x.unwrap());
                a["y"] = json!(req.y.unwrap());
            }
            if let Some(route) = req
                .input_route
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["input_route"] = json!(route);
            }
            Ok(("browser_click", a))
        }
        BrowserAction::Type => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "type requires --target-id (from browser-use state)".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "type requires --tab-id".to_string())?;
            let r = req
                .element_ref
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "type requires --ref".to_string())?;
            let text = req
                .text
                .as_ref()
                .ok_or_else(|| "type requires --text".to_string())?;
            let mut a = json!({
                "session": session,
                "target_id": target,
                "tab_id": tab,
                "ref": r,
                "text": text,
            });
            if let Some(mode) = req
                .type_mode
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["mode"] = json!(mode);
            }
            if req.replace {
                a["replace"] = json!(true);
            }
            Ok(("browser_type", a))
        }
        BrowserAction::Navigate => {
            let target = req.target_id.as_ref().ok_or_else(|| {
                "navigate requires --target-id (from browser-use state)".to_string()
            })?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "navigate requires --tab-id".to_string())?;
            let url = req
                .url
                .as_ref()
                .ok_or_else(|| "navigate requires --url".to_string())?;
            Ok((
                "browser_navigate",
                json!({
                    "session": session,
                    "target_id": target,
                    "tab_id": tab,
                    "url": url,
                }),
            ))
        }
        BrowserAction::Pointer => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "pointer requires --target-id".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "pointer requires --tab-id".to_string())?;
            let action = req
                .pointer_action
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    "pointer requires --action (hover|right_click|double_click|scroll|drag)"
                        .to_string()
                })?;
            let mut a = json!({
                "session": session,
                "target_id": target,
                "tab_id": tab,
                "action": action,
            });
            if let Some(r) = req
                .element_ref
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["ref"] = json!(r);
            }
            if let Some(x) = req.x {
                a["x"] = json!(x);
            }
            if let Some(y) = req.y {
                a["y"] = json!(y);
            }
            if let Some(dx) = req.delta_x {
                a["delta_x"] = json!(dx);
            }
            if let Some(dy) = req.delta_y {
                a["delta_y"] = json!(dy);
            }
            if let Some(x) = req.to_x {
                a["to_x"] = json!(x);
            }
            if let Some(y) = req.to_y {
                a["to_y"] = json!(y);
            }
            if let Some(r) = req
                .destination_ref
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["destination_ref"] = json!(r);
            }
            if let Some(route) = req
                .input_route
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["input_route"] = json!(route);
            }
            Ok(("browser_pointer", a))
        }
        BrowserAction::Dialog => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "dialog requires --target-id".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "dialog requires --tab-id".to_string())?;
            let action = req
                .dialog_action
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "dialog requires --action (inspect|accept|dismiss)".to_string())?;
            let mut a = json!({
                "session": session,
                "target_id": target,
                "tab_id": tab,
                "action": action,
            });
            if let Some(id) = req
                .dialog_id
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["dialog_id"] = json!(id);
            }
            if let Some(t) = req.prompt_text.as_ref() {
                a["prompt_text"] = json!(t);
            }
            if let Some(m) = req
                .delivery_mode
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                a["delivery_mode"] = json!(m);
            }
            Ok(("browser_dialog", a))
        }
        BrowserAction::Download => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "download requires --target-id".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "download requires --tab-id".to_string())?;
            let r = req
                .element_ref
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "download requires --ref".to_string())?;
            let dir = req
                .download_dir
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    crate::download::default_download_root()
                        .to_string_lossy()
                        .into_owned()
                });
            Ok((
                "browser_download",
                json!({
                    "session": session,
                    "target_id": target,
                    "tab_id": tab,
                    "ref": r,
                    "destination_root": dir,
                }),
            ))
        }
        BrowserAction::PressKey => Err(
            "press-key is only available with --backend embedded (CUA has no browser_press_key)"
                .into(),
        ),
        BrowserAction::Upload => {
            let target = req
                .target_id
                .as_ref()
                .ok_or_else(|| "upload requires --target-id".to_string())?;
            let tab = req
                .tab_id
                .as_ref()
                .ok_or_else(|| "upload requires --tab-id".to_string())?;
            let r = req
                .element_ref
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "upload requires --ref".to_string())?;
            if req.files.is_empty() {
                return Err("upload requires --file (one or more local paths)".into());
            }
            Ok((
                "browser_set_input_files",
                json!({
                    "session": session,
                    "target_id": target,
                    "tab_id": tab,
                    "ref": r,
                    "files": req.files,
                }),
            ))
        }
        BrowserAction::End => Ok((
            "end_session",
            json!({
                "session": session,
            }),
        )),
        BrowserAction::Tabs => Err(
            "tabs is only available with --backend embedded (in-app Browser tabs are renderer-owned)"
                .into(),
        ),
    }
}

fn snapshot_args(
    req: &BrowserRequest,
    session: &str,
    target: &str,
    tab: &str,
) -> Result<Value, String> {
    let format = req
        .snapshot_format
        .as_deref()
        .unwrap_or(DEFAULT_SNAPSHOT_FORMAT);
    if !matches!(format, "semantic_v2" | "dom_refs_v1") {
        return Err("external snapshot format must be semantic_v2 or dom_refs_v1".into());
    }
    let mut args =
        json!({"session": session, "target_id": target, "tab_id": tab, "snapshot_format": format});
    if req.include_screenshot {
        args["include_screenshot"] = json!(true);
    }
    for (key, value) in [
        ("query", &req.query),
        ("scope_ref", &req.scope_ref),
        ("continuation", &req.continuation),
    ] {
        if let Some(text) = value.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            args[key] = json!(text);
        }
    }
    Ok(args)
}

/// A native bind enumerates tabs. Only a snapshot has refs, including valid
/// empty pages/queries. Keep the semantic outline, content and paging data.
#[allow(clippy::result_large_err)]
fn finish_browser_state(
    req: &BrowserRequest,
    mut result: Value,
    snapshot: impl FnOnce(&Value) -> Result<Value, String>,
) -> Result<Value, BrowserResult> {
    let state_error = |code, message: &str| {
        fail_with_recovery("state", "external", code, message, recovery_for(code))
    };
    let mut selected = req.target_id.clone().zip(req.tab_id.clone());
    if result["mode"] == "bind" {
        let target = result["target_id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                state_error(
                    BROWSER_SETUP_REQUIRED,
                    "The bound window has no browser target ID.",
                )
            })?;
        let tabs = result["tabs"]
            .as_array()
            .ok_or_else(|| state_error(BROWSER_SETUP_REQUIRED, "The bound window has no tabs."))?;
        let tab = match tabs.as_slice() {
            [tab] => Some(tab),
            _ => {
                let mut active = tabs.iter().filter(|t| t["active"] == true);
                active.next().filter(|_| active.next().is_none())
            }
        }
        .and_then(|tab| tab["tab_id"].as_str().filter(|s| !s.trim().is_empty()));
        let Some(tab) = tab else {
            let ids = tabs
                .iter()
                .filter_map(|row| row["tab_id"].as_str())
                .filter(|id| !id.trim().is_empty())
                .collect::<Vec<_>>();
            let mut error = if ids.is_empty() {
                state_error(
                    BROWSER_SETUP_REQUIRED,
                    "The bound window has no tab to snapshot.",
                )
            } else {
                state_error(BROWSER_AMBIGUOUS_TARGET, &format!(
                    "Select a tab with --target-id {target} --tab-id <id>. Tabs in this window: {}.", ids.join(", ")))
            };
            error.result = Some(result);
            return Err(error);
        };
        let args = snapshot_args(req, &session_id(req), target, tab)
            .map_err(|e| state_error(BROWSER_INVALID_ARGS, &e))?;
        selected = Some((target.to_owned(), tab.to_owned()));
        result = snapshot(&args)
            .map_err(|e| map_engine_failure("state", "external", &json!({"error":e}), &e))?;
        if let Some(message) = desktop_use::engine_protocol::engine_payload_is_failure(&result) {
            return Err(map_engine_failure("state", "external", &result, &message));
        }
    }
    if result["mode"] != "snapshot" || !result["refs"].is_array() {
        return Err(state_error(
            BROWSER_SETUP_REQUIRED,
            "The engine did not return a page snapshot.",
        ));
    }
    if let Some((target, tab)) = selected {
        for (key, expected) in [("target_id", target), ("tab_id", tab)] {
            if result[key]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty() && id != expected)
            {
                return Err(state_error(BROWSER_SETUP_REQUIRED, "The snapshot belongs to a different browser tab. Bind the intended window again."));
            }
            result[key] = json!(expected);
        }
    }
    result["elements"] = result["refs"].clone();
    if result.pointer("/snapshot/format") == Some(&json!("semantic_v2")) {
        result["snapshot_format"] = json!("semantic_v2");
        if let Some(complete) = result
            .pointer("/snapshot/complete")
            .and_then(Value::as_bool)
        {
            result["truncated"] = json!(!complete);
        }
        if let Some(total) = result
            .pointer("/snapshot/total_nodes")
            .and_then(Value::as_u64)
        {
            result["total_candidates"] = json!(total);
        }
    } else {
        result["snapshot_format"] = json!("dom_refs_v1");
    }
    Ok(result)
}

fn enrich_prepare_result(v: &mut Value, requested_pid: Option<i32>) {
    let prepared_pid = v
        .get("prepared_pid")
        .and_then(Value::as_i64)
        .or_else(|| v.get("pid").and_then(Value::as_i64))
        .or_else(|| v.pointer("/process/pid").and_then(Value::as_i64))
        .or_else(|| v.pointer("/browser/pid").and_then(Value::as_i64));
    let prepared_window = v
        .get("window_id")
        .and_then(Value::as_i64)
        .or_else(|| v.pointer("/window/id").and_then(Value::as_i64));
    if let Some(pid) = prepared_pid {
        v["prepared_pid"] = json!(pid);
        if requested_pid.is_some_and(|req| i64::from(req) != pid) {
            v["rebind_required"] = json!(true);
        }
    }
    if let Some(wid) = prepared_window {
        v["prepared_window_id"] = json!(wid);
    }
}

impl BrowserBackend for ExternalBackend {
    fn execute(&self, req: BrowserRequest) -> BrowserResult {
        let action = action_name(req.action);
        let backend = BrowserBackendKind::External.as_str();

        if is_existing_profile(req.profile_strategy.as_deref()) {
            return fail_with_recovery(
                action,
                backend,
                BROWSER_PROFILE_GRANT_REQUIRED,
                "`existing_profile` is not granted on this Desktop Use host. The daemon is started without `--grant existing-profile`.",
                recovery_for(BROWSER_PROFILE_GRANT_REQUIRED),
            );
        }

        let (tool, args) = match build_tool_call(&req) {
            Ok(v) => v,
            Err(e) => {
                let code = if e.contains("only available") {
                    BROWSER_UNSUPPORTED
                } else {
                    BROWSER_INVALID_ARGS
                };
                return fail_with_recovery(
                    action,
                    backend,
                    code,
                    BrowserError::InvalidArgs(e).message(),
                    recovery_for(code),
                );
            }
        };

        let mgr = DesktopUseManager::new();
        let engine = match mgr.require_engine() {
            Ok(p) => p,
            Err(e) => {
                let code = if e == desktop_use::strings::ERR_ENGINE_NOT_INSTALLED {
                    "control_engine_not_installed"
                } else {
                    "control_engine_failed"
                };
                return fail_with_recovery(action, backend, code, e, recovery_for(code));
            }
        };
        let socket = mgr.socket_path();
        let host_app = mgr.host_app_path();
        if let Err(e) = host::ensure_daemon(&engine, &socket, host_app.as_deref()) {
            return fail_with_recovery(
                action,
                backend,
                "control_engine_failed",
                e,
                recovery_for("control_engine_failed"),
            );
        }

        let session = session_id(&req);
        if req.action != BrowserAction::End {
            match host::call_tool(
                &engine,
                &socket,
                "start_session",
                &json!({"session": session}),
            ) {
                Ok(started) => {
                    if let Some(message) =
                        desktop_use::engine_protocol::engine_payload_is_failure(&started)
                    {
                        return map_engine_failure(action, backend, &started, &message);
                    }
                }
                Err(message) => {
                    return fail_with_recovery(
                        action,
                        backend,
                        "control_engine_failed",
                        message,
                        recovery_for("control_engine_failed"),
                    )
                }
            }
        }

        match host::call_tool(&engine, &socket, tool, &args) {
            Ok(mut v) => {
                if let Some(fail_msg) = desktop_use::engine_protocol::engine_payload_is_failure(&v)
                {
                    return map_engine_failure(action, backend, &v, &fail_msg);
                }
                if crate::chrome::wants_action_chrome(req.action, req.element_ref.as_deref()) {
                    if let Some(target) = crate::binding::window_for_external_action(
                        &req, &session, &v,
                    )
                    .and_then(|window| {
                        crate::chrome::chrome_target_for_request(
                            req.action,
                            Some(session.clone()),
                            Some(window.window_id),
                            Some(window.pid),
                            None,
                            None,
                        )
                    }) {
                        let _ = crate::chrome::show_browser_action_chrome(&target);
                    }
                }
                if req.action == BrowserAction::Prepare {
                    enrich_prepare_result(&mut v, req.pid);
                }
                if req.action == BrowserAction::State {
                    match finish_browser_state(&req, v, |args| {
                        host::call_tool(&engine, &socket, "get_browser_state", args)
                    }) {
                        Ok(snap) => v = snap,
                        Err(failure) => return failure,
                    }
                }
                let mut result = BrowserResult {
                    ok: true,
                    action: action.into(),
                    backend: backend.into(),
                    result: Some(v),
                    ..BrowserResult::default()
                };
                if req.action == BrowserAction::Prepare
                    && result
                        .result
                        .as_ref()
                        .and_then(|v| v.get("rebind_required"))
                        .and_then(Value::as_bool)
                        == Some(true)
                {
                    result.recovery = Some(
                        "List windows with `atmos desktop-use drive verify`. Bind with `prepared_pid` and its window ID."
                            .into(),
                    );
                }
                result
            }
            Err(e) => map_engine_failure(
                action,
                backend,
                &json!({ "error": e }),
                "browser engine failed",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_semantic_snapshots_include_valid_empty_queries_without_reading_again() {
        let snap = json!({
            "mode":"snapshot","snapshot":{"id":"p4","format":"semantic_v2","complete":false,"total_nodes":44,"continuation":"bc-next"},
            "outline":"heading","refs":[],"content_refs":[{"ref":"p4:1","name":"heading"}]
        });
        let out = finish_browser_state(&BrowserRequest::default(), snap, |_| {
            panic!("second snapshot invalidates refs")
        })
        .unwrap();
        assert_eq!(out["elements"], json!([]));
        assert_eq!(out["content_refs"][0]["ref"], "p4:1");
        assert_eq!(out["snapshot"]["continuation"], "bc-next");
        assert_eq!(out["truncated"], true);
        assert_eq!(out["total_candidates"], 44);
    }

    #[test]
    fn bind_reads_its_active_tab_with_the_requested_options_and_never_guesses() {
        let mut bind = json!({"mode":"bind","target_id":"win","tabs":[{"tab_id":"one","active":false},{"tab_id":"two","active":true}]});
        let req = BrowserRequest {
            query: Some("Save".into()),
            session: Some("browser-qa".into()),
            include_screenshot: true,
            ..Default::default()
        };
        let out = finish_browser_state(&req, bind.clone(), |args| {
            assert_eq!(args, &json!({"session":"browser-qa","target_id":"win","tab_id":"two","snapshot_format":"semantic_v2","query":"Save","include_screenshot":true}));
            Ok(json!({"mode":"snapshot","snapshot_id":"p2","refs":[{"ref":"p2:0"}],"truncated":false}))
        }).unwrap();
        assert_eq!(out["elements"][0]["ref"], "p2:0");
        assert_eq!(out["snapshot_format"], "dom_refs_v1");
        let mut envelope = BrowserResult {
            result: Some(out),
            ..Default::default()
        };
        crate::binding::fill_result_ids(&mut envelope);
        assert_eq!(envelope.target_id.as_deref(), Some("win"));
        assert_eq!(envelope.tab_id.as_deref(), Some("two"));
        assert!(finish_browser_state(&req, bind.clone(), |_| Ok(
            json!({"mode":"snapshot","refs":[],"tab_id":"other"})
        ))
        .is_err());
        bind["tabs"][1]["active"] = json!(false);
        let error = finish_browser_state(&req, bind, |_| panic!("ambiguous tab")).unwrap_err();
        assert_eq!(error.error_code.as_deref(), Some(BROWSER_AMBIGUOUS_TARGET));
        let empty = json!({"mode":"bind","target_id":"win","tabs":[{"tab_id":" "}]});
        let error = finish_browser_state(&req, empty, |_| panic!("blank tab id")).unwrap_err();
        assert_eq!(error.error_code.as_deref(), Some(BROWSER_SETUP_REQUIRED));
    }
}
