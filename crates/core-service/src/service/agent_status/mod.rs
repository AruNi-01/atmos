//! Agent Status kernel: occupancy of an agent on a surface.
//!
//! Hooks and the Agent Chat host are adapters. This module owns the live
//! occupancy store, attention latches, grouping, occupancy policy, and
//! notify intents (permission / task-complete) consumed by NotificationService.

mod activity;
mod activity_store;
mod attention;
mod attention_summary;
mod attention_summary_generate;
mod catalog;
mod child_lifecycle;
mod cursor_shell;
mod program_status;
mod session_agent;
mod workspace_agent_group;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use super::notification::NotificationService;

pub(crate) use activity::CHILD_STOP_TITLE;
pub use activity::{
    AgentActivity, AgentChildActivity, AgentLiveKind, AgentPendingPermission, AgentTodoItem,
    AgentToolLine, AgentTurn,
};
pub use attention::{AgentAttentionLatch, AgentAttentionReason};
pub use attention_summary::{
    AgentAttentionSummary, AttentionSummaryPayload, AttentionSummarySettings,
    AttentionSummaryStatus,
};
pub use attention_summary_generate::generate_attention_summary;
pub(crate) use cursor_shell::{CursorShellTools, CursorShellWatch};
pub use session_agent::{
    page_agent_sessions, AgentSessionChatRef, AgentSessionListFilter, AgentSessionLiveSet,
    AgentSessionStatusSnapshot, AGENT_SESSION_PAGE_LIMIT,
};
pub use workspace_agent_group::{
    resolve_workspace_agent_group_key, WorkspaceAgentGroupKey, WorkspaceAgentGroupSnapshot,
};

/// How long late mid-turn progress events are ignored after a terminal idle /
/// forced idle transition. Prevents a delayed PostToolUse from resurrecting a
/// spinner after the user interrupted or the agent already stopped.
const RUNNING_SUPPRESS_AFTER_IDLE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOccupancy {
    Idle,
    Running,
    PermissionRequest,
}

impl std::fmt::Display for AgentOccupancy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Idle => write!(f, "idle"),
            Self::Running => write!(f, "running"),
            Self::PermissionRequest => write!(f, "permission_request"),
        }
    }
}

/// Classifies a state write so the service can apply suppress / re-entry rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccupancyUpdateKind {
    /// Session start or a fresh user prompt. Always applied; clears suppress.
    NewTurn,
    /// Mid-turn progress (tools, streaming). Suppressed after recent idle.
    Progress,
    /// Permission / interactive wait.
    Permission,
    /// Agent reported turn/session finished (Stop, SessionEnd, AgentEnd, …).
    TerminalIdle,
    /// The same reporting program explicitly transitioned into Done.
    ProgramDone,
    /// A terminal hook confirmed a successfully completed turn.
    CompletedTurn,
    /// Manual force, interrupt inference, stale TTL, or pane teardown.
    ForcedIdle,
    /// Settle Idle after child-only work without a new task-complete notify
    /// (lead already completed; children briefly revived the pane).
    QuietIdle,
}

/// Occupancy transitions that should ping the user.
/// Shared by sticky attention latches and NotificationService.
pub(crate) fn agent_notify_intent(
    previous_state: Option<AgentOccupancy>,
    state: AgentOccupancy,
    kind: OccupancyUpdateKind,
) -> Option<AgentAttentionReason> {
    if matches!(
        kind,
        OccupancyUpdateKind::QuietIdle | OccupancyUpdateKind::ForcedIdle
    ) {
        return None;
    }
    if state == AgentOccupancy::PermissionRequest
        && previous_state != Some(AgentOccupancy::PermissionRequest)
    {
        return Some(AgentAttentionReason::PermissionRequest);
    }
    if state == AgentOccupancy::Idle
        && (kind == OccupancyUpdateKind::ProgramDone
            || matches!(
                previous_state,
                Some(AgentOccupancy::Running | AgentOccupancy::PermissionRequest)
            ))
    {
        return Some(AgentAttentionReason::TaskComplete);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentSurface {
    #[default]
    Terminal,
    Chat,
}

impl AgentSurface {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Chat => "chat",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentToolType {
    ClaudeCode,
    Codex,
    Cursor,
    Gemini,
    Antigravity,
    FactoryDroid,
    Kiro,
    Opencode,
    Devin,
    Kilocode,
    Ampcode,
    Pi,
    Hermes,
    GrokBuild,
    /// Unknown ACP / generic provider.
    Agent,
}

impl std::fmt::Display for AgentToolType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClaudeCode => write!(f, "claude-code"),
            Self::Codex => write!(f, "codex"),
            Self::Cursor => write!(f, "cursor"),
            Self::Gemini => write!(f, "gemini"),
            Self::Antigravity => write!(f, "antigravity"),
            Self::FactoryDroid => write!(f, "factory-droid"),
            Self::Kiro => write!(f, "kiro"),
            Self::Devin => write!(f, "devin"),
            Self::Kilocode => write!(f, "kilocode"),
            Self::Opencode => write!(f, "opencode"),
            Self::Ampcode => write!(f, "ampcode"),
            Self::Pi => write!(f, "pi"),
            Self::Hermes => write!(f, "hermes"),
            Self::GrokBuild => write!(f, "grok-build"),
            Self::Agent => write!(f, "agent"),
        }
    }
}

/// Context injected by Atmos tmux environment variables, carried via HTTP headers.
/// `context_id` is the effective context: workspace GUID when inside a workspace,
/// or project GUID when developing on main/local project.
#[derive(Debug, Clone, Default)]
pub struct AgentStatusContext {
    pub context_id: Option<String>,
    pub pane_id: Option<String>,
    pub terminal_kind: Option<String>,
    pub side_chat_id: Option<String>,
    pub source_pane_id: Option<String>,
    pub hook_version: Option<u32>,
    pub surface: AgentSurface,
    pub surface_id: Option<String>,
    pub space_id: Option<String>,
    pub provider_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentStatusRecord {
    pub session_id: String,
    pub tool: AgentToolType,
    pub state: AgentOccupancy,
    pub timestamp: String,
    pub project_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side_chat_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_pane_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_version: Option<u32>,
    #[serde(default)]
    pub surface: AgentSurface,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// A hook confirmed completion of the current terminal turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hook_completed: bool,
    /// Authoritative pane report while a registered terminal agent owns the pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<super::terminal::TerminalProgramStatus>,
    /// The program cleared its record while an actual hook approval was still open.
    /// Release this temporary row when the last waiter resolves or expires.
    #[serde(skip)]
    pub(super) held_for_hook_wait: bool,
    /// Latest hook occupancy while an independently actionable request has priority.
    #[serde(skip)]
    pub(super) underlying_hook_state: Option<AgentOccupancy>,
    #[serde(skip)]
    pub(crate) cursor_shell: Option<CursorShellWatch>,
}

/// The live event carries the same fields as the initial snapshot.
pub type AgentStatusUpdate = AgentStatusRecord;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentStatusEvent {
    StateChanged(AgentStatusUpdate),
    SessionsCleared { session_ids: Vec<String> },
    ActivityUpdated(Box<AgentActivity>),
    ActivityCleared { session_ids: Vec<String> },
    AttentionRaised(AgentAttentionLatch),
    AttentionCleared { stable_pane_ids: Vec<String> },
    AttentionSummaryUpdated(AgentAttentionSummary),
    AttentionSummaryCleared { stable_pane_ids: Vec<String> },
}

/// Snapshot of a lead TerminalIdle that arrived while child agents were still
/// active. Flushed when the last child stops so task-complete fires once.
#[derive(Debug, Clone)]
pub(super) struct PendingTerminalIdle {
    tool: AgentToolType,
    project_path: Option<String>,
    ctx: AgentStatusContext,
    kind: OccupancyUpdateKind,
}

use super::agent_chat::AgentChatMeta;
use agent::{AgentEvent, TurnStop};

pub fn chat_status_session_id(chat_id: &str) -> String {
    format!("chat:{chat_id}")
}

pub fn parse_chat_status_session_id(session_id: &str) -> Option<&str> {
    session_id.strip_prefix("chat:")
}

pub fn provider_to_tool(provider_id: &str) -> AgentToolType {
    let id = provider_id.trim().to_ascii_lowercase();
    match id.as_str() {
        "claude" | "claude-code" | "claude_code" | "claude-acp" | "claude-code-acp"
        | "claude-agent-acp" => AgentToolType::ClaudeCode,
        "codex" | "codex-acp" => AgentToolType::Codex,
        "cursor" | "cursor-agent" => AgentToolType::Cursor,
        "gemini" | "gemini-cli" | "gemini_cli" => AgentToolType::Gemini,
        "antigravity" | "antigravity-acp" | "antigravity-cli" | "agy" => AgentToolType::Antigravity,
        "droid" | "factory-droid" | "factory_droid" => AgentToolType::FactoryDroid,
        "kiro" | "kiro-cli" | "kiro-cli-chat" => AgentToolType::Kiro,
        "devin" | "devin-acp" => AgentToolType::Devin,
        "kilo" | "kilocode" | "kilo-code" => AgentToolType::Kilocode,
        "opencode" => AgentToolType::Opencode,
        "amp" | "amp-acp" | "ampcode" => AgentToolType::Ampcode,
        "pi" | "pi-acp" => AgentToolType::Pi,
        "hermes" | "hermes-acp" | "hermes-agent" => AgentToolType::Hermes,
        "grok" | "grok-build" => AgentToolType::GrokBuild,
        _ => AgentToolType::Agent,
    }
}

/// Provider id used by Agent Sessions (`{provider}:{native_id}`).
/// Agents without a session source return `None`.
pub fn host_session_provider(tool: AgentToolType) -> Option<&'static str> {
    match tool {
        AgentToolType::ClaudeCode => Some("claude"),
        AgentToolType::Codex => Some("codex"),
        AgentToolType::Cursor => Some("cursor"),
        AgentToolType::Opencode => Some("opencode"),
        AgentToolType::Pi => Some("pi"),
        AgentToolType::GrokBuild => Some("grok"),
        AgentToolType::Gemini
        | AgentToolType::Antigravity
        | AgentToolType::Devin
        | AgentToolType::Kilocode
        | AgentToolType::FactoryDroid
        | AgentToolType::Kiro
        | AgentToolType::Ampcode
        | AgentToolType::Hermes
        | AgentToolType::Agent => None,
    }
}

