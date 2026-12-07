//! Server-owned terminal titles.
//!
//! Observe shell and window titles and OSC 7501 in the pane byte stream. Title
//! changes are debounced; program status transitions are published immediately.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::program_status::{ProgramRecords, ProgramReport};
use super::TerminalProgramStatus;
use crate::service::agent_status::AgentStatusService;
use runtime_manager::state_dir;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};
use tracing::debug;

const DEBOUNCE: Duration = Duration::from_millis(400);
const MAX_OSC_BODY: usize = 1024;
const STORE_FILE: &str = "terminal-titles.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TerminalTitleUpdate {
    /// Host order shared by live broadcasts, cold snapshots and direct terminal replies.
    #[serde(default)]
    pub revision: u64,
    pub workspace_id: String,
    pub tmux_window_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux_window_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux_window_id: Option<String>,
    pub session_id: String,
    /// Null clears a previously stored title. Always present on the wire.
    #[serde(default)]
    pub osc_title: Option<String>,
    #[serde(default)]
    pub dynamic_title: Option<String>,
    #[serde(default)]
    pub session_title: Option<String>,
    #[serde(default)]
    pub program_status: Option<TerminalProgramStatus>,
    /// Only the host projects this evidence into the Agent inbox. OSC reports on the wire stay unchanged.
    #[serde(skip)]
    pub(crate) program_identity: Option<ProgramIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProgramIdentity {
    Reporter(String),
    Foreground(String),
}

#[derive(Debug, Clone)]
pub(crate) enum TerminalStatusEvent {
    Program(TerminalTitleUpdate),
    Rebound(TerminalTitleUpdate),
    /// All program events through this host revision precede this marker in the feed.
    OwnershipWatermark(u64),
    ForegroundEnded {
        pane: String,
        at: chrono::DateTime<chrono::Utc>,
    },
}

pub(crate) struct TerminalStatusSnapshot {
    pub revision: u64,
    pub titles: Vec<TerminalTitleUpdate>,
    pub foreground_ends: HashMap<String, chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone)]
pub struct TitleIdentity {
    pub workspace_id: String,
    pub tmux_window_name: String,
    pub tmux_window_index: Option<u32>,
    pub tmux_window_id: Option<String>,
    pub server_generation: Option<String>,
    pub session_id: String,
}

impl TitleIdentity {
    fn logical(&self) -> String {
        format!("{}:{}", self.workspace_id, self.tmux_window_name)
    }
    fn key(&self) -> String {
        if let Some(id) = &self.tmux_window_id {
            format!("{}\0\0{id}", self.workspace_id)
        } else if !self.tmux_window_name.is_empty() {
            format!("{}\0{}", self.workspace_id, self.tmux_window_name)
        } else if let Some(index) = self.tmux_window_index {
            format!("{}\0#{index}", self.workspace_id)
        } else {
            format!("{}\0{}", self.workspace_id, self.session_id)
        }
    }
}

#[derive(Clone)]
pub struct TitleHub {
    inner: Arc<HubInner>,
}

struct HubInner {
    records: Mutex<TitleRecords>,
    panes: Mutex<HashMap<String, ObservedPane>>,
    foreground_ends: Mutex<HashMap<String, chrono::DateTime<chrono::Utc>>>,
    pending: Mutex<HashMap<String, Instant>>,
    started: Mutex<bool>,
    wake: Condvar,
    events: broadcast::Sender<TerminalTitleUpdate>,
    status_events: broadcast::Sender<TerminalStatusEvent>,
    path: PathBuf,
}

struct TitleRecords {
    hook_observers: Vec<std::sync::Weak<AgentStatusService>>,
    server_generation: Option<String>,
    ambiguous: HashSet<String>,
    rows: HashMap<String, TerminalTitleUpdate>,
    revision: u64,
}

impl TitleRecords {
    fn advance(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }
}

struct ObservedPane {
    logical: String,
    /// tmux's %pane_id, independent of the visible window name and connection.
    pane_id: String,
    owner: Arc<()>,
    programs: ProgramRecords,
    /// A real shell preexec identifies script launchers that tmux sees as node or python.
    shell_command: Option<String>,
    cursor_screen: CursorScreenSignal,
}

type CursorScreenSignal = Arc<parking_lot::Mutex<Option<watch::Sender<()>>>>;

impl Drop for ObservedPane {
    fn drop(&mut self) {
        self.cursor_screen.lock().take();
    }
}

pub(super) struct TitleStream {
    hub: TitleHub,
    identity: TitleIdentity,
    owner: Arc<()>,
    scanner: OscScanner,
    cursor_screen: CursorScreenSignal,
}

impl TitleStream {
    pub fn observe(&mut self, data: &[u8]) {
        // Only an armed Shell tool has a listener. A burst of PTY writes becomes
        // one pending viewport change; no terminal content enters this channel.
        if let Some(tx) = self.cursor_screen.lock().as_ref() {
            tx.send_replace(());
        }
        let hits = self.scanner.push(data);
        if hits.is_empty() {
            return;
        }
        let mut panes = self
            .hub
            .inner
            .panes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(pane) = panes.get_mut(&self.identity.key()) else {
            return;
        };
        if !Arc::ptr_eq(&self.owner, &pane.owner) {
            return;
        }
        for hit in hits {
            if matches!(
                &hit,
                OscHit::Program(_)
                    | OscHit::Prompt
                    | OscHit::Reset
                    | OscHit::Shim {
                        kind: ShimKind::Shell,
                        ..
                    }
            ) {
                pane.cursor_screen.lock().take();
            }
            match hit {
                OscHit::Program(report) => pane.programs.apply(report),
                OscHit::Reset => pane.programs.clear(),
                OscHit::Prompt => {
                    pane.shell_command = None;
                    pane.programs.prompt();
                }
                OscHit::Shim {
                    kind: ShimKind::Shell,
                    start,
                    ref payload,
                } => {
                    if pane.programs.is_empty()
                        && (!start || pane.shell_command.is_some())
                        && !self.hub.is_ambiguous(&pane.logical)
                    {
                        self.hub.foreground_ended(
                            &self.identity.workspace_id,
                            &self.identity.tmux_window_name,
                        );
                    }
                    pane.shell_command = start
                        .then(|| extract_command_name(payload))
                        .filter(|command| !command.is_empty() && !is_tmux_index(command));
                    if start {
                        pane.programs.clear();
                    } else {
                        pane.programs.prompt();
                    }
                    self.hub.apply(&self.identity, hit);
                }
                // The host applies its own reattach hint before forwarding it to the
                // client. An attached-stream fallback may also see the forwarded bytes.
                OscHit::Shim {
                    kind: ShimKind::Reattach,
                    ..
                } => continue,
                title => {
                    self.hub.apply(&self.identity, title);
                    continue;
                }
            }
            self.hub.apply(
                &self.identity,
                OscHit::ProgramProjection(pane.programs.current().map(|(report, app)| {
                    let identity = app
                        .map(ProgramIdentity::Reporter)
                        .or_else(|| pane.shell_command.clone().map(ProgramIdentity::Foreground));
                    (report, identity)
                })),
            );
        }
    }

    pub fn restore_native_title(&self, raw: &str) {
        let panes = self
            .hub
            .inner
            .panes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if panes
            .get(&self.identity.key())
            .is_some_and(|pane| Arc::ptr_eq(&pane.owner, &self.owner))
            && self
                .hub
                .inner
                .records
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .rows
                .get(&self.identity.key())
                .is_none_or(|row| row.osc_title.is_none() && row.session_title.is_none())
        {
            self.hub
                .apply(&self.identity, OscHit::WindowTitle(raw.to_owned()));
        }
    }

    pub fn relocate(&mut self, name: &str, index: u32) {
        if self.identity.tmux_window_index != Some(index) || self.identity.tmux_window_name != name
        {
            self.rebind(TitleIdentity {
                tmux_window_name: name.to_owned(),
                tmux_window_index: Some(index),
                ..self.identity.clone()
            });
        }
    }

    pub fn workspace(&self) -> &str {
        &self.identity.workspace_id
    }

    pub fn reset_decoder(&mut self) {
        self.scanner = OscScanner::default();
    }

    /// Reattach the same physical pane without cutting a fragmented report.
    pub fn rebind(&mut self, identity: TitleIdentity) -> bool {
        let Some(mut panes) = self.hub.owners_for(&identity) else {
            return false;
        };
        let old_key = self.identity.key();
        if !panes
            .get(&old_key)
            .is_some_and(|p| Arc::ptr_eq(&p.owner, &self.owner))
        {
            return false;
        }
        self.hub.rebind_pane(&mut panes, &old_key, &identity);
        self.identity = identity;
        true
    }

