use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use crate::acp_client::client::{AcpSessionEvent, AcpTurnStop};
use crate::acp_client::types::{AgentConfigOption, StreamDelta, ToolCallUpdate};
use crate::contract::AgentPersistenceHandle;
use crate::contract::AgentTool;
use crate::contract::AgentToolKind;
use crate::contract::TextKind;
use crate::contract::{AgentCurrentConfig, AgentIdentity, AgentSupportedOptions, Capability};
use crate::contract::{AgentDescriptor, TurnStop};
use crate::contract::{
    AgentEvent, AgentEventEnvelope, AgentPermissionOption, AgentPermissionRequest,
};
use crate::contract::{GrokGoal, GrokWorkflow};
use crate::options::{
    is_mode_config_id, is_permission_mode_config_id, probe_result_from_config_options,
};
use crate::policy::{
    boolean_fast_modes, capabilities_for_provider, is_droid_chat_provider, is_fast_on,
    option_support_for_provider,
};
use crate::providers::grok::{append_grok_child_prompt, map_xai_ext_events};
use crate::providers::text_parts::{close_nested_subagent_text, close_open_parts, TextParts};

use super::overlays::OverlayState;
use super::tool_map::{map_tool_call, merge_tool_call_patch, ToolEventKind, ToolMapOut};

pub(crate) struct EventMapState {
    pub provider_id: String,
    pub persistence: Option<AgentPersistenceHandle>,
    pub pending: VecDeque<AgentEventEnvelope>,
    pub assistant_message_id: Option<String>,
    pub thinking_message_id: Option<String>,
    /// Last completed host-turn answer. Follow-up ACP streams that replay it
    /// (Droid) are stripped so they cannot concatenate onto the next turn.
    last_completed_answer: Option<String>,
    replay_prefix: String,
    /// ACP exposes no part index, so part ids are `{message_id}:{ordinal}`.
    pub parts: TextParts,
    pub replaying: bool,
    pub identity: AgentIdentity,
    pub capabilities: crate::contract::AgentCapabilities,
    pub supported_options: AgentSupportedOptions,
    pub current_config: AgentCurrentConfig,
    pub tools: HashMap<String, ToolCallUpdate>,
    pub overlay: OverlayState,
    /// Grok-family ACP (`grok-build` / `grok-acp`): `modelId` → `totalContextTokens`.
    pub model_context_windows: HashMap<String, u64>,
    /// Cursor plan-phase: a `createPlan` / `updatePlan` PlanDocument tool was seen.
    /// Companion ACP `session/update` `plan` entries must not drive the execution
    /// PlanUpdated / PlanBlockView dock until we leave plan phase.
    pub plan_document_active: bool,
    pub grok_goal: Option<GrokGoal>,
    pub grok_workflow: Option<GrokWorkflow>,
}

impl EventMapState {
    pub(crate) fn new(
        provider_id: String,
        current_config: AgentCurrentConfig,
        replaying: bool,
    ) -> Self {
        let capabilities = capabilities_for_provider(&provider_id);
        Self {
            identity: AgentIdentity {
                id: provider_id.clone(),
                name: provider_id.clone(),
                version: None,
            },
            provider_id,
            persistence: None,
            pending: VecDeque::new(),
            assistant_message_id: None,
            thinking_message_id: None,
            last_completed_answer: None,
            replay_prefix: String::new(),
            parts: TextParts::default(),
            replaying,
            capabilities,
            supported_options: AgentSupportedOptions::default(),
            current_config,
            tools: HashMap::new(),
            overlay: OverlayState::default(),
            model_context_windows: HashMap::new(),
            plan_document_active: false,
            grok_goal: None,
            grok_workflow: None,
        }
    }

    fn is_cursor(&self) -> bool {
        crate::policy::canonicalize_chat_provider_id(&self.provider_id) == "cursor"
    }

    fn is_droid(&self) -> bool {
        is_droid_chat_provider(&self.provider_id)
    }

    fn in_plan_mode(&self) -> bool {
        self.current_config
            .mode
            .as_deref()
            .is_some_and(|mode| mode.eq_ignore_ascii_case("plan"))
    }

    /// Cursor emits `sessionUpdate: "plan"` alongside createPlan. Those entries are
    /// plan-phase checklist companions — not live execution todos.
    fn should_suppress_session_plan(&self) -> bool {
        self.is_cursor() && (self.in_plan_mode() || self.plan_document_active)
    }

    pub(crate) fn load_model_context_windows(&mut self, catalog: &serde_json::Value) {
        for (id, window) in crate::map::grok_model_context_windows_from_catalog(catalog) {
            self.model_context_windows.insert(id, window);
        }
    }

    pub(crate) fn known_context_window(&self) -> Option<u64> {
        let model = self.current_config.model.as_deref()?;
        if let Some(window) = self.model_context_windows.get(model) {
            return Some(*window);
        }
        let base = model.split(['·', ' ']).next()?.trim();
        self.model_context_windows.get(base).copied().or_else(|| {
            self.model_context_windows.iter().find_map(|(id, window)| {
                (model.starts_with(id.as_str()) || id.as_str() == base).then_some(*window)
            })
        })
    }

    fn is_grok_family(&self) -> bool {
        self.provider_id.to_ascii_lowercase().contains("grok")
    }

    pub(crate) fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor {
            identity: self.identity.clone(),
            capabilities: self.capabilities.clone(),
            support: option_support_for_provider(&self.provider_id),
            supported_options: self.supported_options.clone(),
            current_config: self.current_config.clone(),
        }
    }
}

