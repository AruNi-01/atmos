use std::sync::Arc;
use std::time::Duration;

use agent::testing::{FakeAgentProvider, StaticProviderFactory};
use agent::{
    AgentAvailableCommand, AgentEvent, AgentEventEnvelope, AgentMode, AgentModel,
    AgentOptionsSnapshot, AgentPermissionOption, AgentProvider, AgentThinkingSupport, AgentTool,
    AgentToolKind, AgentToolParams, AgentToolResult, AgentToolStatus, NoopAcpOptionsProbe,
    OptionsProbe, OptionsProbeStrategy, OptionsSource, OptionsStatus, ProbePlan, TextKind,
    UserMessageKind,
};
use tokio::time::timeout;

use crate::error::ServiceError;

use super::coalesce::{concat_adjacent_text, TextChunkCoalescer, COALESCE_FLUSH};
use super::options::{parse_followup_policy, FollowupPolicy, OptionsPrefetchWorker};
use super::service::AgentChatService;
use super::store::AgentChatStore;
use super::types::{
    AgentChatOrigin, AgentChatPayload, AgentChatSessionOpOutcome, CreateAgentChatRequest,
    MessagePart, QueueItemStatus, RewindView, RuntimeStatus, SessionLifecycleAction,
    SessionLifecycleStatus, TranscriptEnvelope, TranscriptEvent, TurnStatus,
};

fn make_service(provider: Arc<FakeAgentProvider>) -> (tempfile::TempDir, AgentChatService) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(AgentChatStore::new(dir.path().join("chats")));
    let factory = Arc::new(StaticProviderFactory::new(provider));
    (dir, AgentChatService::new(store, factory))
}

fn create_req(cwd: &str) -> CreateAgentChatRequest {
    create_req_for(cwd, "claude")
}

fn create_req_for(cwd: &str, provider_id: &str) -> CreateAgentChatRequest {
    CreateAgentChatRequest {
        workspace_id: None,
        project_id: None,
        space_id: None,
        cwd: cwd.into(),
        origin: AgentChatOrigin::Normal,
        provider_id: provider_id.into(),
        model: (provider_id == "claude").then(|| "opus".into()),
        thinking: None,
        mode: None,
        permission_mode: None,
        fast: None,
        context: None,
        title: None,
        source: None,
        automation_run_guid: None,
    }
}

fn seed_two_user_turns(service: &AgentChatService, chat_id: &str) {
    service
        .store()
        .append_record(
            chat_id,
            &TranscriptEnvelope::new("turn-1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            chat_id,
            &TranscriptEnvelope::new(
                "turn-1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "first".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    service
        .store()
        .append_record(
            chat_id,
            &TranscriptEnvelope::new("turn-2", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            chat_id,
            &TranscriptEnvelope::new(
                "turn-2",
                TranscriptEvent::UserMessage {
                    message_id: "u2".into(),
                    kind: UserMessageKind::Normal,
                    text: "second".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
}

fn seed_user_checkpoint(
    service: &AgentChatService,
    chat_id: &str,
    turn_id: &str,
    checkpoint_id: &str,
) {
    service
        .store()
        .append_record(
            chat_id,
            &TranscriptEnvelope::new(
                turn_id,
                TranscriptEvent::UserCheckpoint {
                    checkpoint_id: checkpoint_id.into(),
                },
            ),
        )
        .unwrap();
}

fn pending_option_ids(pending: &agent::AgentSessionOpRequest) -> Vec<&str> {
    pending
        .options
        .iter()
        .map(|option| option.option_id.as_str())
        .collect()
}

#[tokio::test]
async fn s4_get_does_not_spawn_provider() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(provider.create_count(), 0);
    assert_eq!(provider.resume_count(), 0);
    assert!(snapshot.messages.is_empty());
    assert!(snapshot.meta.persistence_handle.is_none());
}

#[tokio::test]
async fn s13_get_new_jsonl_exposes_params_result_without_spawn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("turn-1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "turn-1",
                TranscriptEvent::ToolCall {
                    tool: AgentTool {
                        tool_call_id: "tc_1".into(),
                        parent_tool_call_id: None,
                        name: "Bash".into(),
                        title: Some("ls".into()),
                        kind: AgentToolKind::Execute,
                        status: AgentToolStatus::Completed,
                        params: AgentToolParams::Execute {
                            command: "ls".into(),
                            cwd: None,
                            background: false,
                            task_id: None,
                        },
                        result: Some(AgentToolResult::Execute {
                            output: "ok".into(),
                            exit_code: Some(0),
                        }),
                    }
                    .into(),
                    ordinal: None,
                },
            ),
        )
        .unwrap();

    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(provider.create_count(), 0);
    assert_eq!(provider.resume_count(), 0);

    let json = serde_json::to_value(&snapshot).expect("snapshot json");
    let parts = json["messages"][0]["parts"].as_array().expect("parts");
    let tool = parts
        .iter()
        .find(|part| part["type"] == "tool_call")
        .expect("tool part");
    assert_eq!(tool["params"]["type"], "execute");
    assert_eq!(tool["params"]["command"], "ls");
    assert_eq!(tool["result"]["type"], "execute");
    assert!(tool.get("input").is_none());
    assert!(tool.get("output").is_none());
    assert!(tool.get("content").is_none());
    assert!(tool.get("native").is_none());
}

#[tokio::test]
async fn s7_continue_resumes_same_chat() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let first = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(provider.create_count(), 1);
    let after = service.get(&meta.id).await.unwrap();
    let handle = after
        .meta
        .persistence_handle
        .clone()
        .expect("handle after spawn");
    assert_ne!(handle, meta.id);
    drop(first);

    let provider2 = Arc::new(FakeAgentProvider::new("claude"));
    let store = Arc::new(AgentChatStore::new(service.store().root().to_path_buf()));
    store
        .update_meta(&meta.id, |row| {
            row.persistence_handle = Some(handle.clone());
            row.runtime_status = RuntimeStatus::Detached;
        })
        .unwrap();
    let resumed = AgentChatService::new(
        store,
        Arc::new(StaticProviderFactory::new(
            Arc::clone(&provider2) as Arc<dyn AgentProvider>
        )),
    );
    let turn = resumed.send(&meta.id, "again", Vec::new()).await.unwrap();
    assert_eq!(provider2.resume_count(), 1);
    assert_eq!(provider2.create_count(), 0);
    assert_eq!(resumed.get(&meta.id).await.unwrap().meta.id, meta.id);
    assert_eq!(
        provider2.last_resume_handle().await.as_deref(),
        Some(handle.as_str())
    );
    drop(turn);
}

#[tokio::test]
async fn send_emits_create_session_lifecycle_and_persists() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    let mut statuses = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AgentChatPayload::SessionLifecycle { action, status, .. } = event.payload {
            statuses.push((action, status));
        }
    }
    assert_eq!(
        statuses,
        [
            (
                SessionLifecycleAction::Create,
                SessionLifecycleStatus::Running
            ),
            (
                SessionLifecycleAction::Create,
                SessionLifecycleStatus::Completed
            )
        ]
    );
    let snapshot = service.get(&meta.id).await.unwrap();
    let assistant = snapshot
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant");
    match assistant
        .parts
        .iter()
        .find(|part| matches!(part, MessagePart::SessionLifecycle { .. }))
    {
        Some(MessagePart::SessionLifecycle { action, status, .. }) => {
            assert_eq!(*action, SessionLifecycleAction::Create);
            assert_eq!(*status, SessionLifecycleStatus::Completed);
        }
        other => panic!("expected create session part, got {other:?}"),
    }
    let jsonl = std::fs::read_to_string(service.store().dir_for(&meta.id).join("transcript.jsonl"))
        .unwrap();
    assert!(jsonl.contains("\"type\":\"session_lifecycle\""));
    assert!(jsonl.contains("\"action\":\"create\""));
}

#[tokio::test]
async fn resume_emits_resume_session_lifecycle() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let handle = service
        .get(&meta.id)
        .await
        .unwrap()
        .meta
        .persistence_handle
        .clone()
        .expect("handle after spawn");

    let provider2 = Arc::new(FakeAgentProvider::new("claude"));
    let store = Arc::new(AgentChatStore::new(service.store().root().to_path_buf()));
    store
        .update_meta(&meta.id, |row| {
            row.persistence_handle = Some(handle);
            row.runtime_status = RuntimeStatus::Detached;
        })
        .unwrap();
    let resumed = AgentChatService::new(
        store,
        Arc::new(StaticProviderFactory::new(
            Arc::clone(&provider2) as Arc<dyn AgentProvider>
        )),
    );
    let mut rx = resumed.subscribe();
    let _ = resumed.send(&meta.id, "again", Vec::new()).await.unwrap();
    let mut statuses = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AgentChatPayload::SessionLifecycle { action, status, .. } = event.payload {
            statuses.push((action, status));
        }
    }
    assert_eq!(
        statuses,
        [
            (
                SessionLifecycleAction::Resume,
                SessionLifecycleStatus::Running
            ),
            (
                SessionLifecycleAction::Resume,
                SessionLifecycleStatus::Completed
            )
        ]
    );
}

#[tokio::test]
async fn live_runtime_does_not_emit_another_session_lifecycle() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    let mut session_events = 0;
    while let Ok(event) = rx.try_recv() {
        if matches!(event.payload, AgentChatPayload::SessionLifecycle { .. }) {
            session_events += 1;
        }
    }
    assert_eq!(session_events, 0);
}

#[tokio::test]
async fn s7_continue_without_handle_creates_on_same_id() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    assert_eq!(service.get(&meta.id).await.unwrap().meta.id, meta.id);
    assert_eq!(provider.create_count(), 1);
}

#[tokio::test]
async fn s8_idle_send_starts_turn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let turn_id = service.send(&meta.id, "go", Vec::new()).await.unwrap();
    let started = timeout(Duration::from_secs(1), async {
        loop {
            let event = rx.recv().await.unwrap();
            if matches!(event.payload, AgentChatPayload::TurnStarted { .. }) {
                break event;
            }
        }
    })
    .await
    .expect("turn_started event");
    match started.payload {
        AgentChatPayload::TurnStarted { turn_id: id, .. } => assert_eq!(id, turn_id),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn s9_queue_reloads_and_dispatch_skips_paused() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "busy", Vec::new()).await.unwrap();
    service.queue_add(&meta.id, "next", Vec::new()).unwrap();
    let paused = service.queue_add(&meta.id, "hold", Vec::new()).unwrap();
    service
        .queue_update(&meta.id, &paused.id, None, Some(QueueItemStatus::Paused))
        .unwrap();

    let reloaded = AgentChatStore::new(service.store().root().to_path_buf())
        .read_queue(&meta.id)
        .unwrap();
    assert_eq!(reloaded.len(), 2);
    assert!(reloaded
        .iter()
        .any(|item| item.status == QueueItemStatus::Paused));

    provider.set_auto_complete(true);
    provider.complete_current().await;
    timeout(Duration::from_secs(2), async {
        loop {
            let queue = service.store().read_queue(&meta.id).unwrap();
            let snapshot = service.get(&meta.id).await.unwrap();
            let next_gone = queue.iter().all(|item| item.prompt != "next");
            let hold_paused = queue
                .iter()
                .any(|item| item.prompt == "hold" && item.status == QueueItemStatus::Paused);
            if next_gone
                && hold_paused
                && snapshot
                    .messages
                    .iter()
                    .filter(|m| m.role == "user")
                    .count()
                    >= 2
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("unpaused next item should dispatch as a new turn");
    let queue = service.store().read_queue(&meta.id).unwrap();
    assert!(queue.iter().all(|item| item.prompt != "next"));
    assert!(queue
        .iter()
        .any(|item| item.prompt == "hold" && item.status == QueueItemStatus::Paused));
    assert!(
        service
            .get(&meta.id)
            .await
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.role == "user")
            .count()
            >= 2
    );
}

#[tokio::test]
async fn overlapping_send_rejects_second_turn() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let first = service.send(&meta.id, "one", Vec::new());
    let second = service.send(&meta.id, "two", Vec::new());
    let (a, b) = tokio::join!(first, second);
    let ok = a.is_ok() as u8 + b.is_ok() as u8;
    assert_eq!(ok, 1);
    assert!(a.is_err() || b.is_err());
}

#[tokio::test]
async fn send_after_turn_completed_starts_a_new_turn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut events = service.subscribe();
    let first = service.send(&meta.id, "one", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.expect("event");
            if matches!(
                event.payload,
                AgentChatPayload::TurnCompleted { ref turn_id, .. } if turn_id == &first
            ) {
                return;
            }
        }
    })
    .await
    .expect("first turn completed");
    let second = service
        .send(&meta.id, "two", Vec::new())
        .await
        .expect("idle send after complete must start a new turn");
    assert_ne!(first, second);
}

#[tokio::test]
async fn send_after_stale_unknown_turn_does_not_fail_previous_turn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut events = service.subscribe();
    let first = service.send(&meta.id, "one", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.expect("event");
            if matches!(
                event.payload,
                AgentChatPayload::TurnCompleted { ref turn_id, .. } if turn_id == &first
            ) {
                return;
            }
        }
    })
    .await
    .expect("first turn completed");

    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "unknown",
                TranscriptEvent::TextChunk {
                    part_id: "ghost".into(),
                    message_id: "ghost".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "background wakeup".into(),
                },
            ),
        )
        .unwrap();

    let second = service
        .send(&meta.id, "two", Vec::new())
        .await
        .expect("stale unknown turn must not block send");
    assert_ne!(first, second);

    let turns = service.store().folded_turns(&meta.id).unwrap();
    let unknown = turns.iter().find(|turn| turn.id == "unknown").unwrap();
    assert_eq!(unknown.status, TurnStatus::Canceled);
    assert!(turns
        .iter()
        .all(|turn| turn.id != "unknown" || !matches!(turn.status, TurnStatus::Failed)));
}