fn host_event_to_status(event: &AgentEvent) -> Option<(AgentOccupancy, OccupancyUpdateKind)> {
    match event {
        AgentEvent::TurnStarted { .. } | AgentEvent::UserMessage { .. } => {
            Some((AgentOccupancy::Running, OccupancyUpdateKind::NewTurn))
        }
        AgentEvent::ToolCallStarted { .. } | AgentEvent::TextChunk { .. } => {
            Some((AgentOccupancy::Running, OccupancyUpdateKind::Progress))
        }
        AgentEvent::PermissionRequested { .. } => Some((
            AgentOccupancy::PermissionRequest,
            OccupancyUpdateKind::Permission,
        )),
        // Chat applies this as soon as the user clicks Allow. Terminal never
        // sees a click, so it stays on PermissionRequest until the next tool.
        AgentEvent::PermissionResolved { .. } => {
            Some((AgentOccupancy::Running, OccupancyUpdateKind::Progress))
        }
        AgentEvent::TurnCanceled { .. } => {
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::ForcedIdle))
        }
        AgentEvent::TurnCompleted { stop, .. } => Some((
            AgentOccupancy::Idle,
            if *stop == TurnStop::Canceled {
                OccupancyUpdateKind::ForcedIdle
            } else {
                OccupancyUpdateKind::TerminalIdle
            },
        )),
        AgentEvent::TurnFailed { .. } => {
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::TerminalIdle))
        }
        AgentEvent::SessionClosed => Some((AgentOccupancy::Idle, OccupancyUpdateKind::ForcedIdle)),
        AgentEvent::GrokGoalUpdated { goal: Some(_) }
        | AgentEvent::GrokWorkflowUpdated { workflow: Some(_) } => {
            Some((AgentOccupancy::Running, OccupancyUpdateKind::Progress))
        }
        _ => None,
    }
}

pub fn apply_host_event(service: &AgentStatusService, meta: &AgentChatMeta, event: &AgentEvent) {
    let session_id = chat_status_session_id(&meta.id);
    // Use the chat session id as the stable pane key so attention / focus ack
    // share one identity with the web `chat:{id}` surface.
    let ctx = AgentStatusContext {
        context_id: meta
            .workspace_id
            .clone()
            .or_else(|| meta.project_id.clone()),
        pane_id: Some(session_id.clone()),
        terminal_kind: None,
        side_chat_id: None,
        source_pane_id: None,
        hook_version: None,
        surface: AgentSurface::Chat,
        surface_id: Some(meta.id.clone()),
        space_id: meta.space_id.clone(),
        provider_id: Some(meta.provider_id.clone()),
    };
    let tool = provider_to_tool(&meta.provider_id);
    if let Some((state, kind)) = host_event_to_status(event) {
        service.update_state(&session_id, tool, state, Some(meta.cwd.clone()), &ctx, kind);
    }
    // Tool complete / plan / child events may not change occupancy but still
    // fold Observer turns. Occupancy writes run first so the session row exists.
    service.observe_host(&session_id, tool, event, &ctx);
}

pub struct AgentStatusService {
    pub(crate) sessions: RwLock<HashMap<String, AgentStatusRecord>>,
    /// Current reporting programs which do not identify any registered Agent.
    non_agent_programs: RwLock<HashSet<String>>,
    /// Last ownership change for panes with a queued pre-collision OSC update.
    hook_ownership_revisions: Mutex<HashMap<String, u64>>,
    /// Observer turn history. Outlives idle session-row sweep.
    activity: RwLock<HashMap<String, AgentActivity>>,
    /// Sticky attention latches keyed by stable pane id (`{context}:{tmux_window}`).
    /// Independent of idle session rows so refresh still shows need-attention.
    attention: RwLock<HashMap<String, AgentAttentionLatch>>,
    /// Unattended task-complete auto-summaries keyed by stable pane id.
    summaries: RwLock<HashMap<String, AgentAttentionSummary>>,
    /// Monotonic token for in-flight summary generations.
    summary_generation: RwLock<u64>,
    /// After terminal/forced idle, ignore Progress→Running until this time.
    suppress_running_until: RwLock<HashMap<String, DateTime<Utc>>>,
    /// Lead session → active child agent ids (Task / SubagentStart roster).
    active_children: RwLock<HashMap<String, HashSet<String>>>,
    /// Lead TerminalIdle deferred until `active_children` drains.
    pending_terminal_idle: RwLock<HashMap<String, PendingTerminalIdle>>,
    /// Sessions closed via ForcedIdle / SessionEnd / interrupt. Blocks late
    /// SubagentStart from recreating Running until the next NewTurn.
    force_closed_sessions: RwLock<HashSet<String>>,
    notification_service: RwLock<Option<Arc<NotificationService>>>,
    event_tx: broadcast::Sender<AgentStatusEvent>,
    /// Known project root paths. Kept for diagnostics / future use but
    /// primary filtering is done at the hook level via ATMOS_MANAGED env var.
    known_project_paths: RwLock<HashSet<String>>,
    catalog: Option<catalog::CatalogBridge>,
    /// Last inbox bucket enqueued for a pane. Same-bucket progress does not write.
    inbox_buckets: RwLock<HashMap<String, workspace_agent_group::WorkspaceAgentGroupKey>>,
    /// Terminal permission payload waiting for the hook HTTP handler to arm a reply.
    hook_permission_stash: Mutex<HashMap<(String, String), StashedHookPermission>>,
    /// In-flight hook replies. The HTTP handler holds the receiver.
    hook_permission_tx: Mutex<HashMap<(String, String), ArmedHookPermission>>,
    /// Disk snapshot of Observer turns. Off until the API enables it.
    persist: std::sync::Arc<activity_store::PersistState>,
}

struct StashedHookPermission {
    session_id: String,
    pending: AgentPendingPermission,
    tool_input: serde_json::Value,
}

struct ArmedHookPermission {
    session_id: String,
    pending: AgentPendingPermission,
    tx: tokio::sync::oneshot::Sender<HookPermissionDecision>,
}

#[derive(Debug, Clone)]
pub struct HookPermissionDecision {
    pub allow: bool,
    pub answers: Option<serde_json::Value>,
}

pub struct HookPermissionWait {
    pub request_id: String,
    pub tool_input: serde_json::Value,
    pub rx: tokio::sync::oneshot::Receiver<HookPermissionDecision>,
    // The HTTP handler holds the request until the reply, timeout or cancellation.
    // Drop after rx so a closed receiver is visible to the service.
    _cleanup: HookWaitCleanup,
}