pub(crate) fn map_event(
    state: &mut EventMapState,
    turn_id: Option<String>,
    event: AcpSessionEvent,
) -> Option<AgentEventEnvelope> {
    if should_drop_replay(state.replaying, &event) {
        return None;
    }
    match event {
        AcpSessionEvent::SessionReady { acp_session_id } => {
            state.persistence = Some(AgentPersistenceHandle::new(acp_session_id.clone()));
            Some(wrap(
                turn_id,
                AgentEvent::SessionStarted {
                    persistence_handle: Some(acp_session_id),
                },
            ))
        }
        AcpSessionEvent::Stream(delta) => map_stream(state, turn_id, delta),
        AcpSessionEvent::ToolCall(update) => {
            let seen = state.tools.contains_key(&update.tool_call_id);
            let mut update = merge_stored_tool(state, update);
            if update.parent_tool_call_id.is_none() {
                update.parent_tool_call_id =
                    parent_tool_call_for_session(state, update.session_id.as_deref());
            }
            let nested_parent = (!seen)
                .then(|| update.parent_tool_call_id.clone())
                .flatten();
            let new_host_tool = !seen && update.parent_tool_call_id.is_none();
            match map_tool_call(&state.provider_id, &update, &mut state.overlay) {
                ToolMapOut::FoldThinking { text, done } => {
                    let event = fold_thinking(state, turn_id.clone(), text, done);
                    Some(complete_before_assistant(state, turn_id, event))
                }
                ToolMapOut::FoldPlan { plan } => {
                    // updateTodos / execution TodoWrite — live Plan dock again.
                    if state.is_cursor() {
                        state.plan_document_active = false;
                    }
                    Some(close_before_tool(
                        state,
                        turn_id.clone(),
                        wrap(turn_id, AgentEvent::PlanUpdated { plan }),
                        new_host_tool,
                    ))
                }
                ToolMapOut::Hide => None,
                ToolMapOut::Tool(tool) => {
                    let clear_execution_plan = tool.kind
                        == crate::contract::AgentToolKind::PlanDocument
                        && state.is_cursor()
                        && !state.plan_document_active;
                    if tool.kind == crate::contract::AgentToolKind::PlanDocument
                        && state.is_cursor()
                    {
                        state.plan_document_active = true;
                    }
                    let kind = tool_status_kind(tool.status);
                    let mapped = wrap(turn_id.clone(), tool_event(tool, kind));
                    let mapped = match nested_parent.clone() {
                        Some(parent) => close_nested_subagent_text(
                            &mut state.parts,
                            &mut state.pending,
                            turn_id.clone(),
                            &parent,
                            mapped,
                        ),
                        None => mapped,
                    };
                    if clear_execution_plan {
                        // Drop any companion session-plan that already polluted the dock.
                        state.pending.push_back(wrap(
                            turn_id.clone(),
                            AgentEvent::PlanUpdated {
                                plan: serde_json::json!({ "entries": [] }),
                            },
                        ));
                    }
                    Some(close_before_tool(state, turn_id, mapped, new_host_tool))
                }
                ToolMapOut::Replace { tool_call_id, tool } => {
                    debug_assert_eq!(tool_call_id, tool.tool_call_id);
                    let kind = match tool.status {
                        crate::contract::AgentToolStatus::Completed => ToolEventKind::Completed,
                        crate::contract::AgentToolStatus::Failed => ToolEventKind::Failed,
                        _ => ToolEventKind::Updated,
                    };
                    // A poll can have a new wire ID while updating an existing tool.
                    Some(wrap(turn_id, tool_event(tool, kind)))
                }
            }
        }
        AcpSessionEvent::PermissionRequest(request) => Some(complete_before_thinking(
            state,
            turn_id.clone(),
            wrap(
                turn_id,
                AgentEvent::PermissionRequested {
                    request: AgentPermissionRequest {
                        request_id: request.request_id,
                        tool: request.tool,
                        description: request.description,
                        content_markdown: request.content_markdown,
                        options: request
                            .options
                            .into_iter()
                            .map(|option| AgentPermissionOption {
                                option_id: option.option_id,
                                name: option.name,
                                kind: option.kind,
                            })
                            .collect(),
                        questions: request.questions,
                        plan_todos: request.plan_todos,
                    },
                },
            ),
        )),
        AcpSessionEvent::TurnEnd(stop) => {
            if !state.is_grok_family() {
                state.overlay.grok_tasks.clear();
                state.tools.clear();
            }
            // Grok-build ACP: session/prompt TurnEnd arrives while spawn_subagent
            // children are still running. Keep grok_tasks/tools so
            // subagent_finished and child sessionId updates stay on the spawn.
            let turn_id = turn_id?;
            let event = match stop {
                AcpTurnStop::Canceled => AgentEvent::TurnCanceled {
                    turn_id: turn_id.clone(),
                },
                AcpTurnStop::Failed => AgentEvent::TurnFailed {
                    turn_id: turn_id.clone(),
                    error: "turn failed".into(),
                },
                AcpTurnStop::Completed => AgentEvent::TurnCompleted {
                    turn_id: turn_id.clone(),
                    stop: TurnStop::Completed,
                },
            };
            Some(close_host_streams(
                state,
                Some(turn_id.clone()),
                wrap(Some(turn_id), event),
            ))
        }
        AcpSessionEvent::Error { message, .. } => turn_id.map(|turn_id| {
            let event = wrap(
                Some(turn_id.clone()),
                AgentEvent::TurnFailed {
                    turn_id: turn_id.clone(),
                    error: message,
                },
            );
            close_host_streams(state, Some(turn_id), event)
        }),
        AcpSessionEvent::Plan(plan) => {
            if state.should_suppress_session_plan() {
                // Plan-phase companion todos for createPlan — keep PlanDocument /
                // ApprovalCard planIntent; do not feed PlanBlockView.
                return None;
            }
            Some(complete_before_thinking(
                state,
                turn_id.clone(),
                wrap(
                    turn_id,
                    AgentEvent::PlanUpdated {
                        plan: serde_json::to_value(plan).unwrap_or(serde_json::Value::Null),
                    },
                ),
            ))
        }
        AcpSessionEvent::Usage(usage) => {
            let value = serde_json::to_value(&usage).unwrap_or(serde_json::Value::Null);
            let mut first = None;
            let context = if state.is_grok_family() {
                crate::map::grok_context_usage(&value, state.known_context_window())
            } else {
                crate::map::acp_context_usage(&value)
            };
            if let Some(context) = context {
                first = Some(wrap(
                    turn_id.clone(),
                    AgentEvent::ContextUsageUpdated { usage: context },
                ));
            }
            let spend = wrap(turn_id, AgentEvent::UsageUpdated { usage: value });
            if let Some(context_event) = first {
                state.pending.push_back(spend);
                Some(context_event)
            } else {
                Some(spend)
            }
        }
        AcpSessionEvent::TurnUsage(usage) => Some(wrap(
            turn_id,
            AgentEvent::UsageUpdated {
                usage: serde_json::to_value(usage).unwrap_or(serde_json::Value::Null),
            },
        )),
        AcpSessionEvent::ConfigOptionsUpdate(options) => {
            merge_config_options(state, &options);
            Some(wrap(
                turn_id,
                AgentEvent::ConfigChanged {
                    config: serde_json::to_value(&state.current_config)
                        .unwrap_or(serde_json::Value::Null),
                },
            ))
        }
        AcpSessionEvent::LoadCompleted => {
            state.replaying = false;
            None
        }
        AcpSessionEvent::SessionClosed { .. } | AcpSessionEvent::SessionEnded => {
            state.overlay.grok_tasks.clear();
            state.tools.clear();
            Some(close_host_streams(
                state,
                turn_id.clone(),
                wrap(turn_id, AgentEvent::SessionClosed),
            ))
        }
        AcpSessionEvent::SessionInfoUpdate(update) => match update.title {
            Some(Some(title)) => {
                let title = title.trim().to_string();
                if title.is_empty() {
                    None
                } else {
                    Some(wrap(turn_id, AgentEvent::SessionTitleUpdated { title }))
                }
            }
            _ => None,
        },
        AcpSessionEvent::AvailableCommandsUpdate(commands) => Some(wrap(
            turn_id,
            AgentEvent::AvailableCommandsUpdated { commands },
        )),
        AcpSessionEvent::AgentInfoUpdate(info) => {
            if let Some(info) = info {
                state.identity.name = info
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or(info.name);
                if !info.version.is_empty() {
                    state.identity.version = Some(info.version);
                }
            }
            None
        }
        AcpSessionEvent::CapabilitiesUpdate(snapshot) => {
            if snapshot.session_resume.supported || snapshot.load_session.supported {
                state.capabilities.resume = Capability::Supported;
            }
            None
        }
    }
}