#[tokio::test]
async fn s16_two_subscribers_see_the_same_send() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut first = service.subscribe();
    let mut second = service.subscribe();
    let _ = service
        .send(&meta.id, "hello-s16", Vec::new())
        .await
        .unwrap();
    let id_a = timeout(Duration::from_secs(2), async {
        loop {
            let event = first.recv().await.expect("event");
            if let AgentChatPayload::UserMessage {
                message_id,
                text,
                created_at,
                ..
            } = event.payload
            {
                if text == "hello-s16" {
                    assert!(created_at.is_some());
                    return message_id;
                }
            }
        }
    })
    .await
    .expect("first subscriber saw send");
    let id_b = timeout(Duration::from_secs(2), async {
        loop {
            let event = second.recv().await.expect("event");
            if let AgentChatPayload::UserMessage {
                message_id,
                text,
                created_at,
                ..
            } = event.payload
            {
                if text == "hello-s16" {
                    assert!(created_at.is_some());
                    return message_id;
                }
            }
        }
    })
    .await
    .expect("second subscriber saw send");
    assert_eq!(id_a, id_b);
}

#[tokio::test]
async fn send_persists_client_supplied_message_id() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service
        .send_with_message_id(
            &meta.id,
            "hello",
            Vec::new(),
            Some("pending-client-id".into()),
        )
        .await
        .unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    let user = snapshot
        .messages
        .iter()
        .find(|message| message.role == "user")
        .expect("user message");
    assert_eq!(user.id, "pending-client-id");
}