    /// Late notifications from a replaced observer must not retire a new pane.
    pub fn retire(&self) {
        let key = self.identity.key();
        let mut panes = self
            .hub
            .inner
            .panes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if panes
            .get(&key)
            .is_some_and(|pane| Arc::ptr_eq(&self.owner, &pane.owner))
        {
            panes.remove(&key);
            self.hub.remove_record(&key);
            self.hub.reconcile_group(&panes, &self.identity.logical());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShimKind {
    /// Real shell preexec/precmd. CMD_END clears the session topic.
    Shell,
    /// Reattach inject. CMD_END must keep the session topic.
    Reattach,
}

#[derive(Debug)]
enum OscHit {
    Program(ProgramReport),
    ProgramProjection(Option<(TerminalProgramStatus, Option<ProgramIdentity>)>),
    Reset,
    Prompt,
    WindowTitle(String),
    Shim {
        kind: ShimKind,
        start: bool,
        payload: String,
    },
}

pub fn title_hub(engine: &core_engine::TmuxEngine) -> TitleHub {
    TitleHub::for_tmux(default_store_path(), engine)
}

impl TitleHub {
    #[cfg(test)]
    pub(super) fn start(path: PathBuf) -> Self {
        Self::with_generation(path, None)
    }

    pub(super) fn for_tmux(path: PathBuf, engine: &core_engine::TmuxEngine) -> Self {
        let generation = if path.exists() {
            engine.server_generation()
        } else {
            None
        };
        Self::with_generation(path, generation)
    }

    fn with_generation(path: PathBuf, server_generation: Option<String>) -> Self {
        let (events, _) = broadcast::channel(64);
        let (mut rows, previous_revision) = load_records(&path, server_generation.as_deref());
        // A restarted host cannot vouch for prior occupancy.
        let revision = previous_revision
            .saturating_add(1)
            .max(chrono::Utc::now().timestamp_micros() as u64);
        for row in rows.values_mut() {
            row.revision = revision;
        }
        let records = TitleRecords {
            hook_observers: Vec::new(),
            server_generation,
            rows,
            revision,
            ambiguous: HashSet::new(),
        };
        let inner = Arc::new(HubInner {
            records: Mutex::new(records),
            panes: Mutex::new(HashMap::new()),
            foreground_ends: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            started: Mutex::new(false),
            wake: Condvar::new(),
            events,
            status_events: broadcast::channel(256).0,
            path,
        });
        Self { inner }
    }

    fn ensure_debounce_thread(&self) {
        let mut started = self
            .inner
            .started
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if *started {
            return;
        }
        *started = true;
        drop(started);
        let thread_inner = Arc::clone(&self.inner);
        thread::Builder::new()
            .name("atmos-terminal-titles".into())
            .spawn(move || debounce_loop(thread_inner))
            .ok();
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TerminalTitleUpdate> {
        self.inner.events.subscribe()
    }

    fn foreground_ended(&self, workspace: &str, window: &str) {
        if !workspace.is_empty() && !window.is_empty() {
            let pane = format!("{workspace}:{window}");
            let at = chrono::Utc::now();
            let mut ends = self
                .inner
                .foreground_ends
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ends.insert(pane.clone(), at);
            let _ = self
                .inner
                .status_events
                .send(TerminalStatusEvent::ForegroundEnded { pane, at });
        }
    }

    pub(super) fn acknowledge_foreground_end(&self, pane: &str, at: chrono::DateTime<chrono::Utc>) {
        let mut ends = self
            .inner
            .foreground_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if ends.get(pane) == Some(&at) {
            ends.remove(pane);
        }
    }

    /// The single host status consumer recovers unconsumed shell boundaries
    /// together with the current program records on startup and receiver lag.
    pub(super) fn status_feed(
        &self,
    ) -> (
        TerminalStatusSnapshot,
        broadcast::Receiver<TerminalStatusEvent>,
    ) {
        let records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        let mut ends = self
            .inner
            .foreground_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let rx = self.inner.status_events.subscribe();
        (
            TerminalStatusSnapshot {
                revision: records.revision,
                titles: records
                    .rows
                    .values()
                    .filter(|row| {
                        !records
                            .ambiguous
                            .contains(&format!("{}:{}", row.workspace_id, row.tmux_window_name))
                    })
                    .cloned()
                    .collect(),
                foreground_ends: std::mem::take(&mut *ends),
            },
            rx,
        )
    }

    pub fn list(&self) -> Vec<TerminalTitleUpdate> {
        let guard = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        guard.rows.values().cloned().collect()
    }

    /// Drop a destroyed window so a reused name does not inherit its titles.
    pub fn forget(&self, workspace_id: &str, window_name: &str) {
        if workspace_id.is_empty() || window_name.is_empty() {
            return;
        }
        let key = format!("{workspace_id}\0{window_name}");
        let mut panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        panes.remove(&key);
        self.remove_record(&key);
    }

    /// tmux window IDs are server-wide. A successful kill also retires cold
    /// title rows and attached-stream fallbacks that have no master observer.
    pub(super) fn forget_physical_window(&self, id: &str) {
        let mut panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        let suffix = format!("\0\0{id}");
        let keys: HashSet<_> = {
            let records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
            panes
                .keys()
                .chain(records.rows.keys())
                .filter(|key| key.ends_with(&suffix))
                .cloned()
                .collect()
        };
        for key in keys {
            let logical = panes.remove(&key).map(|p| p.logical.clone());
            self.remove_record(&key);
            if let Some(logical) = logical {
                self.reconcile_group(&panes, &logical);
            }
        }
    }

    fn remove_record(&self, key: &str) {
        let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut previous) = records.rows.remove(key) else {
            return;
        };
        previous.revision = records.advance();
        previous.osc_title = None;
        previous.dynamic_title = None;
        previous.session_title = None;
        previous.program_identity = None;
        let ambiguous = records.ambiguous.contains(&format!(
            "{}:{}",
            previous.workspace_id, previous.tmux_window_name
        )) || records.rows.values().any(|row| {
            row.workspace_id == previous.workspace_id
                && row.tmux_window_name == previous.tmux_window_name
        });
        if previous.program_status.take().is_some() && !ambiguous {
            let _ = self
                .inner
                .status_events
                .send(TerminalStatusEvent::Program(previous.clone()));
        }
        if !ambiguous {
            self.foreground_ended(&previous.workspace_id, &previous.tmux_window_name);
        }
        let _ = self.inner.events.send(previous);
        drop(records);
        self.inner
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        persist_records(&self.inner);
    }

    #[cfg(test)]
    pub fn lookup(&self, workspace_id: &str, window_name: &str) -> Option<TerminalTitleUpdate> {
        self.snapshot(workspace_id, window_name, None).0
    }

    /// An absent row is a current host observation too. The shared watermark
    /// orders that clear without keeping a tombstone for every retired pane.
    #[cfg(test)]
    pub(super) fn snapshot(
        &self,
        workspace: &str,
        window: &str,
        window_index: Option<u32>,
    ) -> (Option<TerminalTitleUpdate>, u64) {
        self.snapshot_for_target(workspace, window, window_index, None, None)
    }

    pub(super) fn snapshot_for_target(
        &self,
        workspace: &str,
        window: &str,
        window_index: Option<u32>,
        attached_pane: Option<&str>,
        window_id: Option<&str>,
    ) -> (Option<TerminalTitleUpdate>, u64) {
        let panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        let records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        let row = if let Some(id) = window_id {
            let key = format!("{workspace}\0\0{id}");
            records.rows.get(&key).filter(|_| {
                attached_pane.is_none_or(|id| panes.get(&key).is_some_and(|p| p.pane_id == id))
            })
        } else {
            let mut matching = records.rows.iter().filter(|(key, row)| {
                row.workspace_id == workspace
                    && row.tmux_window_name == window
                    && match attached_pane {
                        Some(id) => panes.get(*key).is_some_and(|p| p.pane_id == id),
                        None => row
                            .tmux_window_index
                            .zip(window_index)
                            .is_none_or(|(a, b)| a == b),
                    }
            });
            let first = matching.next().map(|(_, row)| row);
            if matching.next().is_some()
                || (window_index.is_none()
                    && attached_pane.is_none()
                    && records.ambiguous.contains(&format!("{workspace}:{window}")))
            {
                None
            } else {
                first
            }
        };
        (
            row.cloned(),
            row.map_or(records.revision, |row| row.revision),
        )
    }

    /// Rebind both watcher and fallback streams under the same ownership lock.
    fn rebind_pane(
        &self,
        panes: &mut HashMap<String, ObservedPane>,
        old_key: &str,
        identity: &TitleIdentity,
    ) {
        let key = identity.key();
        let mut row = self
            .inner
            .records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .rows
            .get(old_key)
            .cloned();
        let old_logical = panes
            .get(old_key)
            .expect("verified pane owner")
            .logical
            .clone();
        let logical = identity.logical();
        let moved = key != old_key || logical != old_logical;
        if moved {
            let mut pane = panes.remove(old_key).expect("verified pane owner");
            pane.cursor_screen.lock().take();
            self.remove_record(old_key);
            // A destination key may still have a persisted title from its old pane.
            if key != old_key {
                self.remove_record(&key);
            }
            pane.logical.clone_from(&logical);
            panes.insert(key.clone(), pane);
            self.reconcile_group(panes, &old_logical);
            self.reconcile_group(panes, &logical);
        }
        if let Some(ref mut row) = row {
            if !moved
                && row.session_id == identity.session_id
                && row.tmux_window_index == identity.tmux_window_index
            {
                return;
            }
            row.workspace_id.clone_from(&identity.workspace_id);
            row.tmux_window_name.clone_from(&identity.tmux_window_name);
            row.tmux_window_index = identity.tmux_window_index;
            row.tmux_window_id.clone_from(&identity.tmux_window_id);
            row.session_id.clone_from(&identity.session_id);
            let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
            row.revision = records.advance();
            records.rows.insert(key, row.clone());
            if moved && row.program_status.is_some() && !records.ambiguous.contains(&logical) {
                let _ = self
                    .inner
                    .status_events
                    .send(TerminalStatusEvent::Rebound(row.clone()));
            }
            let _ = self.inner.events.send(row.clone());
            drop(records);
            persist_records(&self.inner);
        }
    }

    /// While this guard is held a newer tmux server cannot replace the ownership map.
    fn owners_for(
        &self,
        identity: &TitleIdentity,
    ) -> Option<std::sync::MutexGuard<'_, HashMap<String, ObservedPane>>> {
        let panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(expected) = &identity.server_generation {
            let records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
            if records.server_generation.as_ref() != Some(expected) {
                return None;
            }
        }
        Some(panes)
    }

    #[cfg(test)]
    fn begin_stream(&self, identity: TitleIdentity, pane_id: &str) -> TitleStream {
        self.try_begin_stream(identity, pane_id)
            .expect("matching test owner")
    }

    pub(super) fn try_begin_stream(
        &self,
        identity: TitleIdentity,
        pane_id: &str,
    ) -> Option<TitleStream> {
        let mut panes = self.owners_for(&identity)?;
        let key = identity.key();
        let owner = Arc::new(());
        if panes.get(&key).is_some_and(|pane| pane.pane_id != pane_id) {
            let old = panes.remove(&key).expect("known pane owner");
            self.remove_record(&key);
            self.reconcile_group(&panes, &old.logical);
        } else if panes.contains_key(&key) {
            self.rebind_pane(&mut panes, &key, &identity);
        }
        let logical = identity.logical();
        let pane = panes.entry(key).or_insert_with(|| ObservedPane {
            logical: logical.clone(),
            pane_id: pane_id.to_owned(),
            owner: owner.clone(),
            programs: ProgramRecords::default(),
            shell_command: None,
            cursor_screen: Default::default(),
        });
        pane.owner = owner.clone();
        let cursor_screen = pane.cursor_screen.clone();
        self.reconcile_group(&panes, &logical);
        Some(TitleStream {
            hub: self.clone(),
            identity,
            owner,
            scanner: OscScanner::default(),
            cursor_screen,
        })
    }

    pub(super) fn observe_hook_ambiguity(&self, status: &Arc<AgentStatusService>) {
        let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        records
            .hook_observers
            .retain(|observer| observer.strong_count() > 0);
        if !records
            .hook_observers
            .iter()
            .any(|observer| observer.ptr_eq(&Arc::downgrade(status)))
        {
            records.hook_observers.push(Arc::downgrade(status));
            for pane in &records.ambiguous {
                status.set_hook_ambiguity(pane, true, records.revision);
            }
        }
    }

    /// Numeric window and pane IDs restart with each tmux server. The first
    /// verified attachment establishes its generation, even if the API started before tmux.
    pub(super) fn verify_server_generation(
        &self,
        expected: Option<&str>,
        read_current: impl FnOnce() -> Option<String>,
    ) -> bool {
        let mut panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        // Read under the ownership lock. A delayed attach cannot roll back a
        // newer observation that already retired the previous server's rows.
        let Some(generation) = read_current() else {
            return false;
        };
        if expected.is_some_and(|expected| expected != generation) {
            return false;
        }
        let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        if records.server_generation.as_ref() == Some(&generation) {
            return true;
        }
        let keys: HashSet<_> = panes
            .keys()
            .chain(records.rows.keys())
            .filter(|key| key.contains("\0\0@"))
            .cloned()
            .collect();
        drop(records);
        for key in keys {
            let owner = panes.remove(&key);
            self.remove_record(&key);
            if let Some(owner) = owner {
                self.reconcile_group(&panes, &owner.logical);
            }
        }
        records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        records.server_generation = Some(generation);
        true
    }

    pub(super) fn with_hook_ambiguity<T>(
        &self,
        logical: &str,
        ambiguous: bool,
        apply: impl FnOnce() -> T,
    ) -> Option<T> {
        // Registrations and retirements publish ownership under this same lock.
        // The synchronous hook mutation must not call back into the title hub.
        let records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        (records.ambiguous.contains(logical) == ambiguous).then(apply)
    }

    pub(super) fn is_ambiguous(&self, logical: &str) -> bool {
        self.inner
            .records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ambiguous
            .contains(logical)
    }

    pub(super) fn has_observed_window(&self, workspace: &str, window: &str) -> bool {
        let logical = format!("{workspace}:{window}");
        self.inner
            .panes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|p| p.logical == logical)
    }

    /// Hooks address a logical name and cannot identify which of two native windows emitted them.
    fn reconcile_group(&self, panes: &HashMap<String, ObservedPane>, logical: &str) {
        let mut group = panes.iter().filter(|(_, p)| p.logical == logical);
        let survivor = group.next();
        let ambiguous = group.next().is_some();
        let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        let changed = if ambiguous {
            records.ambiguous.insert(logical.to_owned())
        } else {
            records.ambiguous.remove(logical)
        };
        if !changed {
            return;
        }
        let revision = records.revision;
        records.hook_observers.retain(|observer| {
            let Some(status) = observer.upgrade() else {
                return false;
            };
            status.set_hook_ambiguity(logical, ambiguous, revision);
            true
        });
        let _ = self
            .inner
            .status_events
            .send(TerminalStatusEvent::OwnershipWatermark(revision));
        if ambiguous {
            for (_, pane) in panes.iter().filter(|(_, p)| p.logical == logical) {
                pane.cursor_screen.lock().take();
            }
        } else if let Some(key) = survivor.map(|(key, _)| key).filter(|key| {
            records
                .rows
                .get(*key)
                .is_some_and(|r| r.program_status.is_some())
        }) {
            let revision = records.advance();
            let row = records.rows.get_mut(key).expect("known surviving program");
            row.revision = revision;
            let _ = self
                .inner
                .status_events
                .send(TerminalStatusEvent::Rebound(row.clone()));
        }
    }

    /// Replace any previous tool watch for this logical pane. Only the shell's
    /// observed launcher may vouch for Cursor (the tmux process may be a PTY proxy).
    pub(super) fn cursor_screen_watch(
        &self,
        workspace: &str,
        window: &str,
        arm: bool,
    ) -> Option<(String, watch::Receiver<()>)> {
        let panes = self.inner.panes.lock().unwrap_or_else(|e| e.into_inner());
        let logical = format!("{workspace}:{window}");
        let mut owners = panes.values().filter(|p| p.logical == logical);
        let pane = owners.next()?;
        if owners.next().is_some() {
            return None;
        }
        let mut slot = pane.cursor_screen.lock();
        slot.take();
        if !arm || !pane.programs.is_empty() {
            return None;
        }
        let command = std::path::Path::new(pane.shell_command.as_deref()?)
            .file_name()?
            .to_str()?;
        if !matches!(command, "cursor-agent" | "agent") {
            return None;
        }
        let (tx, rx) = watch::channel(());
        *slot = Some(tx);
        Some((pane.pane_id.clone(), rx))
    }

    /// Restore the same command to the host snapshot and to the attached terminal.
    /// Only a real preexec from this physical pane outranks a foreground-process probe.
    pub(super) fn reattach_title(
        &self,
        identity: &TitleIdentity,
        pane_id: &str,
        start: bool,
        fallback: &str,
    ) -> Option<Vec<u8>> {
        let panes = self.owners_for(identity)?;
        let pane = panes.get(&identity.key())?;
        if pane.pane_id != pane_id {
            return None;
        }
        let (start, payload) = match pane.shell_command.as_deref() {
            Some(command) => (true, command),
            None => (start, fallback),
        };
        if payload.is_empty()
            || payload.chars().any(char::is_control)
            || (start && is_tmux_index(payload))
        {
            return None;
        }
        self.apply(
            identity,
            OscHit::Shim {
                kind: ShimKind::Reattach,
                start,
                payload: payload.to_owned(),
            },
        );
        let kind = if start { "CMD_START" } else { "CMD_END" };
        Some(format!("\x1b]9998;{kind}:{payload}\x07").into_bytes())
    }

    fn apply(&self, identity: &TitleIdentity, hit: OscHit) {
        let key = identity.key();
        let mut records = self.inner.records.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(hit, OscHit::ProgramProjection(None)) && !records.rows.contains_key(&key) {
            return;
        }
        let current = records
            .rows
            .get(&key)
            .cloned()
            .unwrap_or(TerminalTitleUpdate {
                revision: 0,
                workspace_id: identity.workspace_id.clone(),
                tmux_window_name: identity.tmux_window_name.clone(),
                tmux_window_index: identity.tmux_window_index,
                tmux_window_id: identity.tmux_window_id.clone(),
                session_id: identity.session_id.clone(),
                osc_title: None,
                dynamic_title: None,
                session_title: None,
                program_status: None,
                program_identity: None,
            });
        let current_status = current.program_status.clone();
        let current_identity = current.program_identity.clone();
        let mut next = reduce_title(current, identity, hit);
        if records.rows.get(&key) == Some(&next) {
            return;
        }
        let status_changed =
            current_status != next.program_status || current_identity != next.program_identity;
        next.revision = records.advance();
        records.rows.insert(key.clone(), next.clone());
        if status_changed {
            // State edges drive occupancy and must not pass through title debounce.
            if !records.ambiguous.contains(&identity.logical()) {
                let _ = self
                    .inner
                    .status_events
                    .send(TerminalStatusEvent::Program(next.clone()));
            }
            let _ = self.inner.events.send(next);
            return;
        }
        drop(records);

        let mut pending = self.inner.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.insert(key, Instant::now() + DEBOUNCE);
        drop(pending);
        self.ensure_debounce_thread();
        self.inner.wake.notify_one();
    }
}

fn reduce_title(
    mut current: TerminalTitleUpdate,
    identity: &TitleIdentity,
    hit: OscHit,
) -> TerminalTitleUpdate {
    current.workspace_id = identity.workspace_id.clone();
    current.tmux_window_id.clone_from(&identity.tmux_window_id);
    if !identity.tmux_window_name.is_empty() {
        current.tmux_window_name = identity.tmux_window_name.clone();
    }
    if identity.tmux_window_index.is_some() {
        current.tmux_window_index = identity.tmux_window_index;
    }
    if !identity.session_id.is_empty() {
        current.session_id = identity.session_id.clone();
    }

    match hit {
        OscHit::ProgramProjection(value) => {
            (current.program_status, current.program_identity) =
                value.map_or((None, None), |(status, identity)| (Some(status), identity));
        }
        OscHit::Program(_) | OscHit::Reset | OscHit::Prompt => {}
        OscHit::WindowTitle(raw) => {
            let cleaned = sanitize_title(&raw);
            if cleaned.is_empty() {
                current.osc_title = None;
                current.session_title = None;
            } else {
                current.osc_title = Some(cleaned.clone());
                current.session_title = next_session_title(current.session_title.take(), &cleaned);
            }
        }
        OscHit::Shim {
            kind,
            start,
            payload,
        } => {
            if start {
                let command = match kind {
                    ShimKind::Shell => extract_command_name(&payload),
                    ShimKind::Reattach => payload,
                };
                let allow = match kind {
                    ShimKind::Shell => true,
                    ShimKind::Reattach => {
                        !is_dynamic_downgrade(current.dynamic_title.as_deref(), &command)
                    }
                };
                if allow && !command.is_empty() && !is_tmux_index(&command) {
                    // A new shell command replaces the whole title. The previous
                    // process's OSC topic must not sit beside the new command.
                    // Reattach injects keep the topic so refresh does not wipe it.
                    if kind == ShimKind::Shell
                        && current
                            .dynamic_title
                            .as_deref()
                            .is_some_and(|previous| previous != command)
                    {
                        current.osc_title = None;
                        current.session_title = None;
                    }
                    current.dynamic_title = Some(command);
                }
            } else {
                if kind == ShimKind::Shell {
                    current.osc_title = None;
                    current.session_title = None;
                }
                let path = shorten_path(payload.trim());
                if !path.is_empty() {
                    current.dynamic_title = Some(path);
                }
            }
        }
    }
    current
}

fn debounce_loop(inner: Arc<HubInner>) {
    let mut pending = inner.pending.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if pending.is_empty() {
            pending = inner.wake.wait(pending).unwrap_or_else(|e| e.into_inner());
            continue;
        }
        let next_deadline = pending.values().copied().min();
        let Some(deadline) = next_deadline else {
            continue;
        };
        let now = Instant::now();
        if deadline > now {
            let wait = inner.wake.wait_timeout(pending, deadline - now);
            let (guard, _) = match wait {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
            pending = guard;
            continue;
        }

        let now = Instant::now();
        let due: Vec<String> = pending
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &due {
            pending.remove(key);
        }
        drop(pending);
        if !due.is_empty() {
            persist_records(&inner);
            let records = inner.records.lock().unwrap_or_else(|e| e.into_inner());
            for key in due {
                if let Some(latest) = records.rows.get(&key) {
                    let _ = inner.events.send(latest.clone());
                }
            }
        }
        pending = inner.pending.lock().unwrap_or_else(|e| e.into_inner());
    }
}

fn default_store_path() -> PathBuf {
    state_dir()
        .map(|dir| dir.join(STORE_FILE))
        .unwrap_or_else(|_| PathBuf::from(STORE_FILE))
}

#[derive(Serialize, Deserialize)]
struct TitleFile {
    #[serde(default)]
    server_generation: Option<String>,
    version: u32,
    titles: Vec<TerminalTitleUpdate>,
}

fn load_records(
    path: &PathBuf,
    generation: Option<&str>,
) -> (HashMap<String, TerminalTitleUpdate>, u64) {
    let Ok(bytes) = fs::read(path) else {
        return Default::default();
    };
    let Ok(file) = serde_json::from_slice::<TitleFile>(&bytes) else {
        return Default::default();
    };
    let previous_revision = file
        .titles
        .iter()
        .map(|row| row.revision)
        .max()
        .unwrap_or(0);
    let same_server = generation.is_some() && file.server_generation.as_deref() == generation;
    let rows = file
        .titles
        .into_iter()
        .filter(|row| row.tmux_window_id.is_none() || same_server)
        .map(|mut title| {
            title.program_status = None;
            let key = TitleIdentity {
                workspace_id: title.workspace_id.clone(),
                tmux_window_name: title.tmux_window_name.clone(),
                tmux_window_index: title.tmux_window_index,
                tmux_window_id: title.tmux_window_id.clone(),
                server_generation: None,
                session_id: title.session_id.clone(),
            }
            .key();
            (key, title)
        })
        .collect();
    (rows, previous_revision)
}

fn persist_records(inner: &HubInner) {
    let records = inner.records.lock().unwrap_or_else(|e| e.into_inner());
    let file = TitleFile {
        version: 2,
        server_generation: records.server_generation.clone(),
        // Reconnecting clients reuse live pane records. A restarted host cannot
        // vouch for the occupancy of a former tmux process.
        titles: records
            .rows
            .values()
            .cloned()
            .map(|mut title| {
                title.program_status = None;
                title
            })
            .collect(),
    };
    drop(records);
    let Ok(bytes) = serde_json::to_vec_pretty(&file) else {
        return;
    };
    if let Some(parent) = inner.path.parent() {
        if fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let tmp = inner.path.with_extension("json.tmp");
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, &inner.path).is_err() {
        debug!("terminal title store rename failed");
    }
}

#[derive(Default)]
struct OscScanner {
    state: Scan,
    code: u32,
    digits: u8,
    body: Vec<u8>,
    overflow: bool,
}

#[derive(Default, Clone, Copy)]
enum Scan {
    #[default]
    Ground,
    Esc,
    Code,
    Body,
    BodyEsc,
    // Opaque APC, DCS, PM and SOS payloads end at ST or cancellation.
    ControlString,
    ControlStringEsc,
}

impl OscScanner {
    fn push(&mut self, data: &[u8]) -> Vec<OscHit> {
        let mut hits = Vec::new();
        for &byte in data {
            match self.state {
                Scan::Ground => {
                    if byte == 0x1b {
                        self.state = Scan::Esc;
                    }
                }
                Scan::Esc => {
                    if byte == b']' {
                        self.state = Scan::Code;
                        self.code = 0;
                        self.digits = 0;
                        self.body.clear();
                        self.overflow = false;
                    } else if matches!(byte, b'P' | b'_' | b'^' | b'X') {
                        self.state = Scan::ControlString;
                    } else {
                        if byte == b'c' {
                            hits.push(OscHit::Reset);
                        }
                        self.state = Scan::Ground;
                    }
                }
                Scan::Code => {
                    if byte.is_ascii_digit() {
                        self.code = self
                            .code
                            .saturating_mul(10)
                            .saturating_add((byte - b'0') as u32);
                        self.digits = self.digits.saturating_add(1);
                        if self.digits > 6 {
                            self.reset();
                        }
                    } else if byte == b';' && self.digits > 0 {
                        self.state = Scan::Body;
                    } else {
                        self.reset();
                    }
                }
                Scan::Body => {
                    if matches!(byte, 0x18 | 0x1a) {
                        self.reset();
                    } else if byte == 0x07 {
                        self.finish(&mut hits, 1);
                    } else if byte == 0x1b {
                        self.state = Scan::BodyEsc;
                    } else {
                        let limit = if self.code == 7501 {
                            4096 - 8
                        } else {
                            MAX_OSC_BODY
                        };
                        if self.body.len() < limit {
                            self.body.push(byte);
                        } else {
                            self.overflow = true;
                        }
                    }
                }
                Scan::ControlString => match byte {
                    0x1b => self.state = Scan::ControlStringEsc,
                    0x18 | 0x1a => self.reset(),
                    _ => {}
                },
                Scan::ControlStringEsc => match byte {
                    b'\\' | 0x18 | 0x1a => self.reset(),
                    0x1b => {}
                    _ => self.state = Scan::ControlString,
                },
                Scan::BodyEsc => {
                    if byte == b'\\' {
                        self.finish(&mut hits, 2);
                    } else {
                        self.reset();
                    }
                }
            }
        }
        hits
    }

