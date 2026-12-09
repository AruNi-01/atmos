//! Apply inbound `AgentEvent`s onto `transcript.jsonl` / `live.jsonl` and live `AgentChatEvent`s.
//! This is the chat ingest path — not Atmos Project.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use agent::providers::{chat_provider_kind, ChatProviderKind};
use agent::{
    apply_droid_fast_current_config, apply_droid_mode_permission_current_config,
    apply_grok_fast_current_config, attach_grok_goal_child, attach_grok_workflow_agent,
    boolean_fast_modes, canonicalize_chat_provider_id, collapse_droid_fast_models,
    collapse_grok_fast_models, droid_fast_base, encode_droid_fast_model, encode_grok_fast_model,
    fold_droid_composer_options, grok_fast_base, is_droid_chat_provider, is_grok_chrome_tool,
    looks_like_grok_goal_child, merge_grok_goal, merge_grok_workflow, overlay_droid_model_catalog,
    AgentAvailableCommand, AgentEvent, AgentEventEnvelope, AgentMode, AgentModel,
    AgentRuntimeConfigUpdate, AgentRuntimeControl, AgentThinkingSupport, AgentTool, Capability,
    GrokGoal, GrokWorkflow, SessionOpOutcome, TextKind, TurnStop,
};
use chrono::Utc;
use serde::Deserialize;
use tokio::sync::{broadcast, Mutex};

use crate::error::Result;

use super::store::AgentChatStore;
use super::types::{
    advertised_option_for_kind, apply_context_usage, apply_text_offset, config_kind_matches,
    config_values_equal, elapsed_ms, keep_pending_session_selection, map_advertised_select_value,
    merge_session_usage, message_part_fold_id, parse_session_usage, parse_turn_usage,
    pending_context_change, pending_fast_change, pending_permission_mode_change,
    pending_session_config_change, pending_thinking_change, resolve_session_config_select,
    sort_parts_by_recorded_ordinals, AgentChatEvent, AgentChatMeta, AgentChatPayload,
    AgentChatSessionOpOutcome, AgentChatSnapshot, FoldedMessage, MessagePart, Part, PartBody,
    PendingPermission, PendingSessionOp, ResolvedSessionConfig, RuntimeStatus,
    SessionAdvertisedOption, SessionAdvertisedOptionValue, SessionConfigChange, SessionHintTone,
    ToolCallState, TranscriptEnvelope, TranscriptEvent, TurnStatus,
    SESSION_HINT_MODEL_SWITCH_FAILED, SESSION_HINT_MODE_SWITCH_FAILED,
};

/// Cap for non-text recent events. Text is recovered by per-part backfill, not this ring.
pub(super) const RECENT_EVENT_CAP: usize = 2048;

pub(super) struct TrackedPart {
    pub turn_id: String,
    pub part: Part,
    pub opened_at: chrono::DateTime<Utc>,
}

pub(super) struct RuntimeState {
    pub(super) current_turn_id: Option<String>,
    /// Survives `TurnCompleted` so Grok background-wakeup streams (no live
    /// prompt) attach to the user turn instead of `turn_id=unknown`.
    pub(super) last_turn_id: Option<String>,
    pub(super) pending_permission: Option<PendingPermission>,
    pub(super) pending_session_op: Option<PendingSessionOp>,
    pub(super) parts: HashMap<String, TrackedPart>,
    // Provider message IDs can change several times in one displayed turn.
    // Keep counting across settlement too, for agents that wake the same turn.
    next_part_ordinal: u32,
    pub(super) known_turns: std::collections::HashSet<String>,
    pub(super) last_activity: Instant,
    pub(super) turn_started_at: Option<chrono::DateTime<Utc>>,
    pub(super) thinking_started_at: Option<chrono::DateTime<Utc>>,
    pub(super) thinking_ms: u64,
    pub(super) last_thinking_segment_ms: u64,
    pub(super) turn_usage: Option<super::types::TurnUsage>,
    /// High-frequency persist landed; WS should emit `TurnSnapshot` on the merge tick.
    pub(super) snapshot_dirty: bool,
}

impl RuntimeState {
    pub(super) fn new(current_turn_id: Option<String>) -> Self {
        let mut known_turns = std::collections::HashSet::new();
        if let Some(id) = current_turn_id.as_ref() {
            known_turns.insert(id.clone());
        }
        Self {
            last_turn_id: current_turn_id.clone(),
            current_turn_id,
            pending_permission: None,
            pending_session_op: None,
            parts: HashMap::new(),
            next_part_ordinal: 0,
            known_turns,
            last_activity: Instant::now(),
            turn_started_at: None,
            thinking_started_at: None,
            thinking_ms: 0,
            last_thinking_segment_ms: 0,
            turn_usage: None,
            snapshot_dirty: false,
        }
    }

    fn take_part_ordinal(&mut self) -> u32 {
        let ordinal = self.next_part_ordinal;
        self.next_part_ordinal = ordinal.saturating_add(1);
        ordinal
    }

    pub(super) fn begin_turn(&mut self, turn_id: String, started_at: chrono::DateTime<Utc>) {
        self.known_turns.insert(turn_id.clone());
        self.current_turn_id = Some(turn_id.clone());
        self.last_turn_id = Some(turn_id);
        self.turn_started_at = Some(started_at);
        self.thinking_started_at = None;
        self.thinking_ms = 0;
        self.last_thinking_segment_ms = 0;
        self.turn_usage = None;
    }

    pub(super) fn persist_turn_id(&self, adapter_turn_id: Option<&str>) -> String {
        const UNKNOWN: &str = "unknown";
        let usable = |id: &str| {
            let id = id.trim();
            (!id.is_empty() && id != UNKNOWN).then(|| id.to_string())
        };
        self.current_turn_id
            .as_deref()
            .and_then(usable)
            .or_else(|| adapter_turn_id.and_then(usable))
            .or_else(|| self.last_turn_id.as_deref().and_then(usable))
            .unwrap_or_else(|| UNKNOWN.to_string())
    }

    fn ensure_turn_clock(&mut self) {
        if self.current_turn_id.is_some() && self.turn_started_at.is_none() {
            self.turn_started_at = Some(Utc::now());
        }
    }

    fn mark_thinking(&mut self, previous_activity: Instant) {
        if self.thinking_started_at.is_some() {
            return;
        }
        // Droid ACP buffers `thinking-text-delta` until `streaming-complete`, then
        // dumps one fat thought chunk. Count from the last chat event so
        // "Thought for Ns" matches wall time instead of the dump (~1s).
        let gap = previous_activity
            .elapsed()
            .min(Duration::from_secs(30 * 60));
        let mut start = Utc::now()
            - chrono::Duration::from_std(gap).unwrap_or_else(|_| chrono::Duration::zero());
        if let Some(turn) = self.turn_started_at {
            if start < turn {
                start = turn;
            }
        }
        self.thinking_started_at = Some(start);
    }

    fn close_thinking(&mut self) -> u64 {
        if let Some(start) = self.thinking_started_at.take() {
            let ms = u64::try_from((Utc::now() - start).num_milliseconds().max(0)).unwrap_or(0);
            self.thinking_ms = self.thinking_ms.saturating_add(ms);
            if ms > 0 {
                self.last_thinking_segment_ms = ms;
            }
            ms
        } else {
            0
        }
    }

    fn take_last_thinking_segment_ms(&mut self) -> Option<u64> {
        let ms = self.last_thinking_segment_ms;
        self.last_thinking_segment_ms = 0;
        (ms > 0).then_some(ms)
    }