#[tokio::test]
async fn s10_steer_same_turn_no_cancel() {
    let mut provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    provider.supports_steer = true;
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let turn_id = service.send(&meta.id, "busy", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    service
        .steer(&meta.id, &turn_id, "do it this way")
        .await
        .unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    let steered = snapshot
        .messages
        .iter()
        .any(|message| message.kind == UserMessageKind::Steer);
    assert!(steered);
    assert_eq!(provider.steer_count(), 1);
    assert_eq!(provider.cancel_count(), 0);
}

#[tokio::test]
async fn s11_steer_unsupported_or_stale_does_not_cancel() {
    let mut provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    provider.supports_steer = false;
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let turn_id = service.send(&meta.id, "busy", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let err = service.steer(&meta.id, &turn_id, "nope").await.unwrap_err();
    assert!(err.to_string().to_ascii_lowercase().contains("steer"));
    assert_eq!(provider.cancel_count(), 0);

    let mut provider2 = FakeAgentProvider::new("claude");
    provider2.set_auto_complete(false);
    provider2.supports_steer = true;
    let provider2 = Arc::new(provider2);
    let (_dir2, service2) = make_service(Arc::clone(&provider2));
    let meta2 = service2.create(create_req("/tmp/proj")).unwrap();
    let turn = service2.send(&meta2.id, "busy", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let err = service2
        .steer(&meta2.id, "stale-turn", "x")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("expected_turn_id") || err.to_string().contains("running"));
    assert_eq!(provider2.cancel_count(), 0);
    drop(turn);
}

#[tokio::test]
async fn s6_configure_sets_model_before_spawn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let updated = service
        .configure(
            &meta.id,
            Some("grok".into()),
            Some("grok-4".into()),
            Some("high".into()),
            Some("agent".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(updated.provider_id, "grok");
    assert_eq!(
        updated.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
    assert_eq!(
        updated.descriptor.current_config.thinking.as_deref(),
        Some("high")
    );
    assert_eq!(
        updated.descriptor.current_config.mode.as_deref(),
        Some("agent")
    );
    assert_eq!(provider.create_count(), 0);
    assert_eq!(provider.config_count(), 0);
}

#[tokio::test]
async fn configure_while_running_does_not_set_live_config() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "running", Vec::new()).await.unwrap();

    let updated = service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            Some("high".into()),
            Some("plan".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(updated.provider_id, "claude");
    assert_eq!(
        updated.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
    assert_eq!(
        updated.descriptor.current_config.thinking.as_deref(),
        Some("high")
    );
    assert_eq!(
        updated.descriptor.current_config.mode.as_deref(),
        Some("plan")
    );
    assert_eq!(provider.config_count(), 0);
}

#[tokio::test]
async fn send_after_model_switch_emits_session_config_change() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");

    let mut rx = service.subscribe();
    service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            None,
            Some("plan".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(provider.config_count(), 2);

    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let mut saw_change = false;
    while let Ok(event) = rx.try_recv() {
        if let AgentChatPayload::SessionConfigChange { model, mode, .. } = event.payload {
            assert_eq!(model.as_ref().map(|item| item.to.as_str()), Some("grok-4"));
            assert_eq!(
                model.as_ref().and_then(|item| item.from.as_deref()),
                Some("opus")
            );
            assert_eq!(mode.as_ref().map(|item| item.to.as_str()), Some("plan"));
            saw_change = true;
        }
    }
    assert!(
        saw_change,
        "expected session_config_change after idle configure sync"
    );
    assert_eq!(provider.create_count(), 1);
    assert_eq!(provider.config_count(), 2);
    let applied = provider.last_config().await.expect("live set_config");
    assert_eq!(applied.mode.as_deref(), Some("plan"));

    let snapshot = service.get(&meta.id).await.unwrap();
    let config_part = snapshot.messages.iter().rev().find_map(|message| {
        message
            .parts
            .iter()
            .find(|part| matches!(part, MessagePart::SessionConfigChange { .. }))
    });
    match config_part {
        Some(MessagePart::SessionConfigChange { model, mode, .. }) => {
            assert_eq!(model.as_ref().map(|item| item.to.as_str()), Some("grok-4"));
            assert_eq!(mode.as_ref().map(|item| item.to.as_str()), Some("plan"));
        }
        other => panic!("expected session_config_change part, got {other:?}"),
    }
    assert_eq!(snapshot.meta.applied_model.as_deref(), Some("grok-4"));
    assert_eq!(snapshot.meta.applied_mode.as_deref(), Some("plan"));
}

#[tokio::test]
async fn send_after_mode_switch_sets_live_config() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");

    service
        .configure(
            &meta.id,
            None,
            None,
            None,
            Some("plan".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(provider.create_count(), 1);
    assert_eq!(provider.config_count(), 1);

    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(provider.create_count(), 1);
    assert_eq!(provider.config_count(), 1);
    let applied = provider.last_config().await.expect("live set_config");
    assert_eq!(applied.model, None);
    assert_eq!(applied.mode.as_deref(), Some("plan"));
}

#[tokio::test]
async fn send_after_unlisted_model_still_tries_set_config() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() && provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");
    provider
        .push_event(AgentEvent::ConfigChanged {
            config: serde_json::json!([{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "opus",
                "options": [{ "value": "opus", "name": "Opus" }]
            }]),
        })
        .await;
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if !snapshot.meta.descriptor.supported_options.models.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("session should advertise config options");

    service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(
        snapshot.meta.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(provider.config_count(), 1);
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(
        snapshot.meta.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
    assert_eq!(snapshot.meta.applied_model.as_deref(), Some("grok-4"));
}

#[tokio::test]
async fn send_after_advertised_model_switch_uses_agent_config_id() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() && provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");
    provider
        .push_event(AgentEvent::ConfigChanged {
            config: serde_json::json!([{
                "id": "models",
                "category": "model",
                "type": "select",
                "currentValue": "opus",
                "options": [
                    { "value": "opus", "name": "Opus" },
                    { "value": "grok-4", "name": "Grok" }
                ]
            }]),
        })
        .await;
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if !snapshot.meta.descriptor.supported_options.models.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("session should advertise config options");

    service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(
        snapshot.meta.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );

    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    assert_eq!(provider.config_count(), 1);
    let applied = provider.last_config().await.expect("live set_config");
    assert_eq!(applied.model.as_deref(), Some("grok-4"));
    assert!(applied.extra_config.is_empty());
}

#[tokio::test]
async fn thinking_config_failure_does_not_report_model_switch_failed() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_fail_thinking_config(true);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() && provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");
    provider
        .push_event(AgentEvent::ConfigChanged {
            config: serde_json::json!([
                {
                    "id": "models",
                    "category": "model",
                    "type": "select",
                    "currentValue": "opus",
                    "options": [
                        { "value": "opus", "name": "Opus" },
                        { "value": "grok-4", "name": "Grok" }
                    ]
                },
                {
                    "id": "thought_level",
                    "category": "thought_level",
                    "type": "select",
                    "currentValue": "low",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "high", "name": "High" }
                    ]
                }
            ]),
        })
        .await;
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if !snapshot.meta.descriptor.supported_options.models.is_empty()
                && !snapshot
                    .meta
                    .descriptor
                    .supported_options
                    .thinking
                    .is_none()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("session should advertise config options");

    service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            Some("high".into()),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let mut saw_model_failed = false;
    while let Ok(event) = rx.try_recv() {
        if matches!(
            event.payload,
            AgentChatPayload::SessionHint { ref kind, .. } if kind == "model_switch_failed"
        ) {
            saw_model_failed = true;
        }
    }
    assert!(
        !saw_model_failed,
        "a failed thinking write must not report a failed model switch"
    );
    assert_eq!(provider.config_count(), 2);
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(
        snapshot.meta.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
    assert_eq!(snapshot.meta.applied_model.as_deref(), Some("grok-4"));
}

#[tokio::test]
async fn send_after_failed_set_config_reverts() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_fail_set_config(true);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first turn should finish");

    let mut rx = service.subscribe();
    service
        .configure(
            &meta.id,
            None,
            Some("grok-4".into()),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(provider.config_count(), 1);
    let _ = service.send(&meta.id, "again", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;

    let mut saw_change = false;
    let mut saw_failed = false;
    while let Ok(event) = rx.try_recv() {
        if matches!(event.payload, AgentChatPayload::SessionConfigChange { .. }) {
            saw_change = true;
        }
        if matches!(
            event.payload,
            AgentChatPayload::SessionHint { ref kind, .. } if kind == "model_switch_failed"
        ) {
            saw_failed = true;
        }
    }
    assert!(!saw_change, "failed set_config should not record a switch");
    assert!(saw_failed, "expected session_hint");
    assert_eq!(provider.config_count(), 1);
    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(
        snapshot.meta.descriptor.current_config.model.as_deref(),
        Some("opus")
    );
    assert_eq!(snapshot.meta.applied_model.as_deref(), Some("opus"));
}

#[tokio::test]
async fn configure_rejects_agent_change_while_running() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "running", Vec::new()).await.unwrap();

    let err = service
        .configure(
            &meta.id,
            Some("grok".into()),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("cannot change agent"),
        "unexpected error: {err}"
    );
    assert_eq!(
        service.get(&meta.id).await.unwrap().meta.provider_id,
        "claude"
    );
    assert_eq!(provider.config_count(), 0);
}

#[tokio::test]
async fn session_op_respond_errors_when_no_pending_op() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let err = service
        .session_op_respond(&meta.id, "req-1", "opt-1")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("no pending session op"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn session_op_respond_missing_chat_is_not_found() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let err = service
        .session_op_respond(&uuid::Uuid::new_v4().to_string(), "req-1", "opt-1")
        .await
        .unwrap_err();
    assert!(
        err.to_string().to_ascii_lowercase().contains("not found"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn app069_s10_native_rewind_is_session_op_not_user_turn() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let jsonl = std::fs::read_to_string(service.store().dir_for(&meta.id).join("transcript.jsonl"))
        .unwrap();
    assert!(
        !jsonl.contains("/rewind"),
        "intercept must not persist /rewind as a user turn: {jsonl}"
    );
    let snapshot = service.get(&meta.id).await.unwrap();
    assert!(snapshot.pending_session_op.is_some());
    assert!(snapshot.meta.rewind_view.is_none());
}

#[tokio::test]
async fn app069_s13_cancel_session_op_does_not_set_rewind_view() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service, &meta.id);
    let jsonl_path = service.store().dir_for(&meta.id).join("transcript.jsonl");
    let before = std::fs::read_to_string(&jsonl_path).unwrap();
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending session op");
    service
        .session_op_respond(&meta.id, &pending.request_id, "cancel")
        .await
        .unwrap();
    let after = service.get(&meta.id).await.unwrap();
    assert!(after.meta.rewind_view.is_none());
    assert!(after.pending_session_op.is_none());
    let jsonl_after = std::fs::read_to_string(&jsonl_path).unwrap();
    assert_eq!(jsonl_after, before);
    assert_eq!(after.messages.len(), 2);
}

#[tokio::test]
async fn app069_s13_failed_session_op_does_not_set_rewind_view_or_fork() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "/fork", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending session op");
    let mut rx = service.subscribe();
    service
        .session_op_respond(&meta.id, &pending.request_id, "fork")
        .await
        .unwrap();
    let mut saw_failed_error = None;
    while let Ok(event) = rx.try_recv() {
        if let AgentChatPayload::SessionOpResolved { outcome, error, .. } = event.payload {
            if matches!(outcome, AgentChatSessionOpOutcome::Failed) {
                saw_failed_error = error;
            }
        }
    }
    assert_eq!(
        saw_failed_error.as_deref(),
        Some("session op is not supported")
    );
    let after = service.get(&meta.id).await.unwrap();
    assert!(after.meta.rewind_view.is_none());
    assert!(after.pending_session_op.is_none());
    let listed = service.list(None, None, None, true, None, None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, meta.id);
}

#[tokio::test]
async fn app069_s16_applied_fork_creates_sibling_and_emits_session_forked() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_applied_fork_session_id("vendor-fork-1");
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    service
        .queue_add(&meta.id, "queued-later", Vec::new())
        .unwrap();
    assert_eq!(service.store().read_queue(&meta.id).unwrap().len(), 1);

    let _ = service.send(&meta.id, "/fork", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending session op");
    let mut rx = service.subscribe();
    service
        .session_op_respond(&meta.id, &pending.request_id, "fork")
        .await
        .unwrap();

    let listed = service.list(None, None, None, true, None, None).unwrap();
    assert_eq!(listed.len(), 2);
    let child = listed
        .iter()
        .find(|row| row.id != meta.id)
        .expect("child chat");
    let child_snap = service.get(&child.id).await.unwrap();
    assert_eq!(
        child_snap.meta.parent_chat_id.as_deref(),
        Some(meta.id.as_str())
    );
    assert_eq!(
        child_snap.meta.persistence_handle.as_deref(),
        Some("vendor-fork-1")
    );
    assert_eq!(child_snap.meta.cwd, meta.cwd);
    assert!(service.store().read_queue(&child.id).unwrap().is_empty());
    assert_eq!(service.store().read_queue(&meta.id).unwrap().len(), 1);
    let parent_after = service.get(&meta.id).await.unwrap();
    assert!(parent_after.pending_session_op.is_none());
    assert_ne!(
        parent_after.meta.persistence_handle.as_deref(),
        Some("vendor-fork-1")
    );

    let mut saw_applied = false;
    let mut saw_forked = false;
    while let Ok(event) = rx.try_recv() {
        match event.payload {
            AgentChatPayload::SessionOpResolved { outcome, .. } => {
                saw_applied = matches!(outcome, AgentChatSessionOpOutcome::Applied);
            }
            AgentChatPayload::SessionForked {
                parent_chat_id,
                chat_id,
            } => {
                assert_eq!(parent_chat_id, meta.id);
                assert_eq!(chat_id, child.id);
                saw_forked = true;
            }
            _ => {}
        }
    }
    assert!(saw_applied, "expected session_op_resolved Applied");
    assert!(saw_forked, "expected session_forked");
}

#[tokio::test]
async fn app069_s10_acp_send_fork_goes_as_prompt() {
    let provider = Arc::new(FakeAgentProvider::new("gemini"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(CreateAgentChatRequest {
            workspace_id: None,
            project_id: None,
            space_id: None,
            cwd: "/tmp/proj".into(),
            origin: AgentChatOrigin::Normal,
            provider_id: "gemini".into(),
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
    let _ = service.send(&meta.id, "/fork", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let jsonl = std::fs::read_to_string(service.store().dir_for(&meta.id).join("transcript.jsonl"))
        .unwrap();
    assert!(jsonl.contains("/fork"), "{jsonl}");
    let snapshot = service.get(&meta.id).await.unwrap();
    assert!(snapshot.pending_session_op.is_none());
}

#[tokio::test]
async fn app069_s10_acp_send_rewind_goes_as_prompt() {
    let provider = Arc::new(FakeAgentProvider::new("gemini"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(create_req_for("/tmp/proj", "gemini"))
        .unwrap();
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let jsonl = std::fs::read_to_string(service.store().dir_for(&meta.id).join("transcript.jsonl"))
        .unwrap();
    assert!(jsonl.contains("/rewind"), "{jsonl}");
    let snapshot = service.get(&meta.id).await.unwrap();
    assert!(snapshot.pending_session_op.is_none());
    assert!(snapshot.meta.rewind_view.is_none());
}

#[tokio::test]
async fn app069_s12_codex_rewind_chrome_has_no_restore_code() {
    let provider = Arc::new(FakeAgentProvider::new("codex"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(create_req_for("/tmp/proj", "codex"))
        .unwrap();
    seed_two_user_turns(&service, &meta.id);
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending rewind");
    let ids: Vec<_> = pending
        .options
        .iter()
        .map(|option| option.option_id.as_str())
        .collect();
    let names: Vec<_> = pending
        .options
        .iter()
        .map(|option| option.name.as_str())
        .collect();
    assert!(!ids.contains(&"rewind_code"));
    assert!(!ids.contains(&"rewind_both"));
    assert!(names.iter().all(|name| !name.contains("Restore code")));
}

#[tokio::test]
async fn app069_s13_failed_rewind_leaves_jsonl_and_view() {
    let provider = Arc::new(FakeAgentProvider::new("codex"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(create_req_for("/tmp/proj", "codex"))
        .unwrap();
    seed_two_user_turns(&service, &meta.id);
    let jsonl_path = service.store().dir_for(&meta.id).join("transcript.jsonl");
    let before = std::fs::read_to_string(&jsonl_path).unwrap();
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending rewind");
    let option_id = pending
        .options
        .iter()
        .find(|option| option.option_id != "cancel")
        .map(|option| option.option_id.clone())
        .expect("rewind option");
    service
        .session_op_respond(&meta.id, &pending.request_id, &option_id)
        .await
        .unwrap();
    let after = service.get(&meta.id).await.unwrap();
    assert!(after.meta.rewind_view.is_none());
    assert!(after.pending_session_op.is_none());
    let jsonl_after = std::fs::read_to_string(&jsonl_path).unwrap();
    assert_eq!(jsonl_after, before);
}

#[tokio::test]
async fn app069_s14_opencode_redo_clears_view_without_deleting_jsonl() {
    let provider = FakeAgentProvider::new("opencode");
    provider.set_applied_fork_session_id("unused-fork");
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(create_req_for("/tmp/proj", "opencode"))
        .unwrap();
    seed_two_user_turns(&service, &meta.id);
    service
        .store()
        .update_meta(&meta.id, |row| {
            row.rewind_view = Some(RewindView {
                until_turn_id: "turn-1".into(),
            });
        })
        .unwrap();
    let hidden = service.get(&meta.id).await.unwrap();
    assert_eq!(hidden.messages.len(), 1);
    let jsonl_path = service.store().dir_for(&meta.id).join("transcript.jsonl");
    let before = std::fs::read_to_string(&jsonl_path).unwrap();
    assert!(before.contains("second"));
    let _ = service.send(&meta.id, "/redo", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending redo");
    service
        .session_op_respond(&meta.id, &pending.request_id, "redo")
        .await
        .unwrap();
    let restored = service.get(&meta.id).await.unwrap();
    assert!(restored.meta.rewind_view.is_none());
    assert!(restored.messages.len() >= 2);
    let jsonl_after = std::fs::read_to_string(&jsonl_path).unwrap();
    assert_eq!(jsonl_after, before);
}

#[test]
fn app069_s15_session_op_path_does_not_restore_workspace_files() {
    let service = include_str!("service.rs");
    let apply = include_str!("apply_event.rs");
    let store = include_str!("store.rs");
    let production_service = service.split("#[cfg(test)]").next().unwrap_or(service);
    let production_apply = apply.split("#[cfg(test)]").next().unwrap_or(apply);
    let production_store = store.split("#[cfg(test)]").next().unwrap_or(store);
    for src in [production_service, production_apply, production_store] {
        assert!(
            !src.contains("git checkout"),
            "session-op must not git checkout"
        );
        assert!(!src.contains("Command::new(\"git\")"));
        assert!(!src.contains("git worktree"));
    }
}

#[tokio::test]
async fn app069_checkpoint_id_persists_and_rehydrates_on_resume() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service, &meta.id);
    seed_user_checkpoint(&service, &meta.id, "turn-1", "claude-uuid-1");
    let folded = service.store().folded_turns(&meta.id).unwrap();
    let user = folded
        .iter()
        .find(|turn| turn.id == "turn-1")
        .and_then(|turn| turn.messages.iter().find(|message| message.role == "user"))
        .expect("user turn");
    assert_eq!(user.checkpoint_id.as_deref(), Some("claude-uuid-1"));

    service
        .store()
        .update_meta(&meta.id, |row| {
            row.persistence_handle = Some("vendor-session".into());
        })
        .unwrap();
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(provider.resume_count(), 1);
    let cfg = provider
        .last_runtime_config()
        .await
        .expect("runtime config");
    assert_eq!(cfg.checkpoints.len(), 1);
    assert_eq!(cfg.checkpoints[0].turn_id, "turn-1");
    assert_eq!(cfg.checkpoints[0].checkpoint_id, "claude-uuid-1");
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending rewind");
    assert!(pending_option_ids(&pending).contains(&"turn:claude-uuid-1"));
}

#[tokio::test]
async fn app069_live_user_checkpoint_event_folds_onto_user_message() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(true);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut events = service.subscribe();
    let turn_id = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let event = events.recv().await.expect("event");
            if matches!(event.payload, AgentChatPayload::TurnCompleted { .. }) {
                return;
            }
        }
    })
    .await
    .expect("turn completed");
    timeout(Duration::from_secs(2), async {
        while !provider.events_ready().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("events ready");
    provider
        .push_event(AgentEvent::UserCheckpoint {
            turn_id: turn_id.clone(),
            checkpoint_id: "live-uuid".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(40)).await;
    let folded = service.store().folded_turns(&meta.id).unwrap();
    let user = folded
        .iter()
        .find(|turn| turn.id == turn_id)
        .and_then(|turn| turn.messages.iter().find(|message| message.role == "user"))
        .expect("user");
    assert_eq!(user.checkpoint_id.as_deref(), Some("live-uuid"));
}

#[tokio::test]
async fn app069_phase_two_omits_restore_files_when_vendor_has_none() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_prepare_has_file_changes(Some(false));
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service, &meta.id);
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase one");
    let turn_opt = pending
        .options
        .iter()
        .find(|option| option.option_id.starts_with("turn:"))
        .map(|option| option.option_id.clone())
        .expect("turn option");
    service
        .session_op_respond(&meta.id, &pending.request_id, &turn_opt)
        .await
        .unwrap();
    let phase_two = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase two");
    let ids = pending_option_ids(&phase_two);
    assert!(ids.contains(&"rewind_conversation"));
    assert!(!ids.contains(&"rewind_code"));
    assert!(!ids.contains(&"rewind_both"));
}

#[tokio::test]
async fn app069_phase_two_includes_restore_files_when_vendor_has_changes() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_prepare_has_file_changes(Some(true));
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service, &meta.id);
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase one");
    let turn_opt = pending
        .options
        .iter()
        .find(|option| option.option_id.starts_with("turn:"))
        .map(|option| option.option_id.clone())
        .expect("turn option");
    service
        .session_op_respond(&meta.id, &pending.request_id, &turn_opt)
        .await
        .unwrap();
    let phase_two = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase two");
    let ids = pending_option_ids(&phase_two);
    assert!(ids.contains(&"rewind_conversation"));
    assert!(ids.contains(&"rewind_code"));
    assert!(ids.contains(&"rewind_both"));
}

#[tokio::test]
async fn app069_applied_conversation_rewind_sets_view_code_does_not() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_applied_rewind(true);
    provider.set_prepare_has_file_changes(Some(true));
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service, &meta.id);
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase one");
    let turn_opt = pending
        .options
        .iter()
        .find(|option| option.option_id.starts_with("turn:"))
        .map(|option| option.option_id.clone())
        .expect("turn option");
    service
        .session_op_respond(&meta.id, &pending.request_id, &turn_opt)
        .await
        .unwrap();
    let phase_two = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase two");
    service
        .session_op_respond(&meta.id, &phase_two.request_id, "rewind_conversation")
        .await
        .unwrap();
    let after = service.get(&meta.id).await.unwrap();
    assert_eq!(
        after
            .meta
            .rewind_view
            .as_ref()
            .map(|view| view.until_turn_id.as_str()),
        Some("turn-1")
    );
    assert_eq!(after.messages.len(), 1);

    let provider2 = FakeAgentProvider::new("claude");
    provider2.set_applied_rewind(true);
    provider2.set_prepare_has_file_changes(Some(true));
    let provider2 = Arc::new(provider2);
    let (_dir2, service2) = make_service(Arc::clone(&provider2));
    let meta2 = service2.create(create_req("/tmp/proj")).unwrap();
    seed_two_user_turns(&service2, &meta2.id);
    let _ = service2
        .send(&meta2.id, "/rewind", Vec::new())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending2 = service2
        .get(&meta2.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase one");
    let turn_opt2 = pending2
        .options
        .iter()
        .find(|option| option.option_id.starts_with("turn:"))
        .map(|option| option.option_id.clone())
        .expect("turn option");
    service2
        .session_op_respond(&meta2.id, &pending2.request_id, &turn_opt2)
        .await
        .unwrap();
    let phase_two2 = service2
        .get(&meta2.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase two");
    service2
        .session_op_respond(&meta2.id, &phase_two2.request_id, "rewind_code")
        .await
        .unwrap();
    let after2 = service2.get(&meta2.id).await.unwrap();
    assert!(after2.meta.rewind_view.is_none());
    assert_eq!(after2.messages.len(), 2);
}

#[tokio::test]
async fn app069_s15_applied_rewind_does_not_mutate_workspace_files() {
    let workspace = tempfile::tempdir().unwrap();
    let marker = workspace.path().join("keep.txt");
    std::fs::write(&marker, b"untouched").unwrap();
    let provider = FakeAgentProvider::new("claude");
    provider.set_applied_rewind(true);
    provider.set_prepare_has_file_changes(Some(true));
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service
        .create(create_req(workspace.path().to_str().unwrap()))
        .unwrap();
    seed_two_user_turns(&service, &meta.id);
    let _ = service.send(&meta.id, "/rewind", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase one");
    let turn_opt = pending
        .options
        .iter()
        .find(|option| option.option_id.starts_with("turn:"))
        .map(|option| option.option_id.clone())
        .expect("turn option");
    service
        .session_op_respond(&meta.id, &pending.request_id, &turn_opt)
        .await
        .unwrap();
    let phase_two = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("phase two");
    service
        .session_op_respond(&meta.id, &phase_two.request_id, "rewind_code")
        .await
        .unwrap();
    assert_eq!(std::fs::read(&marker).unwrap(), b"untouched");
}

#[tokio::test]
async fn app069_pi_fork_chrome_uses_vendor_entry_options() {
    let provider = FakeAgentProvider::new("pi");
    provider.set_prepare_options(vec![
        AgentPermissionOption {
            option_id: "fork".into(),
            name: "Fork here".into(),
            kind: "fork".into(),
        },
        AgentPermissionOption {
            option_id: "fork_entry:ent_1".into(),
            name: "hello there".into(),
            kind: "fork".into(),
        },
    ]);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req_for("/tmp/proj", "pi")).unwrap();
    let _ = service.send(&meta.id, "/fork", Vec::new()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let pending = service
        .get(&meta.id)
        .await
        .unwrap()
        .pending_session_op
        .expect("pending fork");
    let ids = pending_option_ids(&pending);
    assert!(ids.contains(&"fork"));
    assert!(ids.contains(&"fork_entry:ent_1"));
    assert!(ids.contains(&"cancel"));
    assert_eq!(
        pending
            .options
            .iter()
            .find(|option| option.option_id == "fork")
            .map(|option| option.name.as_str()),
        Some("Fork here")
    );
}

#[test]
fn s12_followup_policy_defaults_to_queue() {
    assert_eq!(parse_followup_policy(None), FollowupPolicy::Queue);
    assert_eq!(parse_followup_policy(Some("")), FollowupPolicy::Queue);
    assert_eq!(parse_followup_policy(Some("steer")), FollowupPolicy::Steer);
}

#[tokio::test]
async fn s13_cancel_does_not_persist_draft() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "running", Vec::new()).await.unwrap();
    let before = service.get(&meta.id).await.unwrap().messages.len();
    service.cancel(&meta.id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let after = service.get(&meta.id).await.unwrap();
    assert_eq!(after.messages.len(), before);
    assert!(after.running_turn_id.is_none());
}

#[tokio::test]
async fn s14_permission_blocks_queue_allows_steer() {
    let mut provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    provider.emit_permission_on_prompt = true;
    provider.supports_steer = true;
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let turn_id = service
        .send(&meta.id, "need perm", Vec::new())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    service.queue_add(&meta.id, "later", Vec::new()).unwrap();
    service.steer(&meta.id, &turn_id, "guidance").await.unwrap();
    let snapshot = service.get(&meta.id).await.unwrap();
    assert!(snapshot
        .messages
        .iter()
        .any(|message| message.kind == UserMessageKind::Steer));
    let queue = service.store().read_queue(&meta.id).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].status, QueueItemStatus::Pending);
}

#[tokio::test]
async fn s18_prefetch_worker_starts_once() {
    let root = tempfile::tempdir().unwrap();
    let engine = OptionsProbe::with_acp_probe(
        root.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_millis(20),
    ));
    worker
        .set_plans(vec![
            ProbePlan {
                agent_id: "claude".into(),
                static_models: vec![AgentModel {
                    id: "opus".into(),
                    label: "Opus".into(),
                    group: None,
                    is_default: true,
                    thinking: None,
                    context: Vec::new(),
                    fast: false,
                    multiplier: None,
                    fast_multiplier: None,
                }],
                thinking: AgentThinkingSupport::None,
                strategies: vec![OptionsProbeStrategy::Config],
                ..Default::default()
            },
            ProbePlan {
                agent_id: "codex".into(),
                static_models: vec![AgentModel {
                    id: "gpt".into(),
                    label: "GPT".into(),
                    group: None,
                    is_default: true,
                    thinking: None,
                    context: Vec::new(),
                    fast: false,
                    multiplier: None,
                    fast_multiplier: None,
                }],
                strategies: vec![OptionsProbeStrategy::Config],
                ..Default::default()
            },
        ])
        .await;
    let mut rx = worker.subscribe();
    worker.on_web_connect();
    worker.on_web_connect();
    assert!(worker.is_started());
    timeout(Duration::from_secs(2), async {
        let mut seen = 0;
        while seen < 2 {
            let _ = rx.recv().await.unwrap();
            seen += 1;
        }
    })
    .await
    .expect("catalog updated events");
}

#[tokio::test]
async fn s19_fresh_ok_cache_skips_probe() {
    let root = tempfile::tempdir().unwrap();
    let engine = OptionsProbe::with_acp_probe(
        root.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    let spec = ProbePlan {
        agent_id: "factory-droid".into(),
        static_models: vec![AgentModel {
            id: "opus".into(),
            label: "Opus".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        strategies: vec![OptionsProbeStrategy::Config],
        ..Default::default()
    };
    worker.set_plans(vec![spec.clone()]).await;
    let first = worker.get(&spec, true).await;
    assert_eq!(first.status, OptionsStatus::Ok);
    let probes = worker.probe_count();
    worker.on_web_connect();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(worker.probe_count(), probes);
    let cached = worker.get(&spec, false).await;
    assert_eq!(cached.source, agent::OptionsSource::Cache);
}

#[tokio::test]
async fn failed_probe_keeps_last_good_cursor_catalog() {
    let root = tempfile::tempdir().unwrap();
    let engine = OptionsProbe::with_acp_probe(
        root.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    worker.put_options_for_test(&AgentOptionsSnapshot {
        agent_id: "cursor".into(),
        status: OptionsStatus::Ok,
        models: vec![AgentModel {
            id: "composer-2.5".into(),
            label: "Composer 2.5".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        modes: vec![AgentMode {
            id: "agent".into(),
            label: "Agent".into(),
            is_default: true,
        }],
        permission_modes: Vec::new(),
        commands: Vec::new(),
        thinking: AgentThinkingSupport::None,
        strategies_used: Vec::new(),
        fetched_at: chrono::Utc::now(),
        source: OptionsSource::Cache,
        message: None,
    });
    let mut rx = worker.subscribe();
    let spec = ProbePlan {
        agent_id: "cursor".into(),
        acp: true,
        strategies: vec![OptionsProbeStrategy::Acp],
        ..Default::default()
    };
    let result = worker.get(&spec, true).await;
    assert_eq!(result.status, OptionsStatus::Ok);
    assert_eq!(result.models[0].id, "composer-2.5");
    assert!(
        rx.try_recv().is_err(),
        "failed probe must not broadcast an empty error catalog"
    );
    let cached = worker.cache_get("cursor").expect("last-good cache");
    assert_eq!(cached.status, OptionsStatus::Ok);
    assert_eq!(cached.models[0].id, "composer-2.5");
}

#[tokio::test]
async fn auth_required_keeps_last_good_and_broadcasts_auth_message() {
    use agent::acp_client::{encode_auth_required, parse_auth_required_error, AuthMethodSummary};
    use async_trait::async_trait;
    use std::path::Path;

    struct AuthRequiredAcp;
    #[async_trait]
    impl agent::AcpOptionsProbe for AuthRequiredAcp {
        async fn probe(
            &self,
            _agent_id: &str,
            _isolated_cwd: &Path,
        ) -> Result<agent::AcpOptionsProbeResult, String> {
            Err(encode_auth_required(
                vec![AuthMethodSummary {
                    id: "oauth".into(),
                    name: "Browser".into(),
                    description: None,
                }],
                "Authentication required by agent",
            )
            .expect("encode"))
        }
    }

    let root = tempfile::tempdir().unwrap();
    let engine =
        OptionsProbe::with_acp_probe(root.path().join("options-probe"), Box::new(AuthRequiredAcp));
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    worker.put_options_for_test(&AgentOptionsSnapshot {
        agent_id: "cursor".into(),
        status: OptionsStatus::Ok,
        models: vec![AgentModel {
            id: "composer-2.5".into(),
            label: "Composer 2.5".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        modes: vec![AgentMode {
            id: "agent".into(),
            label: "Agent".into(),
            is_default: true,
        }],
        permission_modes: Vec::new(),
        commands: Vec::new(),
        thinking: AgentThinkingSupport::None,
        strategies_used: Vec::new(),
        fetched_at: chrono::Utc::now(),
        source: OptionsSource::Cache,
        message: None,
    });
    let mut rx = worker.subscribe();
    let spec = ProbePlan {
        agent_id: "cursor".into(),
        acp: true,
        strategies: vec![OptionsProbeStrategy::Acp],
        ..Default::default()
    };
    let result = worker.get(&spec, true).await;
    assert_eq!(result.status, OptionsStatus::Ok);
    assert_eq!(result.models[0].id, "composer-2.5");
    let update = rx.try_recv().expect("auth overlay broadcast");
    let payload = parse_auth_required_error(update.options.message.as_deref().unwrap_or(""))
        .expect("auth payload on overlay");
    assert_eq!(payload.methods[0].id, "oauth");
    let cached = worker.cache_get("cursor").expect("last-good cache");
    assert_eq!(cached.status, OptionsStatus::Ok);
    assert_eq!(cached.models[0].id, "composer-2.5");
    assert!(cached.message.is_none());
}

#[tokio::test]
async fn degraded_ok_probe_keeps_last_good_for_any_agent() {
    let root = tempfile::tempdir().unwrap();
    let engine = OptionsProbe::with_acp_probe(
        root.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    worker.put_options_for_test(&AgentOptionsSnapshot {
        agent_id: "grok".into(),
        status: OptionsStatus::Ok,
        models: vec![AgentModel {
            id: "grok-4.6".into(),
            label: "Grok 4.6".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        modes: vec![AgentMode {
            id: "default".into(),
            label: "Default".into(),
            is_default: true,
        }],
        permission_modes: vec![AgentMode {
            id: "yolo".into(),
            label: "Yolo".into(),
            is_default: false,
        }],
        commands: vec![AgentAvailableCommand {
            name: "10x".into(),
            description: "audit".into(),
            hint: None,
        }],
        thinking: AgentThinkingSupport::None,
        strategies_used: Vec::new(),
        fetched_at: chrono::Utc::now(),
        source: OptionsSource::Cache,
        message: None,
    });
    let mut rx = worker.subscribe();
    let spec = ProbePlan {
        agent_id: "grok".into(),
        strategies: vec![OptionsProbeStrategy::Config],
        static_models: vec![AgentModel {
            id: "grok-4.6".into(),
            label: "Grok 4.6".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        ..Default::default()
    };
    let result = worker.get(&spec, true).await;
    assert_eq!(result.status, OptionsStatus::Ok);
    assert_eq!(result.commands[0].name, "10x");
    assert!(
        rx.try_recv().is_err(),
        "models-only refresh must not replace last-good commands"
    );
    let cached = worker.cache_get("grok").expect("last-good cache");
    assert_eq!(cached.commands[0].name, "10x");
    assert_eq!(cached.permission_modes[0].id, "yolo");
}

#[tokio::test]
async fn first_failed_probe_still_caches_error() {
    let root = tempfile::tempdir().unwrap();
    let engine = OptionsProbe::with_acp_probe(
        root.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        root.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    let spec = ProbePlan {
        agent_id: "cursor".into(),
        acp: true,
        strategies: vec![OptionsProbeStrategy::Acp],
        ..Default::default()
    };
    let result = worker.get(&spec, true).await;
    assert_eq!(result.status, OptionsStatus::Error);
    let cached = worker.cache_get("cursor").expect("error cache");
    assert_eq!(cached.status, OptionsStatus::Error);
}

#[tokio::test]
async fn s20_merge_cli_wins_thinking_from_config_and_probe_isolated() {
    use agent::{merge_options_snapshots, OptionsFragment};
    let config = OptionsFragment {
        models: vec![AgentModel {
            id: "opus".into(),
            label: "Opus".into(),
            group: None,
            is_default: false,
            thinking: Some(AgentThinkingSupport::Enum {
                arg: Some("--effort".into()),
                options: vec!["low".into(), "high".into()],
            }),
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        thinking: AgentThinkingSupport::Enum {
            arg: Some("--effort".into()),
            options: vec!["low".into(), "high".into()],
        },
        strategy: Some(OptionsProbeStrategy::Config),
        ..Default::default()
    };
    let cli = OptionsFragment {
        models: vec![AgentModel {
            id: "opus".into(),
            label: "Opus".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        status: Some(OptionsStatus::Ok),
        strategy: Some(OptionsProbeStrategy::Cli),
        ..Default::default()
    };
    let merged = merge_options_snapshots("claude", &[config, cli]);
    assert!(matches!(merged.thinking, AgentThinkingSupport::Enum { .. }));
    assert!(merged.models[0].is_default);
}

#[test]
fn next_seq_does_not_rewrite_meta_per_delta() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentChatStore::new(dir.path().join("chats"));
    let meta = store.create(create_req("/tmp/proj")).unwrap();
    let meta_path = store.dir_for(&meta.id).join("meta.json");
    let before = std::fs::read_to_string(&meta_path).unwrap();
    for _ in 0..32 {
        store.next_seq(&meta.id).unwrap();
    }
    let after = std::fs::read_to_string(&meta_path).unwrap();
    assert_eq!(before, after);
    assert_eq!(store.get_meta(&meta.id).unwrap().last_event_seq, 32);
    store.persist_seq(&meta.id).unwrap();
    assert_eq!(store.get_meta(&meta.id).unwrap().last_event_seq, 32);
}

#[tokio::test]
async fn idle_unload_resumes_same_chat_on_next_send() {
    for id in ["codex", "claude", "pi", "opencode", "grok", "cursor"] {
        let provider = Arc::new(FakeAgentProvider::new(id));
        let (_dir, service) = make_service(Arc::clone(&provider));
        let meta = service.create(create_req_for("/tmp/proj", id)).unwrap();
        let mut events = service.subscribe();
        let first = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
        wait_for_chat_payload(&mut events, |event| {
            matches!(event, AgentChatPayload::TurnCompleted { turn_id, .. } if turn_id == &first)
        })
        .await;
        let handle = service.get(&meta.id).await.unwrap().meta.persistence_handle;
        assert!(handle.is_some(), "{id}");
        let closed = timeout(Duration::from_secs(2), service.unload_idle(Duration::ZERO))
            .await
            .expect("idle close must not depend on event channel EOF");
        assert_eq!(closed, vec![meta.id.clone()], "{id}");
        assert_eq!(provider.close_count(), 1, "{id}");
        assert_eq!(
            service.get(&meta.id).await.unwrap().meta.runtime_status,
            RuntimeStatus::Closed
        );

        let second = service
            .send(&meta.id, "continue", Vec::new())
            .await
            .unwrap();
        wait_for_chat_payload(&mut events, |event| {
            matches!(event, AgentChatPayload::TurnCompleted { turn_id, status: TurnStatus::Completed, .. } if turn_id == &second)
        })
        .await;
        assert_eq!(provider.create_count(), 1, "{id}");
        assert_eq!(provider.resume_count(), 1, "{id}");
        assert_eq!(provider.last_resume_handle().await, handle, "{id}");
        assert_eq!(provider.send_count(), 2, "{id}");
        let snapshot = service.get(&meta.id).await.unwrap();
        assert_eq!(snapshot.meta.runtime_status, RuntimeStatus::Ready, "{id}");
        assert_eq!(
            snapshot
                .messages
                .iter()
                .filter(|m| m.role == "user")
                .count(),
            2
        );
    }
}

#[tokio::test]
async fn idle_unload_keeps_runtimes_that_cannot_resume() {
    for supports_resume in [false, true] {
        let mut provider = FakeAgentProvider::new("cursor");
        provider.supports_resume = supports_resume;
        let provider = Arc::new(provider);
        let (_dir, service) = make_service(provider.clone());
        let meta = service
            .create(create_req_for("/tmp/proj", "cursor"))
            .unwrap();
        let mut events = service.subscribe();
        service.send(&meta.id, "hello", Vec::new()).await.unwrap();
        wait_for_chat_payload(&mut events, |event| {
            matches!(event, AgentChatPayload::TurnCompleted { .. })
        })
        .await;
        if supports_resume {
            // Resume support alone isn't enough without a persisted handle.
            service
                .store()
                .update_meta(&meta.id, |meta| meta.persistence_handle = None)
                .unwrap();
        }
        assert!(service.unload_idle(Duration::ZERO).await.is_empty());
        assert_eq!(provider.close_count(), 0);
        service
            .send(&meta.id, "continue", Vec::new())
            .await
            .unwrap();
        assert_eq!(provider.resume_count(), 0);
        assert_eq!(provider.send_count(), 2);
    }
}

#[tokio::test]
async fn terminal_session_event_settles_running_turn_and_releases_runtime() {
    let provider = Arc::new(FakeAgentProvider::new("codex"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(provider.clone());
    let meta = service
        .create(create_req_for("/tmp/proj", "codex"))
        .unwrap();
    let mut events = service.subscribe();
    let first = service.send(&meta.id, "first", Vec::new()).await.unwrap();
    assert!(service.unload_idle(Duration::ZERO).await.is_empty());
    let handle = service.get(&meta.id).await.unwrap().meta.persistence_handle;

    // The fake (like Codex) keeps its event sender after delivering SessionClosed.
    provider.push_event(AgentEvent::SessionClosed).await;
    wait_for_chat_payload(&mut events, |event| {
        matches!(event, AgentChatPayload::TurnCompleted { turn_id, status: TurnStatus::Failed, .. } if turn_id == &first)
    })
    .await;
    wait_for_chat_payload(&mut events, |event| {
        matches!(
            event,
            AgentChatPayload::RuntimeStatus {
                status: RuntimeStatus::Closed,
                ..
            }
        )
    })
    .await;
    let second = service
        .send(&meta.id, "continue", Vec::new())
        .await
        .unwrap();
    assert_eq!(provider.last_resume_handle().await, handle);
    assert_eq!(provider.resume_count(), 1);
    assert_eq!(provider.send_count(), 2);
    assert_eq!(
        service.get(&meta.id).await.unwrap().running_turn_id,
        Some(second)
    );
}

async fn wait_for_chat_payload(
    events: &mut tokio::sync::broadcast::Receiver<super::types::AgentChatEvent>,
    matches: impl Fn(&AgentChatPayload) -> bool,
) {
    timeout(Duration::from_secs(2), async {
        while !matches(&events.recv().await.expect("chat event").payload) {}
    })
    .await
    .expect("chat event timeout");
}

#[tokio::test]
async fn close_workspace_closes_matching_runtimes() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let mut req = create_req("/tmp/ws");
    req.workspace_id = Some("ws-1".into());
    let meta = service.create(req).unwrap();
    let _ = service.send(&meta.id, "busy", Vec::new()).await.unwrap();
    assert_eq!(service.close_workspace("ws-1").await, 1);
    timeout(Duration::from_secs(2), async {
        while provider.close_count() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("workspace close");
}

#[tokio::test]
async fn pump_end_does_not_drop_replacement_runtime() {
    let provider = FakeAgentProvider::new("claude");
    provider.set_auto_complete(false);
    let provider = Arc::new(provider);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "one", Vec::new()).await.unwrap();
    service.cancel(&meta.id).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() && !snapshot.messages.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first turn ended");
    let _ = service
        .send(&meta.id, "two", Vec::new())
        .await
        .expect("replacement send");
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(provider.create_count() + provider.resume_count() >= 1);
    let snapshot = service.get(&meta.id).await.unwrap();
    assert!(snapshot.running_turn_id.is_some() || !snapshot.messages.is_empty());
}

fn assistant_texts(snapshot: &super::types::AgentChatSnapshot) -> String {
    snapshot
        .messages
        .iter()
        .filter(|message| message.role == "assistant")
        .flat_map(|message| &message.parts)
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

#[tokio::test]
async fn get_projects_live_turn_timing_from_server_clock() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "a1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Thinking,
            offset: 0,
            text: "hmm".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(1100)).await;

    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(snapshot.meta.runtime_status, RuntimeStatus::RunningTurn);
    assert!(snapshot.running_turn_id.is_some());
    assert!(snapshot.running_turn_started_at.is_some());
    let assistant = snapshot
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant");
    assert!(assistant.streaming);
    let worked = assistant.worked_ms.expect("live worked_ms");
    assert!(worked >= 1_000, "worked_ms={worked}");
    let thinking = assistant.thinking_ms.expect("live thinking_ms");
    assert!(thinking >= 1_000, "thinking_ms={thinking}");
    let thinking_part = assistant
        .parts
        .iter()
        .find_map(|part| match part {
            MessagePart::Thinking { duration_ms, .. } => Some(*duration_ms),
            _ => None,
        })
        .flatten()
        .expect("open thinking duration");
    assert!(
        thinking_part >= 1_000,
        "thinking part duration={thinking_part}"
    );
}

#[tokio::test]
async fn get_overlays_unpersisted_live_text_without_duplicate_ids() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "DISK".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 4,
            text: "LIVE".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(180)).await;

    let disk = service.store().get_snapshot(&meta.id).unwrap();
    let live = service.get(&meta.id).await.unwrap();
    let disk_text = assistant_texts(&disk);
    let live_text = assistant_texts(&live);
    assert!(
        live_text.contains("DISK") && live_text.contains("LIVE"),
        "live snapshot should splice persisted + unpersisted text: live={live_text:?} disk={disk_text:?}"
    );
    assert!(
        live_text.len() >= disk_text.len(),
        "live snapshot should not drop disk text: live={live_text:?} disk={disk_text:?}"
    );
    let mut ids = std::collections::HashSet::new();
    for message in &live.messages {
        assert!(
            ids.insert(message.id.as_str()),
            "duplicate message id {}",
            message.id
        );
    }
}

#[tokio::test]
async fn get_stream_seq_covers_overlaid_deltas() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "Hello".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id,
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 5,
            text: " world".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(180)).await;

    let live = service.get(&meta.id).await.unwrap();
    assert!(
        assistant_texts(&live).contains("Hello world"),
        "overlay should include live stream text: {}",
        assistant_texts(&live)
    );
    let missed = service.events_after(&meta.id, live.meta.last_event_seq);
    let replayed: Vec<&str> = missed
        .iter()
        .filter_map(|event| match &event.payload {
            AgentChatPayload::TextChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        replayed.is_empty(),
        "subscribe after get() must not replay overlaid stream chunks: {replayed:?} seq={}",
        live.meta.last_event_seq
    );
}

fn execute_tool(id: &str, status: agent::AgentToolStatus) -> agent::AgentTool {
    agent::AgentTool {
        tool_call_id: id.into(),
        parent_tool_call_id: None,
        name: "Execute".into(),
        title: Some("ls".into()),
        kind: agent::AgentToolKind::Execute,
        status,
        params: agent::AgentToolParams::Execute {
            command: "ls".into(),
            cwd: None,
            background: false,
            task_id: None,
        },
        result: None,
    }
}

fn assistant_part_kinds(snapshot: &super::types::AgentChatSnapshot) -> Vec<String> {
    snapshot
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .map(|message| {
            message
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Thinking { text, .. } if !text.is_empty() => {
                        Some("thinking".into())
                    }
                    MessagePart::ToolCall { .. } => Some("tool".into()),
                    MessagePart::Text { text, .. } if !text.is_empty() => Some("text".into()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn interleaved_thinking_and_tools_survive_disk_reload() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "think-1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Thinking,
            offset: 0,
            text: "first".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Running),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Completed),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "think-2".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 1,
            kind: TextKind::Thinking,
            offset: 0,
            text: "second".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t2", agent::AgentToolStatus::Running),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("t2", agent::AgentToolStatus::Completed),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "think-3".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 2,
            kind: TextKind::Thinking,
            offset: 0,
            text: "third".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider.complete_current().await;

    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn ended");

    let live = service.get(&meta.id).await.unwrap();
    assert_eq!(
        assistant_part_kinds(&live),
        ["thinking", "tool", "thinking", "tool", "thinking"],
        "live snapshot should keep thinking/tool interleaving"
    );
    let thinking: Vec<_> = live
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant")
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thinking, ["first", "second", "third"]);

    let disk = service.store().get_snapshot(&meta.id).unwrap();
    assert_eq!(
        assistant_part_kinds(&disk),
        ["thinking", "tool", "thinking", "tool", "thinking"],
        "reload from transcript.jsonl should not collapse thinking into one part after tools"
    );
}

#[tokio::test]
async fn interleaved_text_tool_text_thinking_tool_survives_disk_reload() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "txt-0".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "look".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Running),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Completed),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "txt-1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 1,
            kind: TextKind::Answer,
            offset: 0,
            text: "mid".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "think-1".into(),
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 2,
            kind: TextKind::Thinking,
            offset: 0,
            text: "hmm".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t2", agent::AgentToolStatus::Running),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("t2", agent::AgentToolStatus::Completed),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider.complete_current().await;

    timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = service.get(&meta.id).await.unwrap();
            if snapshot.running_turn_id.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn ended");

    let expected = ["text", "tool", "text", "thinking", "tool"];
    let live = service.get(&meta.id).await.unwrap();
    assert_eq!(
        assistant_part_kinds(&live),
        expected,
        "live snapshot should keep text/tool/thinking interleaving"
    );
    let live_text: Vec<_> = live
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant")
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(live_text, ["look", "mid"]);

    let disk = service.store().get_snapshot(&meta.id).unwrap();
    assert_eq!(
        assistant_part_kinds(&disk),
        expected,
        "reload from transcript.jsonl should not dump intermediate text after tools"
    );
    let disk_text: Vec<_> = disk
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant")
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(disk_text, ["look", "mid"]);
}

#[tokio::test]
async fn chat_and_host_session_import_keep_first_seen_order_after_compaction() {
    use super::apply_event::{apply_event, RuntimeState};
    use super::store::{agent_events_to_transcript, fold_agent_events};
    use super::types::{flatten_messages, FoldedMessage};

    let chunk = |id: &str, kind| AgentEvent::TextChunk {
        part_id: id.into(),
        message_id: id.into(),
        parent_part_id: None,
        ordinal: 0,
        kind,
        offset: 0,
        text: id.into(),
    };
    let approval = agent::AgentPermissionRequest {
        request_id: "approval".into(),
        tool: "Read".into(),
        description: "Read a file".into(),
        content_markdown: None,
        options: Vec::new(),
        questions: Vec::new(),
        plan_todos: Vec::new(),
    };
    let events: Vec<_> = [
        chunk("z-opening", TextKind::Answer),
        AgentEvent::PlanUpdated {
            plan: serde_json::json!({ "step": 1 }),
        },
        AgentEvent::ToolCallStarted {
            tool_call: execute_tool("read", AgentToolStatus::Running),
        },
        AgentEvent::PermissionRequested { request: approval },
        chunk("m-thinking", TextKind::Thinking),
        chunk("a-final", TextKind::Answer),
        AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("read", AgentToolStatus::Completed),
        },
        AgentEvent::PlanUpdated {
            plan: serde_json::json!({ "step": 2 }),
        },
        AgentEvent::PartClosed {
            part_id: "a-final".into(),
            duration_ms: None,
        },
        AgentEvent::PartClosed {
            part_id: "z-opening".into(),
            duration_ms: None,
        },
        AgentEvent::TurnCompleted {
            turn_id: "turn".into(),
            stop: agent::TurnStop::Completed,
        },
    ]
    .into_iter()
    .map(|payload| AgentEventEnvelope::new(Some("turn".into()), payload))
    .collect();

    fn assert_order(messages: &[FoldedMessage]) {
        let parts: Vec<_> = messages
            .iter()
            .filter(|message| message.role == "assistant")
            .flat_map(|message| &message.parts)
            .map(|part| match part {
                MessagePart::Text { text, .. } | MessagePart::Thinking { text, .. } => {
                    text.as_str()
                }
                MessagePart::Plan { plan } if plan["step"] == 2 => "plan",
                MessagePart::ToolCall {
                    tool_call_id,
                    status: AgentToolStatus::Completed,
                    ..
                } => tool_call_id.as_str(),
                MessagePart::Permission { request } => request.request_id.as_str(),
                other => panic!("unexpected part {other:?}"),
            })
            .collect();
        assert_eq!(
            parts,
            [
                "z-opening",
                "plan",
                "read",
                "approval",
                "m-thinking",
                "a-final"
            ]
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let store = AgentChatStore::new(dir.path().join("chats"));
    let chat = store.create(create_req("/tmp/proj")).unwrap();
    let state = tokio::sync::Mutex::new(RuntimeState::new(Some("turn".into())));
    let (sender, _receiver) = tokio::sync::broadcast::channel(64);
    let recent = Default::default();
    for event in &events {
        apply_event(&chat.id, event.clone(), &store, &state, &sender, &recent)
            .await
            .unwrap();
    }
    assert_order(&store.get_snapshot(&chat.id).unwrap().messages);
    assert_order(&flatten_messages(fold_agent_events(&events)).0);

    let imported = store.create(create_req("/tmp/proj")).unwrap();
    for record in agent_events_to_transcript(&events) {
        store.append_record(&imported.id, &record).unwrap();
    }
    assert_order(
        &store
            .get_snapshot_page(&imported.id, 1, None)
            .unwrap()
            .0
            .messages,
    );
}

#[tokio::test]
async fn live_turn_snapshot_keeps_text_tool_thinking_ordinal_order() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "txt-0".into(),
            message_id: "z-opening".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "look".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Running),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallCompleted {
            tool_call: execute_tool("t1", agent::AgentToolStatus::Completed),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "txt-1".into(),
            message_id: "m-update".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "mid".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: "think-1".into(),
            message_id: "a-thinking".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Thinking,
            offset: 0,
            text: "hmm".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("t2", agent::AgentToolStatus::Running),
        })
        .await;
    let assistant = timeout(Duration::from_secs(2), async {
        loop {
            let event = rx.recv().await.expect("chat event");
            if let AgentChatPayload::TurnSnapshot { messages, .. } = event.payload {
                if let Some(assistant) = messages.into_iter().find(|message| {
                    message.role == "assistant"
                        && message.parts.iter().any(|part| {
                            matches!(part, MessagePart::ToolCall { tool_call_id, .. } if tool_call_id == "t2")
                        })
                }) {
                    return assistant;
                }
            }
        }
    })
    .await
    .expect("live TurnSnapshot containing the second tool call");
    assert_eq!(
        assistant.id, "z-opening",
        "later provider messages must keep the original assistant row"
    );
    let kinds: Vec<_> = assistant
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Thinking { text, .. } if !text.is_empty() => Some("thinking"),
            MessagePart::ToolCall { .. } => Some("tool"),
            MessagePart::Text { text, .. } if !text.is_empty() => Some("text"),
            _ => None,
        })
        .collect();
    let texts: Vec<_> = assistant
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } if !text.is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        ["text", "tool", "text", "thinking", "tool"],
        "live TurnSnapshot must follow #307 recorded-ordinal slot order"
    );
    assert_eq!(texts, ["look", "mid"]);
}

#[test]
fn create_stamps_ready_options_into_descriptor() {
    let provider = Arc::new(FakeAgentProvider::new("factory-droid"));
    let (dir, service) = make_service(Arc::clone(&provider));
    let engine = OptionsProbe::with_acp_probe(
        dir.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        dir.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    worker.put_options_for_test(&AgentOptionsSnapshot {
        agent_id: "factory-droid".into(),
        status: OptionsStatus::Ok,
        models: vec![AgentModel {
            id: "glm-5".into(),
            label: "GLM 5".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        modes: Vec::new(),
        permission_modes: vec![AgentMode {
            id: "default".into(),
            label: "Default".into(),
            is_default: true,
        }],
        commands: Vec::new(),
        thinking: AgentThinkingSupport::Enum {
            arg: None,
            options: vec!["low".into(), "high".into()],
        },
        strategies_used: Vec::new(),
        fetched_at: chrono::Utc::now(),
        source: OptionsSource::Cache,
        message: None,
    });
    service.set_options_worker(worker);
    let meta = service
        .create(create_req_for("/tmp/proj", "factory-droid"))
        .unwrap();
    assert_eq!(
        meta.descriptor
            .supported_options
            .models
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["glm-5"]
    );
    assert_eq!(
        meta.descriptor.current_config.model.as_deref(),
        Some("glm-5")
    );
    assert_eq!(
        meta.descriptor.current_config.permission_mode.as_deref(),
        Some("default")
    );
}

#[tokio::test]
async fn configure_rebuilds_descriptor_when_switching_provider() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (dir, service) = make_service(Arc::clone(&provider));
    let engine = OptionsProbe::with_acp_probe(
        dir.path().join("options-probe"),
        Box::new(NoopAcpOptionsProbe),
    );
    let worker = Arc::new(OptionsPrefetchWorker::new(
        dir.path().to_path_buf(),
        engine,
        Duration::from_secs(30),
    ));
    worker.put_options_for_test(&AgentOptionsSnapshot {
        agent_id: "grok".into(),
        status: OptionsStatus::Ok,
        models: vec![AgentModel {
            id: "grok-4".into(),
            label: "Grok 4".into(),
            group: None,
            is_default: true,
            thinking: None,
            context: Vec::new(),
            fast: false,
            multiplier: None,
            fast_multiplier: None,
        }],
        modes: vec![AgentMode {
            id: "default".into(),
            label: "Default".into(),
            is_default: true,
        }],
        permission_modes: vec![AgentMode {
            id: "ask_always".into(),
            label: "Ask always".into(),
            is_default: true,
        }],
        commands: vec![AgentAvailableCommand {
            name: "compact".into(),
            description: "Compact conversation".into(),
            hint: None,
        }],
        thinking: AgentThinkingSupport::Enum {
            arg: None,
            options: vec!["low".into(), "high".into()],
        },
        strategies_used: Vec::new(),
        fetched_at: chrono::Utc::now(),
        source: OptionsSource::Cache,
        message: None,
    });
    service.set_options_worker(worker);
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    assert!(meta.descriptor.supported_options.models.is_empty());
    let updated = service
        .configure(
            &meta.id,
            Some("grok".into()),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(updated.provider_id, "grok");
    assert_eq!(updated.descriptor.identity.id, "grok");
    assert_eq!(
        updated
            .descriptor
            .supported_options
            .models
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["grok-4"]
    );
    assert_eq!(
        updated.descriptor.current_config.model.as_deref(),
        Some("grok-4")
    );
}

#[tokio::test]
async fn list_resource_roots_exposes_live_pid_for_workspace_chat() {
    let provider = Arc::new(FakeAgentProvider::new("claude").with_root_pid(4242));
    let (_dir, service) = make_service(provider);
    let mut req = create_req("/tmp/ws");
    req.workspace_id = Some("ws-1".into());
    let meta = service.create(req).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let roots = service.list_resource_roots().await;
            if roots.iter().any(|root| {
                root.session_id == format!("chat:{}", meta.id) && root.root_pid == Some(4242)
            }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("chat resource root should expose pid");
    let roots = service.list_resource_roots().await;
    let root = roots
        .iter()
        .find(|root| root.session_id == format!("chat:{}", meta.id))
        .expect("chat root");
    assert_eq!(root.context_id, "ws-1");
    assert_eq!(root.root_pid, Some(4242));
}

#[test]
fn live_session_chats_omits_unsourced_md_live_after_list_hydrate() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let mut normal = create_req("/tmp/normal");
    normal.workspace_id = Some("ws-1".into());
    let normal = service.create(normal).unwrap();
    let mut live = create_req("/tmp/live");
    live.workspace_id = Some("ws-1".into());
    live.title = Some("@file:/tmp/note.md".into());
    let live = service.create(live).unwrap();
    service
        .store()
        .append_record(
            &live.id,
            &TranscriptEnvelope::new("turn-1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            &live.id,
            &TranscriptEnvelope::new(
                "turn-1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "Read ~/.atmos/skills/.system/atmos-md-live-agent/SKILL.md\n\
                           POST http://127.0.0.1:30303/api/md-live/agent/invoke"
                        .into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    let chats = service.live_session_chats().unwrap();
    assert!(chats.iter().any(|chat| chat.id == normal.id));
    assert!(
        chats.iter().all(|chat| chat.id != live.id),
        "hydrated md-live must not appear in the sidebar live set: {chats:?}"
    );
    assert_eq!(
        service
            .store()
            .get_meta(&live.id)
            .unwrap()
            .source
            .as_deref(),
        Some(crate::AGENT_CHAT_SOURCE_MD_LIVE)
    );
}

#[tokio::test]
async fn lifecycle_load_without_runtime_closes_leftover_open_parts() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let store = service.store();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "hello".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TextChunk {
                    part_id: "p1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "leftover".into(),
                },
            ),
        )
        .unwrap();

    let snapshot = service.get(&meta.id).await.unwrap();
    assert_eq!(snapshot.running_turn_id.as_deref(), Some("t1"));
    let assistant = snapshot
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant");
    assert!(
        !assistant.streaming,
        "load with no live runtime must not leave streaming true: {assistant:?}"
    );

    let jsonl = std::fs::read_to_string(store.dir_for(&meta.id).join("transcript.jsonl")).unwrap();
    let finished = jsonl
        .lines()
        .filter(|line| !line.trim().is_empty())
        .any(|line| {
            let record: TranscriptEnvelope = serde_json::from_str(line).unwrap();
            matches!(
                record.event,
                TranscriptEvent::PartFinished {
                    ref part_id,
                    ref text,
                    ..
                } if part_id == "p1" && text == "leftover"
            )
        });
    assert!(
        finished,
        "load must persist PartFinished for leftover text: {jsonl}"
    );

    let again = service.get(&meta.id).await.unwrap();
    let assistant = again
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant");
    assert!(!assistant.streaming);
}

fn seed_leftover_open_text(store: &AgentChatStore, chat_id: &str) {
    store
        .append_record(
            chat_id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    store
        .append_record(
            chat_id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "hello".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    store
        .append_record(
            chat_id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TextChunk {
                    part_id: "p1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "leftover".into(),
                },
            ),
        )
        .unwrap();
}

fn leftover_part_finished(path: &std::path::Path) -> bool {
    jsonl_events(path).into_iter().any(|event| {
        matches!(
            event,
            TranscriptEvent::PartFinished {
                ref part_id,
                ref text,
                ..
            } if part_id == "p1" && text == "leftover"
        )
    })
}

#[tokio::test]
async fn ensure_chat_unknown_is_not_found() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (dir, service) = make_service(provider);
    let chat_id = uuid::Uuid::new_v4().to_string();
    let error = service.ensure_chat(&chat_id).await.unwrap_err();
    assert!(
        matches!(error, ServiceError::NotFound(_)),
        "missing chat must be NotFound, got {error:?}"
    );
    assert!(
        !dir.path().join("chats").join(&chat_id).exists(),
        "ensure_chat must not create a chat dir for a missing id"
    );
}

#[tokio::test]
async fn ensure_chat_closes_leftover_open_parts_without_folding() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let store = service.store();
    seed_leftover_open_text(store, &meta.id);
    let folds_before = store.fold_chat_dir_calls();

    service.ensure_chat(&meta.id).await.unwrap();

    assert_eq!(
        store.fold_chat_dir_calls(),
        folds_before,
        "ensure_chat must not fold transcript.jsonl"
    );
    let transcript = store.dir_for(&meta.id).join("transcript.jsonl");
    let live = store.dir_for(&meta.id).join("live.jsonl");
    assert!(
        leftover_part_finished(&transcript),
        "ensure_chat must persist PartFinished for leftover text"
    );
    assert!(
        std::fs::read_to_string(&live)
            .unwrap_or_default()
            .trim()
            .is_empty(),
        "ensure_chat must truncate live.jsonl after leftover close"
    );

    service.ensure_chat(&meta.id).await.unwrap();
    let finished_count = jsonl_events(&transcript)
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                TranscriptEvent::PartFinished {
                    ref part_id,
                    ..
                } if part_id == "p1"
            )
        })
        .count();
    assert_eq!(
        finished_count, 1,
        "second ensure_chat must not append another PartFinished"
    );
}

fn append_user_turns_jsonl(chat_dir: &std::path::Path, count: usize) {
    let path = chat_dir.join("transcript.jsonl");
    let mut body = std::fs::read_to_string(&path).unwrap_or_default();
    for n in 1..=count {
        body.push_str(&format!(
            r#"{{"event_id":"e-start-{n}","turn_id":"t{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"turn_started"}}}}
{{"event_id":"e-user-{n}","turn_id":"t{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"user_message","message_id":"m{n}","kind":"normal","text":"msg {n}","attachments":[]}}}}
{{"event_id":"e-done-{n}","turn_id":"t{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"turn_completed","status":"completed"}}}}
"#
        ));
    }
    std::fs::write(&path, body).expect("write transcript");
}

fn append_user_assistant_turns_jsonl(chat_dir: &std::path::Path, count: usize) {
    let path = chat_dir.join("transcript.jsonl");
    let mut body = std::fs::read_to_string(&path).unwrap_or_default();
    for n in 1..=count {
        body.push_str(&format!(
            r#"{{"event_id":"e-start-{n}","turn_id":"ta{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"turn_started"}}}}
{{"event_id":"e-user-{n}","turn_id":"ta{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"user_message","message_id":"u{n}","kind":"normal","text":"ask {n}","attachments":[]}}}}
{{"event_id":"e-asst-{n}","turn_id":"ta{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"assistant_snapshot","message_id":"a{n}","text":"reply {n}"}}}}
{{"event_id":"e-done-{n}","turn_id":"ta{n}","timestamp":"2026-01-01T00:00:00Z","event":{{"type":"turn_completed","status":"completed"}}}}
"#
        ));
    }
    std::fs::write(&path, body).expect("write transcript");
}

fn transcript_envelope_count(chat_dir: &std::path::Path) -> u64 {
    std::fs::read_to_string(chat_dir.join("transcript.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count() as u64
}

#[tokio::test]
async fn get_page_does_not_full_fold_a_long_transcript() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/page-long")).unwrap();
    let chat_dir = service.store().dir_for(&meta.id);
    append_user_turns_jsonl(&chat_dir, 200);
    let total = transcript_envelope_count(&chat_dir);
    let folds_before = service.store().fold_chat_dir_calls();
    let folded_before = service.store().paged_fold_envelopes();

    let (snapshot, has_more) = service.get_page(&meta.id, 20, None).await.unwrap();

    assert!(has_more);
    assert_eq!(snapshot.messages.len(), 20);
    assert_eq!(snapshot.messages[0].id, "m181");
    assert_eq!(snapshot.messages[19].id, "m200");
    assert_eq!(
        service.store().fold_chat_dir_calls(),
        folds_before,
        "lean page must not call fold_chat_dir"
    );
    let folded = service.store().paged_fold_envelopes() - folded_before;
    assert!(
        folded > 0 && folded * 2 < total,
        "paged fold must be O(page), folded={folded} total={total}"
    );
}

#[tokio::test]
async fn get_page_matches_full_fold_tail() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/page-match")).unwrap();
    append_user_assistant_turns_jsonl(&service.store().dir_for(&meta.id), 40);

    let full = service.get(&meta.id).await.unwrap();
    let (paged, has_more) = service.get_page(&meta.id, 20, None).await.unwrap();
    let expected: Vec<String> = full
        .messages
        .iter()
        .rev()
        .take(20)
        .rev()
        .map(|message| message.id.clone())
        .collect();
    let got: Vec<String> = paged
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    assert_eq!(got, expected);
    assert!(has_more);
    assert!(full.messages.len() > 20);
}

#[tokio::test]
async fn get_page_before_id_does_not_full_fold() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/page-before")).unwrap();
    let chat_dir = service.store().dir_for(&meta.id);
    append_user_turns_jsonl(&chat_dir, 200);
    let total = transcript_envelope_count(&chat_dir);
    let folds_before = service.store().fold_chat_dir_calls();
    let folded_before = service.store().paged_fold_envelopes();

    let (page, has_more) = service.get_page(&meta.id, 20, Some("m181")).await.unwrap();

    let ids: Vec<String> = page
        .messages
        .iter()
        .map(|message| message.id.clone())
        .collect();
    let expected: Vec<String> = (161..=180).map(|n| format!("m{n}")).collect();
    assert_eq!(ids, expected);
    assert!(has_more);
    assert_eq!(service.store().fold_chat_dir_calls(), folds_before);
    let folded = service.store().paged_fold_envelopes() - folded_before;
    assert!(
        folded > 0 && folded * 2 < total,
        "older page must fold the window only, folded={folded} total={total}"
    );
}

#[tokio::test]
async fn ensure_chat_empty_live_does_not_scan_transcript() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/empty-live")).unwrap();
    append_user_turns_jsonl(&service.store().dir_for(&meta.id), 200);
    std::fs::write(service.store().dir_for(&meta.id).join("live.jsonl"), "").unwrap();
    let folds_before = service.store().fold_chat_dir_calls();
    let transcript_before = service.store().leftover_transcript_envelopes_read();

    service.ensure_chat(&meta.id).await.unwrap();

    assert_eq!(
        service.store().leftover_transcript_envelopes_read(),
        transcript_before,
        "empty live must not scan transcript.jsonl"
    );
    assert_eq!(service.store().fold_chat_dir_calls(), folds_before);
}

#[tokio::test]
async fn ensure_chat_closes_leftover_without_full_transcript_scan() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/leftover-tail")).unwrap();
    let chat_dir = service.store().dir_for(&meta.id);
    append_user_turns_jsonl(&chat_dir, 200);
    std::fs::write(
        chat_dir.join("live.jsonl"),
        r#"{"event_id":"e-left","turn_id":"t-left","timestamp":"2026-01-01T00:00:00Z","event":{"type":"text_chunk","part_id":"p-left","message_id":"a-left","ordinal":0,"kind":"answer","offset":0,"text":"leftover"}}
"#,
    )
    .unwrap();
    let folds_before = service.store().fold_chat_dir_calls();
    let total = transcript_envelope_count(&chat_dir);
    let transcript_before = service.store().leftover_transcript_envelopes_read();

    service.ensure_chat(&meta.id).await.unwrap();

    let transcript_read = service.store().leftover_transcript_envelopes_read() - transcript_before;
    assert!(
        leftover_part_finished_id(&chat_dir.join("transcript.jsonl"), "p-left", "leftover"),
        "ensure_chat must persist PartFinished for leftover text"
    );
    assert!(std::fs::read_to_string(chat_dir.join("live.jsonl"))
        .unwrap_or_default()
        .trim()
        .is_empty());
    assert_eq!(service.store().fold_chat_dir_calls(), folds_before);
    assert!(
        transcript_read <= 64 && transcript_read < total,
        "leftover close must not full-scan transcript, read={transcript_read} total={total}"
    );

    service.ensure_chat(&meta.id).await.unwrap();
    let finished_count = jsonl_events(&chat_dir.join("transcript.jsonl"))
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                TranscriptEvent::PartFinished { ref part_id, .. } if part_id == "p-left"
            )
        })
        .count();
    assert_eq!(finished_count, 1);
}

#[tokio::test]
async fn ensure_chat_skips_already_finished_via_transcript_tail() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/leftover-dup")).unwrap();
    let chat_dir = service.store().dir_for(&meta.id);
    append_user_turns_jsonl(&chat_dir, 200);
    let mut transcript = std::fs::read_to_string(chat_dir.join("transcript.jsonl")).unwrap();
    transcript.push_str(
        r#"{"event_id":"e-fin","turn_id":"t-left","timestamp":"2026-01-01T00:00:01Z","event":{"type":"part_finished","part_id":"p1","message_id":"a1","ordinal":0,"kind":"answer","text":"leftover"}}
"#,
    );
    std::fs::write(chat_dir.join("transcript.jsonl"), transcript).unwrap();
    std::fs::write(
        chat_dir.join("live.jsonl"),
        r#"{"event_id":"e-left","turn_id":"t-left","timestamp":"2026-01-01T00:00:00Z","event":{"type":"text_chunk","part_id":"p1","message_id":"a1","ordinal":0,"kind":"answer","offset":0,"text":"leftover"}}
"#,
    )
    .unwrap();
    let total = transcript_envelope_count(&chat_dir);
    let transcript_before = service.store().leftover_transcript_envelopes_read();

    service.ensure_chat(&meta.id).await.unwrap();

    let finished_count = jsonl_events(&chat_dir.join("transcript.jsonl"))
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                TranscriptEvent::PartFinished { ref part_id, .. } if part_id == "p1"
            )
        })
        .count();
    assert_eq!(finished_count, 1, "must not append a second PartFinished");
    assert!(std::fs::read_to_string(chat_dir.join("live.jsonl"))
        .unwrap_or_default()
        .trim()
        .is_empty());
    let transcript_read = service.store().leftover_transcript_envelopes_read() - transcript_before;
    assert!(
        transcript_read <= 64 && transcript_read < total,
        "already-finished lookup must stay in the tail, read={transcript_read} total={total}"
    );
}

fn leftover_part_finished_id(path: &std::path::Path, want_part: &str, want_text: &str) -> bool {
    jsonl_events(path).into_iter().any(|event| {
        matches!(
            event,
            TranscriptEvent::PartFinished {
                ref part_id,
                ref text,
                ..
            } if part_id == want_part && text == want_text
        )
    })
}

fn jsonl_events(path: &std::path::Path) -> Vec<TranscriptEvent> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let record: TranscriptEnvelope = serde_json::from_str(line).unwrap();
            record.event
        })
        .collect()
}

#[test]
fn transcript_turn_completion_compacts_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let store = AgentChatStore::new(dir.path().join("chats"));
    let meta = store.create(create_req("/tmp/s12")).unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "hello".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    for (index, piece) in ["Hel", "lo ", "world"].iter().enumerate() {
        store
            .append_record(
                &meta.id,
                &TranscriptEnvelope::new(
                    "t1",
                    TranscriptEvent::TextChunk {
                        part_id: "answer-1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: (index as u64) * 3,
                        text: (*piece).into(),
                    },
                ),
            )
            .unwrap();
    }
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TextChunk {
                    part_id: "think-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 1,
                    kind: TextKind::Thinking,
                    offset: 0,
                    text: "hmm".into(),
                },
            ),
        )
        .unwrap();

    let live_path = store.dir_for(&meta.id).join("live.jsonl");
    let transcript_path = store.dir_for(&meta.id).join("transcript.jsonl");
    let live_before = jsonl_events(&live_path);
    assert_eq!(
        live_before
            .iter()
            .filter(|event| matches!(event, TranscriptEvent::TextChunk { .. }))
            .count(),
        4,
        "in-flight chunks belong on live.jsonl"
    );
    assert!(
        jsonl_events(&transcript_path)
            .iter()
            .all(|event| !matches!(event, TranscriptEvent::TextChunk { .. })),
        "durable file must not store in-flight TextChunks"
    );

    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TurnCompleted {
                    status: TurnStatus::Completed,
                    error: None,
                    worked_ms: Some(10),
                    thinking_ms: Some(2),
                    usage: None,
                },
            ),
        )
        .unwrap();

    let live_after = std::fs::read_to_string(&live_path).unwrap();
    assert!(
        live_after.trim().is_empty(),
        "live.jsonl must be truncated: {live_after:?}"
    );
    assert_eq!(std::fs::metadata(&live_path).unwrap().len(), 0);

    let finished: Vec<_> = jsonl_events(&transcript_path)
        .into_iter()
        .filter_map(|event| match event {
            TranscriptEvent::PartFinished {
                part_id,
                text,
                kind,
                ..
            } => Some((part_id, kind, text)),
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 2, "one PartFinished per part: {finished:?}");
    let answer = finished
        .iter()
        .find(|(part_id, kind, _)| part_id == "answer-1" && *kind == TextKind::Answer)
        .expect("answer PartFinished");
    let thinking = finished
        .iter()
        .find(|(part_id, kind, _)| part_id == "think-1" && *kind == TextKind::Thinking)
        .expect("thinking PartFinished");
    assert_eq!(answer.2, "Hello world");
    assert_eq!(thinking.2, "hmm");

    let snapshot = store.get_snapshot(&meta.id).unwrap();
    let assistant = snapshot
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .expect("assistant");
    let answer_text = assistant.parts.iter().find_map(|part| match part {
        MessagePart::Text { text, .. } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(answer_text, Some("Hello world"));
}

#[test]
fn transcript_durable_bytes_are_linear_in_content() {
    const CONTENT_LEN: usize = 10_000;
    const CHUNK_LEN: usize = 10;
    let dir = tempfile::tempdir().unwrap();
    let store = AgentChatStore::new(dir.path().join("chats"));
    let meta = store.create(create_req("/tmp/s13")).unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::UserMessage {
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "ask".into(),
                    attachments: Vec::new(),
                },
            ),
        )
        .unwrap();
    let chunk = "x".repeat(CHUNK_LEN);
    let chunks = CONTENT_LEN / CHUNK_LEN;
    for index in 0..chunks {
        store
            .append_record(
                &meta.id,
                &TranscriptEnvelope::new(
                    "t1",
                    TranscriptEvent::TextChunk {
                        part_id: "answer-1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: (index * CHUNK_LEN) as u64,
                        text: chunk.clone(),
                    },
                ),
            )
            .unwrap();
    }
    store
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TurnCompleted {
                    status: TurnStatus::Completed,
                    error: None,
                    worked_ms: Some(1),
                    thinking_ms: Some(0),
                    usage: None,
                },
            ),
        )
        .unwrap();

    let transcript_path = store.dir_for(&meta.id).join("transcript.jsonl");
    let live_path = store.dir_for(&meta.id).join("live.jsonl");
    let durable = std::fs::metadata(&transcript_path).unwrap().len();
    let max = (CONTENT_LEN as u64) * 8 + 4096;
    assert!(
        durable <= max,
        "durable bytes must stay O(n), got {durable} for {CONTENT_LEN} content bytes (max {max})"
    );
    let transcript = std::fs::read_to_string(&transcript_path).unwrap();
    assert!(
        !transcript.contains("\"type\":\"text_chunk\""),
        "chunks must not remain on transcript.jsonl after compaction"
    );
    let finished: Vec<_> = jsonl_events(&transcript_path)
        .into_iter()
        .filter(|event| matches!(event, TranscriptEvent::PartFinished { .. }))
        .collect();
    assert_eq!(finished.len(), 1, "one PartFinished for the 10 KB answer");
    match &finished[0] {
        TranscriptEvent::PartFinished { text, .. } => {
            assert_eq!(text.len(), CONTENT_LEN);
        }
        other => panic!("expected PartFinished, got {other:?}"),
    }
    assert_eq!(std::fs::metadata(&live_path).unwrap().len(), 0);
}

