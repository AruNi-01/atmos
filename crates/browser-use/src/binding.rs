use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::types::{
    BrowserAction, BrowserBackendKind, BrowserRequest, BrowserResult, ResolvedFrom,
};

const BINDING_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeWindow {
    pub pid: i32,
    pub window_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrowserBinding {
    pub schema: u32,
    pub binding_id: String,
    pub backend: BrowserBackendKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_window: Option<NativeWindow>,
    pub updated_at_ms: u64,
}

impl BrowserBinding {
    pub fn new(
        binding_id: impl Into<String>,
        backend: BrowserBackendKind,
        target_id: Option<String>,
        tab_id: Option<String>,
        session_id: Option<String>,
    ) -> Self {
        Self {
            schema: BINDING_SCHEMA,
            binding_id: binding_id.into(),
            backend,
            target_id,
            tab_id,
            session_id,
            native_window: None,
            updated_at_ms: now_ms(),
        }
    }
}

/// Scope lookup order for native (non-MCP) tools and the CLI.
/// First match wins: explicit id, then these environment keys.
pub const BINDING_SCOPE_ENV: &[&str] = &[
    "ATMOS_BROWSER_USE_BINDING_ID",
    "ATMOS_SIDE_CHAT_ID",
    "ATMOS_PANE_ID",
];

/// When Atmos did not inject a pane/chat id, follow-up `click --ref` still
/// needs a disk key so the two-line skill loop can omit `--target-id`.
pub const DEFAULT_BINDING_SCOPE: &str = "atmos-browser-use";

/// Caller-supplied route for a future native tool. Same resolver as `execute()`.
#[derive(Debug, Clone, Default)]
pub struct NativeRouteHint {
    pub backend: BrowserBackendKind,
    pub backend_explicit: bool,
    pub target_id: Option<String>,
    pub tab_id: Option<String>,
    pub session_id: Option<String>,
    pub binding_id: Option<String>,
}

/// Resolve `{backend,target_id,tab_id}` for any native Browser Use caller.
/// Do not reimplement this order in CLI / host / future tool shims.
pub fn resolve_native_route(hint: NativeRouteHint) -> AppliedBinding {
    apply_binding_defaults(
        hint.backend,
        hint.backend_explicit,
        hint.target_id,
        hint.tab_id,
        hint.session_id,
        hint.binding_id.as_deref(),
    )
}

pub fn resolve_binding_id(explicit: Option<&str>) -> Option<String> {
    Some(
        resolve_binding_scope(explicit, env_nonempty)
            .unwrap_or_else(|| DEFAULT_BINDING_SCOPE.to_string()),
    )
}

/// Pure scope resolver. `lookup` is `env_nonempty` in production.
pub fn resolve_binding_scope(
    explicit: Option<&str>,
    lookup: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| BINDING_SCOPE_ENV.iter().find_map(|key| lookup(key)))
}

// A cleared row keeps its revision so an older request cannot recreate it.
#[derive(Default, Serialize, Deserialize)]
struct BindingState {
    #[serde(default)]
    revision: u64,
    #[serde(flatten)]
    binding: Option<BrowserBinding>,
}

struct BindingReceipt {
    bytes: Option<Vec<u8>>,
    state: BindingState,
}

impl BindingReceipt {
    fn read(path: &Path) -> io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let state = bytes
            .as_deref()
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        Ok(Self { bytes, state })
    }
}

pub fn load_binding(binding_id: &str) -> Option<BrowserBinding> {
    BindingReceipt::read(&binding_path(binding_id))
        .ok()?
        .state
        .binding
}

pub fn save_binding(binding: &BrowserBinding) -> Result<(), String> {
    write_state(
        &binding_path(&binding.binding_id),
        None,
        Some(binding.clone()),
    )
    .map_err(|error| error.to_string())
}

pub fn clear_binding(binding_id: &str) -> Result<(), String> {
    write_state(&binding_path(binding_id), None, None).map_err(|error| error.to_string())
}

