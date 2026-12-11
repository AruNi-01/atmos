//! Atmos **Browser Use** — page-level control, orthogonal to Desktop Use.
//!
//! Backends:
//! - [`ExternalBackend`]: system Chrome/Chromium via managed Desktop Use host/engine
//! - [`EmbeddedBackend`]: Atmos in-app browser via host control plane
//!
//! **No MCP.**

mod backends;
pub mod binding;
mod chrome;
mod download;
mod envelope;
mod errors;
mod surface;
mod types;

pub use backends::{EmbeddedBackend, ExternalBackend};
pub use binding::{
    apply_binding_defaults, apply_result_to_binding, clear_binding, commit_binding_from_result,
    engine_session_id, extract_ids, fill_result_ids, load_binding, resolve_binding_id,
    resolve_binding_scope, resolve_native_route, save_binding, AppliedBinding, BrowserBinding,
    NativeRouteHint, BINDING_SCOPE_ENV, DEFAULT_BINDING_SCOPE,
};
pub use chrome::{
    chrome_target_for_request, show_browser_action_chrome, status_for_browser_action,
    wants_action_chrome, BrowserChromeTarget, DEFAULT_BROWSER_USE_SESSION,
};
pub use envelope::{capability_flags, fill_result_envelope};
pub use types::{
    action_name, BrowserAction, BrowserBackendKind, BrowserError, BrowserRequest, BrowserResult,
    DEFAULT_SNAPSHOT_FORMAT, EMBEDDED_SNAPSHOT_FORMAT, ERR_EMBEDDED_HOST_UNAVAILABLE, ERR_NO_MCP,
};

use backends::BrowserBackend;
use errors::{fail_with_recovery, recovery_for, BROWSER_DOWNLOAD_DENIED};

fn apply_scoped_binding(
    req: &mut BrowserRequest,
) -> (Option<types::ResolvedFrom>, binding::BindingSnapshot) {
    req.target_id.take_if(|id| id.trim().is_empty());
    req.tab_id.take_if(|id| id.trim().is_empty());
    let target_explicit = req.target_id.is_some();
    let snapshot = binding::BindingSnapshot::capture(req.binding_id.as_deref());
    let mut applied = binding::resolve_snapshot(
        &snapshot,
        req.backend,
        req.backend_explicit,
        req.target_id.clone(),
        req.tab_id.clone(),
        req.session.clone(),
    );
    // Embedded `state` without an explicit target must hit last-active / ensure.
    // Injecting the stored id would pin the old tab and skip pick handoff.
    if req.action == BrowserAction::State
        && applied.backend == BrowserBackendKind::Embedded
        && !target_explicit
    {
        applied.target_id = None;
    }
    // An explicitly named native window starts a fresh external bind. Reusing
    // a previous tab's opaque IDs here snapshots the previous window.
    if req.action == BrowserAction::State
        && applied.backend == BrowserBackendKind::External
        && (req.pid.is_some() || req.window_id.is_some())
    {
        applied.target_id = req.target_id.clone();
        applied.tab_id = req.tab_id.clone();
        applied.resolved_from = None;
    }
    req.backend = applied.backend;
    req.binding_id = Some(snapshot.scope.clone());
    req.target_id = applied.target_id;
    req.tab_id = applied.tab_id;
    req.session = applied.session_id;
    (applied.resolved_from, snapshot)
}

/// Dispatch a browser-use request to the selected backend.
pub fn execute(mut req: BrowserRequest) -> BrowserResult {
    let (resolved_from, snapshot) = apply_scoped_binding(&mut req);
    if req.action == BrowserAction::Download {
        match download::resolve_download_dir(req.download_dir.as_deref()) {
            Ok(dir) => req.download_dir = Some(dir),
            Err(message) => {
                let backend = match req.backend {
                    BrowserBackendKind::External => "external",
                    BrowserBackendKind::Embedded => "embedded",
                };
                let mut result = fail_with_recovery(
                    "download",
                    backend,
                    BROWSER_DOWNLOAD_DENIED,
                    message,
                    recovery_for(BROWSER_DOWNLOAD_DENIED),
                );
                result.resolved_from = resolved_from;
                envelope::fill_result_envelope(&mut result, req.backend);
                return result;
            }
        }
    }

    let mut result = match req.backend {
        BrowserBackendKind::External => ExternalBackend.execute(req.clone()),
        BrowserBackendKind::Embedded => EmbeddedBackend.execute(req.clone()),
    };
    result.resolved_from = resolved_from.or(result.resolved_from);
    binding::fill_result_ids(&mut result);
    binding::record_request_binding(&snapshot, &req, &result);
    surface::attach_surface(&mut result, req.backend);
    envelope::fill_result_envelope(&mut result, req.backend);
    surface::attach_success_recovery(&mut result);
    result
}