#[tokio::test]
async fn backfill_serves_exactly_the_missing_suffix() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service.create(create_req("/tmp/backfill-s17")).unwrap();
    let full = format!("{}{}", "a".repeat(1024), "b".repeat(3072));
    assert_eq!(full.len(), 4096);
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TextChunk {
                    part_id: "answer-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: full.clone(),
                },
            ),
        )
        .unwrap();

    let mut rx = service.subscribe();
    let accepted = service
        .backfill(&meta.id, &[("answer-1".into(), 1024)])
        .await
        .unwrap();
    assert_eq!(accepted, 1);

    let mut chunks = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AgentChatPayload::TextChunk {
            part_id,
            offset,
            text,
            ..
        } = event.payload
        {
            chunks.push((part_id, offset, text));
        }
    }
    assert_eq!(chunks.len(), 1, "one suffix chunk: {chunks:?}");
    assert_eq!(chunks[0].0, "answer-1");
    assert_eq!(chunks[0].1, 1024);
    assert_eq!(chunks[0].2.len(), 3072);
    assert_eq!(chunks[0].2, full[1024..]);
    assert!(chunks[0].2.as_bytes().iter().all(|byte| *byte == b'b'));

    let recent = service.events_after(&meta.id, 0);
    assert!(
        recent
            .iter()
            .all(|event| !matches!(event.payload, AgentChatPayload::TextChunk { .. })),
        "recent_events must not retain text: {recent:?}"
    );
}