    fn finish_timing(&mut self) -> (u64, u64, u64) {
        let closed = self.close_thinking();
        let last_segment_ms = if closed > 0 {
            closed
        } else {
            self.last_thinking_segment_ms
        };
        let worked_ms = self
            .turn_started_at
            .take()
            .map(|start| u64::try_from((Utc::now() - start).num_milliseconds().max(0)).unwrap_or(0))
            .unwrap_or(0);
        let thinking_ms = self.thinking_ms;
        self.thinking_ms = 0;
        self.last_thinking_segment_ms = 0;
        (worked_ms, thinking_ms, last_segment_ms)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_event(
    chat_id: &str,
    envelope: AgentEventEnvelope,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let adapter_event_id = envelope.event_id.clone();
    let adapter_turn_id = envelope.turn_id.clone();
    let emit = |payload: AgentChatPayload| -> Result<()> {
        emit_live_ids(
            chat_id,
            payload,
            store,
            events,
            recent_events,
            Some(adapter_event_id.clone()),
            adapter_turn_id.clone(),
        )
    };
    let emit_host = |payload: AgentChatPayload| -> Result<()> {
        emit_live(chat_id, payload, store, events, recent_events)
    };
    let previous_activity = {
        let mut state = state.lock().await;
        let previous_activity = state.last_activity;
        state.last_activity = Instant::now();
        state.ensure_turn_clock();
        previous_activity
    };
    match envelope.payload {
        AgentEvent::SessionStarted { persistence_handle } => {
            store.update_meta(chat_id, |meta| {
                if let Some(handle) = persistence_handle.clone() {
                    if meta.id == handle {
                        tracing::warn!("refusing to store persistence handle equal to chat id");
                    } else {
                        meta.persistence_handle = Some(handle);
                    }
                }
                if meta.runtime_status == RuntimeStatus::Starting {
                    meta.runtime_status = RuntimeStatus::Ready;
                }
                inject_session_op_commands(&meta.provider_id, &mut meta.available_commands);
            })?;
            let injected = store.get_meta(chat_id)?.available_commands;
            emit(AgentChatPayload::RuntimeStatus {
                status: RuntimeStatus::Ready,
                persistence_handle,
            })?;
            if !injected.is_empty() {
                emit(AgentChatPayload::AvailableCommandsUpdated { commands: injected })?;
            }
        }
        AgentEvent::TextChunk {
            part_id,
            message_id,
            parent_part_id,
            ordinal: _,
            kind,
            offset,
            text,
        } => {
            apply_text_chunk(
                chat_id,
                adapter_event_id.clone(),
                adapter_turn_id.as_deref(),
                previous_activity,
                part_id,
                message_id,
                parent_part_id,
                kind,
                offset,
                text,
                store,
                state,
                events,
                recent_events,
            )
            .await?;
        }
        AgentEvent::PartClosed {
            part_id,
            duration_ms,
        } => {
            apply_part_closed(
                chat_id,
                adapter_event_id.clone(),
                adapter_turn_id.as_deref(),
                part_id,
                duration_ms,
                store,
                state,
                &emit_host,
            )
            .await?;
        }
        AgentEvent::ToolCallStarted { tool_call } => {
            persist_tool(
                store,
                state,
                chat_id,
                tool_call.clone(),
                &emit_host,
                Some(adapter_event_id.clone()),
                adapter_turn_id.as_deref(),
            )
            .await?;
            emit(AgentChatPayload::ToolCallStarted {
                tool_call: tool_call.clone(),
            })?;
            maybe_emit_grok_chrome_from_tool(store, chat_id, &tool_call, &emit_host)?;
        }
        AgentEvent::ToolCallUpdated { tool_call } => {
            persist_tool(
                store,
                state,
                chat_id,
                tool_call.clone(),
                &emit_host,
                Some(adapter_event_id.clone()),
                adapter_turn_id.as_deref(),
            )
            .await?;
            maybe_emit_grok_chrome_from_tool(store, chat_id, &tool_call, &emit_host)?;
        }
        AgentEvent::ToolCallCompleted { tool_call } => {
            persist_tool(
                store,
                state,
                chat_id,
                tool_call.clone(),
                &emit_host,
                Some(adapter_event_id.clone()),
                adapter_turn_id.as_deref(),
            )
            .await?;
            emit(AgentChatPayload::ToolCallCompleted {
                tool_call: tool_call.clone(),
            })?;
            maybe_emit_grok_chrome_from_tool(store, chat_id, &tool_call, &emit_host)?;
        }
        AgentEvent::ToolCallFailed { tool_call, error } => {
            persist_tool(
                store,
                state,
                chat_id,
                tool_call.clone(),
                &emit_host,
                Some(adapter_event_id.clone()),
                adapter_turn_id.as_deref(),
            )
            .await?;
            emit(AgentChatPayload::ToolCallFailed {
                tool_call: tool_call.clone(),
                error,
            })?;
            maybe_emit_grok_chrome_from_tool(store, chat_id, &tool_call, &emit_host)?;
        }
        AgentEvent::GrokGoalUpdated { goal } => {
            let grok_goal = persist_grok_goal(store, chat_id, goal)?;
            emit(AgentChatPayload::GrokGoalUpdated { grok_goal })?;
        }
        AgentEvent::GrokWorkflowUpdated { workflow } => {
            let grok_workflow = persist_grok_workflow(store, chat_id, workflow)?;
            emit(AgentChatPayload::GrokWorkflowUpdated { grok_workflow })?;
        }
        AgentEvent::PlanUpdated { plan } => {
            let turn_id = state
                .lock()
                .await
                .persist_turn_id(adapter_turn_id.as_deref());
            let ordinal = upsert_plan_part(state, turn_id.clone(), plan.clone()).await;
            store.append_record(
                chat_id,
                &TranscriptEnvelope::with_id(
                    adapter_event_id.clone(),
                    turn_id,
                    TranscriptEvent::Plan {
                        plan: plan.clone(),
                        ordinal: Some(ordinal),
                    },
                ),
            )?;
        }
        AgentEvent::PermissionRequested { request } => {
            let turn_id = state
                .lock()
                .await
                .persist_turn_id(adapter_turn_id.as_deref());
            let pending = PendingPermission {
                request_id: request.request_id,
                tool: request.tool,
                description: request.description,
                content_markdown: request.content_markdown,
                options: request.options,
                questions: request.questions,
                plan_todos: request.plan_todos,
                status: "pending".into(),
            };
            let ordinal = {
                let mut state = state.lock().await;
                state.pending_permission = Some(pending.clone());
                state.take_part_ordinal()
            };
            store.append_record(
                chat_id,
                &TranscriptEnvelope::with_id(
                    adapter_event_id.clone(),
                    turn_id,
                    TranscriptEvent::Permission {
                        ordinal: Some(ordinal),
                        request: pending.clone(),
                    },
                ),
            )?;
            store.update_meta(chat_id, |meta| {
                meta.runtime_status = RuntimeStatus::WaitingPermission;
            })?;
            emit(AgentChatPayload::PermissionRequested { request: pending })?;
        }
        AgentEvent::PermissionResolved {
            request_id,
            option_id,
        } => {
            let turn_id = state
                .lock()
                .await
                .persist_turn_id(adapter_turn_id.as_deref());
            let mut resolved = state.lock().await.pending_permission.clone().unwrap_or(
                super::types::PendingPermission {
                    request_id: request_id.clone(),
                    tool: String::new(),
                    description: String::new(),
                    content_markdown: None,
                    options: Vec::new(),
                    questions: Vec::new(),
                    plan_todos: Vec::new(),
                    status: "resolved".into(),
                },
            );
            resolved.status = "resolved".into();
            state.lock().await.pending_permission = None;
            store.append_record(
                chat_id,
                &TranscriptEnvelope::with_id(
                    adapter_event_id.clone(),
                    turn_id,
                    TranscriptEvent::Permission {
                        request: resolved,
                        ordinal: None,
                    },
                ),
            )?;
            store.update_meta(chat_id, |meta| {
                if !matches!(meta.runtime_status, RuntimeStatus::Closed) {
                    meta.runtime_status = RuntimeStatus::RunningTurn;
                }
            })?;
            emit(AgentChatPayload::PermissionResolved {
                request_id,
                option_id,
            })?;
        }
        AgentEvent::SessionOpRequested { request } => {
            let pending = PendingSessionOp {
                request: request.clone(),
                selected_turn_id: None,
            };
            state.lock().await.pending_session_op = Some(pending.clone());
            store.update_meta(chat_id, |meta| {
                meta.pending_session_op = Some(pending);
            })?;
            emit(AgentChatPayload::SessionOpRequested { request })?;
        }
        AgentEvent::SessionOpResolved {
            request_id,
            option_id,
            outcome,
        } => {
            state.lock().await.pending_session_op = None;
            store.update_meta(chat_id, |meta| {
                meta.pending_session_op = None;
            })?;
            emit(AgentChatPayload::SessionOpResolved {
                request_id,
                option_id,
                outcome: session_op_outcome_wire(&outcome),
                error: match &outcome {
                    SessionOpOutcome::Failed { message } => Some(message.clone()),
                    _ => None,
                },
            })?;
        }
        AgentEvent::TurnCompleted { turn_id, stop } => {
            finish_turn(
                chat_id,
                turn_id,
                match stop {
                    TurnStop::Canceled => TurnStatus::Canceled,
                    TurnStop::Failed => TurnStatus::Failed,
                    TurnStop::Completed => TurnStatus::Completed,
                },
                None,
                store,
                state,
                &emit,
                Some(adapter_event_id.clone()),
            )
            .await?;
        }
        AgentEvent::TurnCanceled { turn_id } => {
            finish_turn(
                chat_id,
                turn_id,
                TurnStatus::Canceled,
                None,
                store,
                state,
                &emit,
                Some(adapter_event_id.clone()),
            )
            .await?;
        }
        AgentEvent::TurnFailed { turn_id, error } => {
            finish_turn(
                chat_id,
                turn_id,
                TurnStatus::Failed,
                Some(error),
                store,
                state,
                &emit,
                Some(adapter_event_id.clone()),
            )
            .await?;
        }
        AgentEvent::SessionClosed => {
            store.update_meta(chat_id, |meta| {
                meta.runtime_status = RuntimeStatus::Closed;
                meta.pending_session_op = None;
            })?;
            let closed_parts = {
                let mut state = state.lock().await;
                state.pending_permission = None;
                state.pending_session_op = None;
                let now = Utc::now();
                let thinking_duration = {
                    let host = state.close_thinking();
                    let segment = state.take_last_thinking_segment_ms();
                    if host > 0 {
                        Some(host)
                    } else {
                        segment
                    }
                };
                let mut closed = Vec::new();
                for tracked in state.parts.values_mut() {
                    if tracked.part.closed_at.is_some() {
                        continue;
                    }
                    tracked.part.closed_at = Some(now);
                    let thinking = matches!(
                        tracked.part.body,
                        PartBody::Text {
                            kind: TextKind::Thinking,
                            ..
                        }
                    );
                    let duration_ms = thinking.then_some(thinking_duration).flatten();
                    let finished = text_part_finished(&tracked.part, duration_ms);
                    closed.push((
                        tracked.turn_id.clone(),
                        tracked.part.id.clone(),
                        finished,
                        duration_ms,
                        tracked.opened_at,
                    ));
                }
                closed
            };
            for (turn_id, part_id, finished, duration_ms, opened_at) in closed_parts {
                if let Some(finished) = finished {
                    store.append_record(
                        chat_id,
                        &TranscriptEnvelope::at(turn_id, opened_at, finished),
                    )?;
                }
                emit(AgentChatPayload::PartClosed {
                    part_id,
                    duration_ms,
                })?;
            }
            store.close_leftover_open_parts(chat_id)?;
            emit(AgentChatPayload::RuntimeStatus {
                status: RuntimeStatus::Closed,
                persistence_handle: None,
            })?;
        }
        AgentEvent::SessionTitleUpdated { title } => {
            store.update_meta(chat_id, |meta| {
                meta.title = Some(title.clone());
            })?;
            emit(AgentChatPayload::TitleUpdated { title: Some(title) })?;
        }
        AgentEvent::AvailableCommandsUpdated { commands } => {
            let provider_id = store.get_meta(chat_id)?.provider_id;
            let mut commands = commands;
            inject_session_op_commands(&provider_id, &mut commands);
            store.update_meta(chat_id, |meta| {
                meta.available_commands = commands.clone();
            })?;
            emit(AgentChatPayload::AvailableCommandsUpdated { commands })?;
        }
        AgentEvent::TurnStarted { .. } | AgentEvent::UserMessage { .. } => {}
        AgentEvent::ContextUsageUpdated { usage } => {
            let meta = store.update_meta(chat_id, |meta| {
                meta.session_usage = Some(apply_context_usage(meta.session_usage.clone(), usage));
            })?;
            let session = meta.session_usage.clone().unwrap_or_default();
            emit(AgentChatPayload::ContextUsageUpdated {
                used: usage.used,
                context_window: usage.context_window,
            })?;
            // Keep legacy usage_updated.session in sync for older clients / meta.
            emit(AgentChatPayload::UsageUpdated {
                session: Some(session),
                turn: None,
            })?;
        }
        AgentEvent::UsageUpdated { usage } => {
            let incoming_session = parse_session_usage(&usage);
            let turn = parse_turn_usage(&usage);
            let session = if let Some(incoming) = incoming_session {
                // Cost-only merges; do not invent context windows from vendor spend blobs.
                let meta = store.update_meta(chat_id, |meta| {
                    meta.session_usage =
                        Some(merge_session_usage(meta.session_usage.clone(), incoming));
                })?;
                meta.session_usage
            } else {
                None
            };
            if let Some(turn) = turn.clone() {
                let mut state = state.lock().await;
                state.turn_usage = Some(turn.clone());
                let turn_id = state.persist_turn_id(adapter_turn_id.as_deref());
                drop(state);
                store.append_record(
                    chat_id,
                    &TranscriptEnvelope::with_id(
                        adapter_event_id.clone(),
                        turn_id,
                        TranscriptEvent::Usage {
                            usage: serde_json::to_value(&turn).unwrap_or(usage.clone()),
                        },
                    ),
                )?;
            }
            if session.is_some() || turn.is_some() {
                emit(AgentChatPayload::UsageUpdated { session, turn })?;
            }
        }
        AgentEvent::ConfigChanged { config } => {
            let advertised = parse_advertised_options(&config);
            let (model, thinking, mode, permission_mode, fast, context) =
                selected_session_config(&config);
            if advertised.is_empty()
                && model.is_none()
                && thinking.is_none()
                && mode.is_none()
                && permission_mode.is_none()
                && fast.is_none()
                && context.is_none()
            {
                return Ok(());
            }
            let mut emitted = None;
            store.update_meta(chat_id, |meta| {
                apply_config_changed(
                    meta,
                    advertised,
                    model.as_ref(),
                    thinking.as_ref(),
                    mode.as_ref(),
                    permission_mode.as_ref(),
                    fast.as_ref(),
                    context.as_ref(),
                );
                emitted = Some(meta.descriptor.clone());
            })?;
            if let Some(descriptor) = emitted {
                emit(AgentChatPayload::ConfigUpdated { descriptor })?;
            }
        }
        AgentEvent::Unknown {
            event_type,
            payload,
        } => {
            emit(AgentChatPayload::Unknown {
                event_type,
                payload,
            })?;
        }
        AgentEvent::UserCheckpoint {
            turn_id,
            checkpoint_id,
        } => {
            store.append_record(
                chat_id,
                &TranscriptEnvelope::new(
                    turn_id,
                    TranscriptEvent::UserCheckpoint { checkpoint_id },
                ),
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct ConfigOptionValueWire {
    value: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ConfigOptionWire {
    #[serde(alias = "configId")]
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default, rename = "type", alias = "type")]
    option_type: Option<String>,
    #[serde(default, alias = "currentValue")]
    current_value: Option<String>,
    #[serde(default)]
    options: Vec<ConfigOptionValueWire>,
}

fn preserve_user_selection_over_host_advertised(
    selected: Option<&String>,
    advertised: &str,
    option: Option<&SessionAdvertisedOption>,
    provider_id: &str,
) -> bool {
    let Some(selected) = selected
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
    else {
        return false;
    };
    if config_values_equal(selected, advertised) {
        return false;
    }
    match option {
        Some(option) if !option.options.is_empty() => {
            map_advertised_select_value(option, selected, provider_id).is_some()
        }
        _ => true,
    }
}

fn stamp_advertised_selection(
    options: &[SessionAdvertisedOption],
    kind: &str,
    advertised_current: Option<&String>,
    applied: &mut Option<String>,
    selected: &mut Option<String>,
    provider_id: &str,
) -> Option<String> {
    let value = advertised_current
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())?;
    let option = advertised_option_for_kind(options, kind);
    let had_applied = applied.as_ref().is_some_and(|item| !item.trim().is_empty());
    let keep = keep_pending_session_selection(
        selected.as_ref(),
        applied.as_ref(),
        value,
        option,
        provider_id,
    );
    *applied = Some(value.to_string());
    if keep {
        if let Some(mapped) = option.and_then(|item| {
            selected
                .as_deref()
                .and_then(|requested| map_advertised_select_value(item, requested, provider_id))
        }) {
            *selected = Some(mapped.clone());
            Some(mapped)
        } else {
            selected.clone()
        }
    } else if !had_applied
        && preserve_user_selection_over_host_advertised(
            selected.as_ref(),
            value,
            option,
            provider_id,
        )
    {
        if let Some(mapped) = option.and_then(|item| {
            selected
                .as_deref()
                .and_then(|requested| map_advertised_select_value(item, requested, provider_id))
        }) {
            *selected = Some(mapped.clone());
            Some(mapped)
        } else {
            selected.clone()
        }
    } else {
        *selected = Some(value.to_string());
        Some(value.to_string())
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_config_changed(
    meta: &mut AgentChatMeta,
    advertised: Vec<SessionAdvertisedOption>,
    model: Option<&String>,
    thinking: Option<&String>,
    mode: Option<&String>,
    permission_mode: Option<&String>,
    fast: Option<&String>,
    context: Option<&String>,
) {
    let complete = advertised
        .iter()
        .any(|item| !item.options.is_empty() || item.option_type.eq_ignore_ascii_case("boolean"));
    if complete {
        if let Some(option) = advertised_option_for_kind(&advertised, "model") {
            if !option.options.is_empty() {
                let previous_thinking: HashMap<String, AgentThinkingSupport> = meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .filter_map(|item| {
                        item.thinking
                            .clone()
                            .map(|thinking| (item.id.clone(), thinking))
                    })
                    .collect();
                let previous_context: HashMap<String, Vec<AgentMode>> = meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .filter(|item| item.context.len() >= 2)
                    .map(|item| (item.id.clone(), item.context.clone()))
                    .collect();
                let previous_fast: HashMap<String, bool> = meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .filter(|item| item.fast)
                    .map(|item| (item.id.clone(), true))
                    .collect();
                let previous_group: HashMap<String, String> = meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .filter_map(|item| item.group.clone().map(|group| (item.id.clone(), group)))
                    .collect();
                let previous_multiplier: HashMap<String, (Option<String>, Option<String>)> = meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .map(|item| {
                        (
                            item.id.clone(),
                            (item.multiplier.clone(), item.fast_multiplier.clone()),
                        )
                    })
                    .collect();
                let mut models = models_from_option(option, &meta.provider_id);
                if is_droid_chat_provider(&meta.provider_id) {
                    models = collapse_droid_fast_models(models);
                } else if canonicalize_chat_provider_id(&meta.provider_id) == "grok" {
                    models = collapse_grok_fast_models(models);
                }
                for model in &mut models {
                    if model.thinking.is_none() {
                        if let Some(thinking) = previous_thinking.get(&model.id) {
                            model.thinking = Some(thinking.clone());
                        }
                    }
                    if model.context.is_empty() {
                        if let Some(context) = previous_context.get(&model.id) {
                            model.context = context.clone();
                        }
                    }
                    if previous_fast.contains_key(&model.id) {
                        model.fast = true;
                    }
                    if model.group.is_none() {
                        model.group = previous_group.get(&model.id).cloned();
                    }
                    if let Some((multiplier, fast_multiplier)) = previous_multiplier.get(&model.id)
                    {
                        if model.multiplier.is_none() {
                            model.multiplier = multiplier.clone();
                        }
                        if model.fast_multiplier.is_none() {
                            model.fast_multiplier = fast_multiplier.clone();
                        }
                    }
                }
                if is_droid_chat_provider(&meta.provider_id) {
                    overlay_droid_model_catalog(&mut models);
                }
                meta.descriptor.supported_options.models = models;
            }
        }
        if let Some(option) = advertised_option_for_kind(&advertised, "mode") {
            if !option.options.is_empty() {
                meta.descriptor.supported_options.modes = modes_from_option(option);
            }
        }
        if let Some(option) = advertised_option_for_kind(&advertised, "permission_mode") {
            if !option.options.is_empty() {
                meta.descriptor.supported_options.permission_modes = modes_from_option(option);
            }
        }
        // ACP effort/reasoning is session-scoped to the selected model. Keep the
        // agent-level enum for the current model, and stamp it onto that model so
        // other models do not inherit a stale shared ladder.
        match advertised_option_for_kind(&advertised, "thinking") {
            Some(option) if !option.options.is_empty() => {
                let mut options: Vec<String> = option
                    .options
                    .iter()
                    .map(|item| item.value.clone())
                    .collect();
                agent::sort_thinking_levels(&mut options);
                meta.descriptor.supported_options.thinking = AgentThinkingSupport::Enum {
                    arg: Some(option.id.clone()),
                    options,
                };
            }
            _ => {
                meta.descriptor.supported_options.thinking = AgentThinkingSupport::None;
                meta.descriptor.current_config.thinking = None;
                meta.applied_thinking = None;
            }
        }
        match advertised_option_for_kind(&advertised, "fast") {
            Some(option) if !option.options.is_empty() => {
                meta.descriptor.supported_options.fast = modes_from_option(option);
            }
            Some(option) if option.option_type.eq_ignore_ascii_case("boolean") => {
                let on = option.current_value.as_deref().is_some_and(|value| {
                    value.eq_ignore_ascii_case("true")
                        || value.eq_ignore_ascii_case("on")
                        || value == "1"
                });
                meta.descriptor.supported_options.fast = vec![
                    AgentMode {
                        id: "false".into(),
                        label: "Off".into(),
                        is_default: !on,
                    },
                    AgentMode {
                        id: "true".into(),
                        label: "On".into(),
                        is_default: on,
                    },
                ];
            }
            _ => {
                if meta
                    .descriptor
                    .supported_options
                    .models
                    .iter()
                    .any(|model| model.fast)
                {
                    if meta.descriptor.supported_options.fast.is_empty() {
                        meta.descriptor.supported_options.fast = boolean_fast_modes(false);
                    }
                } else {
                    // Fast is per current model. Auto omits it; keep the true/false
                    // list so other models can still show the switch.
                    meta.descriptor.current_config.fast = None;
                    meta.applied_fast = None;
                }
            }
        }
        match advertised_option_for_kind(&advertised, "context") {
            Some(option) if option.options.len() >= 2 => {
                meta.descriptor.supported_options.context = modes_from_option(option);
            }
            _ => {
                meta.descriptor.supported_options.context.clear();
                meta.descriptor.current_config.context = None;
                meta.applied_context = None;
            }
        }
    }
    stamp_advertised_selection(
        &advertised,
        "model",
        model,
        &mut meta.applied_model,
        &mut meta.descriptor.current_config.model,
        &meta.provider_id,
    );
    stamp_advertised_selection(
        &advertised,
        "thinking",
        thinking,
        &mut meta.applied_thinking,
        &mut meta.descriptor.current_config.thinking,
        &meta.provider_id,
    );
    stamp_advertised_selection(
        &advertised,
        "mode",
        mode,
        &mut meta.applied_mode,
        &mut meta.descriptor.current_config.mode,
        &meta.provider_id,
    );
    stamp_advertised_selection(
        &advertised,
        "permission_mode",
        permission_mode,
        &mut meta.applied_permission_mode,
        &mut meta.descriptor.current_config.permission_mode,
        &meta.provider_id,
    );
    if advertised_option_for_kind(&advertised, "fast").is_some()
        || !meta.descriptor.supported_options.fast.is_empty()
    {
        stamp_advertised_selection(
            &advertised,
            "fast",
            fast,
            &mut meta.applied_fast,
            &mut meta.descriptor.current_config.fast,
            &meta.provider_id,
        );
    }
    if advertised_option_for_kind(&advertised, "context").is_some()
        || !meta.descriptor.supported_options.context.is_empty()
    {
        stamp_advertised_selection(
            &advertised,
            "context",
            context,
            &mut meta.applied_context,
            &mut meta.descriptor.current_config.context,
            &meta.provider_id,
        );
    }
    if complete {
        stamp_session_thinking_on_current_model(meta);
        stamp_session_context_on_current_model(meta);
        if advertised_option_for_kind(&advertised, "fast").is_some() {
            stamp_session_fast_on_current_model(meta);
        }
    }
    if is_droid_chat_provider(&meta.provider_id) {
        apply_droid_fast_current_config(
            &mut meta.descriptor.current_config,
            &meta.descriptor.supported_options.models,
        );
        if let Some(base) = meta.applied_model.as_deref().and_then(droid_fast_base) {
            if meta.descriptor.current_config.model.as_deref() == Some(base) {
                meta.applied_model = Some(base.to_string());
                meta.applied_fast = Some("true".into());
            }
        }
        let modes = std::mem::take(&mut meta.descriptor.supported_options.modes);
        let permission_modes =
            std::mem::take(&mut meta.descriptor.supported_options.permission_modes);
        let (modes, permission_modes) = fold_droid_composer_options(modes, permission_modes);
        meta.descriptor.supported_options.modes = modes;
        meta.descriptor.supported_options.permission_modes = permission_modes;
        apply_droid_mode_permission_current_config(&mut meta.descriptor.current_config);
        meta.applied_mode = meta.descriptor.current_config.mode.clone();
        meta.applied_permission_mode = meta.descriptor.current_config.permission_mode.clone();
    } else if canonicalize_chat_provider_id(&meta.provider_id) == "grok" {
        apply_grok_fast_current_config(
            &mut meta.descriptor.current_config,
            &meta.descriptor.supported_options.models,
        );
        if let Some(base) = meta.applied_model.as_deref().and_then(grok_fast_base) {
            if meta.descriptor.current_config.model.as_deref() == Some(base) {
                meta.applied_model = Some(base.to_string());
                meta.applied_fast = Some("true".into());
            }
        }
    }
}

/// ACP `effort` / `reasoning_*` options describe the *selected* model only.
fn stamp_session_thinking_on_current_model(meta: &mut AgentChatMeta) {
    let current_id = meta.descriptor.current_config.model.clone().or_else(|| {
        meta.descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.is_default)
            .map(|model| model.id.clone())
    });
    let Some(current_id) = current_id else {
        return;
    };
    let thinking = meta.descriptor.supported_options.thinking.clone();
    if let Some(model) = meta
        .descriptor
        .supported_options
        .models
        .iter_mut()
        .find(|model| model.id == current_id)
    {
        model.thinking = Some(thinking);
    }
}

fn stamp_session_context_on_current_model(meta: &mut AgentChatMeta) {
    let current_id = meta.descriptor.current_config.model.clone().or_else(|| {
        meta.descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.is_default)
            .map(|model| model.id.clone())
    });
    let Some(current_id) = current_id else {
        return;
    };
    let context = meta.descriptor.supported_options.context.clone();
    if context.len() < 2 {
        return;
    }
    if let Some(model) = meta
        .descriptor
        .supported_options
        .models
        .iter_mut()
        .find(|model| model.id == current_id)
    {
        model.context = context;
    }
}

fn stamp_session_fast_on_current_model(meta: &mut AgentChatMeta) {
    let current_id = meta.descriptor.current_config.model.clone().or_else(|| {
        meta.descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.is_default)
            .map(|model| model.id.clone())
    });
    let Some(current_id) = current_id else {
        return;
    };
    if let Some(model) = meta
        .descriptor
        .supported_options
        .models
        .iter_mut()
        .find(|model| model.id == current_id)
    {
        model.fast = true;
    }
}

fn models_from_option(option: &SessionAdvertisedOption, provider_id: &str) -> Vec<AgentModel> {
    let decorate_cursor = agent::canonicalize_chat_provider_id(provider_id) == "cursor";
    option
        .options
        .iter()
        .map(|item| {
            let label = if decorate_cursor {
                agent::cursor_model_display_label(&item.value, item.name.as_deref())
            } else {
                item.name.clone().unwrap_or_else(|| item.value.clone())
            };
            AgentModel {
                id: item.value.clone(),
                label,
                group: None,
                is_default: option.current_value.as_deref() == Some(item.value.as_str()),
                thinking: None,
                context: Vec::new(),
                fast: false,
                multiplier: None,
                fast_multiplier: None,
            }
        })
        .collect()
}

fn modes_from_option(option: &SessionAdvertisedOption) -> Vec<AgentMode> {
    option
        .options
        .iter()
        .map(|item| AgentMode {
            id: item.value.clone(),
            label: item.name.clone().unwrap_or_else(|| item.value.clone()),
            is_default: option.current_value.as_deref() == Some(item.value.as_str()),
        })
        .collect()
}

fn parse_advertised_options(config: &serde_json::Value) -> Vec<SessionAdvertisedOption> {
    let options: Vec<ConfigOptionWire> = match serde_json::from_value(config.clone()) {
        Ok(options) => options,
        Err(_) => return Vec::new(),
    };
    options
        .into_iter()
        .map(|option| SessionAdvertisedOption {
            id: option.id,
            name: option.name,
            category: option.category,
            option_type: option.option_type.unwrap_or_else(|| "select".into()),
            current_value: option.current_value,
            options: option
                .options
                .into_iter()
                .map(|item| SessionAdvertisedOptionValue {
                    value: item.value,
                    name: item.name,
                })
                .collect(),
        })
        .collect()
}

#[allow(clippy::type_complexity)]
pub(super) fn selected_session_config(
    config: &serde_json::Value,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    if let Ok(options) = serde_json::from_value::<Vec<ConfigOptionWire>>(config.clone()) {
        let mut model = None;
        let mut thinking = None;
        let mut thinking_preferred = None;
        let mut mode = None;
        let mut permission_mode = None;
        let mut fast = None;
        let mut context = None;
        for option in options {
            let Some(value) = option.current_value.clone().and_then(nonempty_opt) else {
                continue;
            };
            if model.is_none()
                && config_kind_matches(&option.id, option.category.as_deref(), "model")
            {
                model = Some(value);
            } else if permission_mode.is_none()
                && config_kind_matches(&option.id, option.category.as_deref(), "permission_mode")
            {
                permission_mode = Some(value);
            } else if mode.is_none()
                && config_kind_matches(&option.id, option.category.as_deref(), "mode")
            {
                mode = Some(value);
            } else if config_kind_matches(&option.id, option.category.as_deref(), "thinking") {
                let id = option.id.to_ascii_lowercase();
                let preferred = id == "effort" || id == "thought_level" || id.contains("reason");
                if preferred {
                    thinking_preferred = Some(value);
                } else if thinking.is_none() {
                    thinking = Some(value);
                }
            } else if fast.is_none()
                && config_kind_matches(&option.id, option.category.as_deref(), "fast")
            {
                fast = Some(value);
            } else if context.is_none()
                && config_kind_matches(&option.id, option.category.as_deref(), "context")
            {
                context = Some(value);
            }
        }
        return (
            model,
            thinking_preferred.or(thinking),
            mode,
            permission_mode,
            fast,
            context,
        );
    }
    if let Some(obj) = config.as_object() {
        let pick = |key: &str| {
            obj.get(key)
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .and_then(nonempty_opt)
        };
        return (
            pick("model"),
            pick("thinking"),
            pick("mode"),
            pick("permission_mode"),
            pick("fast"),
            pick("context"),
        );
    }
    (None, None, None, None, None, None)
}

fn persist_grok_goal(
    store: &AgentChatStore,
    chat_id: &str,
    incoming: Option<GrokGoal>,
) -> Result<Option<GrokGoal>> {
    let mut stored = None;
    store.update_meta(chat_id, |meta| {
        meta.grok_goal = match incoming.clone() {
            Some(next) => merge_grok_goal(meta.grok_goal.take(), next),
            None => None,
        };
        stored = meta.grok_goal.clone();
    })?;
    Ok(stored)
}

fn persist_grok_workflow(
    store: &AgentChatStore,
    chat_id: &str,
    incoming: Option<GrokWorkflow>,
) -> Result<Option<GrokWorkflow>> {
    let mut stored = None;
    store.update_meta(chat_id, |meta| {
        meta.grok_workflow = match incoming.clone() {
            Some(next) => merge_grok_workflow(meta.grok_workflow.take(), next),
            None => None,
        };
        stored = meta.grok_workflow.clone();
    })?;
    Ok(stored)
}

fn maybe_emit_grok_chrome_from_tool(
    store: &AgentChatStore,
    chat_id: &str,
    tool: &AgentTool,
    emit: &impl Fn(AgentChatPayload) -> Result<()>,
) -> Result<()> {
    if !is_grok_chrome_tool(tool) {
        return Ok(());
    }
    let mut goal_changed = false;
    let mut workflow_changed = false;
    let mut stored_goal = None;
    let mut stored_workflow = None;
    store.update_meta(chat_id, |meta| {
        let prefer_goal = looks_like_grok_goal_child(tool) || meta.grok_workflow.is_none();
        if prefer_goal {
            if let Some(goal) = meta.grok_goal.as_mut() {
                goal_changed = attach_grok_goal_child(goal, tool);
                stored_goal = meta.grok_goal.clone();
            }
        }
        if !goal_changed {
            if let Some(workflow) = meta.grok_workflow.as_mut() {
                workflow_changed = attach_grok_workflow_agent(workflow, tool);
                stored_workflow = meta.grok_workflow.clone();
            }
        }
    })?;
    if goal_changed {
        emit(AgentChatPayload::GrokGoalUpdated {
            grok_goal: stored_goal,
        })?;
    }
    if workflow_changed {
        emit(AgentChatPayload::GrokWorkflowUpdated {
            grok_workflow: stored_workflow,
        })?;
    }
    Ok(())
}

async fn persist_tool(
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    chat_id: &str,
    tool: AgentTool,
    _emit: &impl Fn(AgentChatPayload) -> Result<()>,
    persist_event_id: Option<String>,
    adapter_turn_id: Option<&str>,
) -> Result<()> {
    let turn_id = state.lock().await.persist_turn_id(adapter_turn_id);
    let incoming = ToolCallState::from(tool);
    let ordinal = upsert_tool_part(state, turn_id.clone(), incoming.clone()).await;
    let event = TranscriptEvent::tool_call_with_ordinal(incoming, ordinal);
    let envelope = match persist_event_id {
        Some(event_id) => TranscriptEnvelope::with_id(event_id, turn_id, event),
        None => TranscriptEnvelope::new(turn_id, event),
    };
    store.append_record(chat_id, &envelope)
}

#[allow(clippy::too_many_arguments)]
async fn apply_text_chunk(
    chat_id: &str,
    adapter_event_id: String,
    adapter_turn_id: Option<&str>,
    previous_activity: Instant,
    part_id: String,
    message_id: String,
    parent_part_id: Option<String>,
    kind: TextKind,
    offset: u64,
    text: String,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let turn_id = ensure_turn_row(
        store,
        state,
        chat_id,
        adapter_turn_id,
        events,
        recent_events,
    )
    .await?;
    let persist_ordinal;
    {
        let mut state = state.lock().await;
        if kind == TextKind::Thinking {
            state.mark_thinking(previous_activity);
        }
        if !state.parts.contains_key(&part_id) {
            let ordinal = state.take_part_ordinal();
            state.parts.insert(
                part_id.clone(),
                TrackedPart {
                    turn_id: turn_id.clone(),
                    part: Part {
                        id: part_id.clone(),
                        message_id: message_id.clone(),
                        parent_part_id: parent_part_id.clone(),
                        ordinal,
                        body: PartBody::Text {
                            kind,
                            text: String::new(),
                        },
                        closed_at: None,
                    },
                    opened_at: Utc::now(),
                },
            );
        }
        let tracked = state.parts.get_mut(&part_id).expect("part inserted");
        if let PartBody::Text { text: existing, .. } = &mut tracked.part.body {
            apply_text_offset(existing, offset, &text);
        }
        persist_ordinal = tracked.part.ordinal;
        state.snapshot_dirty = true;
    }
    store.append_record(
        chat_id,
        &TranscriptEnvelope::with_id(
            adapter_event_id,
            turn_id,
            TranscriptEvent::TextChunk {
                part_id,
                message_id,
                parent_part_id,
                ordinal: persist_ordinal,
                kind,
                offset,
                text,
            },
        ),
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn apply_part_closed(
    chat_id: &str,
    adapter_event_id: String,
    adapter_turn_id: Option<&str>,
    part_id: String,
    adapter_duration_ms: Option<u64>,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    emit: &impl Fn(AgentChatPayload) -> Result<()>,
) -> Result<()> {
    let mut state = state.lock().await;
    if !state.parts.contains_key(&part_id) {
        return Ok(());
    }
    let thinking = matches!(
        state.parts.get(&part_id).map(|tracked| &tracked.part.body),
        Some(PartBody::Text {
            kind: TextKind::Thinking,
            ..
        })
    );
    let duration_ms = if thinking {
        let host = state.close_thinking();
        let segment = state.take_last_thinking_segment_ms();
        if host > 0 {
            Some(host)
        } else {
            segment.or(adapter_duration_ms)
        }
    } else {
        adapter_duration_ms
    };
    let turn_id = state
        .parts
        .get(&part_id)
        .map(|tracked| tracked.turn_id.clone())
        .unwrap_or_else(|| state.persist_turn_id(adapter_turn_id));
    if let Some(tracked) = state.parts.get_mut(&part_id) {
        if tracked.part.closed_at.is_none() {
            tracked.part.closed_at = Some(Utc::now());
        }
    }
    let finished = state
        .parts
        .get(&part_id)
        .and_then(|tracked| text_part_finished(&tracked.part, duration_ms));
    let opened_at = state
        .parts
        .get(&part_id)
        .map(|tracked| tracked.opened_at)
        .unwrap_or_else(Utc::now);
    drop(state);
    if let Some(finished) = finished {
        store.append_record(
            chat_id,
            &TranscriptEnvelope {
                event_id: adapter_event_id,
                turn_id: Some(turn_id),
                timestamp: opened_at,
                event: finished,
            },
        )?;
    }
    emit(AgentChatPayload::PartClosed {
        part_id,
        duration_ms,
    })
}

async fn ensure_turn_row(
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    chat_id: &str,
    adapter_turn_id: Option<&str>,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<String> {
    let (turn_id, create) = {
        let mut state = state.lock().await;
        let turn_id = state.persist_turn_id(adapter_turn_id);
        if turn_id == "unknown" || state.known_turns.contains(&turn_id) {
            (turn_id, false)
        } else {
            let exists = store
                .folded_turns(chat_id)
                .ok()
                .is_some_and(|turns| turns.iter().any(|turn| turn.id == turn_id));
            state.known_turns.insert(turn_id.clone());
            if exists {
                (turn_id, false)
            } else {
                let started_at = Utc::now();
                if state.current_turn_id.is_none() {
                    state.begin_turn(turn_id.clone(), started_at);
                } else {
                    state.last_turn_id = Some(turn_id.clone());
                }
                (turn_id, true)
            }
        }
    };
    if create {
        let started_at = Utc::now();
        store.append_record(
            chat_id,
            &TranscriptEnvelope::at(turn_id.clone(), started_at, TranscriptEvent::TurnStarted),
        )?;
        emit_live(
            chat_id,
            AgentChatPayload::TurnStarted {
                turn_id: turn_id.clone(),
                created_at: Some(started_at),
            },
            store,
            events,
            recent_events,
        )?;
    }
    Ok(turn_id)
}

async fn upsert_tool_part(
    state: &Mutex<RuntimeState>,
    turn_id: String,
    tool: ToolCallState,
) -> u32 {
    let mut state = state.lock().await;
    state.snapshot_dirty = true;
    let part_id = tool.tool_call_id.clone();
    if let Some(tracked) = state.parts.get_mut(&part_id) {
        tracked.part.body = match &tracked.part.body {
            PartBody::ToolCall(existing) => {
                PartBody::ToolCall(ToolCallState::merge(existing, tool))
            }
            _ => PartBody::ToolCall(tool),
        };
        return tracked.part.ordinal;
    }
    let message_id = state
        .parts
        .values()
        .filter(|tracked| tracked.turn_id == turn_id)
        .max_by_key(|tracked| tracked.part.ordinal)
        .map(|tracked| tracked.part.message_id.clone())
        .unwrap_or_else(|| format!("tool-{part_id}"));
    let ordinal = state.take_part_ordinal();
    let parent_part_id = tool.parent_tool_call_id.clone();
    state.parts.insert(
        part_id.clone(),
        TrackedPart {
            turn_id,
            part: Part {
                id: part_id,
                message_id,
                parent_part_id,
                ordinal,
                body: PartBody::ToolCall(tool),
                closed_at: None,
            },
            opened_at: Utc::now(),
        },
    );
    ordinal
}

async fn upsert_plan_part(
    state: &Mutex<RuntimeState>,
    turn_id: String,
    plan: serde_json::Value,
) -> u32 {
    let mut state = state.lock().await;
    state.snapshot_dirty = true;
    let part_id = format!("plan-{turn_id}");
    if let Some(tracked) = state.parts.get_mut(&part_id) {
        tracked.part.body = PartBody::Plan { plan };
        return tracked.part.ordinal;
    }
    let message_id = state
        .parts
        .values()
        .filter(|tracked| tracked.turn_id == turn_id)
        .max_by_key(|tracked| tracked.part.ordinal)
        .map(|tracked| tracked.part.message_id.clone())
        .unwrap_or_else(|| format!("plan-{turn_id}"));
    let ordinal = state.take_part_ordinal();
    state.parts.insert(
        part_id.clone(),
        TrackedPart {
            turn_id,
            part: Part {
                id: part_id,
                message_id,
                parent_part_id: None,
                ordinal,
                body: PartBody::Plan { plan },
                closed_at: None,
            },
            opened_at: Utc::now(),
        },
    );
    ordinal
}

fn text_part_finished(part: &Part, duration_ms: Option<u64>) -> Option<TranscriptEvent> {
    let PartBody::Text { kind, text } = &part.body else {
        return None;
    };
    Some(TranscriptEvent::PartFinished {
        part_id: part.id.clone(),
        message_id: part.message_id.clone(),
        parent_part_id: part.parent_part_id.clone(),
        ordinal: part.ordinal,
        kind: *kind,
        text: text.clone(),
        duration_ms,
    })
}

type ClosedTurnPart = (
    String,
    Option<TranscriptEvent>,
    Option<u64>,
    chrono::DateTime<Utc>,
);

fn close_parts_of_turn(
    state: &mut RuntimeState,
    turn_id: &str,
    closed_at: chrono::DateTime<Utc>,
    thinking_duration_ms: Option<u64>,
) -> Vec<ClosedTurnPart> {
    close_open_parts(state, Some(turn_id), closed_at, thinking_duration_ms)
        .into_iter()
        .map(|(part_id, finished, duration_ms, _, opened_at)| {
            (part_id, finished, duration_ms, opened_at)
        })
        .collect()
}

type ClosedOpenPart = (
    String,
    Option<TranscriptEvent>,
    Option<u64>,
    String,
    chrono::DateTime<Utc>,
);

fn close_open_parts(
    state: &mut RuntimeState,
    turn_id: Option<&str>,
    closed_at: chrono::DateTime<Utc>,
    thinking_duration_ms: Option<u64>,
) -> Vec<ClosedOpenPart> {
    let mut closed = Vec::new();
    for tracked in state.parts.values_mut() {
        if turn_id.is_some_and(|id| tracked.turn_id != id) || tracked.part.closed_at.is_some() {
            continue;
        }
        tracked.part.closed_at = Some(closed_at);
        let thinking = matches!(
            tracked.part.body,
            PartBody::Text {
                kind: TextKind::Thinking,
                ..
            }
        );
        let duration_ms = thinking.then_some(thinking_duration_ms).flatten();
        let finished = text_part_finished(&tracked.part, duration_ms);
        closed.push((
            tracked.part.id.clone(),
            finished,
            duration_ms,
            tracked.turn_id.clone(),
            tracked.opened_at,
        ));
    }
    if !closed.is_empty() {
        state.snapshot_dirty = true;
    }
    closed
}

fn prune_closed_parts(state: &mut RuntimeState) {
    state
        .parts
        .retain(|_, tracked| tracked.part.closed_at.is_none());
}

/// Close every still-open part of the chat (all turns) and persist
/// `PartFinished` for leftover text. Used on runtime teardown after the
/// current turn is settled, and when the current turn id is already gone.
pub(super) async fn persist_open_parts_closed(
    chat_id: &str,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    emit: &impl Fn(AgentChatPayload) -> Result<()>,
) -> Result<()> {
    let closed_parts = {
        let mut state = state.lock().await;
        let closed = close_open_parts(&mut state, None, Utc::now(), None);
        prune_closed_parts(&mut state);
        closed
    };
    for (part_id, finished, duration_ms, turn_id, opened_at) in closed_parts {
        if let Some(finished) = finished {
            store.append_record(
                chat_id,
                &TranscriptEnvelope::at(turn_id, opened_at, finished),
            )?;
        }
        emit(AgentChatPayload::PartClosed {
            part_id,
            duration_ms,
        })?;
    }
    store.close_leftover_open_parts(chat_id)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn finish_turn(
    chat_id: &str,
    turn_id: String,
    status: TurnStatus,
    error: Option<String>,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    emit: &impl Fn(AgentChatPayload) -> Result<()>,
    persist_event_id: Option<String>,
) -> Result<()> {
    let (closed_parts, worked_ms, thinking_ms, usage, completed_at) = {
        let mut state = state.lock().await;
        if state.current_turn_id.as_deref() == Some(turn_id.as_str()) {
            state.current_turn_id = None;
        }
        let (worked_ms, thinking_ms, last_thinking_segment_ms) = state.finish_timing();
        let usage = state.turn_usage.take();
        let completed_at = Utc::now();
        let thinking_duration = (last_thinking_segment_ms > 0).then_some(last_thinking_segment_ms);
        let closed_parts =
            close_parts_of_turn(&mut state, &turn_id, completed_at, thinking_duration);
        prune_closed_parts(&mut state);
        (closed_parts, worked_ms, thinking_ms, usage, completed_at)
    };
    for (part_id, finished, duration_ms, opened_at) in closed_parts {
        if let Some(finished) = finished {
            store.append_record(
                chat_id,
                &TranscriptEnvelope::at(turn_id.clone(), opened_at, finished),
            )?;
        }
        emit(AgentChatPayload::PartClosed {
            part_id,
            duration_ms,
        })?;
    }
    let completed = TranscriptEvent::TurnCompleted {
        status,
        error: error.clone(),
        worked_ms: Some(worked_ms),
        thinking_ms: Some(thinking_ms),
        usage: usage.clone(),
    };
    let completed_envelope = match persist_event_id {
        Some(event_id) => TranscriptEnvelope::with_id(event_id, turn_id.clone(), completed),
        None => TranscriptEnvelope::new(turn_id.clone(), completed),
    };
    store.append_record(chat_id, &completed_envelope)?;
    store.update_meta(chat_id, |meta| {
        meta.runtime_status = RuntimeStatus::Ready;
    })?;
    emit(AgentChatPayload::TurnCompleted {
        turn_id,
        status,
        worked_ms: Some(worked_ms),
        thinking_ms: Some(thinking_ms),
        completed_at: Some(completed_at),
        usage,
        error,
    })
}

fn live_turn_ids(state: &RuntimeState) -> std::collections::HashSet<&str> {
    let mut ids = std::collections::HashSet::new();
    if let Some(id) = state.current_turn_id.as_deref() {
        ids.insert(id);
    }
    if let Some(id) = state.last_turn_id.as_deref() {
        ids.insert(id);
    }
    ids
}

fn live_turn_folded_messages(state: &RuntimeState) -> Vec<FoldedMessage> {
    let turn_ids = live_turn_ids(state);
    let mut messages = Vec::new();
    let mut parts: Vec<&TrackedPart> = state
        .parts
        .values()
        .filter(|tracked| turn_ids.contains(tracked.turn_id.as_str()))
        .collect();
    parts.sort_by_key(|tracked| tracked.part.ordinal);
    for tracked in parts {
        overlay_tracked_part(&mut messages, &tracked.part, tracked.opened_at);
    }
    let now = Utc::now();
    let worked_ms = state.turn_started_at.map(|start| elapsed_ms(start, now));
    let open_thinking_ms = state
        .thinking_started_at
        .map(|start| elapsed_ms(start, now));
    let thinking_ms = Some(
        state
            .thinking_ms
            .saturating_add(open_thinking_ms.unwrap_or(0)),
    )
    .filter(|ms| *ms > 0 || open_thinking_ms.is_some());
    let streaming = state.parts.values().any(|tracked| {
        turn_ids.contains(tracked.turn_id.as_str())
            && tracked.part.closed_at.is_none()
            && matches!(tracked.part.body, PartBody::Text { .. })
    });
    if let Some(last) = messages
        .iter_mut()
        .rev()
        .find(|message| message.role == "assistant")
    {
        last.streaming = streaming;
        if let Some(ms) = worked_ms {
            last.worked_ms = Some(ms);
        }
        if thinking_ms.is_some() {
            last.thinking_ms = thinking_ms;
        }
        if let Some(ms) = open_thinking_ms.filter(|ms| *ms > 0) {
            stamp_open_thinking_duration(&mut last.parts, ms);
        }
    }
    messages
}

pub(super) async fn flush_turn_snapshot(
    chat_id: &str,
    store: &AgentChatStore,
    state: &Mutex<RuntimeState>,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let mut state = state.lock().await;
    if !state.snapshot_dirty {
        return Ok(());
    }
    state.snapshot_dirty = false;
    let turn_id = state
        .current_turn_id
        .clone()
        .or_else(|| state.last_turn_id.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let turn_ids = live_turn_ids(&state);
    let open_part_ids = state
        .parts
        .values()
        .filter(|tracked| {
            turn_ids.contains(tracked.turn_id.as_str()) && tracked.part.closed_at.is_none()
        })
        .map(|tracked| tracked.part.id.clone())
        .collect();
    let messages = live_turn_folded_messages(&state);
    drop(state);
    if messages.is_empty() {
        return Ok(());
    }
    emit_live(
        chat_id,
        AgentChatPayload::TurnSnapshot {
            turn_id,
            messages,
            open_part_ids,
        },
        store,
        events,
        recent_events,
    )
}

/// Slot-sort numbered parts by host ordinals; unmapped parts keep their slots.
/// Same rule as jsonl fold (#307).
fn apply_recorded_ordinal_order(messages: &mut [FoldedMessage], state: &RuntimeState) {
    let overlay_ordinals = state
        .parts
        .iter()
        .map(|(id, tracked)| (id.clone(), tracked.part.ordinal))
        .collect();
    for message in messages.iter_mut() {
        if message.role != "assistant" {
            continue;
        }
        message.parts =
            sort_parts_by_recorded_ordinals(std::mem::take(&mut message.parts), &overlay_ordinals);
    }
}

/// Merge live parts onto a disk snapshot. Same `Part` shape — map merge by
/// `part_id`, not a text splice.
pub(super) fn overlay_live_state(snapshot: &mut AgentChatSnapshot, state: &RuntimeState) {
    let mut parts: Vec<&TrackedPart> = state.parts.values().collect();
    parts.sort_by_key(|tracked| tracked.part.ordinal);
    for tracked in parts {
        overlay_tracked_part(&mut snapshot.messages, &tracked.part, tracked.opened_at);
    }
    apply_recorded_ordinal_order(&mut snapshot.messages, state);
    overlay_live_timing(snapshot, state, Utc::now());
    if snapshot.pending_permission.is_none() {
        snapshot.pending_permission = state.pending_permission.clone();
    }
    if snapshot.pending_session_op.is_none() {
        snapshot.pending_session_op = state
            .pending_session_op
            .as_ref()
            .map(|pending| pending.request.clone());
    }
}

fn overlay_live_timing(
    snapshot: &mut AgentChatSnapshot,
    state: &RuntimeState,
    now: chrono::DateTime<Utc>,
) {
    if state.current_turn_id.is_none() && state.turn_started_at.is_none() {
        return;
    }
    if snapshot.running_turn_id.is_none() {
        snapshot.running_turn_id = state.current_turn_id.clone();
    }
    if let Some(start) = state.turn_started_at {
        snapshot.running_turn_started_at = Some(start);
    }
    let worked_ms = state
        .turn_started_at
        .or(snapshot.running_turn_started_at)
        .map(|start| elapsed_ms(start, now));
    let open_thinking_ms = state
        .thinking_started_at
        .map(|start| elapsed_ms(start, now));
    let thinking_ms = Some(
        state
            .thinking_ms
            .saturating_add(open_thinking_ms.unwrap_or(0)),
    )
    .filter(|ms| *ms > 0 || open_thinking_ms.is_some());
    let streaming = state.parts.values().any(|tracked| {
        tracked.part.closed_at.is_none() && matches!(tracked.part.body, PartBody::Text { .. })
    });
    if let Some(last) = snapshot.messages.last_mut() {
        if last.role == "assistant" {
            last.streaming = streaming;
            if let Some(ms) = worked_ms {
                last.worked_ms = Some(ms);
            }
            if thinking_ms.is_some() {
                last.thinking_ms = thinking_ms;
            }
            if let Some(ms) = open_thinking_ms.filter(|ms| *ms > 0) {
                stamp_open_thinking_duration(&mut last.parts, ms);
            }
        }
    }
}

fn stamp_open_thinking_duration(parts: &mut [MessagePart], duration_ms: u64) {
    for part in parts.iter_mut().rev() {
        if let MessagePart::Thinking {
            duration_ms: existing,
            ..
        } = part
        {
            if existing.is_none() {
                *existing = Some(duration_ms);
            }
            return;
        }
    }
}

fn message_has_overlay_part(message: &FoldedMessage, part_id: &str) -> bool {
    message.role == "assistant"
        && message
            .parts
            .iter()
            .any(|item| message_part_fold_id(item) == Some(part_id))
}

fn overlay_target(messages: &[FoldedMessage], part: &Part) -> Option<usize> {
    if let [only] = messages {
        return (only.role == "assistant").then_some(0);
    }
    if let Some(index) = messages
        .iter()
        .rposition(|item| message_has_overlay_part(item, &part.id))
    {
        return Some(index);
    }
    if let Some(index) = messages
        .iter()
        .rposition(|item| item.role == "assistant" && item.id == part.message_id)
    {
        return Some(index);
    }
    let start = messages
        .iter()
        .rposition(|item| item.role == "user")
        .map(|index| index + 1)
        .unwrap_or(0);
    messages
        .iter()
        .enumerate()
        .skip(start)
        .rposition(|(_, item)| item.role == "assistant")
        .map(|rel| start + rel)
}

fn overlay_tracked_part(
    messages: &mut Vec<FoldedMessage>,
    part: &Part,
    opened_at: chrono::DateTime<Utc>,
) {
    if let Some(index) = overlay_target(messages, part) {
        upsert_overlay_part(&mut messages[index], part);
        if part.closed_at.is_none() && matches!(part.body, PartBody::Text { .. }) {
            messages[index].streaming = true;
        }
        return;
    }
    let mut message = FoldedMessage {
        id: part.message_id.clone(),
        role: "assistant".into(),
        kind: agent::UserMessageKind::Normal,
        parts: Vec::new(),
        created_at: opened_at,
        streaming: part.closed_at.is_none() && matches!(part.body, PartBody::Text { .. }),
        ..Default::default()
    };
    upsert_overlay_part(&mut message, part);
    messages.push(message);
}

fn upsert_overlay_part(message: &mut FoldedMessage, part: &Part) {
    match &part.body {
        PartBody::Text {
            kind: TextKind::Answer,
            text,
        } => {
            if let Some(MessagePart::Text {
                text: existing,
                parent_tool_call_id,
                message_id,
            }) = message.parts.iter_mut().find(|item| match item {
                MessagePart::Text {
                    message_id: Some(id),
                    ..
                } => id == &part.id,
                _ => false,
            }) {
                *existing = text.clone();
                *parent_tool_call_id = part.parent_part_id.clone();
                *message_id = Some(part.id.clone());
            } else {
                message.parts.push(MessagePart::Text {
                    text: text.clone(),
                    parent_tool_call_id: part.parent_part_id.clone(),
                    message_id: Some(part.id.clone()),
                });
            }
        }
        PartBody::Text {
            kind: TextKind::Thinking,
            text,
        } => {
            if let Some(MessagePart::Thinking {
                text: existing,
                tool_call_id,
                parent_tool_call_id,
                duration_ms,
            }) = message.parts.iter_mut().find(|item| match item {
                MessagePart::Thinking {
                    tool_call_id: Some(id),
                    ..
                } => id == &part.id,
                _ => false,
            }) {
                *existing = text.clone();
                *tool_call_id = Some(part.id.clone());
                *parent_tool_call_id = part.parent_part_id.clone();
                if part.closed_at.is_none() {
                    *duration_ms = None;
                }
            } else {
                message.parts.push(MessagePart::Thinking {
                    text: text.clone(),
                    tool_call_id: Some(part.id.clone()),
                    duration_ms: None,
                    parent_tool_call_id: part.parent_part_id.clone(),
                });
            }
        }
        PartBody::ToolCall(tool) => {
            if let Some(index) = message.parts.iter().position(|item| {
                matches!(item, MessagePart::ToolCall { tool_call_id, .. } if tool_call_id == &tool.tool_call_id)
            }) {
                let merged = match ToolCallState::from_message_part(&message.parts[index]) {
                    Some(existing) => ToolCallState::merge(&existing, tool.clone()),
                    None => tool.clone(),
                };
                message.parts[index] = merged.to_message_part();
            } else {
                message.parts.push(tool.to_message_part());
            }
        }
        PartBody::Plan { plan } => {
            if let Some(existing) = message
                .parts
                .iter_mut()
                .find(|item| matches!(item, MessagePart::Plan { .. }))
            {
                *existing = MessagePart::Plan { plan: plan.clone() };
            } else {
                message.parts.push(MessagePart::Plan { plan: plan.clone() });
            }
        }
        PartBody::Attachment { path, name } => {
            message.parts.push(MessagePart::Attachment {
                path: path.clone(),
                name: name.clone(),
            });
        }
        PartBody::Error { message: error } => {
            message.parts.push(MessagePart::Error {
                message: error.clone(),
            });
        }
        PartBody::SessionChrome(_) => {}
    }
}

pub(super) fn emit_live(
    chat_id: &str,
    payload: AgentChatPayload,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    emit_live_ids(chat_id, payload, store, events, recent_events, None, None)
}

pub(super) fn emit_live_ids(
    chat_id: &str,
    payload: AgentChatPayload,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
    event_id: Option<String>,
    turn_id: Option<String>,
) -> Result<()> {
    emit_with_seq(
        chat_id,
        payload,
        store,
        events,
        recent_events,
        event_id,
        turn_id,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_with_seq(
    chat_id: &str,
    payload: AgentChatPayload,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
    event_id: Option<String>,
    turn_id: Option<String>,
    assigned_seq: Option<u64>,
) -> Result<()> {
    let revision = match assigned_seq {
        Some(seq) => seq,
        None => store.next_seq(chat_id)?,
    };
    let event = AgentChatEvent {
        chat_id: chat_id.to_string(),
        event_id: event_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        revision,
        turn_id,
        payload,
    };
    push_recent(recent_events, &event);
    let _ = events.send(event);
    store.persist_seq(chat_id)?;
    Ok(())
}

pub(super) fn latest_turn_id(
    store: &AgentChatStore,
    chat_id: &str,
    live_turn: Option<&str>,
) -> Option<String> {
    if let Some(id) = live_turn.map(str::trim).filter(|item| !item.is_empty()) {
        return Some(id.to_string());
    }
    store
        .folded_turns(chat_id)
        .ok()?
        .last()
        .map(|turn| turn.id.clone())
}

pub(super) fn persist_session_hint(
    chat_id: &str,
    turn_id: &str,
    tone: SessionHintTone,
    kind: &str,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let message_id = format!("hint-{turn_id}-{kind}");
    store.append_record(
        chat_id,
        &TranscriptEnvelope::new(
            turn_id,
            TranscriptEvent::SessionHint {
                message_id: message_id.clone(),
                tone,
                kind: kind.to_string(),
            },
        ),
    )?;
    emit_live(
        chat_id,
        AgentChatPayload::SessionHint {
            turn_id: turn_id.to_string(),
            message_id,
            tone,
            kind: kind.to_string(),
        },
        store,
        events,
        recent_events,
    )
}

pub(super) fn persist_switch_failed_hints(
    chat_id: &str,
    live_turn: Option<String>,
    model: bool,
    mode: bool,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let Some(turn_id) = latest_turn_id(store, chat_id, live_turn.as_deref()) else {
        return Ok(());
    };
    if model {
        persist_session_hint(
            chat_id,
            &turn_id,
            SessionHintTone::Warning,
            SESSION_HINT_MODEL_SWITCH_FAILED,
            store,
            events,
            recent_events,
        )?;
    }
    if mode {
        persist_session_hint(
            chat_id,
            &turn_id,
            SessionHintTone::Warning,
            SESSION_HINT_MODE_SWITCH_FAILED,
            store,
            events,
            recent_events,
        )?;
    }
    Ok(())
}

pub(super) fn persist_session_config_change(
    chat_id: &str,
    turn_id: &str,
    change: &SessionConfigChange,
    store: &AgentChatStore,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let message_id = format!("config-{turn_id}");
    store.append_record(
        chat_id,
        &TranscriptEnvelope::new(
            turn_id,
            TranscriptEvent::SessionConfigChange {
                message_id: message_id.clone(),
                model: change.model.clone(),
                mode: change.mode.clone(),
            },
        ),
    )?;
    emit_live(
        chat_id,
        AgentChatPayload::SessionConfigChange {
            turn_id: turn_id.to_string(),
            message_id,
            model: change.model.clone(),
            mode: change.mode.clone(),
        },
        store,
        events,
        recent_events,
    )
}

pub(super) async fn apply_pending_session_config(
    chat_id: &str,
    turn_id: &str,
    store: &AgentChatStore,
    control: &AgentRuntimeControl,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    let meta = store.get_meta(chat_id)?;
    let mut change = pending_session_config_change(&meta);
    if let Some(ref mut pending) = change {
        if let Some(value) = resolve_pending_select(
            &meta,
            "model",
            pending.model.as_ref().map(|item| item.to.as_str()),
        ) {
            if let Some(item) = pending.model.as_mut() {
                item.to = value;
            }
        }
        if let Some(value) = resolve_pending_select(
            &meta,
            "mode",
            pending.mode.as_ref().map(|item| item.to.as_str()),
        ) {
            if let Some(item) = pending.mode.as_mut() {
                item.to = value;
            }
        }
        if pending.is_empty() {
            change = None;
        }
    }
    let thinking = pending_thinking_change(&store.get_meta(chat_id)?);
    let permission_mode = pending_permission_mode_change(&store.get_meta(chat_id)?);
    let fast = pending_fast_change(&store.get_meta(chat_id)?);
    let context = pending_context_change(&store.get_meta(chat_id)?);
    if change.is_none()
        && thinking.is_none()
        && permission_mode.is_none()
        && fast.is_none()
        && context.is_none()
    {
        return stamp_applied_session_config(store, chat_id);
    }
    let outcome = apply_live_session_config(chat_id, store, control, change.as_ref()).await?;
    revert_session_config(
        store,
        chat_id,
        outcome.failed_model,
        outcome.failed_mode,
        outcome.failed_thinking,
        outcome.failed_permission_mode,
        outcome.failed_fast,
        outcome.failed_context,
    )?;
    if outcome.failed_model
        || outcome.failed_mode
        || outcome.failed_thinking
        || outcome.failed_permission_mode
        || outcome.failed_fast
        || outcome.failed_context
    {
        let meta = store.get_meta(chat_id)?;
        emit_live(
            chat_id,
            AgentChatPayload::ConfigUpdated {
                descriptor: meta.descriptor.clone(),
            },
            store,
            events,
            recent_events,
        )?;
    }
    persist_switch_failed_hints(
        chat_id,
        Some(turn_id.to_string()),
        outcome.failed_model && !is_first_user_turn(store, chat_id, turn_id),
        outcome.failed_mode,
        store,
        events,
        recent_events,
    )?;
    if let Some(mut recorded) = change {
        if outcome.failed_model {
            recorded.model = None;
        }
        if outcome.failed_mode {
            recorded.mode = None;
        }
        if !recorded.is_empty() {
            persist_session_config_change(
                chat_id,
                turn_id,
                &recorded,
                store,
                events,
                recent_events,
            )?;
        }
    }
    stamp_applied_session_config(store, chat_id)
}

/// Push pending picker values to a live runtime when idle (after host advertisements).
pub(super) async fn sync_pending_session_config_if_needed(
    chat_id: &str,
    store: &AgentChatStore,
    control: &AgentRuntimeControl,
    state: &Mutex<RuntimeState>,
    events: &broadcast::Sender<AgentChatEvent>,
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
) -> Result<()> {
    if state.lock().await.current_turn_id.is_some() {
        return Ok(());
    }
    let meta = store.get_meta(chat_id)?;
    if pending_session_config_change(&meta).is_none()
        && pending_thinking_change(&meta).is_none()
        && pending_permission_mode_change(&meta).is_none()
        && pending_fast_change(&meta).is_none()
        && pending_context_change(&meta).is_none()
    {
        return Ok(());
    }
    apply_pending_session_config(
        chat_id,
        "config-sync",
        store,
        control,
        events,
        recent_events,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
fn revert_session_config(
    store: &AgentChatStore,
    chat_id: &str,
    revert_model: bool,
    revert_mode: bool,
    revert_thinking: bool,
    revert_permission_mode: bool,
    revert_fast: bool,
    revert_context: bool,
) -> Result<()> {
    store.update_meta(chat_id, |meta| {
        if revert_model {
            meta.descriptor.current_config.model = meta.applied_model.clone();
        }
        if revert_mode {
            meta.descriptor.current_config.mode = meta.applied_mode.clone();
        }
        if revert_thinking {
            meta.descriptor.current_config.thinking = meta.applied_thinking.clone();
        }
        if revert_permission_mode {
            meta.descriptor.current_config.permission_mode = meta.applied_permission_mode.clone();
        }
        if revert_fast {
            meta.descriptor.current_config.fast = meta.applied_fast.clone();
        }
        if revert_context {
            meta.descriptor.current_config.context = meta.applied_context.clone();
        }
    })?;
    Ok(())
}

pub(super) struct ConfigWriteOutcome {
    failed_model: bool,
    failed_mode: bool,
    failed_thinking: bool,
    failed_permission_mode: bool,
    failed_fast: bool,
    failed_context: bool,
}

pub(super) async fn apply_live_session_config(
    chat_id: &str,
    store: &AgentChatStore,
    control: &AgentRuntimeControl,
    change: Option<&SessionConfigChange>,
) -> Result<ConfigWriteOutcome> {
    let meta = store.get_meta(chat_id)?;
    let thinking = pending_thinking_change(&meta)
        .and_then(|value| resolve_pending_select(&meta, "thinking", Some(value.as_str())));
    let permission_mode = pending_permission_mode_change(&meta)
        .and_then(|value| resolve_pending_select(&meta, "permission_mode", Some(value.as_str())));
    let mut fast = pending_fast_change(&meta)
        .and_then(|value| resolve_pending_select(&meta, "fast", Some(value.as_str())));
    let context = pending_context_change(&meta)
        .and_then(|value| resolve_pending_select(&meta, "context", Some(value.as_str())));
    let mut model = change.and_then(|item| item.model.as_ref().map(|value| value.to.clone()));
    let mode = change.and_then(|item| item.mode.as_ref().map(|value| value.to.clone()));
    let mut outcome = ConfigWriteOutcome {
        failed_model: false,
        failed_mode: false,
        failed_thinking: false,
        failed_permission_mode: false,
        failed_fast: false,
        failed_context: false,
    };
    let droid_fast_via_model =
        is_droid_chat_provider(&meta.provider_id) && (model.is_some() || fast.is_some());
    let grok_fast_via_model = canonicalize_chat_provider_id(&meta.provider_id) == "grok"
        && (model.is_some() || fast.is_some());
    let sibling_fast_via_model = droid_fast_via_model || grok_fast_via_model;
    let pending_fast = fast.clone();
    if sibling_fast_via_model {
        if let Some(base) = model
            .clone()
            .or_else(|| meta.descriptor.current_config.model.clone())
        {
            let fast_value = fast
                .clone()
                .or_else(|| meta.descriptor.current_config.fast.clone());
            let wire = if droid_fast_via_model {
                encode_droid_fast_model(
                    &base,
                    fast_value.as_deref(),
                    &meta.descriptor.supported_options.models,
                )
            } else {
                encode_grok_fast_model(
                    &base,
                    fast_value.as_deref(),
                    &meta.descriptor.supported_options.models,
                )
            };
            if sibling_already_on_encoded_model(&meta, &wire, droid_fast_via_model) {
                model = None;
            } else {
                model = Some(wire);
            }
        }
        fast = None;
    }
    if sibling_fast_via_model {
        if let Some(wire) = model {
            let update = AgentRuntimeConfigUpdate {
                model: Some(wire),
                previous_model: meta.applied_model.clone(),
                ..AgentRuntimeConfigUpdate::default()
            };
            if control.set_config(update).await.is_err() {
                outcome.failed_model = true;
                if pending_fast.is_some() {
                    outcome.failed_fast = true;
                }
            }
        }
    } else if let Some(update) = config_write(
        &meta,
        "model",
        model,
        change
            .and_then(|item| item.model.as_ref())
            .and_then(|value| value.from.clone()),
    ) {
        if control.set_config(update).await.is_err() {
            outcome.failed_model = true;
        }
    }
    if let Some(update) = config_write(&meta, "thinking", thinking, meta.applied_thinking.clone()) {
        if control.set_config(update).await.is_err() {
            outcome.failed_thinking = true;
        }
    }
    if let Some(update) = config_write(
        &meta,
        "mode",
        mode,
        change
            .and_then(|item| item.mode.as_ref())
            .and_then(|value| value.from.clone()),
    ) {
        if control.set_config(update).await.is_err() {
            outcome.failed_mode = true;
        }
    }
    if let Some(update) = config_write(
        &meta,
        "permission_mode",
        permission_mode,
        meta.applied_permission_mode.clone(),
    ) {
        if control.set_config(update).await.is_err() {
            outcome.failed_permission_mode = true;
        }
    }
    if let Some(update) = config_write(&meta, "fast", fast, meta.applied_fast.clone()) {
        if control.set_config(update).await.is_err() {
            outcome.failed_fast = true;
        }
    }
    if let Some(update) = config_write(&meta, "context", context, meta.applied_context.clone()) {
        if control.set_config(update).await.is_err() {
            outcome.failed_context = true;
        }
    }
    Ok(outcome)
}

pub(super) fn stamp_applied_session_config(store: &AgentChatStore, chat_id: &str) -> Result<()> {
    store.update_meta(chat_id, |meta| {
        meta.applied_model = meta.descriptor.current_config.model.clone();
        meta.applied_thinking = meta.descriptor.current_config.thinking.clone();
        meta.applied_mode = meta.descriptor.current_config.mode.clone();
        meta.applied_permission_mode = meta.descriptor.current_config.permission_mode.clone();
        meta.applied_fast = meta.descriptor.current_config.fast.clone();
        meta.applied_context = meta.descriptor.current_config.context.clone();
    })?;
    Ok(())
}

pub(super) fn push_recent(
    recent_events: &std::sync::Mutex<HashMap<String, VecDeque<AgentChatEvent>>>,
    event: &AgentChatEvent,
) {
    if matches!(event.payload, AgentChatPayload::TextChunk { .. }) {
        return;
    }
    if let Ok(mut map) = recent_events.lock() {
        let queue = map
            .entry(event.chat_id.clone())
            .or_insert_with(VecDeque::new);
        if let AgentChatPayload::TurnSnapshot { turn_id, .. } = &event.payload {
            let turn_id = turn_id.clone();
            queue.retain(|item| match &item.payload {
                AgentChatPayload::TurnSnapshot {
                    turn_id: existing, ..
                } => existing != &turn_id,
                _ => true,
            });
        }
        queue.push_back(event.clone());
        while queue.len() > RECENT_EVENT_CAP {
            queue.pop_front();
        }
    }
}

fn resolve_pending_select(
    meta: &AgentChatMeta,
    kind: &str,
    requested: Option<&str>,
) -> Option<String> {
    let requested = requested.map(str::trim).filter(|item| !item.is_empty())?;
    match resolve_session_config_select(meta, kind, requested) {
        ResolvedSessionConfig::Advertised { value, .. }
        | ResolvedSessionConfig::PassThrough(value) => Some(value),
        ResolvedSessionConfig::Invalid => None,
    }
}

#[cfg(test)]
fn droid_already_on_encoded_model(meta: &AgentChatMeta, wire: &str) -> bool {
    sibling_already_on_encoded_model(meta, wire, true)
}

fn sibling_already_on_encoded_model(meta: &AgentChatMeta, wire: &str, droid: bool) -> bool {
    let Some(applied) = meta
        .applied_model
        .as_deref()
        .map(str::trim)
        .filter(|item| !item.is_empty())
    else {
        return false;
    };
    let encoded = if droid {
        encode_droid_fast_model(
            applied,
            meta.applied_fast.as_deref(),
            &meta.descriptor.supported_options.models,
        )
    } else {
        encode_grok_fast_model(
            applied,
            meta.applied_fast.as_deref(),
            &meta.descriptor.supported_options.models,
        )
    };
    encoded == wire
}

fn is_first_user_turn(store: &AgentChatStore, chat_id: &str, turn_id: &str) -> bool {
    store
        .folded_turns(chat_id)
        .map(|turns| turns.iter().all(|turn| turn.id == turn_id))
        .unwrap_or(false)
}

fn config_write(
    meta: &AgentChatMeta,
    kind: &str,
    requested: Option<String>,
    previous: Option<String>,
) -> Option<AgentRuntimeConfigUpdate> {
    let requested = requested?;
    match resolve_session_config_select(meta, kind, &requested) {
        ResolvedSessionConfig::Advertised { config_id, value } => {
            let mut extra_config = HashMap::new();
            extra_config.insert(config_id, value);
            Some(AgentRuntimeConfigUpdate {
                extra_config,
                previous_model: if kind == "model" {
                    previous.clone()
                } else {
                    None
                },
                previous_thinking: if kind == "thinking" {
                    previous.clone()
                } else {
                    None
                },
                previous_mode: if kind == "mode" {
                    previous.clone()
                } else {
                    None
                },
                previous_permission_mode: if kind == "permission_mode" {
                    previous.clone()
                } else {
                    None
                },
                previous_fast: if kind == "fast" {
                    previous.clone()
                } else {
                    None
                },
                previous_context: if kind == "context" { previous } else { None },
                ..AgentRuntimeConfigUpdate::default()
            })
        }
        ResolvedSessionConfig::PassThrough(value) => {
            let mut update = AgentRuntimeConfigUpdate::default();
            match kind {
                "model" => {
                    update.model = Some(value);
                    update.previous_model = previous;
                }
                "thinking" => {
                    update.thinking = Some(value);
                    update.previous_thinking = previous;
                }
                "mode" => {
                    update.mode = Some(value);
                    update.previous_mode = previous;
                }
                "permission_mode" => {
                    update.permission_mode = Some(value);
                    update.previous_permission_mode = previous;
                }
                "fast" => {
                    update.fast = Some(value);
                    update.previous_fast = previous;
                }
                "context" => {
                    update.context = Some(value);
                    update.previous_context = previous;
                }
                _ => return None,
            }
            Some(update)
        }
        ResolvedSessionConfig::Invalid => None,
    }
}

pub(super) fn nonempty_opt(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn inject_session_op_commands(
    provider_id: &str,
    commands: &mut Vec<AgentAvailableCommand>,
) {
    if chat_provider_kind(provider_id) == ChatProviderKind::Acp {
        return;
    }
    let caps = agent::capabilities_for_provider(provider_id);
    if caps.fork == Capability::Supported {
        push_command_if_missing(commands, "fork", "Fork this session into a new chat");
    }
    if caps.rewind == Capability::Supported {
        push_command_if_missing(commands, "rewind", "Rewind this conversation");
    }
}

pub(super) fn seed_available_commands(
    provider_id: &str,
    commands: &mut Vec<AgentAvailableCommand>,
    catalog: Option<&agent::AgentOptionsSnapshot>,
) {
    if commands.is_empty() {
        if let Some(catalog) = catalog {
            *commands = catalog.commands.clone();
        }
    }
    inject_session_op_commands(provider_id, commands);
}

fn push_command_if_missing(
    commands: &mut Vec<AgentAvailableCommand>,
    name: &str,
    description: &str,
) {
    let needle = name.trim_start_matches('/');
    if commands
        .iter()
        .any(|command| command.name == name || command.name.trim_start_matches('/') == needle)
    {
        return;
    }
    commands.push(AgentAvailableCommand {
        name: name.to_string(),
        description: description.to_string(),
        hint: None,
    });
}

fn session_op_outcome_wire(outcome: &SessionOpOutcome) -> AgentChatSessionOpOutcome {
    match outcome {
        SessionOpOutcome::Applied => AgentChatSessionOpOutcome::Applied,
        SessionOpOutcome::Canceled => AgentChatSessionOpOutcome::Canceled,
        SessionOpOutcome::Failed { .. } => AgentChatSessionOpOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::agent_chat::store::AgentChatStore;
    use crate::service::agent_chat::types::{
        AgentChatMeta, AgentChatOrigin, AgentChatPayload, CreateAgentChatRequest,
        SessionAdvertisedOption, SessionAdvertisedOptionValue, SessionLifecycleAction,
        SessionLifecycleStatus,
    };
    use agent::{
        AgentEvent, AgentEventEnvelope, AgentTool, AgentToolKind, AgentToolParams, AgentToolStatus,
        GrokGoal, GrokWorkflow, GROK_CHROME_SUBAGENT_NAME,
    };
    use chrono::{Duration, Utc};
    use std::collections::HashMap;
    use std::time::Instant;

    fn meta() -> AgentChatMeta {
        AgentChatMeta {
            id: "chat-1".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted: false,
            title: None,
            cwd: "/tmp".into(),
            workspace_id: None,
            project_id: None,
            space_id: None,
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
            descriptor: crate::service::agent_chat::types::chat_descriptor(
                "claude",
                agent::AgentCurrentConfig::default(),
            ),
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
    fn persist_turn_id_falls_back_to_last_turn_after_complete() {
        let mut state = runtime();
        state.current_turn_id = None;
        assert_eq!(state.persist_turn_id(None), "t1");
        assert_eq!(state.persist_turn_id(Some("unknown")), "t1");
        assert_eq!(state.persist_turn_id(Some("turn-2")), "turn-2");
    }

    fn snapshot_event(chat_id: &str, turn_id: &str, revision: u64) -> AgentChatEvent {
        AgentChatEvent {
            chat_id: chat_id.into(),
            event_id: format!("e{revision}"),
            revision,
            turn_id: Some(turn_id.into()),
            payload: AgentChatPayload::TurnSnapshot {
                turn_id: turn_id.into(),
                messages: Vec::new(),
                open_part_ids: Vec::new(),
            },
        }
    }

    #[test]
    fn push_recent_keeps_latest_snapshot_per_turn() {
        let recent = std::sync::Mutex::new(HashMap::<String, VecDeque<AgentChatEvent>>::new());
        push_recent(&recent, &snapshot_event("c1", "t1", 1));
        push_recent(&recent, &snapshot_event("c1", "t1", 2));
        push_recent(&recent, &snapshot_event("c1", "t2", 3));
        let queue = recent.lock().unwrap().get("c1").cloned().unwrap();
        let turns: Vec<&str> = queue
            .iter()
            .filter_map(|event| match &event.payload {
                AgentChatPayload::TurnSnapshot { turn_id, .. } => Some(turn_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(turns, ["t1", "t2"]);
        assert_eq!(queue[0].revision, 2);
        assert_eq!(queue[1].revision, 3);
    }

    #[test]
    fn live_turn_snapshot_keeps_first_part_opened_at() {
        let opened = Utc::now() - Duration::hours(2);
        let mut state = runtime();
        let mut part = live_text("txt-0", TextKind::Answer, "hello", 0, false);
        part.opened_at = opened;
        state.parts.insert("txt-0".into(), part);
        let messages = live_turn_folded_messages(&state);
        assert_eq!(messages[0].created_at, opened);
    }

    #[test]
    fn droid_skips_set_config_when_encoded_model_already_matches() {
        let mut row = meta();
        row.provider_id = "factory-droid".into();
        row.applied_model = Some("claude-opus-5".into());
        row.descriptor.current_config.model = Some("claude-opus-5".into());
        row.descriptor.current_config.fast = Some("false".into());
        assert!(droid_already_on_encoded_model(&row, "claude-opus-5"));
        row.applied_model = Some("claude-opus-5-fast".into());
        row.applied_fast = Some("true".into());
        assert!(!droid_already_on_encoded_model(&row, "claude-opus-5"));
        assert!(droid_already_on_encoded_model(&row, "claude-opus-5-fast"));
    }

    fn runtime() -> RuntimeState {
        RuntimeState::new(Some("t1".into()))
    }

    fn live_part(
        part_id: &str,
        message_id: &str,
        kind: TextKind,
        text: &str,
        closed: bool,
    ) -> TrackedPart {
        TrackedPart {
            turn_id: "t1".into(),
            part: Part {
                id: part_id.into(),
                message_id: message_id.into(),
                parent_part_id: None,
                ordinal: 0,
                body: PartBody::Text {
                    kind,
                    text: text.into(),
                },
                closed_at: closed.then(Utc::now),
            },
            opened_at: Utc::now(),
        }
    }

    fn live_text(
        part_id: &str,
        kind: TextKind,
        text: &str,
        ordinal: u32,
        closed: bool,
    ) -> TrackedPart {
        let mut part = live_part(part_id, "a1", kind, text, closed);
        part.part.ordinal = ordinal;
        part
    }

    fn live_tool(id: &str, ordinal: u32) -> TrackedPart {
        TrackedPart {
            turn_id: "t1".into(),
            part: Part {
                id: id.into(),
                message_id: "a1".into(),
                parent_part_id: None,
                ordinal,
                body: PartBody::ToolCall(
                    AgentTool {
                        tool_call_id: id.into(),
                        parent_tool_call_id: None,
                        name: "Execute".into(),
                        title: Some("ls".into()),
                        kind: AgentToolKind::Execute,
                        status: AgentToolStatus::Completed,
                        params: AgentToolParams::Execute {
                            command: "ls".into(),
                            cwd: None,
                            background: false,
                            task_id: None,
                        },
                        result: None,
                    }
                    .into(),
                ),
                closed_at: Some(Utc::now()),
            },
            opened_at: Utc::now(),
        }
    }

    fn snapshot_tool(id: &str) -> MessagePart {
        ToolCallState::from(AgentTool {
            tool_call_id: id.into(),
            parent_tool_call_id: None,
            name: "Execute".into(),
            title: Some("ls".into()),
            kind: AgentToolKind::Execute,
            status: AgentToolStatus::Completed,
            params: AgentToolParams::Execute {
                command: "ls".into(),
                cwd: None,
                background: false,
                task_id: None,
            },
            result: None,
        })
        .to_message_part()
    }

    fn overlay_part_kinds(snapshot: &AgentChatSnapshot) -> Vec<&'static str> {
        snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .map(|message| {
                message
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        MessagePart::Text { .. } => Some("text"),
                        MessagePart::Thinking { .. } => Some("thinking"),
                        MessagePart::ToolCall { .. } => Some("tool"),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn snapshot_with_assistant() -> AgentChatSnapshot {
        AgentChatSnapshot {
            meta: meta(),
            messages: vec![FoldedMessage {
                id: "a1".into(),
                role: "assistant".into(),
                parts: vec![MessagePart::Thinking {
                    text: "hmm".into(),
                    tool_call_id: None,
                    duration_ms: None,
                    parent_tool_call_id: None,
                }],
                created_at: Utc::now(),
                streaming: true,
                ..Default::default()
            }],
            queue: Vec::new(),
            pending_permission: None,
            pending_session_op: None,
            running_turn_id: Some("t1".into()),
            running_turn_started_at: None,
        }
    }

    #[test]
    fn dumped_thinking_counts_from_last_activity_gap() {
        let mut state = runtime();
        state.turn_started_at = Some(Utc::now() - chrono::Duration::seconds(8));
        let previous = Instant::now() - std::time::Duration::from_secs(8);
        state.mark_thinking(previous);
        let ms = state.close_thinking();
        assert!(
            (7_000..10_000).contains(&ms),
            "dumped thinking should count the silent gap, got {ms}"
        );
    }

    #[test]
    fn overlay_projects_live_turn_and_thinking_durations() {
        let started = Utc::now() - Duration::seconds(14);
        let thinking_started = Utc::now() - Duration::seconds(3);
        let mut state = runtime();
        state.turn_started_at = Some(started);
        state.thinking_started_at = Some(thinking_started);
        state.thinking_ms = 4_000;
        state.parts.insert(
            "think-1".into(),
            live_part("think-1", "a1", TextKind::Thinking, "hmm live", false),
        );
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].parts[0] = MessagePart::Thinking {
            text: "hmm".into(),
            tool_call_id: Some("think-1".into()),
            duration_ms: None,
            parent_tool_call_id: None,
        };
        overlay_live_state(&mut snapshot, &state);
        assert_eq!(snapshot.running_turn_started_at, Some(started));
        let assistant = &snapshot.messages[0];
        assert!(assistant.streaming);
        let worked = assistant.worked_ms.expect("worked_ms");
        assert!((14_000..16_000).contains(&worked), "worked_ms={worked}");
        let thinking = assistant.thinking_ms.expect("thinking_ms");
        assert!(thinking >= 7_000, "thinking_ms={thinking}");
        match &assistant.parts[0] {
            MessagePart::Thinking {
                text, duration_ms, ..
            } => {
                assert_eq!(text, "hmm live");
                let duration = duration_ms.expect("open thinking duration");
                assert!(
                    (3_000..5_000).contains(&duration),
                    "open thinking duration={duration}"
                );
            }
            other => panic!("expected thinking part, got {other:?}"),
        }
    }

    #[test]
    fn overlay_does_not_overwrite_completed_thinking_blocks() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].parts = vec![
            MessagePart::Thinking {
                text: "first".into(),
                tool_call_id: Some("think-1".into()),
                duration_ms: Some(5_000),
                parent_tool_call_id: None,
            },
            MessagePart::Thinking {
                text: "second".into(),
                tool_call_id: Some("think-2".into()),
                duration_ms: None,
                parent_tool_call_id: None,
            },
        ];
        let mut state = runtime();
        state.parts.insert(
            "think-2".into(),
            live_part("think-2", "a1", TextKind::Thinking, "second live", false),
        );
        overlay_live_state(&mut snapshot, &state);
        match &snapshot.messages[0].parts[..] {
            [MessagePart::Thinking {
                text: first,
                duration_ms: Some(5_000),
                ..
            }, MessagePart::Thinking {
                text: second,
                duration_ms: None,
                ..
            }] => {
                assert_eq!(first, "first");
                assert_eq!(second, "second live");
            }
            other => panic!("unexpected parts: {other:?}"),
        }
    }

    #[test]
    fn late_tool_update_keeps_the_owning_row_after_a_new_prompt() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].id = "history-row".into();
        snapshot.messages[0].parts = vec![snapshot_tool("read")];
        snapshot.messages.push(FoldedMessage {
            id: "new-prompt".into(),
            role: "user".into(),
            ..Default::default()
        });
        snapshot.messages.push(FoldedMessage {
            id: "new-reply".into(),
            role: "assistant".into(),
            ..Default::default()
        });
        let mut state = runtime();
        let mut update = live_tool("read", 1);
        update.part.message_id = "new-reply".into();
        state.parts.insert("read".into(), update);
        overlay_live_state(&mut snapshot, &state);
        assert_eq!(snapshot.messages[0].parts.len(), 1);
        assert!(snapshot.messages[2].parts.is_empty());
    }

    #[test]
    fn overlay_appends_new_text_after_tools_instead_of_overwriting() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].id = "a1".into();
        snapshot.messages[0].parts = vec![
            MessagePart::Text {
                text: "looking".into(),
                parent_tool_call_id: None,
                message_id: Some("look-1".into()),
            },
            MessagePart::Thinking {
                text: "hmm".into(),
                tool_call_id: Some("think-1".into()),
                duration_ms: Some(1_000),
                parent_tool_call_id: None,
            },
        ];
        let mut state = runtime();
        let mut final_part = live_part("a2", "a1", TextKind::Answer, "final", false);
        final_part.part.ordinal = 2;
        state.parts.insert("a2".into(), final_part);
        overlay_live_state(&mut snapshot, &state);
        match &snapshot.messages[0].parts[..] {
            [MessagePart::Text { text: mid, .. }, MessagePart::Thinking { .. }, MessagePart::Text { text: answer, .. }] =>
            {
                assert_eq!(mid, "looking");
                assert_eq!(answer, "final");
            }
            other => panic!("unexpected parts: {other:?}"),
        }
    }

    #[test]
    fn overlay_restores_text_tool_text_thinking_tool_from_live_ordinals() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].id = "a1".into();
        snapshot.messages[0].parts = vec![
            snapshot_tool("t1"),
            snapshot_tool("t2"),
            MessagePart::Text {
                text: "look".into(),
                parent_tool_call_id: None,
                message_id: Some("txt-0".into()),
            },
            MessagePart::Text {
                text: "mid".into(),
                parent_tool_call_id: None,
                message_id: Some("txt-1".into()),
            },
            MessagePart::Thinking {
                text: "hmm".into(),
                tool_call_id: Some("think-1".into()),
                duration_ms: Some(1_000),
                parent_tool_call_id: None,
            },
        ];
        let mut state = runtime();
        state.parts.insert(
            "txt-0".into(),
            live_text("txt-0", TextKind::Answer, "look", 0, true),
        );
        state.parts.insert("t1".into(), live_tool("t1", 1));
        state.parts.insert(
            "txt-1".into(),
            live_text("txt-1", TextKind::Answer, "mid", 2, true),
        );
        state.parts.insert(
            "think-1".into(),
            live_text("think-1", TextKind::Thinking, "hmm", 3, true),
        );
        state.parts.insert("t2".into(), live_tool("t2", 4));
        overlay_live_state(&mut snapshot, &state);
        assert_eq!(
            overlay_part_kinds(&snapshot),
            ["text", "tool", "text", "thinking", "tool"]
        );
        let texts: Vec<_> = snapshot.messages[0]
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["look", "mid"]);
    }

    #[test]
    fn overlay_does_not_dump_disk_text_when_live_ordinals_omit_it() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages[0].id = "a1".into();
        snapshot.messages[0].parts = vec![
            MessagePart::Text {
                text: "look".into(),
                parent_tool_call_id: None,
                message_id: Some("txt-0".into()),
            },
            snapshot_tool("t1"),
            MessagePart::Text {
                text: "mid".into(),
                parent_tool_call_id: None,
                message_id: Some("txt-1".into()),
            },
            MessagePart::Thinking {
                text: "hmm".into(),
                tool_call_id: Some("think-1".into()),
                duration_ms: Some(1_000),
                parent_tool_call_id: None,
            },
            snapshot_tool("t2"),
        ];
        let mut state = runtime();
        state.parts.insert("t1".into(), live_tool("t1", 1));
        state.parts.insert(
            "think-1".into(),
            live_text("think-1", TextKind::Thinking, "hmm live", 3, false),
        );
        state.parts.insert("t2".into(), live_tool("t2", 4));
        overlay_live_state(&mut snapshot, &state);
        assert_eq!(
            overlay_part_kinds(&snapshot),
            ["text", "tool", "text", "thinking", "tool"],
            "disk text missing from the live ordinal map must keep its slot, not move to the end"
        );
        let texts: Vec<_> = snapshot.messages[0]
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["look", "mid"]);
    }

    #[tokio::test]
    async fn turn_snapshot_orders_parts_by_recorded_ordinals() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, mut rx) = broadcast::channel(32);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(Some("t1".into())));
        {
            let mut state = state.lock().await;
            state.parts.insert("t1".into(), live_tool("t1", 1));
            state.parts.insert("t2".into(), live_tool("t2", 4));
            state.parts.insert(
                "txt-0".into(),
                live_text("txt-0", TextKind::Answer, "look", 0, true),
            );
            state.parts.insert(
                "txt-1".into(),
                live_text("txt-1", TextKind::Answer, "mid", 2, true),
            );
            state.parts.insert(
                "think-1".into(),
                live_text("think-1", TextKind::Thinking, "hmm", 3, true),
            );
            state.snapshot_dirty = true;
        }
        flush_turn_snapshot(&meta.id, &store, &state, &tx, &recent)
            .await
            .unwrap();
        let mut kinds = None;
        let mut texts = None;
        while let Ok(event) = rx.try_recv() {
            if let AgentChatPayload::TurnSnapshot { messages, .. } = event.payload {
                let assistant = messages
                    .iter()
                    .find(|message| message.role == "assistant")
                    .expect("assistant");
                kinds = Some(
                    assistant
                        .parts
                        .iter()
                        .filter_map(|part| match part {
                            MessagePart::Text { .. } => Some("text"),
                            MessagePart::Thinking { .. } => Some("thinking"),
                            MessagePart::ToolCall { .. } => Some("tool"),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                );
                texts = Some(
                    assistant
                        .parts
                        .iter()
                        .filter_map(|part| match part {
                            MessagePart::Text { text, .. } => Some(text.clone()),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                );
            }
        }
        assert_eq!(
            kinds.expect("turn snapshot"),
            ["text", "tool", "text", "thinking", "tool"],
            "TurnSnapshot must slot-sort numbered parts the same way as #307"
        );
        assert_eq!(texts.expect("snapshot text"), ["look", "mid"]);
    }

    #[test]
    fn overlay_does_not_clone_a_closed_part_onto_the_next_turn() {
        let mut snapshot = snapshot_with_assistant();
        snapshot.messages = vec![
            FoldedMessage {
                id: "u1".into(),
                role: "user".into(),
                parts: vec![MessagePart::Text {
                    text: "hello".into(),
                    parent_tool_call_id: None,
                    message_id: None,
                }],
                created_at: Utc::now(),
                ..Default::default()
            },
            FoldedMessage {
                id: "session-t1".into(),
                role: "assistant".into(),
                parts: vec![
                    MessagePart::SessionLifecycle {
                        action: SessionLifecycleAction::Create,
                        status: SessionLifecycleStatus::Completed,
                        duration_ms: Some(10_000),
                        error: None,
                    },
                    MessagePart::Text {
                        text: "Hello! How can I help?".into(),
                        parent_tool_call_id: None,
                        message_id: Some("94709822:0".into()),
                    },
                ],
                created_at: Utc::now(),
                completed_at: Some(Utc::now()),
                ..Default::default()
            },
            FoldedMessage {
                id: "u2".into(),
                role: "user".into(),
                parts: vec![MessagePart::Text {
                    text: "介绍一下这个项目".into(),
                    parent_tool_call_id: None,
                    message_id: None,
                }],
                created_at: Utc::now(),
                ..Default::default()
            },
        ];
        let mut state = runtime();
        state.parts.insert(
            "94709822:0".into(),
            live_part(
                "94709822:0",
                "94709822",
                TextKind::Answer,
                "Hello! How can I help?",
                true,
            ),
        );
        overlay_live_state(&mut snapshot, &state);
        assert_eq!(
            snapshot
                .messages
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["u1", "session-t1", "u2"]
        );
        match &snapshot.messages[1].parts[..] {
            [MessagePart::SessionLifecycle { .. }, MessagePart::Text { text, .. }] => {
                assert_eq!(text, "Hello! How can I help?");
            }
            other => panic!("unexpected first-turn parts: {other:?}"),
        }
    }

    #[test]
    fn selected_session_config_reads_camel_case_model() {
        let config = serde_json::json!([
            { "id": "model", "currentValue": "grok-4" },
            { "id": "mode", "current_value": "agent" },
            { "id": "thought_level", "currentValue": "high" }
        ]);
        assert_eq!(
            selected_session_config(&config),
            (
                Some("grok-4".into()),
                Some("high".into()),
                Some("agent".into()),
                None,
                None,
                None
            )
        );
        let permission = serde_json::json!([
            { "id": "permissionMode", "currentValue": "plan" }
        ]);
        assert_eq!(
            selected_session_config(&permission),
            (None, None, None, Some("plan".into()), None, None)
        );
        let current = serde_json::json!({ "permission_mode": "auto", "model": "opus" });
        assert_eq!(
            selected_session_config(&current),
            (
                Some("opus".into()),
                None,
                None,
                Some("auto".into()),
                None,
                None
            )
        );
    }

    #[test]
    fn selected_session_config_prefers_effort_over_boolean_thinking() {
        let config = serde_json::json!([
            { "id": "thinking", "type": "boolean", "currentValue": "false" },
            { "id": "effort", "type": "select", "currentValue": "xhigh" },
            { "id": "model", "currentValue": "gpt-5.3-codex" }
        ]);
        assert_eq!(
            selected_session_config(&config),
            (
                Some("gpt-5.3-codex".into()),
                Some("xhigh".into()),
                None,
                None,
                None,
                None
            )
        );
    }

    #[test]
    fn config_changed_stamps_effort_on_current_model_only() {
        let mut row = meta();
        row.provider_id = "cursor".into();
        row.descriptor = crate::service::agent_chat::types::chat_descriptor(
            "cursor",
            agent::AgentCurrentConfig::default(),
        );
        let advertised = vec![
            SessionAdvertisedOption {
                id: "model".into(),
                name: Some("Model".into()),
                category: None,
                option_type: "select".into(),
                current_value: Some("claude-opus-5".into()),
                options: vec![
                    SessionAdvertisedOptionValue {
                        value: "claude-opus-5".into(),
                        name: Some("Claude Opus 5".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "composer-2.5".into(),
                        name: Some("Composer 2.5".into()),
                    },
                ],
            },
            SessionAdvertisedOption {
                id: "effort".into(),
                name: Some("Effort".into()),
                category: None,
                option_type: "select".into(),
                current_value: Some("high".into()),
                options: vec![
                    SessionAdvertisedOptionValue {
                        value: "low".into(),
                        name: Some("Low".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "high".into(),
                        name: Some("High".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "max".into(),
                        name: Some("Max".into()),
                    },
                ],
            },
        ];
        apply_config_changed(
            &mut row,
            advertised,
            Some(&"claude-opus-5".into()),
            Some(&"high".into()),
            None,
            None,
            None,
            None,
        );
        let opus = row
            .descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.id == "claude-opus-5")
            .expect("opus");
        match &opus.thinking {
            Some(AgentThinkingSupport::Enum { options, .. }) => {
                assert_eq!(options, &["low", "high", "max"]);
            }
            other => panic!("expected opus effort, got {other:?}"),
        }
        let composer = row
            .descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.id == "composer-2.5")
            .expect("composer");
        assert!(composer.thinking.is_none());

        // Simulate a host-driven model switch (current already moved to composer).
        row.descriptor.current_config.model = Some("composer-2.5".into());
        row.applied_model = Some("composer-2.5".into());
        apply_config_changed(
            &mut row,
            vec![
                SessionAdvertisedOption {
                    id: "model".into(),
                    name: Some("Model".into()),
                    category: None,
                    option_type: "select".into(),
                    current_value: Some("composer-2.5".into()),
                    options: vec![
                        SessionAdvertisedOptionValue {
                            value: "claude-opus-5".into(),
                            name: Some("Claude Opus 5".into()),
                        },
                        SessionAdvertisedOptionValue {
                            value: "composer-2.5".into(),
                            name: Some("Composer 2.5".into()),
                        },
                    ],
                },
                SessionAdvertisedOption {
                    id: "fast".into(),
                    name: Some("Fast".into()),
                    category: None,
                    option_type: "boolean".into(),
                    current_value: Some("false".into()),
                    options: vec![],
                },
            ],
            Some(&"composer-2.5".into()),
            None,
            None,
            None,
            Some(&"false".into()),
            None,
        );
        assert!(row.descriptor.supported_options.thinking.is_none());
        let composer = row
            .descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.id == "composer-2.5")
            .expect("composer");
        assert!(matches!(
            composer.thinking,
            Some(AgentThinkingSupport::None)
        ));
        let opus = row
            .descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.id == "claude-opus-5")
            .expect("opus");
        match &opus.thinking {
            Some(AgentThinkingSupport::Enum { options, .. }) => {
                assert_eq!(options, &["low", "high", "max"]);
            }
            other => panic!("expected preserved opus effort, got {other:?}"),
        }
    }

    #[test]
    fn grok_thought_level_highest_first_sorts_low_to_extra_high() {
        let mut row = meta();
        row.provider_id = "grok".into();
        row.descriptor = crate::service::agent_chat::types::chat_descriptor(
            "grok",
            agent::AgentCurrentConfig::default(),
        );
        apply_config_changed(
            &mut row,
            vec![
                SessionAdvertisedOption {
                    id: "model".into(),
                    name: Some("Model".into()),
                    category: None,
                    option_type: "select".into(),
                    current_value: Some("grok-4.6".into()),
                    options: vec![SessionAdvertisedOptionValue {
                        value: "grok-4.6".into(),
                        name: Some("Grok 4.6".into()),
                    }],
                },
                SessionAdvertisedOption {
                    id: "thought_level".into(),
                    name: Some("Effort".into()),
                    category: Some("thinking".into()),
                    option_type: "select".into(),
                    current_value: Some("xhigh".into()),
                    options: ["xhigh", "high", "medium", "low"]
                        .iter()
                        .map(|value| SessionAdvertisedOptionValue {
                            value: (*value).into(),
                            name: None,
                        })
                        .collect(),
                },
            ],
            Some(&"grok-4.6".into()),
            Some(&"xhigh".into()),
            None,
            None,
            None,
            None,
        );
        match &row.descriptor.supported_options.thinking {
            AgentThinkingSupport::Enum { options, .. } => {
                assert_eq!(options, &["low", "medium", "high", "xhigh"]);
            }
            other => panic!("expected sorted grok effort, got {other:?}"),
        }
        let grok = row
            .descriptor
            .supported_options
            .models
            .iter()
            .find(|model| model.id == "grok-4.6")
            .expect("grok-4.6");
        match &grok.thinking {
            Some(AgentThinkingSupport::Enum { options, .. }) => {
                assert_eq!(options, &["low", "medium", "high", "xhigh"]);
            }
            other => panic!("expected stamped grok effort, got {other:?}"),
        }
        assert_eq!(
            row.descriptor.current_config.thinking.as_deref(),
            Some("xhigh")
        );
    }

    #[test]
    fn grok_skips_set_config_when_encoded_model_already_matches() {
        let mut row = meta();
        row.provider_id = "grok".into();
        row.applied_model = Some("grok-4.7".into());
        row.descriptor.current_config.model = Some("grok-4.7".into());
        row.descriptor.current_config.fast = Some("false".into());
        assert!(sibling_already_on_encoded_model(&row, "grok-4.7", false));
        row.applied_model = Some("grok-4.7-build-fast".into());
        row.applied_fast = Some("true".into());
        assert!(!sibling_already_on_encoded_model(&row, "grok-4.7", false));
        assert!(sibling_already_on_encoded_model(
            &row,
            "grok-4.7-build-fast",
            false
        ));
    }

    #[test]
    fn grok_config_changed_collapses_build_fast_models() {
        let mut row = meta();
        row.provider_id = "grok".into();
        row.descriptor = crate::service::agent_chat::types::chat_descriptor(
            "grok",
            agent::AgentCurrentConfig::default(),
        );
        apply_config_changed(
            &mut row,
            vec![SessionAdvertisedOption {
                id: "model".into(),
                name: Some("Model".into()),
                category: None,
                option_type: "select".into(),
                current_value: Some("grok-4.7-build-fast".into()),
                options: vec![
                    SessionAdvertisedOptionValue {
                        value: "grok-4.7".into(),
                        name: Some("Grok 4.7".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "grok-4.7-build-fast".into(),
                        name: Some("Grok 4.7 Fast".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "grok-4.6".into(),
                        name: Some("Grok 4.6".into()),
                    },
                ],
            }],
            Some(&"grok-4.7-build-fast".into()),
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(
            row.descriptor
                .supported_options
                .models
                .iter()
                .map(|model| (model.id.as_str(), model.label.as_str(), model.fast))
                .collect::<Vec<_>>(),
            vec![
                ("grok-4.7", "Grok 4.7", true),
                ("grok-4.6", "Grok 4.6", false),
            ]
        );
        assert_eq!(
            row.descriptor.current_config.model.as_deref(),
            Some("grok-4.7")
        );
        assert_eq!(row.descriptor.current_config.fast.as_deref(), Some("true"));
        assert_eq!(row.applied_model.as_deref(), Some("grok-4.7"));
        assert_eq!(row.applied_fast.as_deref(), Some("true"));
        assert_eq!(row.descriptor.supported_options.fast.len(), 2);
    }

    #[test]
    fn droid_config_changed_collapses_fast_mode_models() {
        let mut row = meta();
        row.provider_id = "factory-droid".into();
        row.descriptor = crate::service::agent_chat::types::chat_descriptor(
            "factory-droid",
            agent::AgentCurrentConfig::default(),
        );
        apply_config_changed(
            &mut row,
            vec![SessionAdvertisedOption {
                id: "model".into(),
                name: Some("Model".into()),
                category: None,
                option_type: "select".into(),
                current_value: Some("gpt-5.5-fast".into()),
                options: vec![
                    SessionAdvertisedOptionValue {
                        value: "gpt-5.5".into(),
                        name: Some("GPT-5.5".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "gpt-5.5-fast".into(),
                        name: Some("GPT-5.5 Fast Mode".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "gpt-5.5-pro".into(),
                        name: Some("GPT-5.5 Pro".into()),
                    },
                ],
            }],
            Some(&"gpt-5.5-fast".into()),
            None,
            None,
            None,
            None,
            None,
        );
        assert_eq!(
            row.descriptor
                .supported_options
                .models
                .iter()
                .map(|model| (model.id.as_str(), model.label.as_str(), model.fast))
                .collect::<Vec<_>>(),
            vec![
                ("gpt-5.5", "GPT-5.5", true),
                ("gpt-5.5-pro", "GPT-5.5 Pro", false),
            ]
        );
        assert_eq!(
            row.descriptor.current_config.model.as_deref(),
            Some("gpt-5.5")
        );
        assert_eq!(row.descriptor.current_config.fast.as_deref(), Some("true"));
        assert_eq!(row.applied_model.as_deref(), Some("gpt-5.5"));
        assert_eq!(row.applied_fast.as_deref(), Some("true"));
        assert_eq!(row.descriptor.supported_options.fast.len(), 2);
    }

    #[test]
    fn droid_config_changed_folds_auto_levels_out_of_mode() {
        let mut row = meta();
        row.provider_id = "factory-droid".into();
        row.descriptor = crate::service::agent_chat::types::chat_descriptor(
            "factory-droid",
            agent::AgentCurrentConfig::default(),
        );
        apply_config_changed(
            &mut row,
            vec![SessionAdvertisedOption {
                id: "mode".into(),
                name: Some("Mode".into()),
                category: Some("mode".into()),
                option_type: "select".into(),
                current_value: Some("Auto (High)".into()),
                options: vec![
                    SessionAdvertisedOptionValue {
                        value: "Auto (Off)".into(),
                        name: Some("Auto (Off)".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "spec".into(),
                        name: Some("Spec".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "Auto (Low)".into(),
                        name: Some("Auto (Low)".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "Auto (Medium)".into(),
                        name: Some("Auto (Medium)".into()),
                    },
                    SessionAdvertisedOptionValue {
                        value: "Auto (High)".into(),
                        name: Some("Auto (High)".into()),
                    },
                ],
            }],
            None,
            None,
            Some(&"Auto (High)".into()),
            None,
            None,
            None,
        );
        assert_eq!(
            row.descriptor
                .supported_options
                .modes
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["auto", "spec"]
        );
        assert_eq!(
            row.descriptor
                .supported_options
                .permission_modes
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["yolo", "accept_edits", "auto", "ask_always"]
        );
        assert_eq!(row.descriptor.current_config.mode.as_deref(), Some("auto"));
        assert_eq!(
            row.descriptor.current_config.permission_mode.as_deref(),
            Some("auto")
        );
    }

    #[test]
    fn inject_session_op_commands_stores_names_without_slash() {
        let mut commands = vec![agent::AgentAvailableCommand {
            name: "/fork".into(),
            description: "old".into(),
            hint: None,
        }];
        inject_session_op_commands("claude", &mut commands);
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "/fork");
        assert_eq!(commands[1].name, "rewind");
        let mut seeded = Vec::new();
        seed_available_commands("opencode", &mut seeded, None);
        assert_eq!(
            seeded
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            ["fork", "rewind"]
        );
        let mut pi = Vec::new();
        seed_available_commands("pi", &mut pi, None);
        assert_eq!(
            pi.iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            ["fork"]
        );
    }

    #[test]
    fn selected_session_config_reads_context() {
        let config = serde_json::json!([
            { "id": "model", "currentValue": "gpt-5.4" },
            { "id": "context", "currentValue": "272k" },
            { "id": "fast", "currentValue": "false" }
        ]);
        assert_eq!(
            selected_session_config(&config),
            (
                Some("gpt-5.4".into()),
                None,
                None,
                None,
                Some("false".into()),
                Some("272k".into())
            )
        );
    }

    #[test]
    fn selected_session_config_ignores_empty_and_unknown() {
        let config = serde_json::json!([
            { "id": "model", "currentValue": "  " },
            { "id": "fast-mode", "currentValue": "true" }
        ]);
        assert_eq!(
            selected_session_config(&config),
            (None, None, None, None, Some("true".into()), None)
        );
    }

    #[tokio::test]
    async fn config_changed_persists_model_without_clearing_mode() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: Some("plan".into()),
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let (tx, mut rx) = broadcast::channel(8);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                None,
                AgentEvent::ConfigChanged {
                    config: serde_json::json!([{ "id": "model", "currentValue": "opus" }]),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(
            updated.descriptor.current_config.model.as_deref(),
            Some("opus")
        );
        assert_eq!(
            updated.descriptor.current_config.mode.as_deref(),
            Some("plan")
        );
        let event = rx.try_recv().expect("config_updated event");
        match event.payload {
            AgentChatPayload::ConfigUpdated { descriptor } => {
                assert_eq!(descriptor.current_config.model.as_deref(), Some("opus"));
                assert_eq!(descriptor.current_config.mode.as_deref(), Some("plan"));
            }
            other => panic!("unexpected payload: {other:?}"),
        }
    }

    #[tokio::test]
    async fn config_changed_keeps_pending_model_when_still_advertised() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: Some("opus".into()),
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        store
            .update_meta(&meta.id, |row| {
                row.applied_model = Some("opus".into());
                row.descriptor.current_config.model = Some("grok-4".into());
            })
            .unwrap();
        let (tx, mut rx) = broadcast::channel(8);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                None,
                AgentEvent::ConfigChanged {
                    config: serde_json::json!([{
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "opus",
                        "options": [
                            { "value": "opus", "name": "Opus" },
                            { "value": "grok-4", "name": "Grok" }
                        ]
                    }]),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(
            updated.descriptor.current_config.model.as_deref(),
            Some("grok-4")
        );
        assert_eq!(updated.applied_model.as_deref(), Some("opus"));
        let mut saw_failed = false;
        while let Ok(event) = rx.try_recv() {
            if matches!(
                event.payload,
                AgentChatPayload::SessionHint { ref kind, .. } if kind == "model_switch_failed"
            ) {
                saw_failed = true;
            }
        }
        assert!(
            !saw_failed,
            "resume advertisements should not hint a failed switch"
        );
    }

    #[tokio::test]
    async fn config_changed_preserves_create_time_model_when_host_differs() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "grok".into(),
                model: Some("grok-composer-2.5-fast".into()),
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let (tx, _rx) = broadcast::channel(8);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                None,
                AgentEvent::ConfigChanged {
                    config: serde_json::json!([{
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "gemini-3.5-flash",
                        "options": [
                            { "value": "gemini-3.5-flash", "name": "Gemini 3.5 Flash" },
                            { "value": "grok-composer-2.5-fast", "name": "Composer 2.5 Fast" }
                        ]
                    }]),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(
            updated.descriptor.current_config.model.as_deref(),
            Some("grok-composer-2.5-fast")
        );
        assert_eq!(updated.applied_model.as_deref(), Some("gemini-3.5-flash"));
        assert!(
            pending_session_config_change(&updated).is_some_and(|change| {
                change
                    .model
                    .as_ref()
                    .is_some_and(|item| item.to == "grok-composer-2.5-fast")
            })
        );
    }

    #[tokio::test]
    async fn config_changed_maps_cursor_cli_model_to_acp_bracket() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "cursor".into(),
                model: Some("gpt-5.3-codex-fast".into()),
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let (tx, _rx) = broadcast::channel(8);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                None,
                AgentEvent::ConfigChanged {
                    config: serde_json::json!([{
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "gemini-3.5-flash[]",
                        "options": [
                            { "value": "gemini-3.5-flash[]", "name": "gemini-3.5-flash" },
                            {
                                "value": "gpt-5.3-codex[reasoning=medium,fast=false]",
                                "name": "gpt-5.3-codex"
                            },
                            { "value": "composer-2.5[fast=true]", "name": "composer-2.5" }
                        ]
                    }]),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(
            updated.descriptor.current_config.model.as_deref(),
            Some("gpt-5.3-codex[reasoning=medium,fast=false]")
        );
        assert_eq!(updated.applied_model.as_deref(), Some("gemini-3.5-flash[]"));
        assert!(updated
            .descriptor
            .supported_options
            .models
            .iter()
            .any(|model| model.id == "gpt-5.3-codex[reasoning=medium,fast=false]"));
        assert!(
            pending_session_config_change(&updated).is_some_and(|change| {
                change
                    .model
                    .as_ref()
                    .is_some_and(|item| item.to == "gpt-5.3-codex[reasoning=medium,fast=false]")
            })
        );
    }

    #[tokio::test]
    async fn config_changed_drops_pending_model_not_in_advertised_options() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: Some("opus".into()),
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        store
            .update_meta(&meta.id, |row| {
                row.applied_model = Some("opus".into());
                row.descriptor.current_config.model = Some("grok-4".into());
            })
            .unwrap();
        let (tx, _rx) = broadcast::channel(8);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                None,
                AgentEvent::ConfigChanged {
                    config: serde_json::json!([{
                        "id": "model",
                        "category": "model",
                        "type": "select",
                        "currentValue": "opus",
                        "options": [{ "value": "opus", "name": "Opus" }]
                    }]),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(
            updated.descriptor.current_config.model.as_deref(),
            Some("opus")
        );
        assert_eq!(updated.applied_model.as_deref(), Some("opus"));
    }

    #[tokio::test]
    async fn grok_goal_keeps_sibling_skeptics_and_nested_text_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "grok".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let (tx, _rx) = broadcast::channel(32);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        let apply = |payload: AgentEvent| {
            apply_event(
                &meta.id,
                AgentEventEnvelope::new(Some("turn-1".into()), payload),
                &store,
                &state,
                &tx,
                &recent,
            )
        };
        apply(AgentEvent::GrokGoalUpdated {
            goal: Some(GrokGoal {
                goal_id: "g1".into(),
                objective: "Explore codebase".into(),
                status: "active".into(),
                phase: "executing".into(),
                planning: true,
                verifying_completion: false,
                last_event: Some("goal_created".into()),
                tokens_used: 0,
                elapsed_ms: 0,
                children: Vec::new(),
            }),
        })
        .await
        .unwrap();

        let skeptic = |id: &str, desc: &str| AgentTool {
            tool_call_id: id.into(),
            parent_tool_call_id: None,
            name: GROK_CHROME_SUBAGENT_NAME.into(),
            title: Some(desc.into()),
            kind: AgentToolKind::Subagent,
            status: AgentToolStatus::Running,
            params: AgentToolParams::Subagent {
                description: desc.into(),
                agent_type: Some("general-purpose".into()),
                task_id: Some(id.into()),
                prompt: None,
            },
            result: None,
        };
        apply(AgentEvent::ToolCallStarted {
            tool_call: skeptic("sa-a", "goal achievement skeptic"),
        })
        .await
        .unwrap();
        apply(AgentEvent::ToolCallStarted {
            tool_call: skeptic("sa-b", "goal achievement skeptic"),
        })
        .await
        .unwrap();
        store
            .append_record(
                &meta.id,
                &crate::service::agent_chat::types::TranscriptEnvelope::new(
                    "turn-1",
                    crate::service::agent_chat::types::TranscriptEvent::TextChunk {
                        part_id: "asst:sa-a".into(),
                        message_id: "asst".into(),
                        parent_part_id: Some("sa-a".into()),
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "only-a".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &crate::service::agent_chat::types::TranscriptEnvelope::new(
                    "turn-1",
                    crate::service::agent_chat::types::TranscriptEvent::TextChunk {
                        part_id: "asst:sa-b".into(),
                        message_id: "asst".into(),
                        parent_part_id: Some("sa-b".into()),
                        ordinal: 1,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "only-b".into(),
                    },
                ),
            )
            .unwrap();

        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let goal = snapshot.meta.grok_goal.expect("grok_goal");
        assert_eq!(
            goal.children
                .iter()
                .map(|child| child.id.as_str())
                .collect::<Vec<_>>(),
            ["sa-a", "sa-b"]
        );
        assert!(goal
            .children
            .iter()
            .all(|child| child.label == "goal achievement skeptic"));
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let texts: Vec<_> = assistant
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text {
                    text,
                    parent_tool_call_id,
                    ..
                } => Some((text.as_str(), parent_tool_call_id.as_deref())),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&("only-a", Some("sa-a"))));
        assert!(texts.contains(&("only-b", Some("sa-b"))));
        assert!(!texts
            .iter()
            .any(|(text, parent)| { *text == "only-a" && *parent != Some("sa-a") }));
    }

    #[tokio::test]
    async fn cleared_goal_and_workflow_drop_only_their_own_slots() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "grok".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let (tx, mut rx) = broadcast::channel(32);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(runtime());
        let apply = |payload: AgentEvent| {
            apply_event(
                &meta.id,
                AgentEventEnvelope::new(Some("turn-1".into()), payload),
                &store,
                &state,
                &tx,
                &recent,
            )
        };

        apply(AgentEvent::GrokGoalUpdated {
            goal: Some(GrokGoal {
                goal_id: "g1".into(),
                objective: "Explore".into(),
                status: "active".into(),
                phase: "executing".into(),
                planning: true,
                verifying_completion: false,
                last_event: None,
                tokens_used: 0,
                elapsed_ms: 0,
                children: Vec::new(),
            }),
        })
        .await
        .unwrap();
        apply(AgentEvent::GrokWorkflowUpdated {
            workflow: Some(GrokWorkflow {
                run_id: "wf-1".into(),
                name: "deep-research".into(),
                objective: "Compare".into(),
                status: "running".into(),
                phases: Vec::new(),
                agents: Vec::new(),
            }),
        })
        .await
        .unwrap();
        assert!(store.get_meta(&meta.id).unwrap().grok_goal.is_some());
        assert!(store.get_meta(&meta.id).unwrap().grok_workflow.is_some());

        apply(AgentEvent::GrokGoalUpdated { goal: None })
            .await
            .unwrap();
        let after_goal = store.get_meta(&meta.id).unwrap();
        assert!(
            after_goal.grok_goal.is_none(),
            "/goal clear must persist None"
        );
        assert!(
            after_goal.grok_workflow.is_some(),
            "goal clear must not wipe the workflow"
        );

        apply(AgentEvent::GrokWorkflowUpdated { workflow: None })
            .await
            .unwrap();
        assert!(
            store.get_meta(&meta.id).unwrap().grok_workflow.is_none(),
            "workflow clear must persist None"
        );

        let mut saw_goal_cleared = 0;
        let mut saw_workflow_cleared = 0;
        while let Ok(event) = rx.try_recv() {
            match event.payload {
                AgentChatPayload::GrokGoalUpdated { grok_goal: None } => saw_goal_cleared += 1,
                AgentChatPayload::GrokWorkflowUpdated {
                    grok_workflow: None,
                } => saw_workflow_cleared += 1,
                _ => {}
            }
        }
        assert!(
            saw_goal_cleared >= 1,
            "goal clear must emit GrokGoalUpdated None, got {saw_goal_cleared}"
        );
        assert!(
            saw_workflow_cleared >= 1,
            "workflow clear must emit GrokWorkflowUpdated None, got {saw_workflow_cleared}"
        );
    }

    fn create_chat(store: &AgentChatStore) -> crate::service::agent_chat::types::AgentChatMeta {
        store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: None,
                automation_run_guid: None,
            })
            .unwrap()
    }

    #[tokio::test]
    async fn lifecycle_turn_settlement_closes_every_part() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, _rx) = broadcast::channel(16);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(Some("t1".into())));
        let apply = |payload: AgentEvent| {
            apply_event(
                &meta.id,
                AgentEventEnvelope::new(Some("t1".into()), payload),
                &store,
                &state,
                &tx,
                &recent,
            )
        };
        apply(AgentEvent::TextChunk {
            part_id: "answer-1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "hi".into(),
        })
        .await
        .unwrap();
        apply(AgentEvent::TextChunk {
            part_id: "think-1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 1,
            kind: TextKind::Thinking,
            offset: 0,
            text: "hmm".into(),
        })
        .await
        .unwrap();
        apply(AgentEvent::ToolCallStarted {
            tool_call: AgentTool {
                tool_call_id: "tool-1".into(),
                parent_tool_call_id: None,
                name: "Read".into(),
                title: None,
                kind: AgentToolKind::Read,
                status: AgentToolStatus::Running,
                params: AgentToolParams::Other {
                    value: serde_json::json!({}),
                },
                result: None,
            },
        })
        .await
        .unwrap();
        apply(AgentEvent::TurnCompleted {
            turn_id: "t1".into(),
            stop: TurnStop::Completed,
        })
        .await
        .unwrap();
        let state = state.lock().await;
        assert!(
            state.parts.is_empty(),
            "closed parts must be dropped at turn end, leftover={:?}",
            state.parts.keys().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn open_part_ids_only_include_the_live_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, mut rx) = broadcast::channel(32);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(Some("t2".into())));
        {
            let mut state = state.lock().await;
            state.parts.insert(
                "stale".into(),
                TrackedPart {
                    turn_id: "t1".into(),
                    part: Part {
                        id: "stale".into(),
                        message_id: "a0".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        body: PartBody::Text {
                            kind: TextKind::Answer,
                            text: "from a previous turn".into(),
                        },
                        closed_at: None,
                    },
                    opened_at: Utc::now(),
                },
            );
        }
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                Some("t2".into()),
                AgentEvent::TextChunk {
                    part_id: "live".into(),
                    message_id: "a2".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "current".into(),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        flush_turn_snapshot(&meta.id, &store, &state, &tx, &recent)
            .await
            .unwrap();
        let mut open_part_ids = None;
        while let Ok(event) = rx.try_recv() {
            if let AgentChatPayload::TurnSnapshot {
                open_part_ids: ids, ..
            } = event.payload
            {
                open_part_ids = Some(ids);
            }
        }
        let ids = open_part_ids.expect("live turn snapshot");
        assert!(
            ids.iter().any(|id| id == "live"),
            "current-turn open part missing: {ids:?}"
        );
        assert!(
            ids.iter().all(|id| id != "stale"),
            "previous-turn residue must not look streaming: {ids:?}"
        );
    }

    #[tokio::test]
    async fn lifecycle_teardown_closes_every_open_part() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, _rx) = broadcast::channel(16);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(Some("t1".into())));
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                Some("t1".into()),
                AgentEvent::TextChunk {
                    part_id: "answer-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "still open".into(),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                Some("t1".into()),
                AgentEvent::TextChunk {
                    part_id: "think-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 1,
                    kind: TextKind::Thinking,
                    offset: 0,
                    text: "hmm".into(),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        state.lock().await.current_turn_id = None;
        let emit = |payload: AgentChatPayload| emit_live(&meta.id, payload, &store, &tx, &recent);
        persist_open_parts_closed(&meta.id, &store, &state, &emit)
            .await
            .unwrap();
        {
            let state = state.lock().await;
            assert!(
                state.parts.is_empty(),
                "teardown must drop closed leftover parts, leftover={:?}",
                state.parts.keys().collect::<Vec<_>>()
            );
        }
        let jsonl =
            std::fs::read_to_string(store.dir_for(&meta.id).join("transcript.jsonl")).unwrap();
        let finished: Vec<_> = jsonl
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<TranscriptEnvelope>(line).unwrap())
            .filter(|record| {
                matches!(
                    record.event,
                    TranscriptEvent::PartFinished { ref part_id, .. }
                        if part_id == "answer-1" || part_id == "think-1"
                )
            })
            .collect();
        assert_eq!(
            finished.len(),
            2,
            "teardown must persist PartFinished: {jsonl}"
        );
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        assert!(
            snapshot
                .messages
                .iter()
                .filter(|message| message.role == "assistant")
                .all(|message| !message.streaming),
            "closed leftover parts must not stream: {:?}",
            snapshot.messages
        );
    }

    #[tokio::test]
    async fn lifecycle_chunk_creates_missing_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, _rx) = broadcast::channel(16);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(None));
        apply_event(
            &meta.id,
            AgentEventEnvelope::new(
                Some("codex-cont".into()),
                AgentEvent::TextChunk {
                    part_id: "p1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "continued".into(),
                },
            ),
            &store,
            &state,
            &tx,
            &recent,
        )
        .await
        .unwrap();
        let turns = store.folded_turns(&meta.id).unwrap();
        let turn = turns
            .iter()
            .find(|turn| turn.id == "codex-cont")
            .expect("provider-started turn");
        assert!(
            turn.messages
                .iter()
                .any(|message| message.parts.iter().any(
                    |part| matches!(part, MessagePart::Text { text, .. } if text == "continued")
                )),
            "chunk must land on the created turn: {turn:?}"
        );
    }

    #[tokio::test]
    async fn lifecycle_usage_and_goal_apply_without_open_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().join("chats"));
        let meta = create_chat(&store);
        let (tx, _rx) = broadcast::channel(16);
        let recent = std::sync::Mutex::new(HashMap::new());
        let state = Mutex::new(RuntimeState::new(None));
        let apply = |payload: AgentEvent| {
            apply_event(
                &meta.id,
                AgentEventEnvelope::new(None, payload),
                &store,
                &state,
                &tx,
                &recent,
            )
        };
        apply(AgentEvent::SessionTitleUpdated {
            title: "between turns".into(),
        })
        .await
        .unwrap();
        apply(AgentEvent::AvailableCommandsUpdated {
            commands: vec![AgentAvailableCommand {
                name: "plan".into(),
                description: "Plan".into(),
                hint: None,
            }],
        })
        .await
        .unwrap();
        apply(AgentEvent::GrokGoalUpdated {
            goal: Some(GrokGoal {
                goal_id: "g1".into(),
                objective: "Ship".into(),
                status: "active".into(),
                phase: "executing".into(),
                planning: false,
                verifying_completion: false,
                last_event: None,
                tokens_used: 0,
                elapsed_ms: 0,
                children: Vec::new(),
            }),
        })
        .await
        .unwrap();
        apply(AgentEvent::UsageUpdated {
            usage: serde_json::json!({
                "cost": { "amount": 0.2, "currency": "USD" }
            }),
        })
        .await
        .unwrap();
        let updated = store.get_meta(&meta.id).unwrap();
        assert_eq!(updated.title.as_deref(), Some("between turns"));
        assert_eq!(updated.available_commands[0].name, "plan");
        assert!(updated.grok_goal.is_some());
        assert_eq!(
            updated
                .session_usage
                .as_ref()
                .and_then(|usage| usage.cost.as_ref())
                .and_then(|cost| cost.amount),
            Some(0.2)
        );
        assert!(state.lock().await.current_turn_id.is_none());
    }
}