    fn finish(&mut self, hits: &mut Vec<OscHit>, terminator_len: usize) {
        let code = self.code;
        if code == 7501
            && (self.overflow
                || 3 + self.digits as usize + self.body.len() + terminator_len > 4096
                || !self.body.is_ascii())
        {
            self.reset();
            return;
        }
        let body = String::from_utf8_lossy(&self.body).to_string();
        self.reset();
        if let Some(hit) = decode_osc(code, &body) {
            hits.push(hit);
        }
    }

    fn reset(&mut self) {
        self.state = Scan::Ground;
        self.code = 0;
        self.digits = 0;
        self.body.clear();
    }
}

fn decode_osc(code: u32, body: &str) -> Option<OscHit> {
    match code {
        0 | 2 => Some(OscHit::WindowTitle(body.to_owned())),
        7501 => ProgramReport::parse(body).map(OscHit::Program),
        133 if body.split(';').next() == Some("A") => Some(OscHit::Prompt),
        9998 | 9999 => {
            let (kind_name, payload) = body.split_once(':')?;
            let start = match kind_name {
                "CMD_START" => true,
                "CMD_END" => false,
                _ => return None,
            };
            Some(OscHit::Shim {
                kind: if code == 9999 {
                    ShimKind::Shell
                } else {
                    ShimKind::Reattach
                },
                start,
                payload: payload.to_string(),
            })
        }
        _ => None,
    }
}

fn sanitize_title(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch <= '\u{001f}' || ch == '\u{007f}' || ('\u{0080}'..='\u{009f}').contains(&ch) {
            continue;
        }
        if pending_space {
            if out.chars().count() + 1 >= 64 {
                break;
            }
            out.push(' ');
            pending_space = false;
        }
        if out.chars().count() >= 64 {
            break;
        }
        out.push(ch);
    }
    out
}