#[tokio::test]
async fn backfill_emits_nothing_when_from_offset_at_or_past_len() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    let (_dir, service) = make_service(provider);
    let meta = service
        .create(create_req("/tmp/backfill-caught-up"))
        .unwrap();
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new("t1", TranscriptEvent::TurnStarted),
        )
        .unwrap();
    service
        .store()
        .append_record(
            &meta.id,
            &TranscriptEnvelope::new(
                "t1",
                TranscriptEvent::TextChunk {
                    part_id: "answer-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "hello".into(),
                },
            ),
        )
        .unwrap();

    let mut rx = service.subscribe();
    let accepted = service
        .backfill(&meta.id, &[("answer-1".into(), 5), ("missing".into(), 0)])
        .await
        .unwrap();
    assert_eq!(accepted, 0);
    assert!(rx.try_recv().is_err());
}

fn coalesce_chunk(part_id: &str, offset: u64, text: &str) -> AgentEventEnvelope {
    AgentEventEnvelope::new(
        Some("t1".into()),
        AgentEvent::TextChunk {
            part_id: part_id.into(),
            message_id: "m1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset,
            text: text.into(),
        },
    )
}

fn coalesce_text(envelope: &AgentEventEnvelope) -> (&str, u64, &str) {
    match &envelope.payload {
        AgentEvent::TextChunk {
            part_id,
            offset,
            text,
            ..
        } => (part_id, *offset, text.as_str()),
        other => panic!("expected TextChunk, got {other:?}"),
    }
}