fn map_stream(
    state: &mut EventMapState,
    turn_id: Option<String>,
    delta: StreamDelta,
) -> Option<AgentEventEnvelope> {
    if delta.kind == "thinking" {
        let event = map_thinking_stream(state, turn_id.clone(), delta);
        Some(complete_before_assistant(state, turn_id, event))
    } else if delta.role == "assistant" {
        let event = map_assistant_stream(state, turn_id.clone(), delta)?;
        Some(complete_before_thinking(state, turn_id, event))
    } else if delta.role == "user" {
        let tool = append_grok_child_prompt(
            &mut state.overlay.grok_tasks,
            state.persistence.as_ref().map(|handle| handle.as_str()),
            delta.session_id.as_deref(),
            &delta.delta,
        )?;
        Some(wrap(
            turn_id,
            AgentEvent::ToolCallUpdated { tool_call: tool },
        ))
    } else {
        None
    }
}

fn parent_tool_call_for_session(state: &EventMapState, session_id: Option<&str>) -> Option<String> {
    let sid = session_id?.trim();
    if sid.is_empty() {
        return None;
    }
    if state
        .persistence
        .as_ref()
        .is_some_and(|handle| handle.as_str() == sid)
    {
        return None;
    }
    state
        .overlay
        .grok_tasks
        .get(sid)
        .filter(|tool| tool.kind == AgentToolKind::Subagent)
        .map(|tool| tool.tool_call_id.clone())
}

pub(crate) fn map_xai_subagent(
    state: &mut EventMapState,
    turn_id: Option<String>,
    method: &str,
    params: serde_json::Value,
) -> Option<AgentEventEnvelope> {
    if !state.is_grok_family() {
        return None;
    }
    let mut events = map_xai_ext_events(
        &mut state.overlay.grok_tasks,
        &mut state.grok_goal,
        &mut state.grok_workflow,
        method,
        &params,
    );
    if events.is_empty() {
        return None;
    }
    let first = events.remove(0);
    for extra in events {
        state.pending.push_back(wrap(turn_id.clone(), extra));
    }
    Some(complete_before_thinking(
        state,
        turn_id.clone(),
        wrap(turn_id, first),
    ))
}

fn map_thinking_stream(
    state: &mut EventMapState,
    turn_id: Option<String>,
    delta: StreamDelta,
) -> AgentEventEnvelope {
    if let Some(parent) = parent_tool_call_for_session(state, delta.session_id.as_deref()) {
        let message_id = format!("subagent-think:{parent}");
        let chunk = state
            .parts
            .nested_chunk(&message_id, parent, TextKind::Thinking, delta.delta);
        return wrap(turn_id, chunk);
    }
    fold_thinking(state, turn_id, delta.delta, delta.done)
}

fn fold_thinking(
    state: &mut EventMapState,
    turn_id: Option<String>,
    text: String,
    done: bool,
) -> AgentEventEnvelope {
    let message_id = state
        .thinking_message_id
        .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
        .clone();
    let part_id = state.parts.synthesized_id(&message_id, TextKind::Thinking);
    if done {
        state.thinking_message_id = None;
        if !text.is_empty() {
            let chunk = state
                .parts
                .chunk(&part_id, &message_id, None, TextKind::Thinking, text);
            let closed = state.parts.close(part_id, None);
            state.pending.push_back(wrap(turn_id.clone(), closed));
            return wrap(turn_id, chunk);
        }
        return wrap(turn_id, state.parts.close(part_id, None));
    }
    let chunk = state
        .parts
        .chunk(&part_id, &message_id, None, TextKind::Thinking, text);
    wrap(turn_id, chunk)
}

fn map_assistant_stream(
    state: &mut EventMapState,
    turn_id: Option<String>,
    delta: StreamDelta,
) -> Option<AgentEventEnvelope> {
    if let Some(parent) = parent_tool_call_for_session(state, delta.session_id.as_deref()) {
        let message_id = format!("subagent-text:{parent}");
        let chunk = state
            .parts
            .nested_chunk(&message_id, parent, TextKind::Answer, delta.delta);
        return Some(wrap(turn_id, chunk));
    }
    let text = match strip_last_answer_replay(state, &delta.delta) {
        ReplayText::Swallow => {
            if delta.done {
                state.assistant_message_id = None;
                state.replay_prefix.clear();
            }
            return None;
        }
        ReplayText::Emit(text) => text,
    };
    let message_id = state
        .assistant_message_id
        .get_or_insert_with(|| uuid::Uuid::new_v4().to_string())
        .clone();
    let part_id = state.parts.synthesized_id(&message_id, TextKind::Answer);
    if delta.done {
        state.assistant_message_id = None;
        let event = if !text.is_empty() {
            let chunk = state
                .parts
                .chunk(&part_id, &message_id, None, TextKind::Answer, text);
            let closed = state.parts.close(part_id.clone(), None);
            state.pending.push_back(wrap(turn_id.clone(), closed));
            wrap(turn_id, chunk)
        } else {
            wrap(turn_id, state.parts.close(part_id.clone(), None))
        };
        remember_completed_answer(state, &part_id);
        return Some(event);
    }
    if text.is_empty() {
        return None;
    }
    let chunk = state
        .parts
        .chunk(&part_id, &message_id, None, TextKind::Answer, text);
    Some(wrap(turn_id, chunk))
}

enum ReplayText {
    Emit(String),
    Swallow,
}

fn strip_last_answer_replay(state: &mut EventMapState, incoming: &str) -> ReplayText {
    let Some(prev) = state.last_completed_answer.as_deref() else {
        return ReplayText::Emit(incoming.to_string());
    };
    if prev.is_empty() {
        return ReplayText::Emit(incoming.to_string());
    }
    let mut combined = String::with_capacity(state.replay_prefix.len() + incoming.len());
    combined.push_str(&state.replay_prefix);
    combined.push_str(incoming);
    if prev.starts_with(&combined) {
        state.replay_prefix = combined;
        return ReplayText::Swallow;
    }
    if let Some(suffix) = combined.strip_prefix(prev) {
        state.last_completed_answer = None;
        state.replay_prefix.clear();
        return ReplayText::Emit(suffix.to_string());
    }
    state.last_completed_answer = None;
    state.replay_prefix.clear();
    ReplayText::Emit(incoming.to_string())
}

fn remember_completed_answer(state: &mut EventMapState, part_id: &str) {
    let full = state.parts.text(part_id).to_string();
    if !full.is_empty() {
        state.last_completed_answer = Some(full);
    }
    state.replay_prefix.clear();
}

fn complete_before_thinking(
    state: &mut EventMapState,
    turn_id: Option<String>,
    next: AgentEventEnvelope,
) -> AgentEventEnvelope {
    if !state.parts.open_of(TextKind::Thinking).is_empty() {
        state.thinking_message_id = None;
    }
    close_open_parts(
        &mut state.parts,
        &mut state.pending,
        turn_id,
        TextKind::Thinking,
        next,
    )
}

fn close_before_tool(
    state: &mut EventMapState,
    turn_id: Option<String>,
    next: AgentEventEnvelope,
    new_host_tool: bool,
) -> AgentEventEnvelope {
    if new_host_tool {
        close_host_streams(state, turn_id, next)
    } else {
        next
    }
}

fn close_host_streams(
    state: &mut EventMapState,
    turn_id: Option<String>,
    next: AgentEventEnvelope,
) -> AgentEventEnvelope {
    let next = complete_before_assistant(state, turn_id.clone(), next);
    complete_before_thinking(state, turn_id, next)
}

fn complete_before_assistant(
    state: &mut EventMapState,
    turn_id: Option<String>,
    next: AgentEventEnvelope,
) -> AgentEventEnvelope {
    if !state.parts.open_of(TextKind::Answer).is_empty() {
        state.assistant_message_id = None;
    }
    close_open_parts(
        &mut state.parts,
        &mut state.pending,
        turn_id,
        TextKind::Answer,
        next,
    )
}