fn write_state(
    path: &Path,
    expected: Option<&BindingReceipt>,
    binding: Option<BrowserBinding>,
) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("binding directory"))?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    // The backend runs without a lock. Compare and replace only this scope
    // under the lock, using the same bytes that supplied the request's route.
    let current = BindingReceipt::read(path)?;
    if expected.is_some_and(|seen| seen.bytes != current.bytes) {
        return Ok(());
    }
    let revision = current
        .state
        .revision
        .checked_add(1)
        .ok_or_else(|| io::Error::other("Browser binding revision exhausted"))?;
    let payload = serde_json::to_vec_pretty(&BindingState { revision, binding })?;
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = fs::write(&tmp, payload).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written
}

pub(crate) struct BindingSnapshot {
    pub(crate) scope: String,
    path: PathBuf,
    // Missing and malformed receipts can be repaired if their contents still
    // match. An I/O error gives us no basis for a conditional write.
    receipt: Option<BindingReceipt>,
}

impl BindingSnapshot {
    pub(crate) fn capture(binding_id: Option<&str>) -> Self {
        let scope = resolve_binding_id(binding_id).expect("default binding scope");
        let path = binding_path(&scope);
        let receipt = BindingReceipt::read(&path).ok();
        Self {
            scope,
            path,
            receipt,
        }
    }

    fn binding(&self) -> Option<&BrowserBinding> {
        self.receipt.as_ref()?.state.binding.as_ref()
    }

    fn replace(&self, binding: Option<BrowserBinding>) {
        if let Some(expected) = &self.receipt {
            let _ = write_state(&self.path, Some(expected), binding);
        }
    }
}

pub struct AppliedBinding {
    pub backend: BrowserBackendKind,
    pub target_id: Option<String>,
    pub tab_id: Option<String>,
    pub session_id: Option<String>,
    pub resolved_from: Option<ResolvedFrom>,
}

pub fn apply_binding_defaults(
    request_backend: BrowserBackendKind,
    backend_explicit: bool,
    target_id: Option<String>,
    tab_id: Option<String>,
    session_id: Option<String>,
    binding_id: Option<&str>,
) -> AppliedBinding {
    resolve_snapshot(
        &BindingSnapshot::capture(binding_id),
        request_backend,
        backend_explicit,
        target_id,
        tab_id,
        session_id,
    )
}

pub(crate) fn resolve_snapshot(
    snapshot: &BindingSnapshot,
    request_backend: BrowserBackendKind,
    backend_explicit: bool,
    target_id: Option<String>,
    tab_id: Option<String>,
    session_id: Option<String>,
) -> AppliedBinding {
    let stored = snapshot.binding();
    let backend = if backend_explicit {
        request_backend
    } else if crate::backends::embedded::embedded_host_available() {
        // Atmos Desktop is up → in-app Browser. Stored `external` must not win.
        BrowserBackendKind::Embedded
    } else if let Some(stored) = stored {
        stored.backend
    } else {
        request_backend
    };
    if let Some(stored) = stored {
        if stored.backend != backend {
            return AppliedBinding {
                backend,
                target_id,
                tab_id,
                session_id,
                resolved_from: None,
            };
        }
    }
    let resolved_target =
        first_nonempty(target_id.clone(), stored.and_then(|b| b.target_id.clone()));
    let resolved_tab = first_nonempty(tab_id.clone(), stored.and_then(|b| b.tab_id.clone()));
    let resolved_session = first_nonempty(
        session_id.clone(),
        stored.and_then(|b| b.session_id.clone()),
    );
    let used_stored = stored.is_some()
        && ((target_id.is_none() && resolved_target.is_some())
            || (tab_id.is_none() && resolved_tab.is_some()));
    AppliedBinding {
        backend,
        target_id: resolved_target,
        tab_id: resolved_tab,
        session_id: resolved_session,
        resolved_from: used_stored.then(|| ResolvedFrom {
            binding_id: Some(snapshot.scope.clone()),
            target_id: stored.and_then(|b| b.target_id.clone()),
            tab_id: stored.and_then(|b| b.tab_id.clone()),
        }),
    }
}