#[test]
fn coalesce_same_part_concat() {
    assert_eq!(
        concat_adjacent_text(0, "ab", 2, "cd").as_deref(),
        Some("abcd")
    );
    assert_eq!(
        concat_adjacent_text(0, "abcd", 2, "cdef").as_deref(),
        Some("abcdef")
    );

    let mut coalescer = TextChunkCoalescer::new();
    assert!(coalescer.push(coalesce_chunk("p", 0, "ab")).is_empty());
    assert!(coalescer.push(coalesce_chunk("p", 2, "cd")).is_empty());
    let flushed = coalescer.flush_all();
    assert_eq!(flushed.len(), 1);
    assert_eq!(coalesce_text(&flushed[0]), ("p", 0, "abcd"));
    assert!(coalescer.is_empty());
}

#[test]
fn coalesce_different_part_isolation() {
    let mut coalescer = TextChunkCoalescer::new();
    assert!(coalescer.push(coalesce_chunk("p1", 0, "ab")).is_empty());
    assert!(coalescer.push(coalesce_chunk("p2", 0, "xy")).is_empty());
    let flushed = coalescer.flush_all();
    assert_eq!(flushed.len(), 2);
    assert_eq!(coalesce_text(&flushed[0]), ("p1", 0, "ab"));
    assert_eq!(coalesce_text(&flushed[1]), ("p2", 0, "xy"));
}