pub(crate) fn should_drop_replay(replaying: bool, event: &AcpSessionEvent) -> bool {
    replaying
        && !matches!(
            event,
            AcpSessionEvent::LoadCompleted
                | AcpSessionEvent::SessionReady { .. }
                | AcpSessionEvent::SessionClosed { .. }
                | AcpSessionEvent::SessionEnded
                | AcpSessionEvent::AvailableCommandsUpdate(_)
        )
}

fn wrap(turn_id: Option<String>, payload: AgentEvent) -> AgentEventEnvelope {
    AgentEventEnvelope::new(turn_id, payload)
}

fn merge_stored_tool(state: &mut EventMapState, update: ToolCallUpdate) -> ToolCallUpdate {
    let merged = match state.tools.get(&update.tool_call_id) {
        Some(prev) => merge_tool_call_patch(prev, update),
        None => update,
    };
    state
        .tools
        .insert(merged.tool_call_id.clone(), merged.clone());
    merged
}

fn tool_status_kind(status: crate::contract::AgentToolStatus) -> ToolEventKind {
    match status {
        crate::contract::AgentToolStatus::Completed => ToolEventKind::Completed,
        crate::contract::AgentToolStatus::Failed => ToolEventKind::Failed,
        _ => ToolEventKind::Started,
    }
}

fn tool_event(tool: AgentTool, kind: ToolEventKind) -> AgentEvent {
    match kind {
        ToolEventKind::Started => AgentEvent::ToolCallStarted { tool_call: tool },
        ToolEventKind::Updated => AgentEvent::ToolCallUpdated { tool_call: tool },
        ToolEventKind::Completed => AgentEvent::ToolCallCompleted { tool_call: tool },
        ToolEventKind::Failed => AgentEvent::ToolCallFailed {
            error: None,
            tool_call: tool,
        },
    }
}

fn merge_config_options(state: &mut EventMapState, options: &[AgentConfigOption]) {
    let probed = probe_result_from_config_options(options, PathBuf::from("."), false);
    if !probed.models.is_empty() {
        state.supported_options.models = probed.models;
    }
    if !probed.modes.is_empty() {
        state.supported_options.modes = probed.modes;
    }
    if !probed.permission_modes.is_empty() {
        state.supported_options.permission_modes = probed.permission_modes;
    }
    if crate::policy::canonicalize_chat_provider_id(&state.provider_id) == "cursor" {
        state.supported_options.permission_modes = crate::policy::expand_sparse_permission_modes(
            "cursor",
            state.supported_options.permission_modes.clone(),
        );
    }
    if !probed.thinking.is_none() {
        state.supported_options.thinking = probed.thinking;
    }
    if let Some(fast) = fast_modes_from_options(options) {
        state.supported_options.fast = fast;
    }
    if let Some(context) = context_modes_from_options(options) {
        state.supported_options.context = context;
    } else {
        state.supported_options.context.clear();
    }
    for option in options {
        let Some(current) = option
            .current_value
            .as_ref()
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let id = option.id.to_ascii_lowercase();
        if id == "model" || id == "models" {
            state.current_config.model = Some(current.clone());
        } else if id == "effort" || id == "thought_level" || id.contains("reason") {
            // Prefer effort/reasoning over boolean `thinking` when both are present.
            state.current_config.thinking = Some(current.clone());
        } else if is_thinking_config_id(&id) && state.current_config.thinking.is_none() {
            state.current_config.thinking = Some(current.clone());
        } else if is_fast_config_id(&id) {
            state.current_config.fast = Some(current.clone());
        } else if is_context_config_id(&id) {
            state.current_config.context = Some(current.clone());
        } else if is_permission_mode_config_id(&option.id) {
            apply_permission_current(state, current);
        } else if is_mode_config_id(&option.id) {
            state.current_config.mode = Some(current.clone());
            if state.is_cursor() && !current.eq_ignore_ascii_case("plan") {
                state.plan_document_active = false;
            }
        }
    }
    if fast_modes_from_options(options).is_some() {
        if let Some(model_id) = state.current_config.model.clone() {
            if let Some(model) = state
                .supported_options
                .models
                .iter_mut()
                .find(|item| item.id == model_id)
            {
                model.fast = true;
            }
        }
    }
    if state.is_droid() {
        apply_droid_fast_options(state);
        apply_droid_composer_modes(state);
    }
}

fn apply_droid_fast_options(state: &mut EventMapState) {
    if !state.supported_options.models.is_empty() {
        let models = std::mem::take(&mut state.supported_options.models);
        state.supported_options.models = crate::options::collapse_droid_fast_models(models);
        crate::options::overlay_droid_model_catalog(&mut state.supported_options.models);
    }
    crate::options::apply_droid_fast_current_config(
        &mut state.current_config,
        &state.supported_options.models,
    );
    if state.supported_options.fast.is_empty()
        && state
            .supported_options
            .models
            .iter()
            .any(|model| model.fast)
    {
        state.supported_options.fast =
            boolean_fast_modes(is_fast_on(state.current_config.fast.as_deref()));
    }
}

fn apply_droid_composer_modes(state: &mut EventMapState) {
    let modes = std::mem::take(&mut state.supported_options.modes);
    let permission_modes = std::mem::take(&mut state.supported_options.permission_modes);
    let (modes, permission_modes) =
        crate::options::probe::cli::droid::fold_droid_composer_options(modes, permission_modes);
    state.supported_options.modes = modes;
    state.supported_options.permission_modes = permission_modes;
    crate::options::probe::cli::droid::apply_droid_mode_permission_current_config(
        &mut state.current_config,
    );
}

fn apply_permission_current(state: &mut EventMapState, current: &str) {
    if crate::policy::is_plan_mode(Some(current)) {
        state.current_config.mode = Some("plan".into());
        return;
    }
    state.current_config.permission_mode =
        crate::policy::normalize_stored_permission(current).or_else(|| Some(current.to_string()));
}

fn is_thinking_config_id(id: &str) -> bool {
    id == "thinking"
        || id == "think"
        || id == "thought_level"
        || id == "effort"
        || id.contains("reason")
}

fn is_fast_config_id(id: &str) -> bool {
    id == "fast" || id == "fast-mode" || id == "fast_mode"
}

fn is_context_config_id(id: &str) -> bool {
    let compact = id.replace('_', "");
    compact == "context" || compact == "contextwindow"
}

fn context_modes_from_options(
    options: &[AgentConfigOption],
) -> Option<Vec<crate::contract::AgentMode>> {
    let option = options.iter().find(|item| {
        let id = item.id.to_ascii_lowercase();
        is_context_config_id(&id)
    })?;
    if option.options.len() < 2 {
        return None;
    }
    Some(
        option
            .options
            .iter()
            .map(|value| crate::contract::AgentMode {
                id: value.value.clone(),
                label: value
                    .name
                    .clone()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| value.value.clone()),
                is_default: option.current_value.as_deref() == Some(value.value.as_str()),
            })
            .collect(),
    )
}