pub fn commit_binding_from_result(
    binding_id: Option<&str>,
    backend: BrowserBackendKind,
    result: &BrowserResult,
) {
    apply_result_to_binding(
        binding_id,
        backend,
        crate::types::BrowserAction::State,
        None,
        result,
    );
}

/// Persist, clear, or leave the scoped binding after an action.
/// `end` / `tabs close` must not leave a dead target as "current".
pub fn apply_result_to_binding(
    binding_id: Option<&str>,
    backend: BrowserBackendKind,
    action: crate::types::BrowserAction,
    tab_action: Option<&str>,
    result: &BrowserResult,
) {
    update_binding(
        &BindingSnapshot::capture(binding_id),
        backend,
        action,
        tab_action,
        result,
        None,
    );
}

pub(crate) fn record_request_binding(
    snapshot: &BindingSnapshot,
    req: &BrowserRequest,
    result: &BrowserResult,
) {
    update_binding(
        snapshot,
        req.backend,
        req.action,
        req.tab_action.as_deref(),
        result,
        Some(req),
    );
}

fn update_binding(
    snapshot: &BindingSnapshot,
    backend: BrowserBackendKind,
    action: BrowserAction,
    tab_action: Option<&str>,
    result: &BrowserResult,
    request: Option<&BrowserRequest>,
) {
    let stored = snapshot.binding();
    if !result.ok {
        if should_clear_dead_binding(result) {
            snapshot.replace(None);
        }
        return;
    }
    if action == crate::types::BrowserAction::End {
        snapshot.replace(None);
        return;
    }
    if action == crate::types::BrowserAction::Tabs {
        let tab_action = tab_action.map(str::trim).unwrap_or("");
        if tab_action == "list" {
            return;
        }
        if tab_action == "close" {
            let (closed_target, _, _) = extract_ids(result);
            if let Some(stored) = stored {
                if closed_target.is_some() && stored.target_id == closed_target {
                    snapshot.replace(None);
                }
            }
            return;
        }
    }
    let (mut target_id, mut tab_id, mut session_id) = extract_ids(result);
    let mut native_window = None;
    if let Some(req) = request
        .filter(|_| backend == BrowserBackendKind::External && action != BrowserAction::Prepare)
    {
        if action == BrowserAction::State
            && req.target_id.is_none()
            && req.tab_id.is_none()
            && target_id.is_some()
            && tab_id.is_some()
        {
            native_window = req
                .pid
                .zip(req.window_id)
                .filter(|(pid, window)| *pid > 0 && *window > 0)
                .map(|(pid, window_id)| NativeWindow { pid, window_id });
        }
        // The native action record can acknowledge delivery without repeating the route.
        target_id = target_id.or_else(|| req.target_id.clone());
        tab_id = tab_id.or_else(|| req.tab_id.clone());
        if target_id.is_some() && tab_id.is_some() {
            session_id = Some(engine_session_id(
                Some(&snapshot.scope),
                req.session.as_deref(),
            ));
        }
    }
    if target_id.is_none() && tab_id.is_none() && session_id.is_none() {
        return;
    }
    let mut binding = BrowserBinding::new(
        &snapshot.scope,
        backend,
        first_nonempty(target_id, stored.and_then(|b| b.target_id.clone())),
        first_nonempty(tab_id, stored.and_then(|b| b.tab_id.clone())),
        first_nonempty(session_id, stored.and_then(|b| b.session_id.clone())),
    );
    let same_route = stored.filter(|previous| {
        binding.backend == previous.backend
            && binding.session_id == previous.session_id
            && binding.target_id == previous.target_id
            && binding.tab_id == previous.tab_id
    });
    binding.native_window =
        native_window.or_else(|| same_route.and_then(|previous| previous.native_window));
    if same_route.is_some_and(|previous| binding.native_window == previous.native_window) {
        return;
    }
    snapshot.replace(Some(binding));
}