struct HookWaitCleanup {
    status: std::sync::Weak<AgentStatusService>,
    key: (String, String),
}

impl Drop for HookWaitCleanup {
    fn drop(&mut self) {
        let Some(service) = self.status.upgrade() else {
            return;
        };
        let removed = {
            let mut waits = service.hook_permission_tx.lock();
            if waits.get(&self.key).is_some_and(|wait| wait.tx.is_closed()) {
                waits.remove(&self.key)
            } else {
                None
            }
        };
        if let Some(removed) = removed {
            service.refresh_hook_permission(&removed.session_id);
            service.clear_activity_permission(&removed.session_id);
        }
    }
}

pub enum HookPermissionOpen {
    Wait(HookPermissionWait),
    /// The CLI should keep its own prompt. Body is written to the hook stdout.
    Immediate(serde_json::Value),
}

pub fn hook_permission_decision(option_id: &str) -> HookPermissionDecision {
    let id = option_id.trim();
    if let Some(rest) = id.strip_prefix("answers:") {
        let answers = serde_json::from_str(rest).unwrap_or(serde_json::Value::Null);
        return HookPermissionDecision {
            allow: true,
            answers: Some(answers),
        };
    }
    let lower = id.to_ascii_lowercase();
    let deny = lower.contains("reject")
        || lower.contains("deny")
        || lower.contains("skip")
        || lower.contains("cancel")
        || lower == "no";
    HookPermissionDecision {
        allow: !deny,
        answers: None,
    }
}

pub fn hook_permission_response(
    tool: AgentToolType,
    tool_input: &serde_json::Value,
    decision: &HookPermissionDecision,
) -> serde_json::Value {
    if matches!(tool, AgentToolType::Gemini | AgentToolType::Antigravity) {
        return serde_json::json!({
            "decision": if decision.allow { "allow" } else { "deny" }
        });
    }
    if decision.allow {
        let updated = claude_updated_input(tool_input, decision.answers.as_ref());
        serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": {
                    "behavior": "allow",
                    "updatedInput": updated
                }
            }
        })
    } else {
        serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": {
                    "behavior": "deny",
                    "message": "Denied",
                    "interrupt": false
                }
            }
        })
    }
}

fn claude_updated_input(
    tool_input: &serde_json::Value,
    answers: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut updated = if tool_input.is_object() {
        tool_input.clone()
    } else {
        serde_json::json!({})
    };
    let Some(answers) = answers else {
        return updated;
    };
    let questions = tool_input
        .get("questions")
        .and_then(|value| value.as_array())
        .cloned()
        .unwrap_or_default();
    let mut mapped = serde_json::Map::new();
    if let Some(given) = answers.as_object() {
        for (index, question) in questions.iter().enumerate() {
            let text = question
                .get("question")
                .or_else(|| question.get("prompt"))
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .trim();
            if text.is_empty() {
                continue;
            }
            let id = question
                .get("id")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let value = given
                .get(id)
                .or_else(|| given.get(text))
                .or_else(|| given.get(&index.to_string()))
                .cloned();
            if let Some(value) = value {
                mapped.insert(text.to_string(), value);
            }
        }
        if mapped.is_empty() {
            mapped = given.clone();
        }
    }
    if let Some(obj) = updated.as_object_mut() {
        if !questions.is_empty() {
            obj.insert("questions".to_string(), serde_json::Value::Array(questions));
        }
        obj.insert(
            "answers".to_string(),
            serde_json::Value::Object(mapped.clone()),
        );
        if mapped.len() == 1 {
            if let Some(value) = mapped.values().next() {
                if let Some(text) = value.as_str() {
                    obj.insert(
                        "answer".to_string(),
                        serde_json::Value::String(text.to_string()),
                    );
                }
            }
        }
    }
    updated
}