#[test]
fn coalesce_gap_does_not_invent_bytes() {
    let mut coalescer = TextChunkCoalescer::new();
    assert!(coalescer.push(coalesce_chunk("p", 0, "ab")).is_empty());
    let flushed = coalescer.push(coalesce_chunk("p", 5, "cd"));
    assert_eq!(flushed.len(), 1);
    assert_eq!(coalesce_text(&flushed[0]), ("p", 0, "ab"));
    assert_eq!(concat_adjacent_text(0, "ab", 5, "cd"), None);
    let held = coalescer.flush_all();
    assert_eq!(held.len(), 1);
    assert_eq!(coalesce_text(&held[0]), ("p", 5, "cd"));
}

#[test]
fn coalesce_gap_cannot_overtake_an_earlier_part() {
    let mut coalescer = TextChunkCoalescer::new();
    coalescer.push(coalesce_chunk("opening", 0, "a"));
    coalescer.push(coalesce_chunk("next", 0, "b"));
    let flushed = coalescer.push(coalesce_chunk("next", 4, "c"));
    assert_eq!(
        flushed.iter().map(coalesce_text).collect::<Vec<_>>(),
        [("opening", 0, "a"), ("next", 0, "b")]
    );
    assert_eq!(coalesce_text(&coalescer.flush_all()[0]), ("next", 4, "c"));
}