fn next_session_title(previous: Option<String>, live: &str) -> Option<String> {
    let cleaned = sanitize_title(live);
    if cleaned.is_empty() {
        return None;
    }
    if let Some(topic) = extract_stable_topic(&cleaned) {
        return Some(topic);
    }
    previous.filter(|value| !value.trim().is_empty())
}

fn extract_stable_topic(osc: &str) -> Option<String> {
    if is_noisy_shell_title(osc) {
        return None;
    }
    if osc.contains(" - ") {
        let mut parts: Vec<&str> = osc
            .split(" - ")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.first() == Some(&"π") && parts.len() >= 3 {
            return Some(parts[1..parts.len() - 1].join(" - "));
        }
        while parts.last().is_some_and(|part| is_realtime_segment(part)) {
            parts.pop();
        }
        while parts.first().is_some_and(|part| is_realtime_segment(part)) {
            parts.remove(0);
        }
        return parts.first().map(|part| (*part).to_string());
    }
    if is_realtime_segment(osc) {
        return None;
    }
    Some(osc.to_string())
}

fn is_realtime_segment(segment: &str) -> bool {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|ch| {
        ('\u{2800}'..='\u{28FF}').contains(&ch) || "●○◉◎◐◑◒◓⣾⣽⣻⢿⡿⣟⣯⣷⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".contains(ch)
    }) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "action required"
            | "thinking"
            | "responding"
            | "waiting"
            | "compacting"
            | "verifying"
            | "running tool"
            | "grok"
    ) || lower.starts_with("running:")
        || lower.starts_with("retrying")
        || is_turn_timer(trimmed)
}