/// Only a successful native bind can associate opaque CDP IDs with a window.
pub(crate) fn window_for_external_action(
    req: &BrowserRequest,
    session: &str,
    reply: &Value,
) -> Option<NativeWindow> {
    let scope = resolve_binding_id(req.binding_id.as_deref())?;
    let stored = load_binding(&scope)?;
    let target = req.target_id.as_deref()?;
    let tab = req.tab_id.as_deref()?;
    let bound_route = (
        stored.target_id.as_deref()?,
        stored.tab_id.as_deref()?,
        stored.session_id.as_deref()?,
    );
    if req.backend != BrowserBackendKind::External
        || stored.backend != req.backend
        || stored.binding_id != scope
        || bound_route != (target, tab, session)
    {
        return None;
    }
    let window = stored.native_window?;
    let matches_reply = |key: &str, expected: &str| {
        reply
            .get(key)
            .is_none_or(|value| value.as_str() == Some(expected))
    };
    (matches_reply("target_id", target)
        && matches_reply("tab_id", tab)
        && matches_reply("session", session)
        && matches_reply("session_id", session)
        && req.pid.is_none_or(|pid| pid == window.pid)
        && req.window_id.is_none_or(|id| id == window.window_id))
    .then_some(window)
}

fn should_clear_dead_binding(result: &BrowserResult) -> bool {
    result.error_code.as_deref() == Some("browser_route_unavailable")
}

pub fn extract_ids(result: &BrowserResult) -> (Option<String>, Option<String>, Option<String>) {
    let from_result = result.result.as_ref();
    (
        first_nonempty(
            result.target_id.clone(),
            json_string(from_result, "target_id"),
        ),
        first_nonempty(result.tab_id.clone(), json_string(from_result, "tab_id")),
        first_nonempty(
            result.session_id.clone(),
            json_string(from_result, "session").or_else(|| json_string(from_result, "session_id")),
        ),
    )
}

pub fn fill_result_ids(result: &mut BrowserResult) {
    let (target_id, tab_id, session_id) = extract_ids(result);
    if result.target_id.is_none() {
        result.target_id = target_id;
    }
    if result.tab_id.is_none() {
        result.tab_id = tab_id;
    }
    if result.session_id.is_none() {
        result.session_id = session_id;
    }
}

pub fn engine_session_id(binding_id: Option<&str>, explicit: Option<&str>) -> String {
    if let Some(session) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return session.to_string();
    }
    match resolve_binding_id(binding_id) {
        Some(id) => format!("atmos-browser-use:{id}"),
        None => "atmos-browser-use".to_string(),
    }
}

fn json_string(value: Option<&Value>, key: &str) -> Option<String> {
    value
        .and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn first_nonempty(primary: Option<String>, fallback: Option<String>) -> Option<String> {
    primary
        .filter(|value| !value.trim().is_empty())
        .or_else(|| fallback.filter(|value| !value.trim().is_empty()))
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn bindings_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ATMOS_BROWSER_USE_HOME") {
        if !p.is_empty() {
            return PathBuf::from(p).join("bindings");
        }
    }
    atmos_home()
        .join("state")
        .join("browser-use")
        .join("bindings")
}

fn binding_path(binding_id: &str) -> PathBuf {
    let digest = Sha256::digest(binding_id.as_bytes());
    // Isolate these keys from the old lossy filenames on case-insensitive filesystems.
    bindings_dir().join("v2").join(format!("{digest:x}.json"))
}