#[test]
fn coalesce_non_text_forces_flush() {
    let mut coalescer = TextChunkCoalescer::new();
    assert!(coalescer.push(coalesce_chunk("p", 0, "ab")).is_empty());
    let flushed = coalescer.push(AgentEventEnvelope::new(
        Some("t1".into()),
        AgentEvent::PartClosed {
            part_id: "p".into(),
            duration_ms: None,
        },
    ));
    assert_eq!(flushed.len(), 2);
    assert_eq!(coalesce_text(&flushed[0]), ("p", 0, "ab"));
    assert!(matches!(flushed[1].payload, AgentEvent::PartClosed { .. }));
    assert!(coalescer.is_empty());
}

#[test]
fn coalesce_flush_stays_in_merge_window() {
    assert!(COALESCE_FLUSH >= Duration::from_millis(50));
    assert!(COALESCE_FLUSH <= Duration::from_millis(60));
}

#[tokio::test]
async fn live_stream_emits_turn_snapshot_not_text_chunk() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "Hello".into(),
        })
        .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 5,
            text: " world".into(),
        })
        .await;
    tokio::time::sleep(COALESCE_FLUSH + Duration::from_millis(40)).await;

    let mut live_text_chunks = 0usize;
    let mut snapshots = Vec::new();
    let mut seqs = Vec::new();
    while let Ok(event) = rx.try_recv() {
        seqs.push(event.revision);
        match event.payload {
            AgentChatPayload::TextChunk { .. } => live_text_chunks += 1,
            AgentChatPayload::TurnSnapshot { messages, .. } => snapshots.push(messages),
            _ => {}
        }
    }
    assert_eq!(
        live_text_chunks, 0,
        "live pump must merge tokens into TurnSnapshot instead of TextChunk"
    );
    assert!(
        !snapshots.is_empty(),
        "expected a merged turn snapshot after the coalesce window"
    );
    let latest = snapshots.last().expect("snapshot");
    let text = latest
        .iter()
        .filter(|message| message.role == "assistant")
        .flat_map(|message| message.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("");
    assert!(
        text.contains("Hello world"),
        "snapshot should carry cumulative turn text, got {text:?}"
    );
    assert!(
        seqs.windows(2).all(|pair| pair[0] <= pair[1]),
        "event seq must be monotonic: {seqs:?}"
    );

    let live = service.get(&meta.id).await.unwrap();
    assert!(
        assistant_texts(&live).contains("Hello world"),
        "get() overlay must match the snapshot text"
    );
    let missed = service.events_after(&meta.id, live.meta.last_event_seq);
    assert!(
        missed
            .iter()
            .all(|event| !matches!(event.payload, AgentChatPayload::TextChunk { .. })),
        "subscribe after get() must not replay stream chunks: {missed:?}"
    );
}

#[tokio::test]
async fn snapshot_then_seq_restore_matches_live_get() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();

    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "alpha".into(),
        })
        .await;
    tokio::time::sleep(COALESCE_FLUSH + Duration::from_millis(40)).await;

    let first = service.get(&meta.id).await.unwrap();
    let first_seq = first.meta.last_event_seq;
    assert!(
        assistant_texts(&first).contains("alpha"),
        "first snapshot missing alpha: {}",
        assistant_texts(&first)
    );

    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id,
            message_id: "a1".into(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 5,
            text: " beta".into(),
        })
        .await;
    tokio::time::sleep(COALESCE_FLUSH + Duration::from_millis(40)).await;

    let missed = service.events_after(&meta.id, first_seq);
    let restored_text = {
        let mut text = assistant_texts(&first);
        for event in &missed {
            if let AgentChatPayload::TurnSnapshot { messages, .. } = &event.payload {
                text = messages
                    .iter()
                    .filter(|message| message.role == "assistant")
                    .flat_map(|message| message.parts.iter())
                    .filter_map(|part| match part {
                        MessagePart::Text { text, .. } => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("");
            }
        }
        text
    };
    let live = service.get(&meta.id).await.unwrap();
    assert!(
        assistant_texts(&live).contains("alpha") && assistant_texts(&live).contains("beta"),
        "live get should include both deltas: {}",
        assistant_texts(&live)
    );
    assert!(
        restored_text.contains("alpha") && restored_text.contains("beta"),
        "snapshot + seq restore should match live text: restored={restored_text:?} live={}",
        assistant_texts(&live)
    );
    assert!(
        missed
            .iter()
            .all(|event| !matches!(event.payload, AgentChatPayload::TextChunk { .. })),
        "gap replay must stay on TurnSnapshot, not TextChunk"
    );
}

fn folded_assistant_text(messages: &[super::types::FoldedMessage]) -> String {
    messages
        .iter()
        .filter(|message| message.role == "assistant")
        .flat_map(|message| message.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

async fn wait_provider_ready(provider: &FakeAgentProvider) {
    timeout(Duration::from_secs(2), async {
        loop {
            if provider.events_ready().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("runtime event channel");
}

async fn collect_until(
    rx: &mut tokio::sync::broadcast::Receiver<super::types::AgentChatEvent>,
    deadline: Duration,
    mut done: impl FnMut(&[super::types::AgentChatEvent]) -> bool,
) -> Vec<super::types::AgentChatEvent> {
    let started = tokio::time::Instant::now();
    let mut events = Vec::new();
    while started.elapsed() < deadline {
        match rx.try_recv() {
            Ok(event) => {
                events.push(event);
                if done(&events) {
                    return events;
                }
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
    events
}

#[tokio::test]
async fn text_snapshot_is_emitted_before_tool_call_started() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    wait_provider_ready(&provider).await;

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id.clone(),
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "Hello before tool".into(),
        })
        .await;
    provider
        .push_event(AgentEvent::ToolCallStarted {
            tool_call: execute_tool("tool-before", agent::AgentToolStatus::Running),
        })
        .await;

    let events = collect_until(&mut rx, Duration::from_secs(2), |items| {
        items
            .iter()
            .any(|event| matches!(event.payload, AgentChatPayload::ToolCallStarted { .. }))
    })
    .await;

    let snapshot_at = events.iter().position(|event| match &event.payload {
        AgentChatPayload::TurnSnapshot { messages, .. } => {
            folded_assistant_text(messages).contains("Hello before tool")
        }
        _ => false,
    });
    let tool_at = events
        .iter()
        .position(|event| matches!(event.payload, AgentChatPayload::ToolCallStarted { .. }));
    assert!(
        snapshot_at.is_some(),
        "expected a text snapshot before the tool call: {events:?}"
    );
    assert!(
        tool_at.is_some(),
        "expected ToolCallStarted on the live bus: {events:?}"
    );
    assert!(
        snapshot_at.unwrap() < tool_at.unwrap(),
        "text snapshot must precede ToolCallStarted: snapshot={snapshot_at:?} tool={tool_at:?} events={events:?}"
    );
}

#[tokio::test]
async fn turn_snapshot_is_emitted_before_turn_completed() {
    let provider = Arc::new(FakeAgentProvider::new("claude"));
    provider.set_auto_complete(false);
    let (_dir, service) = make_service(Arc::clone(&provider));
    let meta = service.create(create_req("/tmp/proj")).unwrap();
    let mut rx = service.subscribe();
    let _ = service.send(&meta.id, "hello", Vec::new()).await.unwrap();
    wait_provider_ready(&provider).await;

    let assistant_id = uuid::Uuid::new_v4().to_string();
    provider
        .push_event(AgentEvent::TextChunk {
            part_id: assistant_id.clone(),
            message_id: assistant_id,
            parent_part_id: None,
            ordinal: 0,
            kind: TextKind::Answer,
            offset: 0,
            text: "final frame".into(),
        })
        .await;
    provider.complete_current().await;

    let events = collect_until(&mut rx, Duration::from_secs(2), |items| {
        items
            .iter()
            .any(|event| matches!(event.payload, AgentChatPayload::TurnCompleted { .. }))
    })
    .await;

    let snapshot_at = events.iter().position(|event| match &event.payload {
        AgentChatPayload::TurnSnapshot { messages, .. } => {
            folded_assistant_text(messages).contains("final frame")
        }
        _ => false,
    });
    let completed_at = events
        .iter()
        .position(|event| matches!(event.payload, AgentChatPayload::TurnCompleted { .. }));
    assert!(
        snapshot_at.is_some(),
        "expected a last-frame snapshot before turn_completed: {events:?}"
    );
    assert!(
        completed_at.is_some(),
        "expected TurnCompleted on the live bus: {events:?}"
    );
    assert!(
        snapshot_at.unwrap() < completed_at.unwrap(),
        "snapshot must precede TurnCompleted: snapshot={snapshot_at:?} completed={completed_at:?} events={events:?}"
    );
}