fn is_turn_timer(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let unit = bytes[bytes.len() - 1].to_ascii_lowercase();
    if !matches!(unit, b's' | b'm' | b'h') {
        return false;
    }
    bytes[..bytes.len() - 1]
        .iter()
        .all(|byte| byte.is_ascii_digit())
}

fn is_noisy_shell_title(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.split_whitespace().count() == 1
        && (trimmed.starts_with('/') || trimmed.starts_with("~/") || trimmed == "~")
    {
        return true;
    }
    trimmed.contains('@') && trimmed.contains(':') && !trimmed.contains(' ')
}

/// Whether a shell dynamic title is an agent command.
/// `None` means the title is missing or only a tmux index, so the caller
/// should keep the existing session. `Some(false)` is a path or another command.
pub(super) fn dynamic_title_runs_agent(title: &str, commands: &HashSet<String>) -> Option<bool> {
    let title = title.trim();
    if title.is_empty() || is_tmux_index(title) || commands.is_empty() {
        return None;
    }
    if is_path_dynamic_title(title) {
        return Some(false);
    }
    let token = command_token(title);
    if token.is_empty() {
        return None;
    }
    if commands.contains(&token) || (commands.contains("grok") && token.starts_with("grok-")) {
        return Some(true);
    }
    Some(false)
}

fn command_token(title: &str) -> String {
    let token = title.split_whitespace().next().unwrap_or("").trim();
    token
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_path_dynamic_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.starts_with(".../")
        || trimmed.starts_with("~/")
        || trimmed == "~"
        || trimmed.starts_with('/')
        || (trimmed.contains('/') && !trimmed.contains(' '))
}

fn is_tmux_index(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_dynamic_downgrade(existing: Option<&str>, next: &str) -> bool {
    let Some(prev) = existing.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    if is_tmux_index(next) {
        return true;
    }
    let next_is_bare =
        !next.chars().any(char::is_whitespace) && !next.contains('/') && next.len() <= 48;
    if !next_is_bare {
        return false;
    }
    if prev.contains('/') || prev.starts_with(".../") || prev.starts_with('~') {
        return false;
    }
    prev.chars().any(char::is_whitespace)
}

fn extract_command_name(full: &str) -> String {
    // Shell preexec supplies the entire invocation, including quoted environment
    // values. Tokenize without expanding variables or executing substitutions.
    let words = shell_words::split(full).unwrap_or_else(|_| {
        // A preexec payload may end inside a quoted argument. Close that quote
        // before tokenizing so spaces inside earlier assignments stay grouped.
        ["'", "\"", " \""]
            .into_iter()
            .find_map(|end| shell_words::split(&format!("{full}{end}")).ok())
            .unwrap_or_default()
    });
    let mut parts = words.iter().map(String::as_str);
    let Some(token) =
        parts.find(|word| !matches!(*word, "sudo" | "command" | "env") && !is_env_assignment(word))
    else {
        return String::new();
    };
    const MULTI: &[&str] = &[
        "cargo", "npm", "yarn", "pnpm", "bun", "docker", "git", "kubectl", "go", "just", "make",
        "python", "ruby", "node",
    ];
    if MULTI.contains(&token) {
        if let Some(arg) = parts.next() {
            return format!("{token} {arg}");
        }
    }
    token.to_string()
}

fn is_env_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .bytes()
                .enumerate()
                .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
    })
}