fn atmos_home() -> PathBuf {
    std::env::var("ATMOS_HOME")
        .map(PathBuf::from)
        .ok()
        .or_else(|| dirs::home_dir().map(|home| home.join(".atmos")))
        .unwrap_or_else(|| PathBuf::from(".atmos"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn with_binding_home(run: impl FnOnce(&Path)) {
        let _guard = TEST_HOME_LOCK.lock().unwrap();
        let home = tempfile::tempdir().unwrap();
        let previous = std::env::var_os("ATMOS_BROWSER_USE_HOME");
        std::env::set_var("ATMOS_BROWSER_USE_HOME", home.path());
        run(home.path());
        match previous {
            Some(value) => std::env::set_var("ATMOS_BROWSER_USE_HOME", value),
            None => std::env::remove_var("ATMOS_BROWSER_USE_HOME"),
        }
    }

    fn request(scope: &str, action: BrowserAction) -> BrowserRequest {
        BrowserRequest {
            action,
            binding_id: Some(scope.into()),
            backend_explicit: true,
            ..Default::default()
        }
    }

    fn begin(mut request: BrowserRequest) -> (BrowserRequest, BindingSnapshot) {
        let (_, snapshot) = crate::apply_scoped_binding(&mut request);
        (request, snapshot)
    }

    fn complete((request, snapshot): (BrowserRequest, BindingSnapshot), reply: &BrowserResult) {
        record_request_binding(&snapshot, &request, reply);
    }

    fn route(target: &str) -> BrowserResult {
        BrowserResult {
            ok: true,
            target_id: Some(target.into()),
            tab_id: Some(format!("tab-{target}")),
            ..Default::default()
        }
    }

    #[test]
    fn stale_page_actions_and_session_end_preserve_new_binding() {
        with_binding_home(|_| {
            let scope = "pane";
            let bind = BrowserRequest {
                pid: Some(41),
                window_id: Some(72),
                ..request(scope, BrowserAction::State)
            };
            complete(begin(bind.clone()), &route("A"));
            let path = binding_path(scope);
            let initial = fs::read(&path).unwrap();
            let click = BrowserRequest {
                element_ref: Some("p2:0".into()),
                ..request(scope, BrowserAction::Click)
            };
            let old_click = begin(click.clone());
            assert_eq!(old_click.0.target_id.as_deref(), Some("A"));
            let explicit = BrowserRequest {
                target_id: Some("C".into()),
                tab_id: Some("tab-C".into()),
                ..click.clone()
            };
            let old_explicit = begin(explicit.clone());
            let old_dead = begin(click.clone());
            let old_end = begin(request(scope, BrowserAction::End));
            let next_bind = begin(BrowserRequest {
                window_id: Some(73),
                ..bind
            });

            // An ordinary snapshot may complete before the explicit switch.
            complete(begin(request(scope, BrowserAction::State)), &route("A"));
            assert_eq!(fs::read(&path).unwrap(), initial);
            complete(next_bind, &route("B"));
            let newer = fs::read(&path).unwrap();
            assert_eq!(
                load_binding(scope)
                    .unwrap()
                    .native_window
                    .unwrap()
                    .window_id,
                73
            );

            let ack = BrowserResult {
                ok: true,
                ..Default::default()
            };
            complete(old_click, &ack);
            complete(old_explicit, &ack);
            complete(
                old_dead,
                &BrowserResult {
                    error_code: Some("browser_route_unavailable".into()),
                    ..Default::default()
                },
            );
            complete(old_end, &ack);
            assert_eq!(fs::read(&path).unwrap(), newer);
            assert_eq!(begin(click).0.target_id.as_deref(), Some("B"));

            complete(begin(explicit), &ack);
            let latest = load_binding(scope).unwrap();
            assert_eq!(latest.target_id.as_deref(), Some("C"));
            assert!(latest.native_window.is_none());
            complete(begin(request(scope, BrowserAction::End)), &ack);
            assert!(load_binding(scope).is_none());
        });
    }

    #[test]
    fn stale_tab_close_and_stale_result_from_empty_scope_preserve_changes() {
        with_binding_home(|_| {
            let scope = "pane";
            let state = BrowserRequest {
                backend: BrowserBackendKind::Embedded,
                ..request(scope, BrowserAction::State)
            };
            let originally_empty = begin(state.clone());
            complete(begin(state.clone()), &route("A"));
            let close = BrowserRequest {
                action: BrowserAction::Tabs,
                tab_action: Some("close".into()),
                ..state.clone()
            };
            let old_close = begin(close.clone());
            assert_eq!(old_close.0.target_id.as_deref(), Some("A"));
            complete(begin(state), &route("B"));
            complete(old_close, &route("A"));
            assert_eq!(load_binding(scope).unwrap().target_id.as_deref(), Some("B"));
            complete(begin(close), &route("B"));
            assert!(load_binding(scope).is_none());
            complete(originally_empty, &route("A"));
            assert!(load_binding(scope).is_none());
        });
    }

    #[test]
    fn damaged_receipt_is_repaired_only_if_unchanged() {
        with_binding_home(|_| {
            let scope = "pane";
            let path = binding_path(scope);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"{").unwrap();
            let bind = BrowserRequest {
                pid: Some(41),
                window_id: Some(72),
                ..request(scope, BrowserAction::State)
            };
            let stale = begin(bind.clone());
            fs::write(&path, b"{\"").unwrap();
            complete(stale, &route("A"));
            assert_eq!(fs::read(&path).unwrap(), b"{\"");
            let concurrent = begin(bind.clone());
            complete(begin(bind), &route("B"));
            complete(concurrent, &route("A"));
            assert_eq!(load_binding(scope).unwrap().target_id.as_deref(), Some("B"));
        });
    }

    #[test]
    fn colliding_legacy_scope_names_update_independently() {
        with_binding_home(|home| {
            let scopes = ["team:x", "team_x", "Team:x"];
            // A literal digest was also a valid scope in the old filename format.
            let legacy_dir = home.join("bindings");
            fs::create_dir_all(&legacy_dir).unwrap();
            let legacy_name = binding_path(scopes[0]);
            let old = BrowserBinding::new(
                "unrelated",
                BrowserBackendKind::External,
                Some("wrong".into()),
                None,
                None,
            );
            fs::write(
                legacy_dir.join(legacy_name.file_name().unwrap()),
                serde_json::to_vec(&old).unwrap(),
            )
            .unwrap();
            let ready = std::sync::Barrier::new(scopes.len());
            std::thread::scope(|threads| {
                for scope in scopes {
                    let ready = &ready;
                    threads.spawn(move || {
                        let pending = begin(request(scope, BrowserAction::State));
                        ready.wait();
                        assert!(pending.0.target_id.is_none());
                        complete(pending, &route(scope));
                    });
                }
            });
            for scope in scopes {
                assert_eq!(
                    begin(request(scope, BrowserAction::Click))
                        .0
                        .target_id
                        .as_deref(),
                    Some(scope)
                );
            }
        });
    }

    #[test]
    fn unavailable_binding_storage_preserves_explicit_page_route() {
        with_binding_home(|home| {
            fs::write(home.join("bindings"), b"occupied").unwrap();
            let pending = begin(BrowserRequest {
                target_id: Some("B".into()),
                tab_id: Some("tab-B".into()),
                element_ref: Some("p2:0".into()),
                ..request("pane", BrowserAction::Click)
            });
            let (verb, args) = crate::build_external_tool_call(&pending.0).unwrap();
            assert_eq!(verb, "browser_click");
            assert_eq!(args["target_id"], "B");
            assert_eq!(args["tab_id"], "tab-B");
            complete(
                pending,
                &BrowserResult {
                    ok: true,
                    ..Default::default()
                },
            );
            assert_eq!(fs::read(home.join("bindings")).unwrap(), b"occupied");
        });
    }

    #[test]
    fn distinct_scopes_have_distinct_bounded_case_insensitive_file_names() {
        let ids = [
            "team:x",
            "team_x",
            "Team:x",
            "team/x",
            "一组",
            "二组",
            &"x".repeat(1000),
        ];
        let names: std::collections::HashSet<_> = ids
            .iter()
            .map(|id| {
                let path = binding_path(id);
                let name = path.file_name().unwrap().to_str().unwrap().to_lowercase();
                assert_eq!(name.len(), 64 + ".json".len());
                assert!(path.ends_with(Path::new("v2").join(&name)));
                name
            })
            .collect();
        assert_eq!(names.len(), ids.len());
    }

    #[test]
    fn resolve_prefers_explicit() {
        assert_eq!(
            resolve_binding_id(Some("pane-1")),
            Some("pane-1".to_string())
        );
    }

    #[test]
    fn apply_without_scope_is_passthrough() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let applied = apply_binding_defaults(
            BrowserBackendKind::External,
            false,
            Some("t".into()),
            Some("tab".into()),
            None,
            None,
        );
        assert_eq!(applied.target_id.as_deref(), Some("t"));
        assert_eq!(applied.backend, BrowserBackendKind::External);
        assert!(applied.resolved_from.is_none());
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn no_env_uses_default_scope_so_follow_up_can_omit_ids() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
            for key in BINDING_SCOPE_ENV {
                std::env::remove_var(key);
            }
        }
        apply_result_to_binding(
            None,
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::State,
            None,
            &BrowserResult {
                ok: true,
                action: "state".into(),
                backend: "embedded".into(),
                target_id: Some("sess".into()),
                tab_id: Some("main".into()),
                ..BrowserResult::default()
            },
        );
        let stored = load_binding(DEFAULT_BINDING_SCOPE).unwrap();
        assert_eq!(stored.target_id.as_deref(), Some("sess"));
        assert_eq!(stored.tab_id.as_deref(), Some("main"));
        let applied =
            apply_binding_defaults(BrowserBackendKind::Embedded, true, None, None, None, None);
        assert_eq!(applied.target_id.as_deref(), Some("sess"));
        assert_eq!(applied.tab_id.as_deref(), Some("main"));
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn desktop_host_overrides_stored_external_unless_explicit() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("control.json"), "{}").unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let binding_id = "pane-external";
        save_binding(&BrowserBinding::new(
            binding_id,
            BrowserBackendKind::External,
            Some("chrome-tgt".into()),
            Some("tab-1".into()),
            None,
        ))
        .unwrap();
        let applied = apply_binding_defaults(
            BrowserBackendKind::External,
            false,
            None,
            None,
            None,
            Some(binding_id),
        );
        assert_eq!(applied.backend, BrowserBackendKind::Embedded);
        assert!(applied.target_id.is_none());
        assert!(applied.resolved_from.is_none());

        let explicit = apply_binding_defaults(
            BrowserBackendKind::External,
            true,
            None,
            None,
            None,
            Some(binding_id),
        );
        assert_eq!(explicit.backend, BrowserBackendKind::External);
        assert_eq!(explicit.target_id.as_deref(), Some("chrome-tgt"));
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn apply_without_scope_defaults_embedded_when_control_json_exists() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("control.json"), "{}").unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let applied = apply_binding_defaults(
            BrowserBackendKind::External,
            false,
            Some("t".into()),
            Some("tab".into()),
            None,
            None,
        );
        assert_eq!(applied.backend, BrowserBackendKind::Embedded);
        assert_eq!(applied.target_id.as_deref(), Some("t"));
        assert_eq!(applied.tab_id.as_deref(), Some("tab"));
        assert!(applied.resolved_from.is_none());
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn scope_order_is_explicit_then_binding_then_side_chat_then_pane() {
        assert_eq!(
            BINDING_SCOPE_ENV,
            &[
                "ATMOS_BROWSER_USE_BINDING_ID",
                "ATMOS_SIDE_CHAT_ID",
                "ATMOS_PANE_ID",
            ]
        );

        let env = |key: &str| match key {
            "ATMOS_BROWSER_USE_BINDING_ID" => Some("from-binding".into()),
            "ATMOS_SIDE_CHAT_ID" => Some("from-chat".into()),
            "ATMOS_PANE_ID" => Some("from-pane".into()),
            _ => None,
        };
        assert_eq!(
            resolve_binding_scope(Some("explicit"), env),
            Some("explicit".into())
        );
        assert_eq!(
            resolve_binding_scope(None, env),
            Some("from-binding".into())
        );

        let no_binding = |key: &str| match key {
            "ATMOS_SIDE_CHAT_ID" => Some("from-chat".into()),
            "ATMOS_PANE_ID" => Some("from-pane".into()),
            _ => None,
        };
        assert_eq!(
            resolve_binding_scope(None, no_binding),
            Some("from-chat".into())
        );

        let pane_only = |key: &str| match key {
            "ATMOS_PANE_ID" => Some("from-pane".into()),
            _ => None,
        };
        assert_eq!(
            resolve_binding_scope(None, pane_only),
            Some("from-pane".into())
        );
        assert_eq!(
            resolve_binding_scope(Some("  "), pane_only),
            Some("from-pane".into())
        );
        assert_eq!(resolve_binding_scope(None, |_| None), None);
    }

    #[test]
    fn end_and_close_do_not_leave_a_dead_target() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let binding_id = "pane-close";
        let stored = BrowserBinding::new(
            binding_id,
            BrowserBackendKind::Embedded,
            Some("dead".into()),
            Some("main".into()),
            None,
        );
        save_binding(&stored).unwrap();

        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::Tabs,
            Some("close"),
            &BrowserResult {
                ok: true,
                action: "tabs".into(),
                backend: "embedded".into(),
                target_id: Some("dead".into()),
                tab_id: Some("main".into()),
                ..BrowserResult::default()
            },
        );
        assert!(load_binding(binding_id).is_none());

        save_binding(&stored).unwrap();
        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::End,
            None,
            &BrowserResult {
                ok: true,
                action: "end".into(),
                backend: "embedded".into(),
                target_id: Some("dead".into()),
                ..BrowserResult::default()
            },
        );
        assert!(load_binding(binding_id).is_none());

        save_binding(&stored).unwrap();
        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::Tabs,
            Some("list"),
            &BrowserResult {
                ok: true,
                action: "tabs".into(),
                backend: "embedded".into(),
                target_id: Some("other".into()),
                tab_id: Some("main".into()),
                ..BrowserResult::default()
            },
        );
        assert_eq!(
            load_binding(binding_id).and_then(|b| b.target_id),
            Some("dead".into())
        );

        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::Tabs,
            Some("close"),
            &BrowserResult {
                ok: true,
                action: "tabs".into(),
                backend: "embedded".into(),
                target_id: Some("other".into()),
                tab_id: Some("main".into()),
                ..BrowserResult::default()
            },
        );
        assert_eq!(
            load_binding(binding_id).and_then(|b| b.target_id),
            Some("dead".into())
        );
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn native_route_reuses_the_same_resolver() {
        let applied = resolve_native_route(NativeRouteHint {
            backend: BrowserBackendKind::Embedded,
            backend_explicit: true,
            target_id: Some("sess".into()),
            tab_id: Some("main".into()),
            ..Default::default()
        });
        assert_eq!(applied.backend, BrowserBackendKind::Embedded);
        assert_eq!(applied.target_id.as_deref(), Some("sess"));
        assert_eq!(applied.tab_id.as_deref(), Some("main"));
        assert!(applied.resolved_from.is_none());
    }

    #[test]
    fn click_does_not_wipe_stored_tab_id() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let binding_id = "pane-merge";
        save_binding(&BrowserBinding::new(
            binding_id,
            BrowserBackendKind::Embedded,
            Some("sess".into()),
            Some("main".into()),
            None,
        ))
        .unwrap();
        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::Click,
            None,
            &BrowserResult {
                ok: true,
                action: "click".into(),
                backend: "embedded".into(),
                target_id: Some("sess".into()),
                ..BrowserResult::default()
            },
        );
        let stored = load_binding(binding_id).unwrap();
        assert_eq!(stored.target_id.as_deref(), Some("sess"));
        assert_eq!(stored.tab_id.as_deref(), Some("main"));
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }

    #[test]
    fn route_unavailable_clears_dead_binding() {
        let _guard = TEST_HOME_LOCK.lock().expect("test home lock");
        let dir = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("ATMOS_BROWSER_USE_HOME", dir.path());
        }
        let binding_id = "pane-dead";
        save_binding(&BrowserBinding::new(
            binding_id,
            BrowserBackendKind::Embedded,
            Some("dead".into()),
            Some("main".into()),
            None,
        ))
        .unwrap();
        apply_result_to_binding(
            Some(binding_id),
            BrowserBackendKind::Embedded,
            crate::types::BrowserAction::State,
            None,
            &BrowserResult {
                ok: false,
                action: "state".into(),
                backend: "embedded".into(),
                error_code: Some("browser_route_unavailable".into()),
                ..BrowserResult::default()
            },
        );
        assert!(load_binding(binding_id).is_none());
        unsafe {
            std::env::remove_var("ATMOS_BROWSER_USE_HOME");
        }
    }
}