fn fast_modes_from_options(
    options: &[AgentConfigOption],
) -> Option<Vec<crate::contract::AgentMode>> {
    let option = options.iter().find(|item| {
        let id = item.id.to_ascii_lowercase();
        is_fast_config_id(&id)
    })?;
    if !option.options.is_empty() {
        return Some(
            option
                .options
                .iter()
                .map(|value| crate::contract::AgentMode {
                    id: value.value.clone(),
                    label: value
                        .name
                        .clone()
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| value.value.clone()),
                    is_default: option.current_value.as_deref() == Some(value.value.as_str()),
                })
                .collect(),
        );
    }
    if option.r#type.eq_ignore_ascii_case("boolean") {
        let current = option.current_value.as_deref().unwrap_or("false");
        let on = current.eq_ignore_ascii_case("true")
            || current.eq_ignore_ascii_case("on")
            || current == "1";
        return Some(vec![
            crate::contract::AgentMode {
                id: "false".into(),
                label: "Off".into(),
                is_default: !on,
            },
            crate::contract::AgentMode {
                id: "true".into(),
                label: "On".into(),
                is_default: on,
            },
        ]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp_client::types::{
        AgentCapabilityState, AgentConfigOption, AgentConfigOptionValue, StreamDelta,
        ToolCallStatus, ToolCallUpdate,
    };
    use crate::contract::AgentAvailableCommand;
    use crate::contract::AgentToolKind;
    use crate::contract::AgentToolStatus;
    use crate::contract::{AgentToolParams, AgentToolResult};
    use crate::providers::text_parts::{reassemble, reassembled_text};

    fn state() -> EventMapState {
        EventMapState::new("gemini".into(), AgentCurrentConfig::default(), false)
    }

    fn payloads(state: &mut EventMapState, event: AcpSessionEvent) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if let Some(first) = map_event(state, Some("turn-1".into()), event) {
            out.push(first.payload);
        }
        while let Some(next) = state.pending.pop_front() {
            out.push(next.payload);
        }
        out
    }

    fn stream_delta(kind: &str, delta: &str) -> AcpSessionEvent {
        AcpSessionEvent::Stream(StreamDelta {
            role: "assistant".into(),
            kind: kind.into(),
            delta: delta.into(),
            done: false,
            usage: None,
            session_id: None,
        })
    }

    #[test]
    fn unclosed_answer_splits_at_a_new_tool_and_at_turn_end() {
        let mut state = state();
        let tool = |status| {
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "read".into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Read".into(),
                acp_kind: Some("read".into()),
                description: String::new(),
                status,
                raw_input: None,
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            })
        };
        let mut events = Vec::new();
        for event in [
            stream_delta("message", "checking"),
            tool(ToolCallStatus::Running),
            stream_delta("message", "found"),
            tool(ToolCallStatus::Completed),
            stream_delta("message", " it"),
            AcpSessionEvent::TurnEnd(AcpTurnStop::Completed),
        ] {
            events.extend(payloads(&mut state, event));
        }
        let [AgentEvent::TextChunk {
            part_id: opening, ..
        }, AgentEvent::PartClosed {
            part_id: closed_opening,
            ..
        }, AgentEvent::ToolCallStarted { .. }, AgentEvent::TextChunk {
            part_id: answer,
            offset: 0,
            ..
        }, AgentEvent::ToolCallCompleted { .. }, AgentEvent::TextChunk {
            part_id: continued,
            offset: 5,
            ..
        }, AgentEvent::PartClosed {
            part_id: closed_answer,
            ..
        }, AgentEvent::TurnCompleted { .. }] = events.as_slice()
        else {
            panic!("unexpected events: {events:?}")
        };
        assert_eq!(opening, closed_opening);
        assert_ne!(opening, answer);
        assert_eq!(answer, continued);
        assert_eq!(answer, closed_answer);
        let next = map_event(
            &mut state,
            Some("turn-2".into()),
            stream_delta("message", "next"),
        )
        .unwrap();
        assert!(
            matches!(next.payload, AgentEvent::TextChunk { part_id, offset: 0, .. } if &part_id != answer)
        );
    }

    #[test]
    fn finished_answer_after_thinking_emits_its_chunk_before_its_close() {
        let mut state = state();
        payloads(&mut state, stream_delta("thinking", "checking"));
        let events = payloads(
            &mut state,
            AcpSessionEvent::Stream(StreamDelta {
                role: "assistant".into(),
                kind: "message".into(),
                delta: "done".into(),
                done: true,
                usage: None,
                session_id: None,
            }),
        );
        assert!(matches!(events.as_slice(), [
            AgentEvent::PartClosed { part_id: thinking, .. },
            AgentEvent::TextChunk { part_id: answer, .. },
            AgentEvent::PartClosed { part_id: closed_answer, .. },
        ] if thinking != answer && answer == closed_answer));
    }

    #[test]
    fn s6_acp_reassembles_chunks_at_offsets() {
        let mut state = state();
        state.thinking_message_id = Some("think-msg".into());
        state.assistant_message_id = Some("ans-msg".into());
        let vendor_thinking = ["Think ", "café."];
        let vendor_answer = ["Hello ", "world."];
        let mut events = Vec::new();
        for text in vendor_thinking {
            events.extend(payloads(&mut state, stream_delta("thinking", text)));
        }
        for text in vendor_answer {
            events.extend(payloads(&mut state, stream_delta("message", text)));
        }

        for event in &events {
            if let AgentEvent::TextChunk {
                part_id,
                message_id,
                ordinal,
                ..
            } = event
            {
                assert_eq!(part_id, &format!("{message_id}:{ordinal}"));
            }
        }

        // Panics on a gap or an overlap in any part's offset sequence.
        let parts = reassemble(&events);
        assert_eq!(
            parts,
            vec![
                (
                    "think-msg:0".to_string(),
                    TextKind::Thinking,
                    vendor_thinking.concat()
                ),
                (
                    "ans-msg:0".to_string(),
                    TextKind::Answer,
                    vendor_answer.concat()
                ),
            ]
        );
        assert_eq!(
            reassembled_text(&events, TextKind::Thinking),
            vendor_thinking.concat()
        );
        assert_eq!(
            reassembled_text(&events, TextKind::Answer),
            vendor_answer.concat()
        );
    }

    #[test]
    fn envelope_has_turn_id_and_no_sequence() {
        let mut state = state();
        let envelope = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::SessionReady {
                acp_session_id: "acp-1".into(),
            },
        )
        .expect("session started");
        assert_eq!(envelope.turn_id.as_deref(), Some("turn-1"));
        assert!(!envelope.event_id.is_empty());
        let json = serde_json::to_value(&envelope).expect("serialize");
        assert!(json.get("sequence").is_none());
    }

    #[test]
    fn tool_call_closes_open_thinking_stream() {
        let mut state = state();
        state.thinking_message_id = Some("think-1".into());
        let part_id = state.parts.synthesized_id("think-1", TextKind::Thinking);
        let events = payloads(&mut state, AcpSessionEvent::SessionClosed { reason: None });
        assert!(matches!(
            events.first(),
            Some(AgentEvent::PartClosed { part_id: closed, .. }) if *closed == part_id
        ));
        assert!(matches!(events.get(1), Some(AgentEvent::SessionClosed)));
        assert!(state.thinking_message_id.is_none());
        assert!(state.parts.open_of(TextKind::Thinking).is_empty());
    }

    #[test]
    fn session_ready_is_not_dropped_during_replay() {
        assert!(!should_drop_replay(
            true,
            &AcpSessionEvent::SessionReady {
                acp_session_id: "s".into(),
            }
        ));
        assert!(should_drop_replay(
            true,
            &AcpSessionEvent::Stream(StreamDelta {
                role: "assistant".into(),
                kind: "message".into(),
                delta: "x".into(),
                done: false,
                usage: None,
                session_id: None,
            })
        ));
        assert!(!should_drop_replay(false, &AcpSessionEvent::LoadCompleted));
        assert!(!should_drop_replay(
            true,
            &AcpSessionEvent::AvailableCommandsUpdate(vec![AgentAvailableCommand {
                name: "plan".into(),
                description: "Create a plan".into(),
                hint: None,
            }])
        ));
    }

    #[test]
    fn load_completed_clears_replay_and_emits_nothing() {
        let mut state = EventMapState::new("gemini".into(), AgentCurrentConfig::default(), true);
        assert!(map_event(&mut state, None, AcpSessionEvent::LoadCompleted).is_none());
        assert!(!state.replaying);
    }

    #[test]
    fn session_ready_does_not_clear_replay() {
        let mut state =
            EventMapState::new("factory-droid".into(), AgentCurrentConfig::default(), true);
        let events = payloads(
            &mut state,
            AcpSessionEvent::SessionReady {
                acp_session_id: "s".into(),
            },
        );
        assert!(state.replaying);
        assert!(matches!(
            events.first(),
            Some(AgentEvent::SessionStarted { .. })
        ));
        assert!(payloads(
            &mut state,
            stream_delta("message", "Hello! How can I help?")
        )
        .is_empty());
    }

    #[test]
    fn follow_up_stream_strips_replayed_previous_answer() {
        let mut state =
            EventMapState::new("factory-droid".into(), AgentCurrentConfig::default(), false);
        let first = payloads(
            &mut state,
            stream_delta("message", "Hello! How can I help?"),
        );
        assert!(matches!(
            first.first(),
            Some(AgentEvent::TextChunk { text, .. }) if text == "Hello! How can I help?"
        ));
        let done = payloads(
            &mut state,
            AcpSessionEvent::Stream(StreamDelta {
                role: "assistant".into(),
                kind: "message".into(),
                delta: String::new(),
                done: true,
                usage: None,
                session_id: None,
            }),
        );
        assert!(done
            .iter()
            .any(|event| matches!(event, AgentEvent::PartClosed { .. })));

        assert!(payloads(
            &mut state,
            stream_delta("message", "Hello! How can I help?")
        )
        .is_empty());
        let next = payloads(&mut state, stream_delta("message", "这是 Atmos"));
        assert!(matches!(
            next.first(),
            Some(AgentEvent::TextChunk { text, .. }) if text == "这是 Atmos"
        ));
    }

    #[test]
    fn follow_up_snapshot_emits_only_the_suffix_beyond_last_answer() {
        let mut state =
            EventMapState::new("factory-droid".into(), AgentCurrentConfig::default(), false);
        let _ = payloads(
            &mut state,
            stream_delta("message", "Hello! How can I help?"),
        );
        let _ = payloads(
            &mut state,
            AcpSessionEvent::Stream(StreamDelta {
                role: "assistant".into(),
                kind: "message".into(),
                delta: String::new(),
                done: true,
                usage: None,
                session_id: None,
            }),
        );
        let next = payloads(
            &mut state,
            stream_delta("message", "Hello! How can I help?这是 Atmos"),
        );
        assert!(matches!(
            next.first(),
            Some(AgentEvent::TextChunk { text, .. }) if text == "这是 Atmos"
        ));
    }

    #[test]
    fn unknown_session_update_does_not_panic() {
        let mut state = state();
        let events = payloads(&mut state, AcpSessionEvent::LoadCompleted);
        assert!(events.is_empty());
        let events = payloads(
            &mut state,
            AcpSessionEvent::Stream(StreamDelta {
                role: "user".into(),
                kind: "message".into(),
                delta: "replay".into(),
                done: false,
                usage: None,
                session_id: None,
            }),
        );
        assert!(events.is_empty());
    }

    #[test]
    fn permission_requested_stays() {
        let mut state = state();
        let events = payloads(
            &mut state,
            AcpSessionEvent::PermissionRequest(crate::acp_client::types::PermissionRequest {
                request_id: "perm_1".into(),
                tool: "edit".into(),
                description: "edit file".into(),
                content_markdown: None,
                risk_level: crate::acp_client::types::RiskLevel::High,
                options: vec![crate::acp_client::types::PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow".into(),
                    kind: "allow_once".into(),
                }],
                questions: Vec::new(),
                plan_todos: Vec::new(),
            }),
        );
        assert!(matches!(
            events.first(),
            Some(AgentEvent::PermissionRequested { request }) if request.request_id == "perm_1"
        ));
    }

    #[test]
    fn config_changed_emits_atmos_current_config() {
        let mut state = state();
        let events = payloads(
            &mut state,
            AcpSessionEvent::ConfigOptionsUpdate(vec![AgentConfigOption {
                id: "models".into(),
                name: Some("Model".into()),
                description: None,
                category: None,
                r#type: "select".into(),
                current_value: Some("opus".into()),
                options: vec![AgentConfigOptionValue {
                    value: "opus".into(),
                    name: Some("Opus".into()),
                    description: None,
                }],
            }]),
        );
        let Some(AgentEvent::ConfigChanged { config }) = events.first() else {
            panic!("expected config changed");
        };
        assert_eq!(config["model"], "opus");
        assert!(config.get("config_options").is_none());
        assert_eq!(state.current_config.model.as_deref(), Some("opus"));
        assert_eq!(state.supported_options.models.len(), 1);
    }

    #[test]
    fn droid_collapses_fast_mode_siblings_into_fast_option() {
        let mut state =
            EventMapState::new("factory-droid".into(), AgentCurrentConfig::default(), false);
        payloads(
            &mut state,
            AcpSessionEvent::ConfigOptionsUpdate(vec![AgentConfigOption {
                id: "model".into(),
                name: Some("Model".into()),
                description: None,
                category: None,
                r#type: "select".into(),
                current_value: Some("gpt-5.6-sol-fast".into()),
                options: vec![
                    AgentConfigOptionValue {
                        value: "gpt-5.6-sol".into(),
                        name: Some("GPT-5.6 Sol".into()),
                        description: None,
                    },
                    AgentConfigOptionValue {
                        value: "gpt-5.6-sol-fast".into(),
                        name: Some("GPT-5.6 Sol Fast Mode".into()),
                        description: None,
                    },
                    AgentConfigOptionValue {
                        value: "gpt-6-astra".into(),
                        name: Some("GPT-6 Astra".into()),
                        description: None,
                    },
                ],
            }]),
        );
        assert_eq!(
            state
                .supported_options
                .models
                .iter()
                .map(|model| (model.id.as_str(), model.label.as_str(), model.fast))
                .collect::<Vec<_>>(),
            vec![
                ("gpt-5.6-sol", "GPT-5.6 Sol", true),
                ("gpt-6-astra", "GPT-6 Astra", false),
            ]
        );
        assert!(state.supported_options.models[0].is_default);
        assert_eq!(state.current_config.model.as_deref(), Some("gpt-5.6-sol"));
        assert_eq!(state.current_config.fast.as_deref(), Some("true"));
        assert_eq!(state.supported_options.fast.len(), 2);
        assert_eq!(state.supported_options.fast[1].id, "true");
    }

    #[test]
    fn permission_mode_config_option_updates_current_config() {
        let mut state = state();
        payloads(
            &mut state,
            AcpSessionEvent::ConfigOptionsUpdate(vec![AgentConfigOption {
                id: "permissionMode".into(),
                name: Some("Permission".into()),
                description: None,
                category: None,
                r#type: "select".into(),
                current_value: Some("plan".into()),
                options: vec![
                    AgentConfigOptionValue {
                        value: "default".into(),
                        name: Some("Normal".into()),
                        description: None,
                    },
                    AgentConfigOptionValue {
                        value: "plan".into(),
                        name: Some("Plan".into()),
                        description: None,
                    },
                ],
            }]),
        );
        assert_eq!(state.current_config.mode.as_deref(), Some("plan"));
        assert!(state.current_config.permission_mode.is_none());
        assert_eq!(state.supported_options.permission_modes.len(), 1);
        assert_eq!(state.supported_options.permission_modes[0].id, "ask_always");
        assert_eq!(state.supported_options.modes.len(), 1);
        assert_eq!(state.supported_options.modes[0].id, "plan");
    }

    #[test]
    fn capabilities_update_is_not_a_chat_event() {
        let mut state = state();
        let events = payloads(
            &mut state,
            AcpSessionEvent::CapabilitiesUpdate(
                crate::acp_client::types::AgentCapabilitiesSnapshot {
                    session_list: AgentCapabilityState::unsupported(None),
                    session_resume: AgentCapabilityState::supported(),
                    session_close: AgentCapabilityState::supported(),
                    logout: AgentCapabilityState::unsupported(None),
                    config_options: AgentCapabilityState::supported(),
                    session_info_update: AgentCapabilityState::unsupported(None),
                    load_session: AgentCapabilityState::supported(),
                },
            ),
        );
        assert!(events.is_empty());
        assert_eq!(state.capabilities.resume, Capability::Supported);
        assert_eq!(state.capabilities.steer, Capability::Unsupported);
    }

    #[test]
    fn s8_tool_call_maps_to_agent_tool_envelope() {
        let mut state = state();
        let envelope = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "tc_1".into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Bash".into(),
                description: String::new(),
                acp_kind: None,
                status: ToolCallStatus::Completed,
                raw_input: Some(serde_json::json!({"command": "ls -la"})),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: Some(serde_json::json!({"output": "ok", "exit_code": 0})),
                detail: None,
            }),
        )
        .expect("tool envelope");
        let json = serde_json::to_value(&envelope).expect("serialize");
        assert_eq!(json["payload"]["type"], "tool_call_completed");
        assert!(json.get("source").is_none());
        assert!(json["payload"].get("source").is_none());
        assert!(json["payload"]["tool_call"].get("native").is_none());
        assert!(json["payload"]["tool_call"].get("input").is_none());
        let AgentEvent::ToolCallCompleted { tool_call } = envelope.payload else {
            panic!("expected tool completed");
        };
        assert_eq!(tool_call.kind, AgentToolKind::Execute);
        assert!(matches!(
            tool_call.params,
            AgentToolParams::Execute { ref command, .. } if command == "ls -la"
        ));
        assert!(matches!(
            tool_call.result,
            Some(AgentToolResult::Execute { .. })
        ));
    }

    #[test]
    fn cursor_nested_parent_tool_use_id_stays_on_the_child() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("testdata/cursor_nested_parent_tool.json")).unwrap();
        let parent = fixture["toolCall"]["_meta"]["claudeCode"]["parentToolUseId"]
            .as_str()
            .unwrap();
        let mut state = EventMapState::new("cursor".into(), AgentCurrentConfig::default(), false);
        let envelope = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "child_read".into(),
                parent_tool_call_id: Some(parent.to_string()),
                session_id: None,
                tool: "Read".into(),
                description: "Read README.md".into(),
                acp_kind: Some("read".into()),
                status: ToolCallStatus::Completed,
                raw_input: Some(serde_json::json!({ "path": "README.md" })),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        )
        .expect("nested read");
        let AgentEvent::ToolCallCompleted { tool_call } = envelope.payload else {
            panic!("expected completed nested read, got {:?}", envelope.payload);
        };
        assert_eq!(
            tool_call.parent_tool_call_id.as_deref(),
            Some("parent_task")
        );
        assert_eq!(tool_call.kind, AgentToolKind::Read);
    }

    #[test]
    fn grok_background_subagent_survives_parent_turn_end() {
        let mut state =
            EventMapState::new("grok-build".into(), AgentCurrentConfig::default(), false);
        let dispatch = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "tc_sub".into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "spawn_subagent".into(),
                description: "Inspect test coverage".into(),
                acp_kind: None,
                status: ToolCallStatus::Completed,
                raw_input: Some(serde_json::json!({
                    "description": "Inspect test coverage",
                    "subagent_type": "explore"
                })),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: Some(serde_json::json!({
                    "task_id": "sa-1",
                    "status": "running"
                })),
                detail: None,
            }),
        )
        .expect("subagent dispatch");
        let AgentEvent::ToolCallStarted { tool_call } = dispatch.payload else {
            panic!("expected started dispatch, got {:?}", dispatch.payload);
        };
        assert_eq!(tool_call.status, AgentToolStatus::Running);
        assert!(state.overlay.grok_tasks.contains_key("sa-1"));

        state.persistence = Some(crate::contract::AgentPersistenceHandle::new("sess_parent"));
        let turn_end = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::TurnEnd(AcpTurnStop::Completed),
        );
        assert!(matches!(
            turn_end.as_ref().map(|event| &event.payload),
            Some(AgentEvent::TurnCompleted { .. })
        ));
        assert!(state.overlay.grok_tasks.contains_key("sa-1"));
        assert!(state.overlay.grok_tasks.contains_key("tc_sub"));

        let spawned: serde_json::Value =
            serde_json::from_str(include_str!("../grok/testdata/subagent_spawned.json")).unwrap();
        map_xai_subagent(
            &mut state,
            Some("turn-1".into()),
            "_x.ai/session_notification",
            spawned,
        )
        .expect("spawned after TurnEnd");

        let child_text = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::Stream(StreamDelta {
                role: "assistant".into(),
                kind: "message".into(),
                delta: "hello from child".into(),
                done: false,
                usage: None,
                session_id: Some("sa-1".into()),
            }),
        )
        .expect("child stream after TurnEnd");
        let AgentEvent::TextChunk {
            parent_part_id,
            kind: TextKind::Answer,
            ..
        } = child_text.payload
        else {
            panic!("expected parented child text, got {:?}", child_text.payload);
        };
        assert_eq!(parent_part_id.as_deref(), Some("tc_sub"));

        let child_tool_events = payloads(
            &mut state,
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "child_read".into(),
                parent_tool_call_id: None,
                session_id: Some("sa-1".into()),
                tool: "Read".into(),
                description: "hello2.txt".into(),
                acp_kind: Some("read".into()),
                status: ToolCallStatus::Completed,
                raw_input: Some(serde_json::json!({ "path": "hello2.txt" })),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        );
        let child_call = child_tool_events
            .iter()
            .find_map(|event| match event {
                AgentEvent::ToolCallCompleted { tool_call }
                | AgentEvent::ToolCallStarted { tool_call }
                | AgentEvent::ToolCallUpdated { tool_call } => Some(tool_call),
                _ => None,
            })
            .expect("child tool after TurnEnd");
        assert_eq!(child_call.parent_tool_call_id.as_deref(), Some("tc_sub"));

        let finished: serde_json::Value =
            serde_json::from_str(include_str!("../grok/testdata/subagent_finished.json")).unwrap();
        let done = map_xai_subagent(
            &mut state,
            Some("turn-1".into()),
            "_x.ai/session_notification",
            finished,
        )
        .expect("finished after TurnEnd");
        let AgentEvent::ToolCallCompleted { tool_call } = done.payload else {
            panic!("expected completed spawn, got {:?}", done.payload);
        };
        assert_eq!(tool_call.tool_call_id, "tc_sub");
        assert_eq!(tool_call.status, AgentToolStatus::Completed);
        match tool_call.result {
            Some(AgentToolResult::Text { text }) => assert_eq!(text, "hello from child"),
            other => panic!("expected child output on the spawn, got {other:?}"),
        }
    }

    #[test]
    fn later_tool_call_update_without_kind_keeps_search() {
        use crate::acp_client::types::AgentToolCallContentItem;

        let mut state = state();
        let started = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "tc_dsh".into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Search".into(),
                description: "Check LLM providers, DB backend, app names".into(),
                acp_kind: Some("search".into()),
                status: ToolCallStatus::Running,
                raw_input: None,
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        )
        .expect("started");
        let AgentEvent::ToolCallStarted { tool_call } = started.payload else {
            panic!("expected started");
        };
        assert_eq!(tool_call.kind, AgentToolKind::Search);

        let done = map_event(
            &mut state,
            Some("turn-1".into()),
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: "tc_dsh".into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Tool".into(),
                description: String::new(),
                acp_kind: Some("other".into()),
                status: ToolCallStatus::Completed,
                raw_input: None,
                content: vec![AgentToolCallContentItem::Text {
                    text: "crates/llm/src/lib.rs:12: Provider".into(),
                }],
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        )
        .expect("completed");
        let AgentEvent::ToolCallCompleted { tool_call } = done.payload else {
            panic!("expected completed");
        };
        assert_eq!(tool_call.kind, AgentToolKind::Search);
        assert_eq!(
            tool_call.title.as_deref(),
            Some("Check LLM providers, DB backend, app names")
        );
        assert!(matches!(
            tool_call.result,
            Some(AgentToolResult::Text { .. }) | Some(AgentToolResult::SearchHits { .. })
        ));
    }

    #[test]
    fn grok_acp_usage_fills_window_from_catalog() {
        use crate::acp_client::types::AgentUsage;
        let mut state =
            EventMapState::new("grok-build".into(), AgentCurrentConfig::default(), false);
        state.current_config.model = Some("grok-4.6".into());
        state.load_model_context_windows(&serde_json::json!({
            "availableModels": [{
                "modelId": "grok-4.6",
                "_meta": { "totalContextTokens": 500_000 }
            }]
        }));
        let events = payloads(
            &mut state,
            AcpSessionEvent::Usage(AgentUsage {
                used: Some(12_000),
                size: None,
                cost: None,
            }),
        );
        let Some(AgentEvent::ContextUsageUpdated { usage }) = events.first() else {
            panic!("expected ContextUsageUpdated, got {events:?}");
        };
        assert_eq!(usage.used, 12_000);
        assert_eq!(usage.context_window, Some(500_000));
    }

    #[test]
    fn cursor_acp_usage_update_maps_used_and_size() {
        use crate::acp_client::types::AgentUsage;
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("testdata/cursor_usage_update.json"))
                .expect("cursor usage fixture");
        let update = &raw["params"]["update"];
        let used = update["used"].as_u64().expect("used");
        let size = update["size"].as_u64().expect("size");
        let mut state = EventMapState::new("cursor".into(), AgentCurrentConfig::default(), false);
        let events = payloads(
            &mut state,
            AcpSessionEvent::Usage(AgentUsage {
                used: Some(used),
                size: Some(size),
                cost: None,
            }),
        );
        let Some(AgentEvent::ContextUsageUpdated { usage }) = events.first() else {
            panic!("expected ContextUsageUpdated, got {events:?}");
        };
        assert_eq!(usage.used, 18_432);
        assert_eq!(usage.context_window, Some(200_000));
        // Not inverted: used stays occupancy, size stays window.
        assert!(usage.used < usage.context_window.unwrap());
    }

    #[test]
    fn cursor_create_plan_suppresses_companion_session_plan() {
        let mut state = EventMapState::new(
            "cursor".into(),
            AgentCurrentConfig {
                mode: Some("plan".into()),
                ..AgentCurrentConfig::default()
            },
            false,
        );
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("testdata/cursor_create_plan.json"))
                .expect("fixture");
        let events = payloads(
            &mut state,
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: raw["toolCallId"].as_str().unwrap().into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Tool".into(),
                description: raw["title"].as_str().unwrap_or("").into(),
                acp_kind: Some("other".into()),
                status: ToolCallStatus::Completed,
                raw_input: Some(raw["rawInput"].clone()),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        );
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::ToolCallCompleted { tool_call }
                    if tool_call.kind == AgentToolKind::PlanDocument
            )),
            "expected PlanDocument tool, got {events:?}"
        );
        assert!(state.plan_document_active);

        // Companion session/update plan (5 pending todos) must NOT become PlanUpdated.
        let companion = payloads(
            &mut state,
            AcpSessionEvent::Plan(crate::acp_client::types::AgentPlan {
                entries: (0..5)
                    .map(|i| crate::acp_client::types::AgentPlanEntry {
                        content: format!("Next step {i}"),
                        priority: "medium".into(),
                        status: "pending".into(),
                    })
                    .collect(),
            }),
        );
        assert!(
            companion.is_empty(),
            "plan-phase session plan must not drive execution dock, got {companion:?}"
        );

        // updateTodos still folds into live PlanUpdated.
        let todo_raw: serde_json::Value =
            serde_json::from_str(include_str!("testdata/cursor_update_todos.json"))
                .expect("todos fixture");
        let todo_events = payloads(
            &mut state,
            AcpSessionEvent::ToolCall(ToolCallUpdate {
                tool_call_id: todo_raw["toolCallId"].as_str().unwrap().into(),
                parent_tool_call_id: None,
                session_id: None,
                tool: "Tool".into(),
                description: todo_raw["title"].as_str().unwrap_or("").into(),
                acp_kind: Some("other".into()),
                status: ToolCallStatus::Completed,
                raw_input: Some(todo_raw["rawInput"].clone()),
                content: Vec::new(),
                locations: Vec::new(),
                raw_output: None,
                detail: None,
            }),
        );
        assert!(
            todo_events
                .iter()
                .any(|event| matches!(event, AgentEvent::PlanUpdated { .. })),
            "updateTodos must still drive PlanUpdated, got {todo_events:?}"
        );
        assert!(!state.plan_document_active);
    }

    #[test]
    fn non_cursor_session_plan_still_emits_plan_updated() {
        let mut state = state();
        let events = payloads(
            &mut state,
            AcpSessionEvent::Plan(crate::acp_client::types::AgentPlan {
                entries: vec![crate::acp_client::types::AgentPlanEntry {
                    content: "Do work".into(),
                    priority: "medium".into(),
                    status: "pending".into(),
                }],
            }),
        );
        assert!(matches!(
            events.first(),
            Some(AgentEvent::PlanUpdated { .. })
        ));
    }
}