fn shorten_path(full: &str) -> String {
    if full.is_empty() || full == "/" {
        return full.to_string();
    }
    let parts: Vec<&str> = full.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() <= 2 {
        return full.to_string();
    }
    format!(".../{}", parts[parts.len() - 2..].join("/"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn next_report(events: &mut broadcast::Receiver<TerminalStatusEvent>) -> TerminalTitleUpdate {
        match events.try_recv().unwrap() {
            TerminalStatusEvent::Program(row) => row,
            other => panic!("expected program update, got {other:?}"),
        }
    }

    #[test]
    fn cursor_screen_follows_only_the_physical_foreground_and_expires_on_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let mut cursor = hub.begin_stream(identity(), "%6");
        let mut other = hub.begin_stream(
            TitleIdentity {
                tmux_window_name: "4".into(),
                ..identity()
            },
            "%7",
        );
        cursor.observe(b"\x1b]0;Cursor Agent\x07");
        assert!(hub.cursor_screen_watch("ws", "3", true).is_none());
        cursor.observe(b"\x1b]9999;CMD_START:/bin/cursor-agent\x07");
        let (physical, mut wake) = hub.cursor_screen_watch("ws", "3", true).unwrap();
        assert_eq!(physical, "%6");
        other.observe(b"printed options");
        assert!(!wake.has_changed().unwrap());
        cursor.observe(b"redraw");
        assert!(wake.has_changed().unwrap());
        wake.borrow_and_update();
        let mut reattached = hub.begin_stream(identity(), "%6");
        reattached.observe(b"more");
        assert!(wake.has_changed().unwrap());
        reattached.observe(b"\x1b]9999;CMD_END:/work\x07");
        assert!(wake.has_changed().is_err());
        assert!(hub.cursor_screen_watch("ws", "3", true).is_none());
        reattached.observe(b"\x1b]9999;CMD_START:cursor-agent\x07");
        let (_, wake) = hub.cursor_screen_watch("ws", "3", true).unwrap();
        hub.begin_stream(identity(), "%8");
        assert!(wake.has_changed().is_err());
    }

    #[test]
    fn foreground_exit_for_hook_only_turns_requires_an_actual_shell_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let (_, mut updates) = hub.status_feed();
        let mut stream = hub.begin_stream(identity(), "%6");
        stream.observe(b"\x1b]9999;CMD_START:kilo\x07");
        let mut resumed = hub.begin_stream(identity(), "%6");
        hub.reattach_title(&identity(), "%6", true, "node");
        stream.observe(b"\x1b]9999;CMD_END:/stale\x07");
        assert!(updates.try_recv().is_err());
        resumed.observe(b"\x1b]9999;CMD_END:/project\x07");
        assert!(
            matches!(updates.try_recv(), Ok(TerminalStatusEvent::ForegroundEnded{pane,..}) if pane == "ws:3")
        );
    }

    #[test]
    fn shell_boundaries_survive_startup_and_lag_until_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        hub.foreground_ended("ws", "3");
        let (snapshot, mut live) = hub.status_feed();
        let initial = snapshot.foreground_ends["ws:3"];
        hub.foreground_ended("ws", "3");
        let Ok(TerminalStatusEvent::ForegroundEnded { pane, at }) = live.try_recv() else {
            panic!("missing live boundary")
        };
        hub.acknowledge_foreground_end(&pane, initial);
        assert_eq!(hub.status_feed().0.foreground_ends[&pane], at);
        hub.foreground_ended("ws", "4");
        let Ok(TerminalStatusEvent::ForegroundEnded { pane, at }) = live.try_recv() else {
            panic!("missing second boundary")
        };
        hub.acknowledge_foreground_end(&pane, at);
        assert!(hub.status_feed().0.foreground_ends.is_empty());
    }

    #[test]
    fn forget_drops_a_destroyed_window_title() {
        let dir = std::env::temp_dir().join(format!("atmos-title-hub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let hub = TitleHub::start(dir.join("titles.json"));
        let identity = TitleIdentity {
            workspace_id: "ws".into(),
            tmux_window_name: "claude".into(),
            tmux_window_index: Some(1),
            tmux_window_id: None,
            server_generation: None,
            session_id: "sess".into(),
        };
        hub.apply(
            &identity,
            OscHit::Shim {
                kind: ShimKind::Shell,
                start: true,
                payload: "claude".into(),
            },
        );
        assert!(hub.lookup("ws", "claude").is_some());
        hub.forget("ws", "claude");
        assert!(hub.lookup("ws", "claude").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_title_distinguishes_agent_command_from_shell() {
        let commands = HashSet::from([
            "claude".to_string(),
            "codex".to_string(),
            "cursor-agent".to_string(),
            "grok".to_string(),
        ]);
        assert_eq!(dynamic_title_runs_agent("claude", &commands), Some(true));
        assert_eq!(
            dynamic_title_runs_agent("cursor-agent", &commands),
            Some(true)
        );
        assert_eq!(
            dynamic_title_runs_agent("grok-macos-aarch64", &commands),
            Some(true)
        );
        assert_eq!(
            dynamic_title_runs_agent(".../proj/app", &commands),
            Some(false)
        );
        assert_eq!(dynamic_title_runs_agent("vim", &commands), Some(false));
        assert_eq!(dynamic_title_runs_agent("3", &commands), None);
        assert_eq!(dynamic_title_runs_agent("", &commands), None);
    }

    fn identity() -> TitleIdentity {
        TitleIdentity {
            workspace_id: "ws".into(),
            tmux_window_name: "3".into(),
            tmux_window_index: Some(3),
            tmux_window_id: None,
            server_generation: None,
            session_id: "sess".into(),
        }
    }

    #[test]
    fn fragmented_program_and_title_stream_has_immediate_edges_and_replay() {
        use super::super::ProgramState;
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let (_, mut events) = hub.status_feed();
        let mut stream = hub.begin_stream(identity(), "%1");
        stream.observe(b"\x1b]7501;?\x07\x1b]2;My topic\x1b\\\x1b]7501;state=work");
        stream.observe(b"ing:app=pi\x1b");
        assert!(events.try_recv().is_err());
        stream.observe(b"\\\x1b]7501;state=blocked:app=pi:kind=permission\x07");
        stream.observe(b"\x1b]7501;state=done:app=pi\x07");
        for state in [
            ProgramState::Working,
            ProgramState::Blocked,
            ProgramState::Done,
        ] {
            let update = next_report(&mut events);
            assert_eq!(update.program_status.unwrap().state, state);
            assert_eq!(update.osc_title.as_deref(), Some("My topic"));
        }
        stream.observe(b"\x1b]9999;CMD_END:/home/test\x07\x1b]133;A\x07");
        let mut resumed = hub.begin_stream(identity(), "%1");
        hub.reattach_title(&identity(), "%1", true, "python");
        // An old observer cannot reinterpret fragments or clobber the replacement.
        stream.observe(b"\x1bc");
        stream.retire();
        assert_eq!(
            hub.lookup("ws", "3").unwrap().program_status.unwrap().state,
            ProgramState::Done
        );
        resumed.observe(b"\x1b]9999;CMD_START:git status\x07");
        assert_eq!(next_report(&mut events).program_status, None);
        resumed.observe(b"\x1b]7501;state=blocked:app=second\x07\x1b]133;A\x07");
        assert_eq!(
            next_report(&mut events).program_status.unwrap().state,
            ProgramState::Blocked
        );
        assert_eq!(next_report(&mut events).program_status, None);
        resumed.observe(b"\x1b]7501;state=error:app=second\x07\x1bc");
        assert_eq!(
            next_report(&mut events).program_status.unwrap().state,
            ProgramState::Error
        );
        assert_eq!(next_report(&mut events).program_status, None);
        resumed.observe(b"\x1b]7501;state=working:app=second\x07");
        let _replacement = hub.begin_stream(identity(), "%2");
        assert!(hub.lookup("ws", "3").is_none());
        resumed.observe(b"\x1b]7501;state=done:app=second\x07");
        assert!(hub.lookup("ws", "3").is_none());
    }

    #[test]
    fn attached_fallback_rename_rebinds_the_same_physical_owner_and_reconciles_both_names() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let window = |id: &str, name: &str| TitleIdentity {
            tmux_window_id: Some(id.into()),
            tmux_window_name: name.into(),
            ..identity()
        };
        let mut original = hub.begin_stream(window("@1", "old"), "%1");
        original.observe(b"\x1b]2;Original\x07\x1b]7501;state=working:app=pi\x07");
        let mut sibling = hub.begin_stream(window("@2", "old"), "%2");
        sibling.observe(b"\x1b]2;Sibling\x07");
        let _other = hub.begin_stream(window("@3", "new"), "%3");
        assert!(hub.is_ambiguous("ws:old"));
        let fallback = hub.begin_stream(window("@1", "new"), "%1");
        original.retire();
        assert!(!hub.is_ambiguous("ws:old"));
        assert!(hub.is_ambiguous("ws:new"));
        assert_eq!(
            hub.lookup("ws", "old").unwrap().osc_title.as_deref(),
            Some("Sibling")
        );
        let row = hub
            .snapshot_for_target("ws", "new", None, Some("%1"), Some("@1"))
            .0
            .unwrap();
        assert_eq!(row.tmux_window_name, "new");
        assert_eq!(row.osc_title.as_deref(), Some("Original"));
        assert!(row.program_status.is_some());
        fallback.retire();
        assert!(!hub.is_ambiguous("ws:new"));
    }

    #[tokio::test]
    async fn persisted_window_ids_require_the_same_tmux_server_generation() {
        let dir = tempfile::Builder::new()
            .prefix("atms")
            .tempdir_in("/tmp")
            .unwrap();
        let engine = Arc::new(core_engine::TmuxEngine::with_socket_dir(dir.path().into()));
        if !core_engine::TmuxEngine::check_installed() {
            return;
        }
        struct Server<'a>(&'a core_engine::TmuxEngine);
        impl Drop for Server<'_> {
            fn drop(&mut self) {
                let _ = self.0.run_tmux_pub(&["kill-server"]);
            }
        }
        let _server = Server(&engine);
        let master = engine.get_session_name("ws");
        let start = || {
            engine
                .run_tmux_pub(&[
                    "new-session",
                    "-d",
                    "-P",
                    "-F",
                    "#{window_id}",
                    "-s",
                    &master,
                    "sleep",
                    "30",
                ])
                .unwrap()
        };
        let path = dir.path().join("titles.json");
        let id = start();
        let generation = engine.server_generation().unwrap();
        let hub = TitleHub::start(path.clone());
        assert!(hub.verify_server_generation(Some(&generation), || engine.server_generation()));
        let physical = TitleIdentity {
            tmux_window_id: Some(id.clone()),
            server_generation: Some(generation.clone()),
            ..identity()
        };
        let mut watcher = hub.begin_stream(physical.clone(), "%0");
        watcher.observe(b"\x1b]2;First server\x07\x1b]7501;state=working:app=pi\x07");
        hub.begin_stream(
            TitleIdentity {
                tmux_window_name: "legacy".into(),
                ..identity()
            },
            "legacy",
        )
        .observe(b"\x1b]2;Legacy title\x07");
        persist_records(&hub.inner);
        let cold = TitleHub::for_tmux(path.clone(), &engine);
        let row = cold
            .snapshot_for_target("ws", "3", None, None, Some(&id))
            .0
            .unwrap();
        assert_eq!(row.osc_title.as_deref(), Some("First server"));
        assert!(row.program_status.is_none());
        let replay = super::super::TerminalService {
            titles: cold.clone(),
            ..super::super::TerminalService::with_tmux_engine(engine.clone())
        };
        let inventory = super::super::TerminalService {
            titles: TitleHub::for_tmux(path.clone(), &engine),
            ..super::super::TerminalService::with_tmux_engine(engine.clone())
        };
        engine.run_tmux_pub(&["kill-server"]).unwrap();
        assert_eq!(start(), id);
        assert!(replay
            .list_terminal_titles()
            .iter()
            .all(|title| title.tmux_window_id.is_none()));
        let candidates = inventory.workspace_candidates("ws").await;
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].title.is_none());
        let next = engine.server_generation().unwrap();
        assert_ne!(next, generation);
        let cold = TitleHub::for_tmux(path.clone(), &engine);
        assert!(cold
            .snapshot_for_target("ws", "3", None, None, Some(&id))
            .0
            .is_none());
        assert_eq!(
            cold.lookup("ws", "legacy").unwrap().osc_title.as_deref(),
            Some("Legacy title")
        );
        assert!(hub.verify_server_generation(Some(&next), || engine.server_generation()));
        watcher.observe(b"\x1b]2;Stale observer\x07");
        assert!(hub
            .snapshot_for_target("ws", "3", None, None, Some(&id))
            .0
            .is_none());
        engine
            .run_tmux_pub(&["rename-window", "-t", &id, "second-window"])
            .unwrap();
        let window = engine.list_windows(&master).unwrap().remove(0);
        let current = TitleIdentity {
            tmux_window_name: window.name,
            tmux_window_index: Some(window.index),
            session_id: "second-client".into(),
            server_generation: Some(next),
            ..physical.clone()
        };
        let mut replacement = hub.begin_stream(current.clone(), "%0");
        replacement.observe(b"\x1b]2;Second server\x07\x1b]7501;state=working:app=codex\x07");
        let attached = super::super::TerminalService {
            titles: hub.clone(),
            ..super::super::TerminalService::with_tmux_engine(engine.clone())
        };
        let observers = super::super::mouse_mode_watch::MouseModeWatchRegistry::new(hub.clone());
        observers
            .ensure_for_pane(engine.clone(), &master, window.index, "%0".into(), current)
            .unwrap();
        // A first-server attach resumes after the second server already owns @0.
        assert!(!hub.verify_server_generation(Some(&generation), || engine.server_generation()));
        assert!(observers
            .ensure_for_pane(
                engine.clone(),
                &master,
                window.index,
                "%0".into(),
                physical.clone()
            )
            .is_err());
        assert!(hub.reattach_title(&physical, "%0", true, "stale").is_none());
        let (output, _rx) = tokio::sync::mpsc::unbounded_channel();
        assert!(attached
            .observe_terminal_output(output, physical, Some("%0"))
            .is_err());
        let replacement = hub
            .snapshot_for_target("ws", "second-window", None, Some("%0"), Some(&id))
            .0
            .unwrap();
        assert_eq!(replacement.tmux_window_name, "second-window");
        assert_eq!(replacement.session_id, "second-client");
        assert_eq!(replacement.osc_title.as_deref(), Some("Second server"));
        assert_eq!(
            replacement.program_status.unwrap().app.as_deref(),
            Some("codex")
        );
        // Pre-generation files retain unaddressed rows only.
        let mut file: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        file.as_object_mut().unwrap().remove("server_generation");
        fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
        assert!(TitleHub::for_tmux(path, &engine)
            .lookup("ws", "legacy")
            .is_some());
    }

    #[test]
    fn indexed_candidates_only_restore_their_own_window_with_a_duplicate_name() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let active = TitleIdentity {
            tmux_window_name: "review".into(),
            ..identity()
        };
        let mut reporter = hub.begin_stream(active, "%3");
        reporter.observe(b"\x1b]2;Topic\x07\x1b]7501;state=working:app=pi\x07");
        let (owner, revision) = hub.snapshot("ws", "review", Some(3));
        let owner = owner.unwrap();
        assert_eq!(owner.osc_title.as_deref(), Some("Topic"));
        assert_eq!(
            owner.program_status.as_ref().unwrap().app.as_deref(),
            Some("pi")
        );
        // Advance the host watermark independently of either same-name window.
        let legacy = TitleIdentity {
            tmux_window_name: "legacy".into(),
            tmux_window_index: None,
            ..identity()
        };
        hub.begin_stream(legacy, "%5")
            .observe(b"\x1b]2;Legacy topic\x07");
        let (unknown_index, watermark) = hub.snapshot("ws", "legacy", Some(5));
        assert!(watermark > revision);
        assert_eq!(
            unknown_index.unwrap().osc_title.as_deref(),
            Some("Legacy topic")
        );
        assert_eq!(hub.snapshot("ws", "review", Some(4)), (None, watermark));
        assert_eq!(
            hub.snapshot("ws", "review", Some(3)),
            (Some(owner.clone()), revision)
        );
        assert_eq!(
            hub.snapshot_for_target("ws", "review", Some(3), Some("%99"), None),
            (None, watermark)
        );
        // The original index may be stale after a move. The physical attachment still owns this observation.
        assert_eq!(
            hub.snapshot_for_target("ws", "review", Some(4), Some("%3"), None),
            (Some(owner.clone()), revision)
        );
        assert_eq!(hub.snapshot("ws", "review", None), (Some(owner), revision));
    }

    #[test]
    fn pane_snapshots_and_broadcasts_order_replay_moves_clears_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("titles.json");
        let hub = TitleHub::start(path.clone());
        let mut live = hub.subscribe();
        let (_, initial) = hub.snapshot("ws", "3", None);
        let mut stream = hub.begin_stream(identity(), "%1");
        stream.observe(b"\x1b]7501;state=working:app=pi\x07");
        let first = live.try_recv().unwrap();
        assert!(first.revision > initial);
        assert_eq!(
            hub.snapshot("ws", "3", None),
            (Some(first.clone()), first.revision)
        );
        stream.observe(b"\x1b]7501;state=working:app=pi\x07");
        assert!(live.try_recv().is_err());
        stream.rebind(TitleIdentity {
            tmux_window_name: "new".into(),
            ..identity()
        });
        let cleared = live.try_recv().unwrap();
        let moved = live.try_recv().unwrap();
        assert!(first.revision < cleared.revision && cleared.revision < moved.revision);
        assert_eq!(cleared.tmux_window_name, "3");
        assert_eq!(cleared.program_status, None);
        assert_eq!(hub.snapshot("ws", "3", None), (None, moved.revision));
        assert_eq!(
            hub.snapshot("ws", "new", None),
            (Some(moved.clone()), moved.revision)
        );
        let restarted = TitleHub::start(path);
        let (restored, revision) = restarted.snapshot("ws", "new", None);
        assert!(revision > moved.revision);
        assert_eq!(restored.unwrap().program_status, None);
        stream.retire();
        let removed = live.try_recv().unwrap();
        assert!(removed.revision > moved.revision);
        assert_eq!(hub.snapshot("ws", "new", None), (None, removed.revision));
        assert!(hub.list().is_empty());
    }

    #[tokio::test]
    async fn anonymous_agent_rebind_restores_identity_and_follows_the_physical_pane_lifetime() {
        use crate::service::agent_status::{AgentOccupancy, AgentStatusService};
        use crate::service::terminal::TerminalService;

        for launch in [
            b"\x1b]7501;state=working:app=pi\x07".as_slice(),
            b"\x1b]9999;CMD_START:/usr/bin/pi\x07\x1b]7501;state=working\x07",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let hub = TitleHub::start(dir.path().join("titles.json"));
            let terminal = Arc::new(TerminalService {
                titles: hub.clone(),
                ..TerminalService::new()
            });
            let subscribe = || {
                let service = Arc::new(AgentStatusService::new());
                service.observe_terminal_programs(terminal.clone());
                service
            };
            let service = subscribe();
            let mut stream = hub.begin_stream(identity(), "%2");
            stream.observe(launch);
            stream.observe(b"\x1b]7501;state=done\x07");
            tokio::task::yield_now().await;
            assert_eq!(
                service.get_all_sessions()[0].provider_id.as_deref(),
                Some("pi")
            );
            service.clear_attention_for_pane("ws:3");

            let moved = TitleIdentity {
                tmux_window_name: "renamed".into(),
                ..identity()
            };
            stream.rebind(moved.clone());
            tokio::task::yield_now().await;
            let fresh = subscribe();
            for status in [&service, &fresh] {
                let sessions = status.get_all_sessions();
                assert_eq!(sessions.len(), 1);
                assert_eq!(sessions[0].session_id, "ws:renamed");
                assert_eq!(sessions[0].provider_id.as_deref(), Some("pi"));
                assert_eq!(sessions[0].program_status.as_ref().unwrap().app, None);
                assert!(status.get_all_attention().is_empty());
            }
            let wire = serde_json::to_value(hub.lookup("ws", "renamed").unwrap()).unwrap();
            assert!(wire["program_status"]["app"].is_null());
            assert!(wire.get("program_identity").is_none());

            stream.observe(b"\x1b]7501;state=working\x07");
            tokio::task::yield_now().await;
            assert_eq!(fresh.get_all_sessions()[0].state, AgentOccupancy::Running);
            // A different named reporter replaces both the old app and shell evidence.
            stream.observe(b"\x1b]7501;state=working:app=cargo\x07\x1b]7501;state=idle\x07");
            tokio::task::yield_now().await;
            assert!(service.get_all_sessions().is_empty());
            assert!(subscribe().get_all_sessions().is_empty());

            stream.observe(b"\x1b]7501;state=working:app=pi\x07");
            // A generic launcher with a branded argument does not identify the new command.
            stream.observe(b"\x1b]9999;CMD_START:node /tmp/pi\x07\x1b]7501;state=idle\x07");
            tokio::task::yield_now().await;
            assert!(fresh.get_all_sessions().is_empty());

            stream.observe(b"\x1b]7501;state=working:app=pi\x07");
            let mut replacement = hub.begin_stream(moved, "%3");
            replacement.observe(b"\x1b]7501;state=working\x07");
            tokio::task::yield_now().await;
            assert!(service.get_all_sessions().is_empty());
            assert!(subscribe().get_all_sessions().is_empty());
        }
    }

    #[test]
    fn oversized_report_is_discarded_without_truncating_or_losing_next_title() {
        let mut scanner = OscScanner::default();
        for (terminator, limit) in [("\x07", 4088), ("\x1b\\", 4087)] {
            let mut body = String::from("state=working:future=");
            body.push_str(&"A".repeat(limit - body.len()));
            assert!(matches!(
                scanner
                    .push(format!("\x1b]7501;{body}{terminator}").as_bytes())
                    .as_slice(),
                [OscHit::Program(_)]
            ));
            assert!(
                matches!(scanner.push(format!("\x1b]7501;{body}x{terminator}\x1b]0;Next\x07").as_bytes()).as_slice(), [OscHit::WindowTitle(title)] if title == "Next")
            );
        }
    }

    #[test]
    fn opaque_and_cancelled_controls_cannot_change_the_pane_report() {
        let mut scanner = OscScanner::default();
        for kind in ['P', '_', 'X', '^'] {
            let wrapped = format!("\x1b{kind}payload\x1b]7501;state=done\x07\x1bc\x1b\\");
            assert!(scanner.push(wrapped.as_bytes()).is_empty());
        }
        assert!(scanner
            .push(b"\x1b]7501;state=working\x18:app=pi\x07")
            .is_empty());
        assert!(matches!(
            scanner.push(b"\x1b]7501;state=done\x07").as_slice(),
            [OscHit::Program(_)]
        ));
    }
    #[test]
    fn pi_named_session_title_excludes_brand_and_cwd() {
        assert_eq!(
            extract_stable_topic("π - OSC - replay check - myrepo").as_deref(),
            Some("OSC - replay check")
        );
    }

    #[test]
    fn grok_topic_survives_activity_osc() {
        let mut current = TerminalTitleUpdate {
            revision: 0,
            workspace_id: "ws".into(),
            tmux_window_name: "3".into(),
            tmux_window_index: Some(3),
            tmux_window_id: None,
            session_id: "sess".into(),
            osc_title: None,
            dynamic_title: None,
            session_title: None,
            program_status: None,
            program_identity: None,
        };
        current = reduce_title(
            current,
            &identity(),
            OscHit::WindowTitle("Greeting and asking who Grok is - grok".into()),
        );
        assert_eq!(
            current.session_title.as_deref(),
            Some("Greeting and asking who Grok is")
        );
        current = reduce_title(
            current,
            &identity(),
            OscHit::WindowTitle("Responding - grok".into()),
        );
        assert_eq!(
            current.session_title.as_deref(),
            Some("Greeting and asking who Grok is")
        );
    }

    #[test]
    fn shell_cmd_end_clears_topic_and_reattach_keeps_it() {
        let mut current = reduce_title(
            TerminalTitleUpdate {
                revision: 0,
                workspace_id: "ws".into(),
                tmux_window_name: "3".into(),
                tmux_window_index: None,
                tmux_window_id: None,
                session_id: "sess".into(),
                osc_title: None,
                dynamic_title: None,
                session_title: None,
                program_status: None,
                program_identity: None,
            },
            &identity(),
            OscHit::WindowTitle("debugging auth".into()),
        );
        current = reduce_title(
            current,
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Reattach,
                start: false,
                payload: "/Users/me/proj/app".into(),
            },
        );
        assert_eq!(current.session_title.as_deref(), Some("debugging auth"));
        assert_eq!(current.dynamic_title.as_deref(), Some(".../proj/app"));

        current = reduce_title(
            current,
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Shell,
                start: false,
                payload: "/Users/me/proj/app".into(),
            },
        );
        assert_eq!(current.session_title, None);
        assert_eq!(current.dynamic_title.as_deref(), Some(".../proj/app"));
        assert_eq!(current.osc_title, None);
    }

    #[test]
    fn shell_command_switch_clears_topic_and_reattach_keeps_it() {
        let mut current = reduce_title(
            TerminalTitleUpdate {
                revision: 0,
                workspace_id: "ws".into(),
                tmux_window_name: "3".into(),
                tmux_window_index: None,
                tmux_window_id: None,
                session_id: "sess".into(),
                osc_title: None,
                dynamic_title: None,
                session_title: None,
                program_status: None,
                program_identity: None,
            },
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Shell,
                start: true,
                payload: "grok --always-approve".into(),
            },
        );
        current = reduce_title(
            current,
            &identity(),
            OscHit::WindowTitle("Introduce and overview the project - grok".into()),
        );
        assert_eq!(
            current.session_title.as_deref(),
            Some("Introduce and overview the project")
        );

        current = reduce_title(
            current,
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Shell,
                start: true,
                payload: "grok".into(),
            },
        );
        assert_eq!(
            current.session_title.as_deref(),
            Some("Introduce and overview the project")
        );

        current = reduce_title(
            current,
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Reattach,
                start: true,
                payload: "vim".into(),
            },
        );
        assert_eq!(
            current.session_title.as_deref(),
            Some("Introduce and overview the project")
        );
        assert_eq!(current.dynamic_title.as_deref(), Some("vim"));

        current = reduce_title(
            current,
            &identity(),
            OscHit::Shim {
                kind: ShimKind::Shell,
                start: true,
                payload: "ls".into(),
            },
        );
        assert_eq!(current.session_title, None);
        assert_eq!(current.osc_title, None);
        assert_eq!(current.dynamic_title.as_deref(), Some("ls"));
    }

    #[test]
    fn scanner_joins_split_shim_osc() {
        let mut scanner = OscScanner::default();
        assert!(scanner.push(b"\x1b]9999;CMD_STA").is_empty());
        let hits = scanner.push(b"RT:git status\x07");
        match hits.as_slice() {
            [OscHit::Shim {
                start: true,
                payload,
                ..
            }] => assert_eq!(payload, "git status"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn command_name_keeps_git_subcommand() {
        assert_eq!(
            extract_command_name("sudo git status --short"),
            "git status"
        );
        assert_eq!(shorten_path("/a/b"), "/a/b");
    }

    #[test]
    fn quoted_environment_assignments_are_not_a_launcher() {
        assert_eq!(
            extract_command_name(
                r#"env A= OPENCODE_CONFIG_CONTENT='{"permission": {"bash": "ask"}}' opencode -m example"#
            ),
            "opencode"
        );
        assert_eq!(extract_command_name("ONLY='a b'"), "");
        assert_eq!(
            extract_command_name("sudo command env LABEL='two words' cursor-agent 'unfinished"),
            "cursor-agent"
        );
        assert_eq!(extract_command_name(r#"env TEST="unterminated value"#), "");
    }

    #[test]
    fn reattach_replays_the_shell_launcher_and_preserves_the_native_topic_for_its_pane() {
        let dir = tempfile::tempdir().unwrap();
        let hub = TitleHub::start(dir.path().join("titles.json"));
        let id = identity();
        let mut stream = hub.begin_stream(id.clone(), "%1");
        for (launcher, runtime) in [("gemini", "node"), ("hermes", "python3")] {
            stream.observe(
                format!("\x1b]9999;CMD_START:{launcher} --help\x07\x1b]2;Review; notes\x07")
                    .as_bytes(),
            );
            let hint = hub.reattach_title(&id, "%1", true, runtime).unwrap();
            assert_eq!(
                hint,
                format!("\x1b]9998;CMD_START:{launcher}\x07").as_bytes()
            );
            let record = hub.lookup("ws", "3").unwrap();
            assert_eq!(record.dynamic_title.as_deref(), Some(launcher));
            assert_eq!(record.osc_title.as_deref(), Some("Review; notes"));
            assert_eq!(record.session_title, record.osc_title);
        }
        stream.observe(b"\x1b]0;3\x07");
        assert_eq!(
            hub.lookup("ws", "3").unwrap().session_title.as_deref(),
            Some("3")
        );
        stream.observe(b"\x1b]9999;CMD_END:/tmp\x07");
        assert_eq!(
            hub.reattach_title(&id, "%1", false, "/tmp").unwrap(),
            b"\x1b]9998;CMD_END:/tmp\x07"
        );
        assert_eq!(hub.lookup("ws", "3").unwrap().osc_title, None);
        stream.observe(b"\x1b]9999;CMD_START:cursor-agent\x07");
        let _replacement = hub.begin_stream(id.clone(), "%2");
        assert!(hub.reattach_title(&id, "%1", true, "node").is_none());
        assert!(hub.reattach_title(&id, "%2", true, "3").is_none());
        assert_eq!(
            hub.reattach_title(&id, "%2", true, "vim").unwrap(),
            b"\x1b]9998;CMD_START:vim\x07"
        );
    }
}