impl AgentStatusService {
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(256);
        Self {
            sessions: RwLock::new(HashMap::new()),
            non_agent_programs: RwLock::new(HashSet::new()),
            hook_ownership_revisions: Mutex::new(HashMap::new()),
            activity: RwLock::new(HashMap::new()),
            attention: RwLock::new(HashMap::new()),
            summaries: RwLock::new(HashMap::new()),
            summary_generation: RwLock::new(0),
            suppress_running_until: RwLock::new(HashMap::new()),
            active_children: RwLock::new(HashMap::new()),
            pending_terminal_idle: RwLock::new(HashMap::new()),
            force_closed_sessions: RwLock::new(HashSet::new()),
            notification_service: RwLock::new(None),
            event_tx,
            known_project_paths: RwLock::new(HashSet::new()),
            catalog: None,
            inbox_buckets: RwLock::new(HashMap::new()),
            hook_permission_stash: Mutex::new(HashMap::new()),
            hook_permission_tx: Mutex::new(HashMap::new()),
            persist: std::sync::Arc::new(activity_store::PersistState::new()),
        }
    }

    /// Load `~/.atmos/data/agent-observer/activity.json` and keep writing it.
    /// Tests leave this off so they do not touch the real home directory.
    pub fn enable_activity_persistence(self: &std::sync::Arc<Self>) {
        let Some(path) = activity_store::observer_activity_file() else {
            warn!("agent observer persistence skipped; no data directory");
            return;
        };
        self.enable_activity_persistence_at(path, false);
    }

    pub(crate) fn enable_activity_persistence_at(
        self: &std::sync::Arc<Self>,
        path: std::path::PathBuf,
        sync: bool,
    ) {
        if self
            .persist
            .enabled
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.persist
            .sync
            .store(sync, std::sync::atomic::Ordering::Relaxed);
        *self.persist.path.lock() = Some(path.clone());
        match activity_store::load_activity_file(&path) {
            Ok(records) => {
                let count = {
                    let mut map = self.activity.write();
                    if map.is_empty() {
                        for mut record in records {
                            activity_store::settle_restored(&mut record);
                            map.insert(record.session_id.clone(), record);
                        }
                        map.len()
                    } else {
                        0
                    }
                };
                if count > 0 {
                    info!(count, "restored agent observer activity");
                    activity_store::write_activity_snapshot(
                        &self.persist,
                        &self.activity_snapshot(),
                    );
                }
            }
            Err(error) => {
                warn!(
                    error = %error,
                    path = %path.display(),
                    "agent observer activity file ignored"
                );
            }
        }
        if !sync {
            activity_store::spawn_writer(std::sync::Arc::clone(&self.persist));
        }
    }

    pub(crate) fn stash_hook_permission(
        &self,
        session_id: &str,
        request: &agent::AgentPermissionRequest,
        tool_input: serde_json::Value,
    ) {
        self.hook_permission_stash.lock().insert(
            (session_id.to_owned(), request.request_id.clone()),
            StashedHookPermission {
                session_id: session_id.to_string(),
                pending: activity::pending_from_request(request),
                tool_input,
            },
        );
    }

    pub(crate) fn present_hook_permission(
        &self,
        session_id: &str,
        request: &agent::AgentPermissionRequest,
    ) {
        let now = Utc::now().to_rfc3339();
        let pending = activity::pending_from_request(request);
        let snapshot = {
            let mut map = self.activity.write();
            let Some(record) = map.get_mut(session_id) else {
                return;
            };
            record.pending_permission = Some(pending);
            record.live_kind = AgentLiveKind::Permission;
            record.last_event_at = now;
            record.clone()
        };
        let _ = self
            .event_tx
            .send(AgentStatusEvent::ActivityUpdated(Box::new(snapshot)));
        self.queue_activity_save();
    }

    pub(crate) fn open_permission_wait(
        self: &Arc<Self>,
        session_id: &str,
        request_id: &str,
    ) -> Option<HookPermissionWait> {
        let key = (session_id.to_owned(), request_id.to_owned());
        let stashed = self.hook_permission_stash.lock().remove(&key)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.hook_permission_tx.lock().insert(
            key.clone(),
            ArmedHookPermission {
                session_id: stashed.session_id.clone(),
                pending: stashed.pending,
                tx,
            },
        );
        self.refresh_hook_permission(&stashed.session_id);
        Some(HookPermissionWait {
            request_id: request_id.to_owned(),
            tool_input: stashed.tool_input,
            rx,
            _cleanup: HookWaitCleanup {
                status: Arc::downgrade(self),
                key,
            },
        })
    }

    pub fn respond_hook_permission(
        &self,
        session_id: &str,
        request_id: &str,
        option_id: &str,
    ) -> bool {
        if session_id.is_empty() && request_id.is_empty() {
            return false;
        }
        let decision = hook_permission_decision(option_id);
        let armed = {
            let mut waits = self.hook_permission_tx.lock();
            let mut matches = waits.keys().filter(|(pane, id)| {
                (session_id.is_empty() || pane == session_id)
                    && (request_id.is_empty() || id == request_id)
            });
            let Some(key) = matches.next().cloned() else {
                return false;
            };
            if matches.next().is_some() {
                return false;
            }
            waits.remove(&key)
        };
        let Some(armed) = armed else {
            return false;
        };
        let sent = armed.tx.send(decision).is_ok();
        self.refresh_hook_permission(&armed.session_id);
        if sent {
            self.clear_activity_permission(&armed.session_id);
        }
        sent
    }

    /// A native TUI can answer its own request before the Atmos HTTP wait returns.
    /// Close that receiver without sending a second decision to the CLI.
    pub(crate) fn finish_native_hook_wait(&self, session_id: &str, request_id: &str) {
        let key = (session_id.to_owned(), request_id.to_owned());
        self.hook_permission_stash.lock().remove(&key);
        let removed = self.hook_permission_tx.lock().remove(&key);
        if removed.is_some() {
            self.refresh_hook_permission(session_id);
            self.clear_activity_permission(session_id);
        }
    }

    fn pending_hook_permission(&self, session_id: &str) -> Option<AgentPendingPermission> {
        self.hook_permission_tx
            .lock()
            .values()
            .filter(|wait| wait.session_id == session_id && !wait.tx.is_closed())
            .min_by_key(|wait| &wait.pending.request_id)
            .map(|wait| wait.pending.clone())
    }

    pub(crate) fn clear_activity_permission(&self, session_id: &str) {
        // A parallel tool can still require an answer after another request resolves.
        let remaining = self.pending_hook_permission(session_id);
        let now = chrono::Utc::now().to_rfc3339();
        let snapshot = {
            let mut map = self.activity.write();
            let Some(activity) = map.get_mut(session_id) else {
                return;
            };
            if activity.pending_permission == remaining
                && (remaining.is_some() || activity.live_kind != AgentLiveKind::Permission)
            {
                return;
            }
            if remaining.is_some() {
                activity.live_kind = AgentLiveKind::Permission;
            } else if activity.live_kind == AgentLiveKind::Permission {
                activity.live_kind = if activity.last_state == AgentOccupancy::Idle {
                    AgentLiveKind::Idle
                } else {
                    AgentLiveKind::Working
                };
            }
            activity.pending_permission = remaining;
            activity.last_event_at = now;
            activity.clone()
        };
        let _ = self
            .event_tx
            .send(AgentStatusEvent::ActivityUpdated(Box::new(snapshot)));
        self.queue_activity_save();
    }

    pub fn set_notification_service(&self, service: Arc<NotificationService>) {
        *self.notification_service.write() = Some(service);
    }

    /// Test-only: drop a latch without clearing its summary (orphan simulation).
    #[cfg(test)]
    pub(crate) fn test_remove_attention_latch_only(&self, stable_pane_id: &str) {
        self.attention.write().remove(stable_pane_id);
    }

    /// Test-only: rewrite summary timestamps so stale pruning can be exercised.
    #[cfg(test)]
    pub(crate) fn test_set_summary_timestamps(
        &self,
        stable_pane_id: &str,
        started_at: String,
        completed_at: Option<String>,
    ) {
        if let Some(entry) = self.summaries.write().get_mut(stable_pane_id) {
            entry.started_at = started_at;
            entry.completed_at = completed_at;
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<AgentStatusEvent> {
        self.event_tx.subscribe()
    }

    /// Replace the set of known project root paths.
    /// Called on startup and whenever projects change.
    pub fn set_known_project_paths(&self, paths: Vec<String>) {
        let mut guard = self.known_project_paths.write();
        guard.clear();
        for p in paths {
            if !p.is_empty() {
                guard.insert(p);
            }
        }
        info!(
            "Agent hooks: known project paths updated ({} entries)",
            guard.len()
        );
    }

    pub fn get_all_sessions(&self) -> Vec<AgentStatusRecord> {
        self.sessions.read().values().cloned().collect()
    }

    pub fn remove_session(&self, session_id: &str) -> bool {
        self.remove_session_with_activity(session_id, true)
    }

    pub fn remove_session_keep_activity(&self, session_id: &str) -> bool {
        self.remove_session_with_activity(session_id, false)
    }

    fn remove_session_with_activity(&self, session_id: &str, drop_activity: bool) -> bool {
        let removed = self.sessions.write().remove(session_id).is_some();
        self.suppress_running_until.write().remove(session_id);
        self.force_closed_sessions.write().remove(session_id);
        self.clear_child_tracking(session_id);
        if removed {
            self.broadcast_sessions_cleared(vec![session_id.to_string()]);
            // Removing the session row drops the latch but keeps auto-summary
            // chrome — the pane may still exist, so the user can still read the
            // recap. Only explicit Dismiss / send / pane destroy drop it.
            self.clear_attention_matching_ids(&[session_id.to_string()]);
        }
        if drop_activity {
            self.drop_activity(&[session_id.to_string()]);
        }
        removed
    }

    /// Drop an activity row even when the coarse session is already gone
    /// (idle sweep / pane-focus dismiss). Returns true if a record was removed.
    pub fn drop_orphaned_activity(&self, session_id: &str) -> bool {
        let had = self.activity.read().contains_key(session_id);
        if had {
            self.drop_activity(&[session_id.to_string()]);
        }
        had
    }

    #[cfg(test)]
    pub(crate) fn test_backdate_session(&self, session_id: &str, timestamp: &str) {
        if let Some(session) = self.sessions.write().get_mut(session_id) {
            session.timestamp = timestamp.to_string();
        }
    }

    #[cfg(test)]
    pub(crate) fn test_backdate_activity(&self, session_id: &str, timestamp: &str) {
        if let Some(activity) = self.activity.write().get_mut(session_id) {
            activity.last_event_at = timestamp.to_string();
        }
    }

    /// Drop every session keyed by, or attributed to, a stable pane id
    /// (`{context}:{tmux_window_name}`). Used when a terminal pane is destroyed.
    pub fn clear_sessions_for_stable_pane(&self, stable_pane_id: &str) -> Vec<String> {
        if stable_pane_id.is_empty() {
            return Vec::new();
        }
        self.non_agent_programs.write().remove(stable_pane_id);
        let removed: Vec<String> = {
            let mut sessions = self.sessions.write();
            let to_remove: Vec<String> = sessions
                .iter()
                .filter(|(id, s)| {
                    *id == stable_pane_id
                        || s.pane_id.as_deref() == Some(stable_pane_id)
                        || s.source_pane_id.as_deref() == Some(stable_pane_id)
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in &to_remove {
                sessions.remove(id);
            }
            to_remove
        };
        {
            let mut suppress = self.suppress_running_until.write();
            for id in &removed {
                suppress.remove(id);
            }
        }
        for id in &removed {
            self.clear_child_tracking(id);
        }
        if !removed.is_empty() {
            info!(
                "Cleared {} agent hook session(s) for destroyed pane {}",
                removed.len(),
                stable_pane_id
            );
            self.broadcast_sessions_cleared(removed.clone());
        } else {
            self.broadcast_sessions_cleared(vec![stable_pane_id.to_string()]);
        }
        self.drop_activity(&removed);
        self.drop_activity_matching_pane(stable_pane_id);
        // Pane is gone — drop sticky attention and auto-summary for this pane
        // and session aliases.
        let mut attention_ids = removed.clone();
        attention_ids.push(stable_pane_id.to_string());
        self.clear_attention_and_summaries_matching_ids(&attention_ids);
        self.forget_catalog_ids(&attention_ids);
        removed
    }

    /// Tell every client a chat exists, before the first status hook.
    pub fn note_chat_opened(&self, chat_id: &str, context_id: &str, provider_id: &str, cwd: &str) {
        let chat_id = chat_id.trim();
        let context_id = context_id.trim();
        if chat_id.is_empty() || context_id.is_empty() {
            return;
        }
        let session_id = chat_status_session_id(chat_id);
        let tool = provider_to_tool(provider_id);
        let now = Utc::now().to_rfc3339();
        self.remember_open_chat(&session_id, context_id, &tool.to_string(), cwd, &now);
        self.broadcast_state_update(AgentStatusUpdate {
            session_id,
            tool,
            state: AgentOccupancy::Idle,
            timestamp: now,
            project_path: {
                let cwd = cwd.trim();
                if cwd.is_empty() {
                    None
                } else {
                    Some(cwd.to_string())
                }
            },
            context_id: Some(context_id.to_string()),
            pane_id: None,
            terminal_kind: None,
            side_chat_id: None,
            source_pane_id: None,
            hook_version: None,
            surface: AgentSurface::Chat,
            surface_id: Some(chat_id.to_string()),
            space_id: None,
            provider_id: Some(provider_id.to_string()),
            hook_completed: false,
            program_status: None,
            held_for_hook_wait: false,
            underlying_hook_state: None,
            cursor_shell: None,
        });
    }

    /// Drop a session whose chat was deleted, and tell every client.
    pub fn close_recorded_session(&self, session_id: &str) {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return;
        }
        let removed = self.remove_session(session_id);
        self.forget_catalog_ids(&[session_id.to_string()]);
        if !removed {
            self.broadcast_sessions_cleared(vec![session_id.to_string()]);
        }
    }

    pub fn force_session_idle(&self, session_id: &str) -> Option<AgentStatusRecord> {
        let existing = {
            let sessions = self.sessions.read();
            sessions.get(session_id).cloned()
        }?;

        if existing.program_status.is_some() || existing.held_for_hook_wait {
            return Some(existing);
        }

        // Tombstone the turn so a delayed SubagentStart cannot revive Running.
        self.force_closed_sessions
            .write()
            .insert(session_id.to_string());

        if existing.state == AgentOccupancy::Idle {
            self.clear_child_tracking(session_id);
            return Some(existing);
        }

        let ctx = AgentStatusContext {
            context_id: existing.context_id.clone(),
            pane_id: existing.pane_id.clone(),
            terminal_kind: existing.terminal_kind.clone(),
            side_chat_id: existing.side_chat_id.clone(),
            source_pane_id: existing.source_pane_id.clone(),
            hook_version: existing.hook_version,
            surface: existing.surface,
            surface_id: existing.surface_id.clone(),
            space_id: existing.space_id.clone(),
            provider_id: existing.provider_id.clone(),
        };

        // Interrupt / teardown owns the lead — drop child roster so a late
        // SubagentStop cannot resurrect the pane.
        self.clear_child_tracking(session_id);

        self.update_state(
            session_id,
            existing.tool,
            AgentOccupancy::Idle,
            existing.project_path,
            &ctx,
            OccupancyUpdateKind::ForcedIdle,
        );

        self.sessions.read().get(session_id).cloned()
    }

    pub fn clear_idle_sessions(&self) -> Vec<String> {
        let mut sessions = self.sessions.write();
        let idle_ids: Vec<String> = sessions
            .iter()
            .filter(|(_, s)| {
                s.program_status.is_none()
                    && !s.held_for_hook_wait
                    && s.state == AgentOccupancy::Idle
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in &idle_ids {
            sessions.remove(id);
        }
        drop(sessions);
        {
            let mut suppress = self.suppress_running_until.write();
            for id in &idle_ids {
                suppress.remove(id);
            }
        }
        for id in &idle_ids {
            self.clear_child_tracking(id);
        }
        if !idle_ids.is_empty() {
            self.broadcast_sessions_cleared(idle_ids.clone());
            self.drop_activity(&idle_ids);
        }
        idle_ids
    }

    /// Remove idle sessions whose last activity is older than `timeout_mins` minutes.
    /// Emits `AgentStatusRecordsCleared` with the removed session IDs so clients can
    /// update their local state without a full refresh.
    pub fn clear_idle_older_than(&self, timeout_mins: u64) {
        let cutoff = Utc::now() - chrono::Duration::minutes(timeout_mins as i64);
        let removed: Vec<String> = {
            let mut sessions = self.sessions.write();
            let to_remove: Vec<String> = sessions
                .iter()
                .filter(|(_, s)| {
                    if s.program_status.is_some()
                        || s.hook_completed
                        || s.state != AgentOccupancy::Idle
                    {
                        return false;
                    }
                    chrono::DateTime::parse_from_rfc3339(&s.timestamp)
                        .map(|t| t < cutoff)
                        .unwrap_or(true)
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in &to_remove {
                sessions.remove(id);
            }
            to_remove
        };

        {
            let mut suppress = self.suppress_running_until.write();
            for id in &removed {
                suppress.remove(id);
            }
        }
        for id in &removed {
            self.clear_child_tracking(id);
        }

        if removed.is_empty() {
            return;
        }

        info!(
            "Cleared {} idle agent hook session(s) older than {} min",
            removed.len(),
            timeout_mins
        );

        self.broadcast_sessions_cleared(removed);
    }

    /// Drop observer activity whose last event is older than `timeout_mins`.
    /// Children live on the lead row, so they leave with it. Occupancy sessions
    /// stay; Agent State cleanup owns those. A still-fresh session keeps its
    /// activity so a later hook can bring the card back with its history.
    /// `timeout_mins == 0` is a no-op.
    pub fn clear_observer_activity_older_than(&self, timeout_mins: u64) {
        if timeout_mins == 0 {
            return;
        }
        let cutoff = Utc::now() - chrono::Duration::minutes(timeout_mins as i64);
        let session_stamps: HashMap<String, String> = self
            .sessions
            .read()
            .iter()
            .map(|(id, session)| (id.clone(), session.timestamp.clone()))
            .collect();
        let stale: Vec<String> = self
            .activity
            .read()
            .iter()
            .filter(|(id, record)| {
                let activity_old = chrono::DateTime::parse_from_rfc3339(&record.last_event_at)
                    .map(|stamp| stamp < cutoff)
                    .unwrap_or(true);
                if !activity_old {
                    return false;
                }
                match session_stamps.get(*id) {
                    None => true,
                    Some(timestamp) => chrono::DateTime::parse_from_rfc3339(timestamp)
                        .map(|stamp| stamp < cutoff)
                        .unwrap_or(true),
                }
            })
            .map(|(id, _)| id.clone())
            .collect();
        if stale.is_empty() {
            return;
        }
        info!(
            "Cleared {} observer activity record(s) idle longer than {} min",
            stale.len(),
            timeout_mins
        );
        self.drop_activity(&stale);
    }

    /// Force non-idle sessions that have not updated within `timeout_mins` back to Idle.
    /// Covers missed Stop/SessionEnd hooks after user interrupt or process death.
    pub fn clear_stale_active_older_than(&self, timeout_mins: u64) {
        let cutoff = Utc::now() - chrono::Duration::minutes(timeout_mins as i64);
        let stale: Vec<(String, AgentToolType, Option<String>, AgentStatusContext)> = {
            let sessions = self.sessions.read();
            sessions
                .iter()
                .filter(|(_, s)| {
                    if s.program_status.is_some()
                        || s.held_for_hook_wait
                        || s.underlying_hook_state.is_some()
                        || (s.cursor_shell.is_some()
                            && s.state == AgentOccupancy::PermissionRequest)
                        || s.surface == AgentSurface::Chat
                    {
                        return false;
                    }
                    if s.state == AgentOccupancy::Idle {
                        return false;
                    }
                    chrono::DateTime::parse_from_rfc3339(&s.timestamp)
                        .map(|t| t < cutoff)
                        .unwrap_or(true)
                })
                .map(|(id, s)| {
                    (
                        id.clone(),
                        s.tool,
                        s.project_path.clone(),
                        AgentStatusContext {
                            context_id: s.context_id.clone(),
                            pane_id: s.pane_id.clone(),
                            terminal_kind: s.terminal_kind.clone(),
                            side_chat_id: s.side_chat_id.clone(),
                            source_pane_id: s.source_pane_id.clone(),
                            hook_version: s.hook_version,
                            surface: s.surface,
                            surface_id: s.surface_id.clone(),
                            space_id: s.space_id.clone(),
                            provider_id: s.provider_id.clone(),
                        },
                    )
                })
                .collect()
        };

        if stale.is_empty() {
            return;
        }

        info!(
            "Forcing {} stale active agent hook session(s) idle (older than {} min)",
            stale.len(),
            timeout_mins
        );

        for (session_id, tool, project_path, ctx) in stale {
            self.update_state(
                &session_id,
                tool,
                AgentOccupancy::Idle,
                project_path,
                &ctx,
                OccupancyUpdateKind::ForcedIdle,
            );
        }
    }

    pub fn update_state(
        &self,
        session_id: &str,
        tool: AgentToolType,
        state: AgentOccupancy,
        project_path: Option<String>,
        ctx: &AgentStatusContext,
        kind: OccupancyUpdateKind,
    ) {
        // OSC owns occupancy until clear or a genuine new foreground command. Rich
        // hook activity and actionable replies are collected independently.
        if self.bind_program_hook(session_id, tool, project_path.as_ref(), ctx) {
            return;
        }
        match kind {
            OccupancyUpdateKind::NewTurn => {
                self.suppress_running_until.write().remove(session_id);
                // A fresh user prompt supersedes a deferred completion; child
                // agents from background work may still be tracked.
                self.pending_terminal_idle.write().remove(session_id);
                // New turn re-opens the pane for child lifecycle traffic.
                self.force_closed_sessions.write().remove(session_id);
                // SessionStart maps to NewTurn+Idle — reset the child roster for
                // a new lead session on the same pane.
                if state == AgentOccupancy::Idle {
                    self.active_children.write().remove(session_id);
                }
            }
            OccupancyUpdateKind::Progress if state == AgentOccupancy::Running => {
                if self.is_running_suppressed(session_id) {
                    debug!(
                        "Suppressing late Progress→Running for session {} (tool={})",
                        session_id, tool
                    );
                    return;
                }
            }
            OccupancyUpdateKind::TerminalIdle | OccupancyUpdateKind::CompletedTurn
                if state == AgentOccupancy::Idle =>
            {
                if self.has_active_children(session_id) {
                    self.arm_pending_terminal_idle(
                        session_id,
                        tool,
                        project_path.clone(),
                        ctx,
                        kind,
                    );
                    // Close the race: the last child may have stopped between the
                    // active-child check and arming. If the roster is empty now,
                    // fall through to settle Idle (completion still fires).
                    if self.has_active_children(session_id) {
                        // Keep the lead non-idle so spinners / attention stay live
                        // while background children finish.
                        self.touch_session_activity(session_id, tool, project_path, ctx);
                        return;
                    }
                }
                self.pending_terminal_idle.write().remove(session_id);
            }
            OccupancyUpdateKind::ForcedIdle if state == AgentOccupancy::Idle => {
                self.force_closed_sessions
                    .write()
                    .insert(session_id.to_string());
                self.clear_child_tracking(session_id);
            }
            OccupancyUpdateKind::QuietIdle if state == AgentOccupancy::Idle => {
                self.clear_child_tracking(session_id);
            }
            _ => {}
        }

        let timestamp = Utc::now().to_rfc3339();

        // Always insert/refresh the session row (including identical Running /
        // PermissionRequest) so the stale-TTL timestamp stays current. Broadcast
        // and notifications are gated below on actual state change.

        let mut session = AgentStatusRecord {
            session_id: session_id.to_string(),
            tool,
            state,
            timestamp: timestamp.clone(),
            project_path,
            context_id: ctx.context_id.clone(),
            pane_id: ctx.pane_id.clone(),
            terminal_kind: ctx.terminal_kind.clone(),
            side_chat_id: ctx.side_chat_id.clone(),
            source_pane_id: ctx.source_pane_id.clone(),
            hook_version: ctx.hook_version,
            surface: ctx.surface,
            surface_id: ctx.surface_id.clone(),
            space_id: ctx.space_id.clone(),
            provider_id: ctx.provider_id.clone(),
            hook_completed: kind == OccupancyUpdateKind::CompletedTurn,
            program_status: None,
            held_for_hook_wait: false,
            underlying_hook_state: None,
            cursor_shell: None,
        };

        let previous = {
            let mut sessions = self.sessions.write();
            if self.non_agent_programs.read().contains(session_id) {
                return;
            }
            if sessions
                .get(session_id)
                .is_some_and(|row| row.program_status.is_some())
            {
                return;
            }
            if self.has_hook_wait(session_id) {
                session.underlying_hook_state = Some(state);
                session.state = AgentOccupancy::PermissionRequest;
            }
            sessions
                .insert(session_id.to_string(), session.clone())
                .map(|row| (row.state, row.hook_completed))
        };

        let previous_state = previous.map(|(state, _)| state);
        let completion_changed =
            previous.is_some_and(|(_, completed)| completed != session.hook_completed);
        let state = session.state;
        if state == AgentOccupancy::Idle
            && matches!(
                kind,
                OccupancyUpdateKind::TerminalIdle
                    | OccupancyUpdateKind::CompletedTurn
                    | OccupancyUpdateKind::ForcedIdle
                    | OccupancyUpdateKind::QuietIdle
            )
        {
            let until = Utc::now()
                + chrono::Duration::from_std(RUNNING_SUPPRESS_AFTER_IDLE)
                    .unwrap_or_else(|_| chrono::Duration::seconds(3));
            self.suppress_running_until
                .write()
                .insert(session_id.to_string(), until);
            self.close_activity_turn(session_id);
        }

        let update = session;

        // Only broadcast / notify when the visible state actually changed.
        if previous_state != Some(state) || completion_changed {
            self.broadcast_state_update(update.clone());
            self.maybe_raise_attention(previous_state, &update, kind);

            if let Some(reason) = agent_notify_intent(previous_state, state, kind) {
                if let Some(ref notification_service) = *self.notification_service.read() {
                    notification_service.on_agent_notify_intent(&update, reason);
                }
            }
        } else if matches!(
            kind,
            OccupancyUpdateKind::TerminalIdle
                | OccupancyUpdateKind::ForcedIdle
                | OccupancyUpdateKind::QuietIdle
        ) {
            // Re-arm suppress without spamming clients when already idle.
            debug!(
                "Re-armed running suppress for already-idle session {}",
                session_id
            );
        }

        self.sync_inbox_catalog(session_id);
    }

    fn is_running_suppressed(&self, session_id: &str) -> bool {
        let now = Utc::now();
        let mut guard = self.suppress_running_until.write();
        match guard.get(session_id).copied() {
            Some(until) if until > now => true,
            Some(_) => {
                guard.remove(session_id);
                false
            }
            None => false,
        }
    }

    fn broadcast_state_update(&self, update: AgentStatusUpdate) {
        debug!(
            "Publishing state: session={} tool={} state={}",
            update.session_id, update.tool, update.state
        );
        if let Err(error) = self.event_tx.send(AgentStatusEvent::StateChanged(update)) {
            warn!("Failed to publish agent status update: {}", error);
        }
    }

    fn broadcast_sessions_cleared(&self, session_ids: Vec<String>) {
        if let Err(error) = self
            .event_tx
            .send(AgentStatusEvent::SessionsCleared { session_ids })
        {
            warn!("Failed to publish agent status sessions cleared: {}", error);
        }
    }
}

impl Default for AgentStatusService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::service::notification::{NotificationService, NotificationSettings};

    fn ctx_with_pane(pane: &str) -> AgentStatusContext {
        AgentStatusContext {
            pane_id: Some(pane.to_string()),
            context_id: Some("ws-1".to_string()),
            ..AgentStatusContext::default()
        }
    }

    fn notifying_status() -> (
        AgentStatusService,
        tokio::sync::broadcast::Receiver<crate::service::notification::NotificationPayload>,
    ) {
        let status = AgentStatusService::new();
        let notifications = Arc::new(NotificationService::new());
        notifications.replace_settings_for_test(NotificationSettings {
            app_toast_notification: true,
            ..NotificationSettings::default()
        });
        let rx = notifications.subscribe_client_notifications();
        status.set_notification_service(notifications);
        (status, rx)
    }

    fn chat_meta(id: &str) -> crate::service::agent_chat::AgentChatMeta {
        use crate::service::agent_chat::types::{
            chat_descriptor, AgentChatMeta, AgentChatOrigin, RuntimeStatus,
        };
        use chrono::Utc;
        AgentChatMeta {
            id: id.into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted: false,
            title: None,
            cwd: "/tmp/ws".into(),
            workspace_id: Some("ws-1".into()),
            project_id: None,
            space_id: Some("main".into()),
            origin: AgentChatOrigin::Normal,
            provider_id: "claude".into(),
            last_message_at: None,
            last_event_seq: 0,
            persistence_handle: None,
            runtime_status: RuntimeStatus::RunningTurn,
            applied_model: None,
            applied_thinking: None,
            applied_mode: None,
            applied_permission_mode: None,
            applied_fast: None,
            applied_context: None,
            available_commands: Vec::new(),
            session_usage: None,
            descriptor: chat_descriptor("claude", agent::AgentCurrentConfig::default()),
            parent_chat_id: None,
            rewind_view: None,
            pending_session_op: None,
            source: None,
            automation_run_guid: None,
            grok_goal: None,
            grok_workflow: None,
        }
    }

    #[test]
    fn progress_after_forced_idle_is_suppressed() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:agent");
        service.update_state(
            "ws-1:agent",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.force_session_idle("ws-1:agent");
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Idle);

        service.update_state(
            "ws-1:agent",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::Progress,
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Idle,
            "late progress must not resurrect running after interrupt"
        );
    }

    #[test]
    fn new_turn_after_forced_idle_is_allowed() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:agent");
        service.update_state(
            "ws-1:agent",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.force_session_idle("ws-1:agent");
        service.update_state(
            "ws-1:agent",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn clear_stale_active_forces_idle() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:stale");
        service.update_state(
            "ws-1:stale",
            AgentToolType::Codex,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::Progress,
        );
        // Rewrite timestamp to the past.
        {
            let mut sessions = service.sessions.write();
            let s = sessions.get_mut("ws-1:stale").unwrap();
            s.timestamp = (Utc::now() - chrono::Duration::minutes(45)).to_rfc3339();
        }
        service.clear_stale_active_older_than(30);
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Idle);
    }

    #[test]
    fn clear_stale_active_skips_chat_surface() {
        let service = AgentStatusService::new();
        let ctx = AgentStatusContext {
            surface: AgentSurface::Chat,
            surface_id: Some("c1".into()),
            context_id: Some("ws-1".into()),
            space_id: Some("main".into()),
            ..AgentStatusContext::default()
        };
        service.update_state(
            "chat:c1",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        {
            let mut sessions = service.sessions.write();
            let s = sessions.get_mut("chat:c1").unwrap();
            s.timestamp = (Utc::now() - chrono::Duration::minutes(45)).to_rfc3339();
        }
        service.clear_stale_active_older_than(30);
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Running,
            "chat occupancy is owned by the host, not the hook TTL sweeper"
        );
    }

    #[test]
    fn clear_sessions_for_stable_pane_removes_matching() {
        let service = AgentStatusService::new();
        let ctx = AgentStatusContext {
            pane_id: Some("ws-1:win".into()),
            context_id: Some("ws-1".into()),
            ..AgentStatusContext::default()
        };
        service.update_state(
            "ws-1:win",
            AgentToolType::Cursor,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "ws-1:win",
            AgentToolType::Cursor,
            AgentOccupancy::Idle,
            None,
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        let (_, _, gen) = service.begin_attention_summary("ws-1:win").expect("begin");
        let _ = service.complete_attention_summary(
            "ws-1:win",
            gen,
            AttentionSummaryPayload {
                summary: "done".into(),
                next_steps: vec![],
                can_close_session: true,
            },
        );
        assert!(!service.get_all_attention().is_empty());
        assert!(service.get_attention_summary("ws-1:win").is_some());

        let removed = service.clear_sessions_for_stable_pane("ws-1:win");
        assert_eq!(removed, vec!["ws-1:win".to_string()]);
        assert!(service.get_all_sessions().is_empty());
        assert!(service.get_all_attention().is_empty());
        assert!(service.get_all_attention_summaries().is_empty());
    }

    #[test]
    fn remove_session_drops_latch_but_keeps_summary() {
        let service = AgentStatusService::new();
        let ctx = AgentStatusContext {
            pane_id: Some("ws-1:win".into()),
            context_id: Some("ws-1".into()),
            ..AgentStatusContext::default()
        };
        service.update_state(
            "ws-1:win",
            AgentToolType::Cursor,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "ws-1:win",
            AgentToolType::Cursor,
            AgentOccupancy::Idle,
            None,
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        let (_, _, gen) = service.begin_attention_summary("ws-1:win").expect("begin");
        let _ = service.complete_attention_summary(
            "ws-1:win",
            gen,
            AttentionSummaryPayload {
                summary: "keep me".into(),
                next_steps: vec![],
                can_close_session: true,
            },
        );
        assert!(service.remove_session("ws-1:win"));
        assert!(service.get_all_sessions().is_empty());
        assert!(service.get_all_attention().is_empty());
        assert_eq!(
            service
                .get_attention_summary("ws-1:win")
                .unwrap()
                .summary
                .as_deref(),
            Some("keep me")
        );
    }

    #[test]
    fn terminal_idle_deferred_while_child_agents_active() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-a",
            true,
        );
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Running,
            "lead Stop must not complete while a child is active"
        );
        assert!(service.has_active_children("ws-1:lead"));
        assert!(service
            .pending_terminal_idle
            .read()
            .contains_key("ws-1:lead"));
    }

    #[test]
    fn last_child_stop_flushes_deferred_terminal_idle() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-a",
            true,
        );
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-a",
            false,
        );
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Idle);
        assert!(!service.has_active_children("ws-1:lead"));
        assert!(!service
            .pending_terminal_idle
            .read()
            .contains_key("ws-1:lead"));
    }

    #[test]
    fn child_origin_idle_never_settles_lead() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.handle_child_origin_event(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-a",
            AgentOccupancy::Idle,
            OccupancyUpdateKind::TerminalIdle,
        );
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
    }

    #[test]
    fn forced_idle_clears_child_roster_and_pending() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-a",
            true,
        );
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        service.force_session_idle("ws-1:lead");
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Idle);
        assert!(!service.has_active_children("ws-1:lead"));
        assert!(service.pending_terminal_idle.read().is_empty());
    }

    #[test]
    fn child_start_after_lead_idle_revives_then_quietly_settles() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        // Background child can outlive the lead turn.
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-late",
            true,
        );
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Running);
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::ClaudeCode,
            Some("/tmp/p".into()),
            &ctx,
            "child-late",
            false,
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Idle,
            "pane must re-settle after child-only revive"
        );
        assert!(!service
            .pending_terminal_idle
            .read()
            .contains_key("ws-1:lead"));
    }

    #[test]
    fn child_start_after_forced_idle_does_not_revive() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::FactoryDroid,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.force_session_idle("ws-1:lead");
        assert_eq!(service.get_all_sessions()[0].state, AgentOccupancy::Idle);
        service.handle_child_lifecycle(
            "ws-1:lead",
            AgentToolType::FactoryDroid,
            Some("/tmp/p".into()),
            &ctx,
            "late-child",
            true,
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Idle,
            "SessionEnd/ForcedIdle tombstone must ignore delayed SubagentStart"
        );
        assert!(!service.has_active_children("ws-1:lead"));
    }

    #[test]
    fn late_child_permission_ignored_when_untracked_and_idle() {
        let service = AgentStatusService::new();
        let ctx = ctx_with_pane("ws-1:lead");
        service.update_state(
            "ws-1:lead",
            AgentToolType::FactoryDroid,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "ws-1:lead",
            AgentToolType::FactoryDroid,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        service.handle_child_origin_event(
            "ws-1:lead",
            AgentToolType::FactoryDroid,
            Some("/tmp/p".into()),
            &ctx,
            "ghost-child",
            AgentOccupancy::PermissionRequest,
            OccupancyUpdateKind::Permission,
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Idle,
            "untracked late AskUser must not resurrect need-attention"
        );
    }

    #[test]
    fn maps_known_providers() {
        assert_eq!(provider_to_tool("claude-acp"), AgentToolType::ClaudeCode);
        assert_eq!(provider_to_tool("mystery-acp"), AgentToolType::Agent);
    }

    #[test]
    fn folds_host_edges() {
        use agent::TurnStop;

        assert_eq!(
            host_event_to_status(&AgentEvent::TurnStarted {
                turn_id: "t1".into()
            }),
            Some((AgentOccupancy::Running, OccupancyUpdateKind::NewTurn))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::PermissionRequested {
                request: agent::AgentPermissionRequest {
                    request_id: "req-1".into(),
                    tool: "edit".into(),
                    description: "edit file".into(),
                    content_markdown: None,
                    options: vec![],
                    questions: vec![],
                    plan_todos: vec![],
                }
            }),
            Some((
                AgentOccupancy::PermissionRequest,
                OccupancyUpdateKind::Permission
            ))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::PermissionResolved {
                request_id: "req-1".into(),
                option_id: "allow".into(),
            }),
            Some((AgentOccupancy::Running, OccupancyUpdateKind::Progress))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::TurnFailed {
                turn_id: "t1".into(),
                error: "boom".into(),
            }),
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::TerminalIdle))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::TurnCanceled {
                turn_id: "t1".into(),
            }),
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::ForcedIdle))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::TurnCompleted {
                turn_id: "t1".into(),
                stop: TurnStop::Completed,
            }),
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::TerminalIdle))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::TurnCompleted {
                turn_id: "t1".into(),
                stop: TurnStop::Canceled,
            }),
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::ForcedIdle))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::SessionClosed),
            Some((AgentOccupancy::Idle, OccupancyUpdateKind::ForcedIdle))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::TextChunk {
                part_id: "p1".into(),
                message_id: "a1".into(),
                parent_part_id: None,
                ordinal: 0,
                kind: agent::TextKind::Answer,
                offset: 0,
                text: "hi".into(),
            }),
            Some((AgentOccupancy::Running, OccupancyUpdateKind::Progress))
        );
        assert_eq!(
            host_event_to_status(&AgentEvent::PartClosed {
                part_id: "p1".into(),
                duration_ms: None,
            }),
            None
        );
    }

    #[test]
    fn chat_permission_requested_raises_attention_latch() {
        use crate::service::agent_chat::types::{
            chat_descriptor, AgentChatMeta, AgentChatOrigin, RuntimeStatus,
        };
        use chrono::Utc;

        let service = AgentStatusService::new();
        let meta = AgentChatMeta {
            id: "abc".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted: false,
            title: None,
            cwd: "/tmp/ws".into(),
            workspace_id: Some("ws-1".into()),
            project_id: None,
            space_id: Some("main".into()),
            origin: AgentChatOrigin::Normal,
            provider_id: "claude".into(),
            last_message_at: None,
            last_event_seq: 0,
            persistence_handle: None,
            runtime_status: RuntimeStatus::RunningTurn,
            applied_model: None,
            applied_thinking: None,
            applied_mode: None,
            applied_permission_mode: None,
            applied_fast: None,
            applied_context: None,
            available_commands: Vec::new(),
            session_usage: None,
            descriptor: chat_descriptor("claude", agent::AgentCurrentConfig::default()),
            parent_chat_id: None,
            rewind_view: None,
            pending_session_op: None,
            source: None,
            automation_run_guid: None,
            grok_goal: None,
            grok_workflow: None,
        };
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::TurnStarted {
                turn_id: "t1".into(),
            },
        );
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::PermissionRequested {
                request: agent::AgentPermissionRequest {
                    request_id: "req-1".into(),
                    tool: "edit".into(),
                    description: "edit file".into(),
                    content_markdown: None,
                    options: vec![],
                    questions: vec![],
                    plan_todos: vec![],
                },
            },
        );
        let attention = service.get_all_attention();
        assert_eq!(attention.len(), 1);
        assert_eq!(attention[0].stable_pane_id, "chat:abc");
        assert_eq!(attention[0].context_id, "ws-1");
        assert_eq!(attention[0].reason, AgentAttentionReason::PermissionRequest);
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::PermissionRequest
        );

        apply_host_event(
            &service,
            &meta,
            &AgentEvent::PermissionResolved {
                request_id: "req-1".into(),
                option_id: "allow".into(),
            },
        );
        assert!(
            service.get_all_attention().is_empty(),
            "chat PermissionResolved must clear the header bell latch"
        );
        assert_eq!(
            service.get_all_sessions()[0].state,
            AgentOccupancy::Running,
            "chat click-to-allow must leave Need permission without waiting for the next tool"
        );
    }

    #[test]
    fn chat_session_id_round_trip() {
        assert_eq!(chat_status_session_id("abc"), "chat:abc");
        assert_eq!(parse_chat_status_session_id("chat:abc"), Some("abc"));
        assert_eq!(parse_chat_status_session_id("ws-1:main"), None);
    }

    #[test]
    fn notify_intent_table() {
        use OccupancyUpdateKind::*;
        let running = Some(AgentOccupancy::Running);
        let permission = Some(AgentOccupancy::PermissionRequest);
        let idle = Some(AgentOccupancy::Idle);

        assert_eq!(
            agent_notify_intent(running, AgentOccupancy::Idle, TerminalIdle),
            Some(AgentAttentionReason::TaskComplete)
        );
        assert_eq!(
            agent_notify_intent(permission, AgentOccupancy::Idle, TerminalIdle),
            Some(AgentAttentionReason::TaskComplete)
        );
        assert_eq!(
            agent_notify_intent(None, AgentOccupancy::PermissionRequest, Permission),
            Some(AgentAttentionReason::PermissionRequest)
        );
        assert_eq!(
            agent_notify_intent(running, AgentOccupancy::PermissionRequest, Permission),
            Some(AgentAttentionReason::PermissionRequest)
        );
        assert_eq!(
            agent_notify_intent(running, AgentOccupancy::Idle, ForcedIdle),
            None
        );
        assert_eq!(
            agent_notify_intent(running, AgentOccupancy::Idle, QuietIdle),
            None
        );
        assert_eq!(
            agent_notify_intent(permission, AgentOccupancy::Running, Progress),
            None
        );
        assert_eq!(
            agent_notify_intent(idle, AgentOccupancy::Running, NewTurn),
            None
        );
        assert_eq!(
            agent_notify_intent(None, AgentOccupancy::Idle, TerminalIdle),
            None
        );
    }

    #[test]
    fn terminal_idle_from_running_broadcasts_task_complete() {
        let (service, mut rx) = notifying_status();
        let ctx = ctx_with_pane("ws-1:main");
        service.update_state(
            "ws-1:main",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        assert!(rx.try_recv().is_err(), "running must not notify");
        service.update_state(
            "ws-1:main",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        let payload = rx.try_recv().expect("task-complete notify");
        assert_eq!(payload.reason, Some(AgentAttentionReason::TaskComplete));
        assert_eq!(payload.session_id, "ws-1:main");
        assert_eq!(payload.surface.as_deref(), Some("terminal"));
    }

    #[test]
    fn forced_idle_from_running_does_not_notify() {
        let (service, mut rx) = notifying_status();
        let ctx = ctx_with_pane("ws-1:main");
        service.update_state(
            "ws-1:main",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.force_session_idle("ws-1:main");
        assert!(
            rx.try_recv().is_err(),
            "user-forced idle must not notify task-complete"
        );
    }

    #[test]
    fn permission_to_idle_broadcasts_task_complete() {
        let (service, mut rx) = notifying_status();
        let ctx = ctx_with_pane("ws-1:main");
        service.update_state(
            "ws-1:main",
            AgentToolType::ClaudeCode,
            AgentOccupancy::PermissionRequest,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::Permission,
        );
        let permission = rx.try_recv().expect("permission notify");
        assert_eq!(
            permission.reason,
            Some(AgentAttentionReason::PermissionRequest)
        );
        service.update_state(
            "ws-1:main",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        let complete = rx.try_recv().expect("permission→idle task-complete");
        assert_eq!(complete.reason, Some(AgentAttentionReason::TaskComplete));
    }

    #[test]
    fn chat_turn_complete_broadcasts_task_complete() {
        let (service, mut rx) = notifying_status();
        let meta = chat_meta("abc");
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::TurnStarted {
                turn_id: "t1".into(),
            },
        );
        assert!(rx.try_recv().is_err(), "turn start must not notify");
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::TurnCompleted {
                turn_id: "t1".into(),
                stop: agent::TurnStop::Completed,
            },
        );
        let payload = rx.try_recv().expect("chat turn-complete notify");
        assert_eq!(payload.reason, Some(AgentAttentionReason::TaskComplete));
        assert_eq!(payload.session_id, "chat:abc");
        assert_eq!(payload.surface.as_deref(), Some("chat"));
        assert_eq!(payload.surface_id.as_deref(), Some("abc"));
    }

    #[test]
    fn chat_turn_canceled_does_not_notify() {
        let (service, mut rx) = notifying_status();
        let meta = chat_meta("abc");
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::TurnStarted {
                turn_id: "t1".into(),
            },
        );
        apply_host_event(
            &service,
            &meta,
            &AgentEvent::TurnCanceled {
                turn_id: "t1".into(),
            },
        );
        assert!(
            rx.try_recv().is_err(),
            "chat cancel must not notify task-complete"
        );
    }
}