/// Map a browser request to control-engine tool + args (external path).
pub fn build_external_tool_call(
    req: &BrowserRequest,
) -> Result<(&'static str, serde_json::Value), String> {
    backends::external::build_tool_call(req)
}

/// Build the embedded host request body.
pub fn build_embedded_body(req: &BrowserRequest) -> Result<serde_json::Value, String> {
    backends::embedded::build_embedded_body(req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn whitespace_ids_in_an_explicit_native_window_start_a_fresh_bind() {
        let mut req = BrowserRequest {
            backend: BrowserBackendKind::External,
            backend_explicit: true,
            binding_id: Some("native-blank-id-regression".into()),
            action: BrowserAction::State,
            pid: Some(21),
            window_id: Some(9),
            target_id: Some(" ".into()),
            tab_id: Some(String::new()),
            ..Default::default()
        };
        assert!(apply_scoped_binding(&mut req).0.is_none());
        assert!(req.target_id.is_none() && req.tab_id.is_none());
        let (_, args) = backends::external::build_tool_call(&req).unwrap();
        assert_eq!(args["pid"], 21);
        assert_eq!(args["window_id"], 9);
        assert!(args.get("tab_id").is_none());
    }

    #[test]
    fn external_followup_recovers_only_its_bound_windows_chrome() {
        use binding::{record_request_binding, window_for_external_action, NativeWindow};
        let _guard = binding::TEST_HOME_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let previous_home = std::env::var_os("ATMOS_BROWSER_USE_HOME");
        std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        let bind = BrowserRequest {
            action: BrowserAction::State,
            backend_explicit: true,
            binding_id: Some("pane".into()),
            pid: Some(41),
            window_id: Some(72),
            ..Default::default()
        };
        let result = BrowserResult {
            ok: true,
            target_id: Some("target-1".into()),
            tab_id: Some("tab-1".into()),
            ..Default::default()
        };
        record_request_binding(
            &binding::BindingSnapshot::capture(bind.binding_id.as_deref()),
            &bind,
            &result,
        );
        let mut click = BrowserRequest {
            action: BrowserAction::Click,
            backend_explicit: true,
            binding_id: bind.binding_id.clone(),
            element_ref: Some("p2:0".into()),
            ..Default::default()
        };
        apply_scoped_binding(&mut click).0.unwrap();
        let (_, args) = build_external_tool_call(&click).unwrap();
        assert_eq!(args["target_id"], "target-1");
        assert_eq!(args["tab_id"], "tab-1");
        assert!(args.get("window_id").is_none());
        let session = args["session"].as_str().unwrap();
        let reply = json!({"effect":"confirmed","delivery":{"mode":"background"}});
        assert_eq!(
            window_for_external_action(&click, session, &reply),
            Some(NativeWindow {
                pid: 41,
                window_id: 72
            })
        );
        assert!(window_for_external_action(&click, "other-session", &reply).is_none());
        assert!(
            window_for_external_action(&click, session, &json!({"tab_id":"unrelated"})).is_none()
        );
        for other in [
            BrowserRequest {
                target_id: Some("unrelated".into()),
                ..click.clone()
            },
            BrowserRequest {
                tab_id: Some("other-tab".into()),
                ..click.clone()
            },
            BrowserRequest {
                window_id: Some(100),
                ..click.clone()
            },
        ] {
            assert!(window_for_external_action(&other, session, &reply).is_none());
        }
        // A later successful action may acknowledge a different route without echoing its IDs.
        let other = BrowserRequest {
            target_id: Some("target-2".into()),
            tab_id: Some("tab-2".into()),
            ..click.clone()
        };
        record_request_binding(
            &binding::BindingSnapshot::capture(other.binding_id.as_deref()),
            &other,
            &BrowserResult {
                ok: true,
                result: Some(reply.clone()),
                ..Default::default()
            },
        );
        assert!(window_for_external_action(&click, session, &reply).is_none());
        let latest = load_binding("pane").unwrap();
        assert_eq!(latest.target_id, other.target_id);
        assert_eq!(latest.tab_id, other.tab_id);
        assert!(latest.native_window.is_none());
        match previous_home {
            Some(value) => std::env::set_var("ATMOS_BROWSER_USE_HOME", value),
            None => std::env::remove_var("ATMOS_BROWSER_USE_HOME"),
        }
    }

    #[test]
    fn embedded_without_host_fails_closed() {
        let _guard = binding::TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: test isolation via env override
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let res = execute(BrowserRequest {
            backend: BrowserBackendKind::Embedded,
            action: BrowserAction::Prepare,
            ..Default::default()
        });
        assert!(!res.ok);
        assert_eq!(
            res.error_code.as_deref(),
            Some(ERR_EMBEDDED_HOST_UNAVAILABLE)
        );
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn external_navigate_requires_target_id_tab_url() {
        let missing = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Navigate,
            tab_id: Some("t1".into()),
            url: Some("https://example.com".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&missing).is_err());

        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Navigate,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            url: Some("https://example.com".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_navigate");
        assert_eq!(args["url"], "https://example.com");
        assert_eq!(args["tab_id"], "t1");
        assert_eq!(args["target_id"], "tgt");
    }

    #[test]
    fn external_click_requires_ref_or_xy() {
        let missing = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Click,
            tab_id: Some("t1".into()),
            element_ref: Some("p1:2".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&missing).is_err());

        let no_target = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Click,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&no_target).is_err());

        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Click,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            element_ref: Some("p1:2".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_click");
        assert_eq!(args["ref"], "p1:2");
        assert_eq!(args["target_id"], "tgt");
        assert_eq!(args["tab_id"], "t1");

        let xy = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Click,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            x: Some(12.0),
            y: Some(34.0),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&xy).unwrap();
        assert_eq!(tool, "browser_click");
        assert_eq!(args["x"], 12.0);
        assert_eq!(args["y"], 34.0);
    }

    #[test]
    fn external_type_requires_ref_and_target() {
        let missing_ref = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Type,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            text: Some("hi".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&missing_ref).is_err());

        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Type,
            target_id: Some("tgt".into()),
            tab_id: Some("t1".into()),
            element_ref: Some("p1:0".into()),
            text: Some("hi".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_type");
        assert_eq!(args["ref"], "p1:0");
        assert_eq!(args["text"], "hi");
        assert_eq!(args["target_id"], "tgt");
    }

    #[test]
    fn external_prepare_defaults_to_isolated_new() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Prepare,
            ..Default::default()
        };
        let (_, isolated) = build_external_tool_call(&req).unwrap();
        assert_eq!(isolated["profile"]["mode"], "isolated_new");
        assert_eq!(isolated["allow_launch"], true);
        assert!(isolated.get("pid").is_none());
        let named = BrowserRequest {
            profile_strategy: Some("isolated_named".into()),
            profile_name: Some("smoke".into()),
            ..req
        };
        let (_, isolated) = build_external_tool_call(&named).unwrap();
        assert_eq!(
            isolated["profile"],
            json!({"mode":"isolated_named","name":"smoke"})
        );
        assert!(isolated.get("pid").is_none());

        // Optimal default: isolated_new + allow_launch (never mutates user profile).
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Prepare,
            pid: Some(123),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_prepare");
        assert_eq!(args["pid"], 123);
        assert_eq!(args["profile"]["mode"], "isolated_new");
        assert_eq!(args["allow_launch"], true);
        assert!(args.get("strategy").is_none());

        // existing_profile without window_id is invalid
        let bad = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Prepare,
            pid: Some(123),
            profile_strategy: Some("existing_profile".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&bad).is_err());

        // existing_profile + window_id
        let ok = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Prepare,
            pid: Some(123),
            window_id: Some(99),
            profile_strategy: Some("existing_profile".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&ok).unwrap();
        assert_eq!(tool, "browser_prepare");
        assert_eq!(args["window_id"], 99);
        assert_eq!(args["strategy"]["kind"], "existing_profile");
    }

    #[test]
    fn external_state_bind_or_snapshot_required() {
        let bare = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::State,
            ..Default::default()
        };
        assert!(build_external_tool_call(&bare).is_err());

        let bind = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::State,
            pid: Some(1),
            window_id: Some(2),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&bind).unwrap();
        assert_eq!(tool, "get_browser_state");
        assert_eq!(args["pid"], 1);
        assert_eq!(args["window_id"], 2);
        // bind mode must not force snapshot_format
        assert!(args.get("snapshot_format").is_none());

        let snap = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::State,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            include_screenshot: true,
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&snap).unwrap();
        assert_eq!(tool, "get_browser_state");
        assert_eq!(args["target_id"], "tgt");
        assert_eq!(args["tab_id"], "tab");
        assert_eq!(args["snapshot_format"], "semantic_v2");
        assert_eq!(args["include_screenshot"], true);
    }

    #[test]
    fn external_pointer_and_dialog_tools() {
        let ptr = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Pointer,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            pointer_action: Some("hover".into()),
            element_ref: Some("p1:0".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&ptr).unwrap();
        assert_eq!(tool, "browser_pointer");
        assert_eq!(args["action"], "hover");
        assert_eq!(args["ref"], "p1:0");

        let dlg = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Dialog,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            dialog_action: Some("inspect".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&dlg).unwrap();
        assert_eq!(tool, "browser_dialog");
        assert_eq!(args["action"], "inspect");
    }

    #[test]
    fn no_mcp_in_error_strings() {
        let _ = json!({ "note": ERR_NO_MCP });
        assert!(ERR_NO_MCP.contains("MCP"));
    }

    #[test]
    fn result_backend_is_external_or_embedded() {
        let res = execute(BrowserRequest {
            backend: BrowserBackendKind::External,
            backend_explicit: true,
            action: BrowserAction::Click,
            ..Default::default()
        });
        assert_eq!(res.backend, "external");
    }

    #[test]
    fn download_outside_system_folder_is_denied() {
        let _guard = binding::TEST_HOME_LOCK.lock().expect("test home lock");
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_DOWNLOADS", root.path());
        }
        let res = execute(BrowserRequest {
            backend: BrowserBackendKind::Embedded,
            action: BrowserAction::Download,
            target_id: Some("s1".into()),
            element_ref: Some("e1".into()),
            download_dir: Some(outside.path().to_string_lossy().into_owned()),
            ..Default::default()
        });
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_DOWNLOADS");
        }
        assert!(!res.ok);
        assert_eq!(res.error_code.as_deref(), Some("browser_download_denied"));
    }

    #[test]
    fn external_download_uses_destination_root() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Download,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            element_ref: Some("e1".into()),
            download_dir: Some("/tmp/out".into()),
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_download");
        assert_eq!(args["destination_root"], "/tmp/out");
        assert!(args.get("dir").is_none());
    }

    #[test]
    fn unknown_strategy_is_invalid_args() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Prepare,
            pid: Some(1),
            profile_strategy: Some("steal_cookies".into()),
            ..Default::default()
        };
        let err = build_external_tool_call(&req).unwrap_err();
        assert!(err.contains("unknown --strategy"));
    }

    #[test]
    fn existing_profile_fails_closed_without_grant() {
        let res = execute(BrowserRequest {
            backend: BrowserBackendKind::External,
            backend_explicit: true,
            action: BrowserAction::Prepare,
            pid: Some(1),
            window_id: Some(2),
            profile_strategy: Some("existing_profile".into()),
            ..Default::default()
        });
        assert!(!res.ok);
        assert_eq!(
            res.error_code.as_deref(),
            Some(crate::errors::BROWSER_PROFILE_GRANT_REQUIRED)
        );
        assert!(res.recovery.as_deref().unwrap().contains("isolated_new"));
    }

    #[test]
    fn external_upload_maps_to_set_input_files() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Upload,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            element_ref: Some("e2".into()),
            files: vec!["/tmp/a.png".into()],
            ..Default::default()
        };
        let (tool, args) = build_external_tool_call(&req).unwrap();
        assert_eq!(tool, "browser_set_input_files");
        assert_eq!(args["files"][0], "/tmp/a.png");
        assert_eq!(args["ref"], "e2");
    }

    #[test]
    fn press_key_is_not_an_external_tool() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::PressKey,
            target_id: Some("tgt".into()),
            tab_id: Some("tab".into()),
            key: Some("Enter".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&req).is_err());
    }

    #[test]
    fn tabs_is_embedded_only() {
        let req = BrowserRequest {
            backend: BrowserBackendKind::External,
            action: BrowserAction::Tabs,
            tab_action: Some("open".into()),
            url: Some("https://example.com".into()),
            ..Default::default()
        };
        assert!(build_external_tool_call(&req)
            .unwrap_err()
            .contains("embedded"));
        assert_eq!(action_name(BrowserAction::Tabs), "tabs");
    }
}
