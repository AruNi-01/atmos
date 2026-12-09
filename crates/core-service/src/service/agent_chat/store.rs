use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::error::{Result, ServiceError};
use crate::utils::path_boundary::{path_or_existing_parent_within_root, path_within_root};

use super::transcript_page::{
    fold_message_page, for_each_jsonl_envelope_reverse, ReverseControl,
    LEFTOVER_TRANSCRIPT_TAIL_MAX,
};
use super::types::{
    agent_chat_source_is_excluded, agent_chat_text_looks_like_md_live, apply_rewind_view,
    apply_text_offset, chat_descriptor, flatten_messages, message_part_fold_id,
    normalize_agent_chat_source, order_legacy_snapshot_parts, sort_positioned_parts,
    AgentChatIndexEntry, AgentChatListFilter, AgentChatMeta, AgentChatSnapshot,
    CreateAgentChatRequest, FoldedMessage, FoldedTurn, MaterializedTextPart, MessagePart,
    PendingPermission, QueueItem, RuntimeStatus, SessionHintTone, SessionLifecycleAction,
    SessionLifecycleStatus, ToolCallState, TranscriptEnvelope, TranscriptEvent, TurnStatus,
    AGENT_CHAT_SOURCE_MD_LIVE,
};
use agent::{
    AgentCurrentConfig, AgentEvent, AgentEventEnvelope, AgentPermissionRequest, TextKind, TurnStop,
};

pub struct AgentChatStore {
    root: PathBuf,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    index_lock: Mutex<()>,
    seqs: Mutex<HashMap<String, u64>>,
    fold_chat_dir_calls: AtomicU64,
    paged_fold_envelopes: AtomicU64,
    paged_transcript_envelopes_read: AtomicU64,
    leftover_transcript_envelopes_read: AtomicU64,
    leftover_live_envelopes_read: AtomicU64,
}

impl AgentChatStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            locks: Mutex::new(HashMap::new()),
            index_lock: Mutex::new(()),
            seqs: Mutex::new(HashMap::new()),
            fold_chat_dir_calls: AtomicU64::new(0),
            paged_fold_envelopes: AtomicU64::new(0),
            paged_transcript_envelopes_read: AtomicU64::new(0),
            leftover_transcript_envelopes_read: AtomicU64::new(0),
            leftover_live_envelopes_read: AtomicU64::new(0),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn create(&self, req: CreateAgentChatRequest) -> Result<AgentChatMeta> {
        let id = uuid::Uuid::new_v4().to_string();
        require_chat_id(&id)?;
        if req.provider_id.trim().is_empty() {
            return Err(ServiceError::Validation(
                "provider_id is required".to_string(),
            ));
        }
        let now = Utc::now();
        let meta = AgentChatMeta {
            id: id.clone(),
            created_at: now,
            updated_at: now,
            deleted: false,
            title: req.title,
            cwd: req.cwd,
            workspace_id: req.workspace_id,
            project_id: req.project_id,
            space_id: req.space_id,
            origin: req.origin,
            provider_id: req.provider_id.clone(),
            last_message_at: None,
            last_event_seq: 0,
            persistence_handle: None,
            runtime_status: RuntimeStatus::Detached,
            applied_model: None,
            applied_thinking: None,
            applied_mode: None,
            applied_permission_mode: None,
            applied_fast: None,
            applied_context: None,
            available_commands: Vec::new(),
            session_usage: None,
            descriptor: chat_descriptor(
                &req.provider_id,
                AgentCurrentConfig {
                    model: req.model,
                    thinking: req.thinking,
                    mode: req.mode,
                    permission_mode: req.permission_mode,
                    fast: req.fast,
                    context: req.context,
                },
            ),
            parent_chat_id: None,
            rewind_view: None,
            pending_session_op: None,
            source: normalize_agent_chat_source(req.source),
            automation_run_guid: req.automation_run_guid,
            grok_goal: None,
            grok_workflow: None,
        };
        if meta
            .persistence_handle
            .as_deref()
            .is_some_and(|handle| handle == meta.id)
        {
            return Err(ServiceError::Processing(
                "chat id must not equal persistence handle".into(),
            ));
        }
        let dir = self.dir_for(&id);
        fs::create_dir_all(&dir).map_err(io_err)?;
        fs::create_dir_all(dir.join("attachments")).map_err(io_err)?;
        self.write_meta(&meta)?;
        self.write_queue_unlocked(&id, &[])?;
        File::create(dir.join("transcript.jsonl")).map_err(io_err)?;
        File::create(dir.join("live.jsonl")).map_err(io_err)?;
        self.upsert_index(&meta)?;
        Ok(meta)
    }

    pub fn create_fork_sibling(
        &self,
        parent_id: &str,
        persistence_handle: String,
        cwd: Option<String>,
    ) -> Result<AgentChatMeta> {
        let parent = self.get_meta(parent_id)?;
        let child = self.create(CreateAgentChatRequest {
            workspace_id: parent.workspace_id.clone(),
            project_id: parent.project_id.clone(),
            space_id: parent.space_id.clone(),
            cwd: cwd.unwrap_or_else(|| parent.cwd.clone()),
            origin: parent.origin,
            provider_id: parent.provider_id.clone(),
            model: parent.descriptor.current_config.model.clone(),
            thinking: parent.descriptor.current_config.thinking.clone(),
            mode: parent.descriptor.current_config.mode.clone(),
            permission_mode: parent.descriptor.current_config.permission_mode.clone(),
            fast: parent.descriptor.current_config.fast.clone(),
            context: parent.descriptor.current_config.context.clone(),
            title: parent.title.clone(),
            source: parent.source.clone(),
            automation_run_guid: parent.automation_run_guid.clone(),
        })?;
        let src = self.dir_for(parent_id).join("transcript.jsonl");
        let dst = self.dir_for(&child.id).join("transcript.jsonl");
        if src.exists() {
            fs::copy(&src, &dst).map_err(io_err)?;
        }
        let rewind_view = parent.rewind_view.clone();
        let descriptor = parent.descriptor.clone();
        let parent_chat_id = parent.id.clone();
        if persistence_handle == child.id {
            return Err(ServiceError::Processing(
                "chat id must not equal persistence handle".into(),
            ));
        }
        self.update_meta(&child.id, |meta| {
            meta.parent_chat_id = Some(parent_chat_id);
            meta.persistence_handle = Some(persistence_handle);
            meta.rewind_view = rewind_view;
            meta.descriptor = descriptor;
            meta.runtime_status = RuntimeStatus::Detached;
        })
    }

    pub fn get_meta(&self, id: &str) -> Result<AgentChatMeta> {
        require_chat_id(id)?;
        let path = self.dir_for(id).join("meta.json");
        if !path.exists() {
            return Err(ServiceError::NotFound(format!("agent chat {id}")));
        }
        let mut meta = read_json::<AgentChatMeta>(&path)?;
        meta.after_load();
        self.apply_live_seq(&mut meta);
        Ok(meta)
    }

    /// How many times this store folded `transcript.jsonl` + `live.jsonl` into turns.
    /// Subscribe existence must not increment this (QUALITY-033).
    #[doc(hidden)]
    pub fn fold_chat_dir_calls(&self) -> u64 {
        self.fold_chat_dir_calls.load(Ordering::SeqCst)
    }

    /// Envelopes passed to `fold_envelopes` on the QUALITY-034 page path.
    #[doc(hidden)]
    pub fn paged_fold_envelopes(&self) -> u64 {
        self.paged_fold_envelopes.load(Ordering::SeqCst)
    }

    /// Transcript jsonl envelopes parsed while building a page (includes skip-to-cursor).
    #[doc(hidden)]
    pub fn paged_transcript_envelopes_read(&self) -> u64 {
        self.paged_transcript_envelopes_read.load(Ordering::SeqCst)
    }

    /// Transcript envelopes reverse-scanned for leftover `PartFinished` (QUALITY-035).
    #[doc(hidden)]
    pub fn leftover_transcript_envelopes_read(&self) -> u64 {
        self.leftover_transcript_envelopes_read
            .load(Ordering::SeqCst)
    }

    /// Live jsonl envelopes scanned for leftover open parts (QUALITY-035).
    #[doc(hidden)]
    pub fn leftover_live_envelopes_read(&self) -> u64 {
        self.leftover_live_envelopes_read.load(Ordering::SeqCst)
    }

    fn count_fold_chat_dir(&self) {
        self.fold_chat_dir_calls.fetch_add(1, Ordering::SeqCst);
    }

    pub fn get_snapshot(&self, id: &str) -> Result<AgentChatSnapshot> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let meta = self.get_meta(id)?;
        self.count_fold_chat_dir();
        let turns = fold_chat_dir(&self.dir_for(id))?;
        let turns = apply_rewind_view(turns, meta.rewind_view.as_ref());
        let queue = self.read_queue_unlocked(id)?;
        let pending_permission =
            last_pending_permission(&self.dir_for(id).join("transcript.jsonl"))?;
        let pending_session_op = meta
            .pending_session_op
            .as_ref()
            .map(|pending| pending.request.clone());
        let (messages, running_turn_id, running_turn_started_at) = flatten_messages(turns);
        Ok(AgentChatSnapshot {
            meta,
            messages,
            queue,
            pending_permission,
            pending_session_op,
            running_turn_id,
            running_turn_started_at,
        })
    }

    /// Last `limit` messages (or the page older than `before_message_id`) without
    /// `fold_chat_dir` over the whole transcript (QUALITY-034).
    pub fn get_snapshot_page(
        &self,
        id: &str,
        limit: usize,
        before_message_id: Option<&str>,
    ) -> Result<(AgentChatSnapshot, bool)> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let meta = self.get_meta(id)?;
        let page = fold_message_page(
            &self.dir_for(id),
            meta.rewind_view.as_ref(),
            limit,
            before_message_id,
        )?;
        self.paged_fold_envelopes
            .fetch_add(page.fold_envelopes, Ordering::SeqCst);
        self.paged_transcript_envelopes_read
            .fetch_add(page.transcript_envelopes_read, Ordering::SeqCst);
        let queue = self.read_queue_unlocked(id)?;
        let pending_session_op = meta
            .pending_session_op
            .as_ref()
            .map(|pending| pending.request.clone());
        Ok((
            AgentChatSnapshot {
                meta,
                messages: page.messages,
                queue,
                pending_permission: page.pending_permission,
                pending_session_op,
                running_turn_id: page.running_turn_id,
                running_turn_started_at: page.running_turn_started_at,
            },
            page.has_more,
        ))
    }

    pub fn folded_turns(&self, id: &str) -> Result<Vec<FoldedTurn>> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        self.count_fold_chat_dir();
        fold_chat_dir(&self.dir_for(id))
    }

    /// Materialized text of one part. The folded log is the source of truth:
    /// a suffix of this text is exactly the chunks a client is missing.
    pub fn materialized_text_part(
        &self,
        id: &str,
        part_id: &str,
    ) -> Result<Option<MaterializedTextPart>> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut records = Vec::new();
        read_envelopes(&self.dir_for(id).join("transcript.jsonl"), &mut records)?;
        read_envelopes(&self.dir_for(id).join("live.jsonl"), &mut records)?;
        records.sort_by_key(|left| left.timestamp);
        Ok(materialize_text_part_from_envelopes(&records, part_id))
    }

    pub fn list(&self, filter: AgentChatListFilter<'_>) -> Result<Vec<AgentChatIndexEntry>> {
        let AgentChatListFilter {
            cwd,
            workspace_id,
            project_id,
            include_deleted,
            all,
            origin,
            exclude_sources,
        } = filter;
        self.backfill_unsourced_md_live()?;
        let entries = match self.read_index() {
            Ok(entries) if !entries.is_empty() => entries,
            _ => self.rebuild_index()?,
        };
        Ok(entries
            .into_iter()
            .filter(|entry| include_deleted || !entry.deleted)
            .filter(|entry| origin.is_none_or(|wanted| entry.origin == wanted))
            .filter(|entry| {
                !agent_chat_source_is_excluded(entry.source.as_deref(), exclude_sources)
            })
            .filter(|entry| {
                if cwd.is_some() || workspace_id.is_some() || project_id.is_some() {
                    return cwd.is_none_or(|cwd| entry.cwd == cwd)
                        && workspace_id.is_none_or(|id| entry.workspace_id.as_deref() == Some(id))
                        && project_id.is_none_or(|id| entry.project_id.as_deref() == Some(id));
                }
                if all {
                    return true;
                }
                entry.workspace_id.is_none() && entry.project_id.is_none()
            })
            .collect())
    }

    /// Backfill Live markdown chats created before source was persisted.
    /// Does not overwrite an existing source (including `"automation"`).
    pub fn set_source_if_empty(&self, id: &str, source: &str) -> Result<AgentChatMeta> {
        let source = source.trim();
        if source.is_empty() {
            return self.get_meta(id);
        }
        self.update_meta_inner(id, false, |meta| {
            if meta
                .source
                .as_deref()
                .map(str::trim)
                .is_none_or(|value| value.is_empty())
            {
                meta.source = Some(source.to_string());
            }
        })
    }

    /// Persist `source=md-live` on unsourced chats whose transcript is the Live contract.
    fn backfill_unsourced_md_live(&self) -> Result<()> {
        let entries = match self.read_index() {
            Ok(entries) if !entries.is_empty() => entries,
            _ => self.rebuild_index()?,
        };
        for entry in entries {
            if entry.deleted {
                continue;
            }
            if entry
                .source
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty())
            {
                continue;
            }
            if !self.unsourced_chat_looks_like_md_live(&entry.id, entry.title.as_deref()) {
                continue;
            }
            self.set_source_if_empty(&entry.id, AGENT_CHAT_SOURCE_MD_LIVE)?;
        }
        Ok(())
    }

    fn unsourced_chat_looks_like_md_live(&self, id: &str, title: Option<&str>) -> bool {
        if agent_chat_text_looks_like_md_live(title.unwrap_or("")) {
            return true;
        }
        jsonl_looks_like_md_live(&self.transcript_path(id))
            || jsonl_looks_like_md_live(&self.live_path(id))
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<AgentChatMeta> {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut meta = self.get_meta(id)?;
        meta.title = Some(title.trim().to_string());
        meta.updated_at = Utc::now();
        self.write_meta(&meta)?;
        self.upsert_index(&meta)?;
        Ok(meta)
    }

    pub fn delete(&self, id: &str) -> Result<AgentChatMeta> {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut meta = self.get_meta(id)?;
        meta.deleted = true;
        meta.updated_at = Utc::now();
        self.write_meta(&meta)?;
        self.upsert_index(&meta)?;
        Ok(meta)
    }

    pub fn update_meta<F>(&self, id: &str, mutate: F) -> Result<AgentChatMeta>
    where
        F: FnOnce(&mut AgentChatMeta),
    {
        self.update_meta_inner(id, true, mutate)
    }

    fn update_meta_inner<F>(
        &self,
        id: &str,
        touch_updated_at: bool,
        mutate: F,
    ) -> Result<AgentChatMeta>
    where
        F: FnOnce(&mut AgentChatMeta),
    {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut meta = self.get_meta_unlocked(id)?;
        self.apply_live_seq(&mut meta);
        mutate(&mut meta);
        if touch_updated_at {
            meta.updated_at = Utc::now();
        }
        self.apply_live_seq(&mut meta);
        self.write_meta(&meta)?;
        self.upsert_index(&meta)?;
        Ok(meta)
    }

    pub fn append_record(&self, id: &str, record: &TranscriptEnvelope) -> Result<()> {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        self.append_record_unlocked(id, record)
    }

    fn append_record_unlocked(&self, id: &str, record: &TranscriptEnvelope) -> Result<()> {
        if matches!(record.event, TranscriptEvent::TurnCompleted { .. }) {
            self.materialize_leftovers_unlocked(id)?;
            append_jsonl(&self.transcript_path(id), record)?;
            return self.truncate_live_unlocked(id);
        }
        let path = match record.event {
            TranscriptEvent::TextChunk { .. } => self.live_path(id),
            _ => self.transcript_path(id),
        };
        append_jsonl(&path, record)
    }

    /// Persist `PartFinished` for leftover open text parts after a detached or
    /// crashed runtime, then truncate `live.jsonl`. Idempotent: already-finished
    /// parts are skipped. A crash between those two steps replays already
    /// materialized chunks; offset rule 2 ignores them.
    pub fn close_leftover_open_parts(&self, id: &str) -> Result<()> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        self.settle_live_unlocked(id)
    }

    fn settle_live_unlocked(&self, id: &str) -> Result<()> {
        if !live_file_has_bytes(&self.live_path(id)) {
            return Ok(());
        }
        self.materialize_leftovers_unlocked(id)?;
        self.truncate_live_unlocked(id)
    }

    fn materialize_leftovers_unlocked(&self, id: &str) -> Result<()> {
        let scan = leftover_open_text_parts(&self.transcript_path(id), &self.live_path(id))?;
        self.leftover_live_envelopes_read
            .fetch_add(scan.live_read, Ordering::SeqCst);
        self.leftover_transcript_envelopes_read
            .fetch_add(scan.transcript_read, Ordering::SeqCst);
        for (part_id, leftover) in scan.leftovers {
            self.append_record_unlocked(
                id,
                &TranscriptEnvelope::at(
                    leftover.turn_id,
                    leftover.first_at,
                    TranscriptEvent::PartFinished {
                        part_id,
                        message_id: leftover.message_id,
                        parent_part_id: leftover.parent_part_id,
                        ordinal: leftover.ordinal,
                        kind: leftover.kind,
                        text: leftover.text,
                        duration_ms: None,
                    },
                ),
            )?;
        }
        Ok(())
    }

    fn truncate_live_unlocked(&self, id: &str) -> Result<()> {
        let path = self.live_path(id);
        let file = File::create(&path).map_err(io_err)?;
        file.sync_all().map_err(io_err)?;
        Ok(())
    }

    fn transcript_path(&self, id: &str) -> PathBuf {
        self.dir_for(id).join("transcript.jsonl")
    }

    fn live_path(&self, id: &str) -> PathBuf {
        self.dir_for(id).join("live.jsonl")
    }

    pub fn read_queue(&self, id: &str) -> Result<Vec<QueueItem>> {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        self.read_queue_unlocked(id)
    }

    pub fn write_queue(&self, id: &str, items: &[QueueItem]) -> Result<()> {
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        self.write_queue_unlocked(id, items)
    }

    pub fn mutate_queue<F, T>(&self, id: &str, mutate: F) -> Result<T>
    where
        F: FnOnce(&mut Vec<QueueItem>) -> Result<T>,
    {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut items = self.read_queue_unlocked(id)?;
        let value = mutate(&mut items)?;
        self.write_queue_unlocked(id, &items)?;
        Ok(value)
    }

    fn read_queue_unlocked(&self, id: &str) -> Result<Vec<QueueItem>> {
        let path = self.dir_for(id).join("queue.json");
        if !path.exists() {
            return Ok(Vec::new());
        }
        read_json(&path)
    }

    fn write_queue_unlocked(&self, id: &str, items: &[QueueItem]) -> Result<()> {
        atomic_write_json(&self.dir_for(id).join("queue.json"), &items)
    }

    pub fn next_seq(&self, id: &str) -> Result<u64> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let mut seqs = self.seqs.lock().expect("agent chat seq map");
        let seq = seqs.entry(id.to_string()).or_insert_with(|| {
            self.get_meta_unlocked(id)
                .map(|meta| meta.last_event_seq)
                .unwrap_or(0)
        });
        *seq = seq.saturating_add(1);
        Ok(*seq)
    }

    pub fn persist_seq(&self, id: &str) -> Result<()> {
        require_chat_id(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let seq = self
            .seqs
            .lock()
            .expect("agent chat seq map")
            .get(id)
            .copied();
        let Some(seq) = seq else {
            return Ok(());
        };
        let mut meta = self.get_meta_unlocked(id)?;
        if meta.last_event_seq == seq {
            return Ok(());
        }
        meta.last_event_seq = seq;
        meta.updated_at = Utc::now();
        self.write_meta(&meta)
    }

    fn apply_live_seq(&self, meta: &mut AgentChatMeta) {
        if let Ok(seqs) = self.seqs.lock() {
            if let Some(seq) = seqs.get(&meta.id).copied() {
                if seq > meta.last_event_seq {
                    meta.last_event_seq = seq;
                }
            }
        }
    }

    fn get_meta_unlocked(&self, id: &str) -> Result<AgentChatMeta> {
        let path = self.dir_for(id).join("meta.json");
        if !path.exists() {
            return Err(ServiceError::NotFound(format!("agent chat {id}")));
        }
        let mut meta = read_json::<AgentChatMeta>(&path)?;
        meta.after_load();
        Ok(meta)
    }

    pub fn dir_for(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn save_attachment(&self, id: &str, filename: &str, data: &[u8]) -> Result<PathBuf> {
        require_chat_id(id)?;
        let _meta = self.get_meta(id)?;
        let lock = self.lock_arc(id);
        let _guard = lock.lock().expect("agent chat lock");
        let root = self.dir_for(id);
        let dir = root.join("attachments");
        fs::create_dir_all(&dir).map_err(io_err)?;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let safe_filename = filename.replace(['/', '\\', '\0'], "_");
        let path = dir.join(format!("{ts}_{safe_filename}"));
        if !path_or_existing_parent_within_root(&path, &root) {
            return Err(ServiceError::Validation(
                "attachment path escapes chat directory".into(),
            ));
        }
        fs::write(&path, data).map_err(io_err)?;
        Ok(path)
    }

    pub fn validate_attachment_paths(&self, id: &str, paths: &[String]) -> Result<()> {
        require_chat_id(id)?;
        if paths.is_empty() {
            return Ok(());
        }
        let root = self.dir_for(id);
        for path in paths {
            let candidate = PathBuf::from(path);
            if !path_within_root(&candidate, &root) {
                return Err(ServiceError::Validation(
                    "attachment is outside the chat directory".into(),
                ));
            }
            if !candidate.is_file() {
                return Err(ServiceError::Validation(format!(
                    "attachment not found: {path}"
                )));
            }
        }
        Ok(())
    }

    fn lock_arc(&self, id: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().expect("agent chat lock map");
        map.entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn write_meta(&self, meta: &AgentChatMeta) -> Result<()> {
        atomic_write_json(&self.dir_for(&meta.id).join("meta.json"), meta)
    }

    fn read_index(&self) -> Result<Vec<AgentChatIndexEntry>> {
        let path = self.root.join("index.json");
        if !path.exists() {
            return Ok(Vec::new());
        }
        read_json(&path)
    }

    fn upsert_index(&self, meta: &AgentChatMeta) -> Result<()> {
        let _guard = self.index_lock.lock().expect("index lock");
        let mut entries = self.read_index().unwrap_or_default();
        let entry = AgentChatIndexEntry::from(meta);
        if let Some(existing) = entries.iter_mut().find(|item| item.id == meta.id) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
        entries.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        atomic_write_json(&self.root.join("index.json"), &entries)
    }

    fn rebuild_index(&self) -> Result<Vec<AgentChatIndexEntry>> {
        let _guard = self.index_lock.lock().expect("index lock");
        let mut entries = Vec::new();
        if self.root.exists() {
            for dir in fs::read_dir(&self.root).map_err(io_err)? {
                let dir = dir.map_err(io_err)?;
                if !dir.path().is_dir() {
                    continue;
                }
                let meta_path = dir.path().join("meta.json");
                if !meta_path.exists() {
                    continue;
                }
                if let Ok(mut meta) = read_json::<AgentChatMeta>(&meta_path) {
                    meta.after_load();
                    entries.push(AgentChatIndexEntry::from(&meta));
                }
            }
        }
        entries.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        atomic_write_json(&self.root.join("index.json"), &entries)?;
        Ok(entries)
    }
}

fn last_pending_permission(path: &Path) -> Result<Option<super::types::PendingPermission>> {
    if !path.exists() {
        return Ok(None);
    }
    let file = File::open(path).map_err(io_err)?;
    let reader = BufReader::new(file);
    let mut pending = None;
    for line in reader.lines() {
        let line = line.map_err(io_err)?;
        let Some(record) = parse_transcript_envelope_line(&line) else {
            continue;
        };
        if let TranscriptEvent::Permission { request, .. } = record.event {
            pending = if request.status == "pending" {
                Some(request)
            } else {
                None
            };
        }
    }
    Ok(pending)
}

#[derive(Clone, Copy)]
struct PartPosition {
    ordinal: u32,
    opened_at: DateTime<Utc>,
}

#[derive(Default)]
struct TurnPartPositions {
    parts: HashMap<String, PartPosition>,
    plans: HashMap<String, PartPosition>,
    permissions: HashMap<String, PartPosition>,
}

impl TurnPartPositions {
    fn order_message(&self, message: &mut FoldedMessage) {
        let position = |part: &MessagePart| match part {
            MessagePart::Plan { .. } => self.plans.get(&message.id),
            MessagePart::Permission { request } => self.permissions.get(&request.request_id),
            _ => message_part_fold_id(part).and_then(|id| self.parts.get(id)),
        };
        let parts = std::mem::take(&mut message.parts);
        let mut seen = HashSet::new();
        // Older hosts restarted ordinals for each provider message. PartFinished
        // carries opening time even if it was appended late during settlement.
        let collision = parts
            .iter()
            .filter_map(position)
            .any(|pos| !seen.insert(pos.ordinal));
        message.parts = if collision {
            sort_positioned_parts(parts, |part| position(part).map(|pos| pos.opened_at))
        } else if seen.is_empty() {
            order_legacy_snapshot_parts(parts)
        } else {
            sort_positioned_parts(parts, |part| position(part).map(|pos| pos.ordinal))
        };
    }
}

type TranscriptPositions = HashMap<String, TurnPartPositions>;

pub fn fold_transcript(path: &Path) -> Result<Vec<FoldedTurn>> {
    let mut turns = Vec::new();
    let mut open_text: HashMap<String, HashSet<String>> = HashMap::new();
    let mut closed_parts: HashSet<String> = HashSet::new();
    let mut ordinals = TranscriptPositions::new();
    apply_jsonl_file(
        path,
        &mut turns,
        &mut open_text,
        &mut closed_parts,
        &mut ordinals,
    )?;
    finalize_folded_turns(&mut turns, &ordinals);
    Ok(turns)
}

fn fold_chat_dir(dir: &Path) -> Result<Vec<FoldedTurn>> {
    let mut transcript = Vec::new();
    let mut live = Vec::new();
    read_envelopes(&dir.join("transcript.jsonl"), &mut transcript)?;
    read_envelopes(&dir.join("live.jsonl"), &mut live)?;
    Ok(fold_envelopes(merge_live_into_transcript(transcript, live)))
}

/// Transcript append order is the order parts happened. `PartFinished` is
/// stamped with the text part's *open* time, which is earlier than tools that
/// ran while that part was still open. Sorting the whole log by timestamp
/// pulls the finished answer back in front of those tools, so a search ends
/// up under the reply and the reply is folded away.
///
/// Live text chunks are the exception: they sit in a second file and have to
/// be woven in by time. Equal timestamps stay with the transcript record
/// (stable with the old sort, which concatenated transcript then live).
pub(super) fn merge_live_into_transcript(
    transcript: Vec<TranscriptEnvelope>,
    mut live: Vec<TranscriptEnvelope>,
) -> Vec<TranscriptEnvelope> {
    live.sort_by_key(|left| left.timestamp);
    let mut merged = Vec::with_capacity(transcript.len() + live.len());
    let mut live_index = 0;
    for record in transcript {
        while live_index < live.len() && live[live_index].timestamp < record.timestamp {
            merged.push(live[live_index].clone());
            live_index += 1;
        }
        merged.push(record);
    }
    merged.extend(live.into_iter().skip(live_index));
    merged
}

fn materialize_text_part_from_envelopes(
    records: &[TranscriptEnvelope],
    want: &str,
) -> Option<MaterializedTextPart> {
    let mut found: Option<MaterializedTextPart> = None;
    for record in records {
        match &record.event {
            TranscriptEvent::TextChunk {
                part_id,
                message_id,
                parent_part_id,
                ordinal,
                kind,
                offset,
                text,
            } if part_id == want => {
                let entry = found.get_or_insert_with(|| MaterializedTextPart {
                    part_id: part_id.clone(),
                    message_id: message_id.clone(),
                    parent_part_id: parent_part_id.clone(),
                    ordinal: *ordinal,
                    kind: *kind,
                    text: String::new(),
                });
                entry.message_id = message_id.clone();
                entry.parent_part_id = parent_part_id.clone();
                entry.ordinal = *ordinal;
                entry.kind = *kind;
                apply_text_offset(&mut entry.text, *offset, text);
            }
            TranscriptEvent::PartFinished {
                part_id,
                message_id,
                parent_part_id,
                ordinal,
                kind,
                text,
                ..
            } if part_id == want => {
                found = Some(MaterializedTextPart {
                    part_id: part_id.clone(),
                    message_id: message_id.clone(),
                    parent_part_id: parent_part_id.clone(),
                    ordinal: *ordinal,
                    kind: *kind,
                    text: text.clone(),
                });
            }
            _ => {}
        }
    }
    found
}

pub(super) fn read_envelopes(path: &Path, out: &mut Vec<TranscriptEnvelope>) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let file = File::open(path).map_err(io_err)?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let line = line.map_err(io_err)?;
        if let Some(record) = parse_transcript_envelope_line(&line) {
            out.push(record);
        }
    }
    Ok(())
}

/// APP-068: skip a jsonl line that is not the current envelope. A truncated last
/// line from a killed API process must not fail the whole snapshot.
pub(super) fn parse_transcript_envelope_line(line: &str) -> Option<TranscriptEnvelope> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    match serde_json::from_str::<TranscriptEnvelope>(trimmed) {
        Ok(record) => Some(record),
        Err(error) => {
            tracing::warn!(
                %error,
                "skipping transcript jsonl line that is not a current envelope"
            );
            None
        }
    }
}

fn apply_jsonl_file(
    path: &Path,
    turns: &mut Vec<FoldedTurn>,
    open_text: &mut HashMap<String, HashSet<String>>,
    closed_parts: &mut HashSet<String>,
    ordinals: &mut TranscriptPositions,
) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let file = File::open(path).map_err(io_err)?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let line = line.map_err(io_err)?;
        let Some(record) = parse_transcript_envelope_line(&line) else {
            continue;
        };
        apply_record(turns, record, open_text, closed_parts, ordinals);
    }
    Ok(())
}

fn finalize_folded_turns(turns: &mut [FoldedTurn], ordinals: &TranscriptPositions) {
    let empty = TurnPartPositions::default();
    for turn in turns {
        let positions = ordinals.get(&turn.id).unwrap_or(&empty);
        for message in &mut turn.messages {
            if message.role == "assistant" {
                positions.order_message(message);
            }
        }
    }
}

pub fn fold_envelopes(envelopes: impl IntoIterator<Item = TranscriptEnvelope>) -> Vec<FoldedTurn> {
    let mut turns = Vec::new();
    let mut open_text: HashMap<String, HashSet<String>> = HashMap::new();
    let mut closed_parts: HashSet<String> = HashSet::new();
    let mut ordinals = TranscriptPositions::new();
    for envelope in envelopes {
        apply_record(
            &mut turns,
            envelope,
            &mut open_text,
            &mut closed_parts,
            &mut ordinals,
        );
    }
    finalize_folded_turns(&mut turns, &ordinals);
    turns
}

/// Fold host `AgentEvent` envelopes with the same `apply_record` path as jsonl.
pub fn fold_agent_events(envelopes: &[AgentEventEnvelope]) -> Vec<FoldedTurn> {
    fold_envelopes(agent_events_to_transcript(envelopes))
}

struct OpenTextPart {
    message_id: String,
    parent_part_id: Option<String>,
    ordinal: u32,
    kind: TextKind,
    text: String,
}

struct LeftoverOpenText {
    turn_id: String,
    message_id: String,
    parent_part_id: Option<String>,
    ordinal: u32,
    kind: TextKind,
    text: String,
    first_at: DateTime<Utc>,
}

struct LeftoverScan {
    leftovers: Vec<(String, LeftoverOpenText)>,
    live_read: u64,
    transcript_read: u64,
}

fn live_file_has_bytes(path: &Path) -> bool {
    path.metadata().map(|meta| meta.len() > 0).unwrap_or(false)
}

fn leftover_open_text_parts(transcript: &Path, live: &Path) -> Result<LeftoverScan> {
    if !live_file_has_bytes(live) {
        return Ok(LeftoverScan {
            leftovers: Vec::new(),
            live_read: 0,
            transcript_read: 0,
        });
    }
    let mut open: HashMap<String, LeftoverOpenText> = HashMap::new();
    let mut finished: HashSet<String> = HashSet::new();
    let live_read = scan_leftover_jsonl(live, &mut open, &mut finished)?;
    let mut transcript_read = 0u64;
    if !open.is_empty() {
        let mut tail = 0usize;
        let walk = for_each_jsonl_envelope_reverse(transcript, |record| {
            tail += 1;
            if let TranscriptEvent::PartFinished { part_id, .. } = record.event {
                open.remove(&part_id);
            }
            if open.is_empty() || tail >= LEFTOVER_TRANSCRIPT_TAIL_MAX {
                Ok(ReverseControl::Stop)
            } else {
                Ok(ReverseControl::Continue)
            }
        })?;
        transcript_read = walk.envelopes_read;
    }
    let mut leftovers: Vec<_> = open.into_iter().collect();
    leftovers.sort_by(|a, b| a.1.ordinal.cmp(&b.1.ordinal).then_with(|| a.0.cmp(&b.0)));
    Ok(LeftoverScan {
        leftovers,
        live_read,
        transcript_read,
    })
}

fn scan_leftover_jsonl(
    path: &Path,
    open: &mut HashMap<String, LeftoverOpenText>,
    finished: &mut HashSet<String>,
) -> Result<u64> {
    if !path.exists() {
        return Ok(0);
    }
    let file = File::open(path).map_err(io_err)?;
    let reader = BufReader::new(file);
    let mut read = 0u64;
    for line in reader.lines() {
        let line = line.map_err(io_err)?;
        let Some(record) = parse_transcript_envelope_line(&line) else {
            continue;
        };
        read += 1;
        let turn_id = record.turn_id.unwrap_or_else(|| "unknown".into());
        let first_at = record.timestamp;
        match record.event {
            TranscriptEvent::TextChunk {
                part_id,
                message_id,
                parent_part_id,
                ordinal,
                kind,
                offset,
                text,
            } => {
                if finished.contains(&part_id) {
                    continue;
                }
                let acc = open.entry(part_id).or_insert_with(|| LeftoverOpenText {
                    turn_id: turn_id.clone(),
                    message_id,
                    parent_part_id,
                    ordinal,
                    kind,
                    text: String::new(),
                    first_at,
                });
                acc.turn_id = turn_id;
                apply_text_offset(&mut acc.text, offset, &text);
            }
            TranscriptEvent::PartFinished { part_id, .. } => {
                finished.insert(part_id.clone());
                open.remove(&part_id);
            }
            _ => {}
        }
    }
    Ok(read)
}

fn envelope_time(envelope: &AgentEventEnvelope) -> DateTime<Utc> {
    envelope.timestamp.unwrap_or_else(Utc::now)
}

fn transcript_from_agent(
    envelope: &AgentEventEnvelope,
    turn_id: Option<String>,
    event: TranscriptEvent,
) -> TranscriptEnvelope {
    TranscriptEnvelope {
        event_id: envelope.event_id.clone(),
        turn_id,
        timestamp: envelope_time(envelope),
        event,
    }
}

fn turn_status_from_stop(stop: TurnStop) -> TurnStatus {
    match stop {
        TurnStop::Completed => TurnStatus::Completed,
        TurnStop::Canceled => TurnStatus::Canceled,
        TurnStop::Failed => TurnStatus::Failed,
    }
}

pub(crate) fn agent_events_to_transcript(
    envelopes: &[AgentEventEnvelope],
) -> Vec<TranscriptEnvelope> {
    let mut out = Vec::new();
    let mut open: HashMap<String, OpenTextPart> = HashMap::new();
    // Host-session imports see the same provider-local ordinals as live Chat.
    // Keep a part's first position through deltas, close and later tool updates.
    let mut part_ordinals = HashMap::new();
    for (index, envelope) in envelopes.iter().enumerate() {
        let event_ordinal = u32::try_from(index).unwrap_or(u32::MAX);
        let turn_id = envelope.turn_id.clone();
        let mut ordinal_for = |id| {
            *part_ordinals
                .entry((envelope.turn_id.as_deref(), id))
                .or_insert(event_ordinal)
        };
        match &envelope.payload {
            AgentEvent::TurnStarted { turn_id: started } => {
                out.push(transcript_from_agent(
                    envelope,
                    Some(started.clone()),
                    TranscriptEvent::TurnStarted,
                ));
            }
            AgentEvent::UserMessage {
                turn_id: user_turn,
                message_id,
                kind,
                text,
                attachments,
            } => {
                let turn = turn_id.clone().unwrap_or_else(|| user_turn.clone());
                out.push(transcript_from_agent(
                    envelope,
                    Some(turn),
                    TranscriptEvent::UserMessage {
                        message_id: message_id.clone(),
                        kind: *kind,
                        text: text.clone(),
                        attachments: attachments.clone(),
                    },
                ));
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
                let ordinal = ordinal_for(part_id.as_str());
                let acc = open.entry(part_id.clone()).or_insert_with(|| OpenTextPart {
                    message_id: message_id.clone(),
                    parent_part_id: parent_part_id.clone(),
                    ordinal,
                    kind: *kind,
                    text: String::new(),
                });
                apply_text_offset(&mut acc.text, *offset, text);
                out.push(transcript_from_agent(
                    envelope,
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: part_id.clone(),
                        message_id: message_id.clone(),
                        parent_part_id: parent_part_id.clone(),
                        ordinal,
                        kind: *kind,
                        offset: *offset,
                        text: text.clone(),
                    },
                ));
            }
            AgentEvent::PartClosed {
                part_id,
                duration_ms,
            } => {
                if let Some(acc) = open.remove(part_id) {
                    out.push(transcript_from_agent(
                        envelope,
                        turn_id,
                        TranscriptEvent::PartFinished {
                            part_id: part_id.clone(),
                            message_id: acc.message_id,
                            parent_part_id: acc.parent_part_id,
                            ordinal: acc.ordinal,
                            kind: acc.kind,
                            text: acc.text,
                            duration_ms: *duration_ms,
                        },
                    ));
                }
            }
            AgentEvent::ToolCallStarted { tool_call }
            | AgentEvent::ToolCallUpdated { tool_call }
            | AgentEvent::ToolCallCompleted { tool_call }
            | AgentEvent::ToolCallFailed { tool_call, .. } => {
                out.push(transcript_from_agent(
                    envelope,
                    turn_id,
                    TranscriptEvent::tool_call_with_ordinal(
                        ToolCallState::from(tool_call.clone()),
                        ordinal_for(tool_call.tool_call_id.as_str()),
                    ),
                ));
            }
            AgentEvent::PlanUpdated { plan } => {
                out.push(transcript_from_agent(
                    envelope,
                    turn_id,
                    TranscriptEvent::Plan {
                        plan: plan.clone(),
                        ordinal: Some(event_ordinal),
                    },
                ));
            }
            AgentEvent::PermissionRequested { request } => {
                out.push(transcript_from_agent(
                    envelope,
                    turn_id,
                    TranscriptEvent::Permission {
                        ordinal: Some(event_ordinal),
                        request: pending_from_agent_request(request, "pending"),
                    },
                ));
            }
            AgentEvent::PermissionResolved { request_id, .. } => {
                out.push(transcript_from_agent(
                    envelope,
                    turn_id,
                    TranscriptEvent::Permission {
                        ordinal: None,
                        request: PendingPermission {
                            request_id: request_id.clone(),
                            tool: String::new(),
                            description: String::new(),
                            content_markdown: None,
                            options: Vec::new(),
                            questions: Vec::new(),
                            plan_todos: Vec::new(),
                            status: "resolved".into(),
                        },
                    },
                ));
            }
            AgentEvent::TurnCompleted {
                turn_id: completed,
                stop,
            } => {
                out.push(transcript_from_agent(
                    envelope,
                    Some(completed.clone()),
                    TranscriptEvent::TurnCompleted {
                        status: turn_status_from_stop(*stop),
                        error: None,
                        worked_ms: None,
                        thinking_ms: None,
                        usage: None,
                    },
                ));
            }
            AgentEvent::TurnFailed {
                turn_id: failed,
                error,
            } => {
                out.push(transcript_from_agent(
                    envelope,
                    Some(failed.clone()),
                    TranscriptEvent::TurnCompleted {
                        status: TurnStatus::Failed,
                        error: Some(error.clone()),
                        worked_ms: None,
                        thinking_ms: None,
                        usage: None,
                    },
                ));
            }
            AgentEvent::TurnCanceled { turn_id: canceled } => {
                out.push(transcript_from_agent(
                    envelope,
                    Some(canceled.clone()),
                    TranscriptEvent::TurnCompleted {
                        status: TurnStatus::Canceled,
                        error: None,
                        worked_ms: None,
                        thinking_ms: None,
                        usage: None,
                    },
                ));
            }
            _ => {}
        }
    }
    out
}

fn apply_record(
    turns: &mut Vec<FoldedTurn>,
    envelope: TranscriptEnvelope,
    open_text: &mut HashMap<String, HashSet<String>>,
    closed_parts: &mut HashSet<String>,
    positions: &mut TranscriptPositions,
) {
    let turn_id = envelope.turn_id.clone().unwrap_or_else(|| "unknown".into());
    let created_at = envelope.timestamp;
    let mut record_position = |id: &str, ordinal: u32| {
        positions
            .entry(turn_id.clone())
            .or_default()
            .parts
            .entry(id.to_owned())
            .or_insert(PartPosition {
                ordinal,
                opened_at: created_at,
            });
    };
    match envelope.event {
        TranscriptEvent::TurnStarted => {
            if !turns.iter().any(|turn| turn.id == turn_id) {
                turns.push(FoldedTurn {
                    id: turn_id.clone(),
                    status: TurnStatus::Running,
                    messages: Vec::new(),
                    created_at,
                    last_event_at: Some(created_at),
                    ..Default::default()
                });
            }
        }
        TranscriptEvent::UserMessage {
            message_id,
            kind,
            text,
            attachments,
        } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            let mut parts = vec![MessagePart::Text {
                text,
                parent_tool_call_id: None,
                message_id: None,
            }];
            for path in attachments {
                parts.push(MessagePart::Attachment { path, name: None });
            }
            upsert_message(
                turn,
                FoldedMessage {
                    id: message_id,
                    role: "user".into(),
                    kind,
                    parts,
                    created_at,
                    streaming: false,
                    ..Default::default()
                },
            );
        }
        TranscriptEvent::UserCheckpoint { checkpoint_id } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            if let Some(user) = turn
                .messages
                .iter_mut()
                .find(|message| message.role == "user")
            {
                user.checkpoint_id = Some(checkpoint_id);
            }
        }
        TranscriptEvent::TextChunk {
            part_id,
            message_id,
            parent_part_id,
            ordinal,
            kind,
            offset,
            text,
        } => {
            record_position(&part_id, ordinal);
            let closed = closed_parts.contains(&part_id);
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_folded_text_part(
                turn,
                part_id,
                message_id,
                parent_part_id,
                kind,
                offset,
                text,
                created_at,
                None,
                closed,
                open_text,
            );
        }
        TranscriptEvent::PartFinished {
            part_id,
            message_id,
            parent_part_id,
            ordinal,
            kind,
            text,
            duration_ms,
        } => {
            record_position(&part_id, ordinal);
            closed_parts.insert(part_id.clone());
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_folded_text_part(
                turn,
                part_id,
                message_id,
                parent_part_id,
                kind,
                0,
                text,
                created_at,
                duration_ms,
                true,
                open_text,
            );
        }
        TranscriptEvent::ThinkingSnapshot {
            message_id,
            text,
            duration_ms,
            ..
        } => {
            let part_id = message_id.clone();
            closed_parts.insert(part_id.clone());
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_folded_text_part(
                turn,
                part_id,
                message_id,
                None,
                TextKind::Thinking,
                0,
                text,
                created_at,
                duration_ms,
                true,
                open_text,
            );
        }
        TranscriptEvent::AssistantSnapshot { message_id, text } => {
            let part_id = message_id.clone();
            closed_parts.insert(part_id.clone());
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_folded_text_part(
                turn,
                part_id,
                message_id,
                None,
                TextKind::Answer,
                0,
                text,
                created_at,
                None,
                true,
                open_text,
            );
        }
        TranscriptEvent::ToolCall { tool, ordinal } => {
            if let Some(ordinal) = ordinal {
                record_position(&tool.tool_call_id, ordinal);
            }
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_tool_call(turn, tool, created_at);
        }
        TranscriptEvent::Plan { plan, ordinal } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            let message = apply_plan(turn, plan, created_at);
            if let Some(ordinal) = ordinal {
                positions
                    .entry(turn_id.clone())
                    .or_default()
                    .plans
                    .entry(message.id.clone())
                    .or_insert(PartPosition {
                        ordinal,
                        opened_at: created_at,
                    });
            }
        }
        TranscriptEvent::Permission { request, ordinal } => {
            if let Some(ordinal) = ordinal {
                positions
                    .entry(turn_id.clone())
                    .or_default()
                    .permissions
                    .entry(request.request_id.clone())
                    .or_insert(PartPosition {
                        ordinal,
                        opened_at: created_at,
                    });
            }
            let turn = upsert_turn(turns, &turn_id, created_at);
            if request.status == "pending" {
                turn.status = TurnStatus::WaitingPermission;
            }
            apply_permission(turn, request, created_at);
        }
        TranscriptEvent::TurnCompleted {
            status,
            error,
            worked_ms,
            thinking_ms,
            usage,
            ..
        } => {
            if let Some(turn) = turns.iter_mut().find(|turn| turn.id == turn_id) {
                turn.status = status;
                turn.completed_at = Some(created_at);
                turn.worked_ms = worked_ms.filter(|ms| *ms > 0).or(turn.worked_ms);
                turn.thinking_ms = thinking_ms.filter(|ms| *ms > 0).or(turn.thinking_ms);
                if usage.is_some() {
                    turn.usage = usage;
                }
                if let Some(message) = error.filter(|value| !value.trim().is_empty()) {
                    turn.messages.push(FoldedMessage {
                        id: format!("error-{turn_id}"),
                        role: "assistant".into(),
                        parts: vec![MessagePart::Error { message }],
                        created_at,
                        ..FoldedMessage::default()
                    });
                }
            }
        }
        TranscriptEvent::Usage { usage } => {
            let parsed = crate::service::agent_chat::types::parse_turn_usage(&usage);
            let index = turns
                .iter()
                .position(|turn| turn.id == turn_id)
                .or_else(|| turns.len().checked_sub(1));
            if let Some(index) = index {
                if parsed.is_some() {
                    turns[index].usage = parsed;
                }
            }
        }
        TranscriptEvent::SessionLifecycle {
            message_id,
            action,
            status,
            duration_ms,
            error,
        } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_session_lifecycle(
                turn,
                message_id,
                action,
                status,
                duration_ms,
                error,
                created_at,
            );
        }
        TranscriptEvent::SessionConfigChange {
            message_id,
            model,
            mode,
        } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_session_config_change(turn, message_id, model, mode, created_at);
        }
        TranscriptEvent::SessionHint {
            message_id,
            tone,
            kind,
        } => {
            let turn = upsert_turn(turns, &turn_id, created_at);
            apply_session_hint(turn, message_id, tone, kind, created_at);
        }
    }
    if let Some(turn) = turns.iter_mut().rev().find(|turn| turn.id == turn_id) {
        turn.last_event_at = Some(
            turn.last_event_at
                .map_or(created_at, |prev| prev.max(created_at)),
        );
    }
}

/// Assistant still accepting new parts. A later user prompt closes it, so the
/// next reply starts a new message instead of splicing onto the previous one.
fn open_assistant_index(turn: &FoldedTurn) -> Option<usize> {
    let index = turn
        .messages
        .iter()
        .rposition(|message| message.role == "assistant")?;
    if turn
        .messages
        .iter()
        .skip(index + 1)
        .any(|message| message.role == "user")
    {
        return None;
    }
    Some(index)
}

fn assistant_message_index(turn: &FoldedTurn, message_id: &str) -> Option<usize> {
    turn.messages
        .iter()
        .rposition(|item| item.id == message_id)
        .or_else(|| open_assistant_index(turn))
}

fn message_index_with_tool(turn: &FoldedTurn, tool_call_id: &str) -> Option<usize> {
    turn.messages.iter().rposition(|message| {
        message.parts.iter().any(|item| {
            matches!(item, MessagePart::ToolCall { tool_call_id: id, .. } if id == tool_call_id)
        })
    })
}

fn message_index_with_permission(turn: &FoldedTurn, request_id: &str) -> Option<usize> {
    turn.messages.iter().rposition(|message| {
        message.parts.iter().any(|item| {
            matches!(
                item,
                MessagePart::Permission { request } if request.request_id == request_id
            )
        })
    })
}

fn note_message_activity(message: &mut FoldedMessage, at: chrono::DateTime<Utc>) {
    message.completed_at = Some(match message.completed_at {
        Some(prev) if prev > at => prev,
        _ => at,
    });
}

fn upsert_turn<'a>(
    turns: &'a mut Vec<FoldedTurn>,
    turn_id: &str,
    created_at: chrono::DateTime<Utc>,
) -> &'a mut FoldedTurn {
    if let Some(index) = turns.iter().position(|turn| turn.id == turn_id) {
        return &mut turns[index];
    }
    turns.push(FoldedTurn {
        id: turn_id.to_string(),
        status: TurnStatus::Running,
        messages: Vec::new(),
        created_at,
        ..Default::default()
    });
    turns.last_mut().expect("just pushed")
}

fn mark_thinking(turn: &mut FoldedTurn, at: chrono::DateTime<Utc>) {
    if turn.thinking_started_at.is_none() {
        turn.thinking_started_at = Some(at);
    }
    turn.thinking_ended_at = Some(at);
}

fn apply_thinking_timing(
    turn: &mut FoldedTurn,
    started_at: Option<chrono::DateTime<Utc>>,
    duration_ms: Option<u64>,
    at: chrono::DateTime<Utc>,
) {
    if let Some(start) = started_at {
        if turn.thinking_started_at.is_none() {
            turn.thinking_started_at = Some(start);
        }
        turn.thinking_ended_at = Some(at);
    } else {
        mark_thinking(turn, at);
    }
    if let Some(ms) = duration_ms.filter(|ms| *ms > 0) {
        turn.thinking_ms = Some(turn.thinking_ms.unwrap_or(0).saturating_add(ms));
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_folded_text_part(
    turn: &mut FoldedTurn,
    part_id: String,
    message_id: String,
    parent_part_id: Option<String>,
    kind: TextKind,
    offset: u64,
    text: String,
    created_at: chrono::DateTime<Utc>,
    duration_ms: Option<u64>,
    closed: bool,
    open_text: &mut HashMap<String, HashSet<String>>,
) {
    if kind == TextKind::Thinking {
        apply_thinking_timing(turn, None, duration_ms, created_at);
    }
    if assistant_message_index(turn, &message_id).is_none() {
        upsert_message(
            turn,
            FoldedMessage {
                id: message_id.clone(),
                role: "assistant".into(),
                kind: agent::UserMessageKind::Normal,
                parts: Vec::new(),
                created_at,
                streaming: false,
                ..Default::default()
            },
        );
    }
    let index = assistant_message_index(turn, &message_id).expect("assistant message");
    let tracking_id = part_id.clone();
    let message = &mut turn.messages[index];
    match kind {
        TextKind::Answer => {
            let existing = message.parts.iter_mut().find_map(|item| match item {
                MessagePart::Text {
                    text: existing,
                    parent_tool_call_id,
                    message_id: stored,
                } if stored.as_deref() == Some(part_id.as_str()) => {
                    Some((existing, parent_tool_call_id, stored))
                }
                _ => None,
            });
            if let Some((existing, parent, stored)) = existing {
                apply_text_offset(existing, offset, &text);
                *parent = parent_part_id;
                *stored = Some(part_id);
            } else {
                let mut body = String::new();
                apply_text_offset(&mut body, offset, &text);
                message.parts.push(MessagePart::Text {
                    text: body,
                    parent_tool_call_id: parent_part_id,
                    message_id: Some(part_id),
                });
            }
        }
        TextKind::Thinking => {
            let existing = message.parts.iter_mut().find_map(|item| match item {
                MessagePart::Thinking {
                    text: existing,
                    tool_call_id,
                    parent_tool_call_id,
                    duration_ms: existing_duration,
                } if tool_call_id.as_deref() == Some(part_id.as_str()) => Some((
                    existing,
                    tool_call_id,
                    parent_tool_call_id,
                    existing_duration,
                )),
                _ => None,
            });
            if let Some((existing, tool_call_id, parent, existing_duration)) = existing {
                apply_text_offset(existing, offset, &text);
                *tool_call_id = Some(part_id);
                *parent = parent_part_id;
                if duration_ms.is_some() {
                    *existing_duration = duration_ms;
                }
            } else {
                let mut body = String::new();
                apply_text_offset(&mut body, offset, &text);
                message.parts.push(MessagePart::Thinking {
                    text: body,
                    tool_call_id: Some(part_id),
                    duration_ms,
                    parent_tool_call_id: parent_part_id,
                });
            }
        }
    }
    let open_parts = open_text.entry(message_id).or_default();
    if closed {
        open_parts.remove(&tracking_id);
    } else {
        open_parts.insert(tracking_id);
    }
    message.streaming = !open_parts.is_empty();
    note_message_activity(message, created_at);
}

fn apply_session_lifecycle(
    turn: &mut FoldedTurn,
    message_id: String,
    action: SessionLifecycleAction,
    status: SessionLifecycleStatus,
    duration_ms: Option<u64>,
    error: Option<String>,
    created_at: chrono::DateTime<Utc>,
) {
    let part = MessagePart::SessionLifecycle {
        action,
        status,
        duration_ms,
        error,
    };
    if let Some(index) = assistant_message_index(turn, &message_id) {
        let message = &mut turn.messages[index];
        if let Some(existing) = message
            .parts
            .iter_mut()
            .find(|item| matches!(item, MessagePart::SessionLifecycle { .. }))
        {
            *existing = part;
            return;
        }
        message.parts.insert(0, part);
        return;
    }
    upsert_message(
        turn,
        FoldedMessage {
            id: message_id,
            role: "assistant".into(),
            kind: agent::UserMessageKind::Normal,
            parts: vec![part],
            created_at,
            streaming: false,
            ..Default::default()
        },
    );
}

fn apply_session_config_change(
    turn: &mut FoldedTurn,
    message_id: String,
    model: Option<super::types::SessionConfigValueChange>,
    mode: Option<super::types::SessionConfigValueChange>,
    created_at: chrono::DateTime<Utc>,
) {
    let part = MessagePart::SessionConfigChange { model, mode };
    if let Some(index) = assistant_message_index(turn, &message_id) {
        let message = &mut turn.messages[index];
        if let Some(existing) = message
            .parts
            .iter_mut()
            .find(|item| matches!(item, MessagePart::SessionConfigChange { .. }))
        {
            *existing = part;
            return;
        }
        let insert_at = message
            .parts
            .iter()
            .rposition(|item| matches!(item, MessagePart::SessionLifecycle { .. }))
            .map(|index| index + 1)
            .unwrap_or(0);
        message.parts.insert(insert_at, part);
        return;
    }
    upsert_message(
        turn,
        FoldedMessage {
            id: message_id,
            role: "assistant".into(),
            kind: agent::UserMessageKind::Normal,
            parts: vec![part],
            created_at,
            streaming: false,
            ..Default::default()
        },
    );
}

fn apply_session_hint(
    turn: &mut FoldedTurn,
    message_id: String,
    tone: SessionHintTone,
    kind: String,
    created_at: chrono::DateTime<Utc>,
) {
    let part = MessagePart::SessionHint {
        tone,
        kind: kind.clone(),
    };
    if let Some(index) = assistant_message_index(turn, &message_id) {
        let message = &mut turn.messages[index];
        if let Some(existing) = message.parts.iter_mut().find(|item| {
            matches!(item, MessagePart::SessionHint { kind: existing_kind, .. } if existing_kind == &kind)
        }) {
            *existing = part;
            return;
        }
        let insert_at = message
            .parts
            .iter()
            .rposition(|item| {
                matches!(
                    item,
                    MessagePart::SessionLifecycle { .. }
                        | MessagePart::SessionConfigChange { .. }
                        | MessagePart::SessionHint { .. }
                )
            })
            .map(|index| index + 1)
            .unwrap_or(0);
        message.parts.insert(insert_at, part);
        return;
    }
    upsert_message(
        turn,
        FoldedMessage {
            id: message_id,
            role: "assistant".into(),
            kind: agent::UserMessageKind::Normal,
            parts: vec![part],
            created_at,
            streaming: false,
            ..Default::default()
        },
    );
}

fn pending_from_agent_request(request: &AgentPermissionRequest, status: &str) -> PendingPermission {
    PendingPermission {
        request_id: request.request_id.clone(),
        tool: request.tool.clone(),
        description: request.description.clone(),
        content_markdown: request.content_markdown.clone(),
        options: request.options.clone(),
        questions: request.questions.clone(),
        plan_todos: request.plan_todos.clone(),
        status: status.into(),
    }
}

fn apply_permission(
    turn: &mut FoldedTurn,
    request: PendingPermission,
    created_at: chrono::DateTime<Utc>,
) {
    let request_id = request.request_id.clone();
    // An existing request stays on its message. A new one joins the open reply,
    // which a later user prompt has already closed.
    let index =
        message_index_with_permission(turn, &request_id).or_else(|| open_assistant_index(turn));
    if let Some(index) = index {
        let message = &mut turn.messages[index];
        if let Some(existing) = message.parts.iter_mut().find_map(|part| match part {
            MessagePart::Permission { request: current } if current.request_id == request_id => {
                Some(current)
            }
            _ => None,
        }) {
            if !request.tool.is_empty() {
                existing.tool = request.tool;
                existing.description = request.description;
                existing.content_markdown = request.content_markdown;
                existing.options = request.options;
                existing.questions = request.questions;
                existing.plan_todos = request.plan_todos;
            }
            if !request.status.is_empty() {
                existing.status = request.status;
            }
            note_message_activity(message, created_at);
            return;
        }
        message.parts.push(MessagePart::Permission { request });
        note_message_activity(message, created_at);
        return;
    }
    let mut created = FoldedMessage {
        id: format!("permission-{}", turn.id),
        role: "assistant".into(),
        kind: agent::UserMessageKind::Normal,
        parts: vec![MessagePart::Permission { request }],
        created_at,
        streaming: false,
        ..Default::default()
    };
    note_message_activity(&mut created, created_at);
    upsert_message(turn, created);
}

fn apply_plan(
    turn: &mut FoldedTurn,
    plan: serde_json::Value,
    created_at: chrono::DateTime<Utc>,
) -> &FoldedMessage {
    let part = MessagePart::Plan { plan };
    if let Some(index) = open_assistant_index(turn) {
        let message = &mut turn.messages[index];
        if let Some(existing) = message
            .parts
            .iter_mut()
            .find(|item| matches!(item, MessagePart::Plan { .. }))
        {
            *existing = part;
            note_message_activity(message, created_at);
            return message;
        }
        message.parts.push(part);
        note_message_activity(message, created_at);
        return message;
    }
    let mut created = FoldedMessage {
        id: format!("plan-{}", turn.id),
        role: "assistant".into(),
        kind: agent::UserMessageKind::Normal,
        parts: vec![part],
        created_at,
        streaming: false,
        ..Default::default()
    };
    note_message_activity(&mut created, created_at);
    upsert_message(turn, created)
}

fn apply_tool_call(turn: &mut FoldedTurn, tool: ToolCallState, created_at: chrono::DateTime<Utc>) {
    let tool_call_id = tool.tool_call_id.clone();
    let index = message_index_with_tool(turn, &tool_call_id).or_else(|| open_assistant_index(turn));
    if let Some(index) = index {
        let message = &mut turn.messages[index];
        if let Some(existing) = message.parts.iter_mut().find(|item| {
            matches!(item, MessagePart::ToolCall { tool_call_id: id, .. } if id == &tool_call_id)
        }) {
            *existing = match ToolCallState::from_message_part(existing) {
                Some(prior) => ToolCallState::merge(&prior, tool).to_message_part(),
                None => tool.to_message_part(),
            };
            note_message_activity(message, created_at);
            return;
        }
        message.parts.push(tool.to_message_part());
        note_message_activity(message, created_at);
        return;
    }
    let mut created = FoldedMessage {
        id: format!("tool-{tool_call_id}"),
        role: "assistant".into(),
        kind: agent::UserMessageKind::Normal,
        parts: vec![tool.to_message_part()],
        created_at,
        streaming: false,
        ..Default::default()
    };
    note_message_activity(&mut created, created_at);
    upsert_message(turn, created);
}

fn upsert_message(turn: &mut FoldedTurn, message: FoldedMessage) -> &FoldedMessage {
    if let Some(index) = turn.messages.iter().position(|item| item.id == message.id) {
        turn.messages[index] = message;
        &turn.messages[index]
    } else {
        turn.messages.push(message);
        turn.messages.last().expect("just inserted")
    }
}

const MD_LIVE_MARKER_SCAN_MAX_BYTES: usize = 256 * 1024;

fn jsonl_looks_like_md_live(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut seen = 0usize;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        let n = match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        seen = seen.saturating_add(n);
        if agent_chat_text_looks_like_md_live(&line) {
            return true;
        }
        if seen >= MD_LIVE_MARKER_SCAN_MAX_BYTES {
            break;
        }
    }
    false
}

fn require_chat_id(id: &str) -> Result<()> {
    uuid::Uuid::parse_str(id)
        .map(|_| ())
        .map_err(|_| ServiceError::Validation("chat id must be a UUID".into()))
}

fn append_jsonl(path: &Path, record: &TranscriptEnvelope) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io_err)?;
    serde_json::to_writer(&mut file, record).map_err(|e| {
        ServiceError::Processing(format!("failed to serialize transcript record: {e}"))
    })?;
    file.write_all(b"\n").map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let tmp = path.with_file_name(format!(
        "{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file")
    ));
    let body = serde_json::to_vec_pretty(value)
        .map_err(|e| ServiceError::Processing(format!("json encode: {e}")))?;
    {
        let mut file = File::create(&tmp).map_err(io_err)?;
        file.write_all(&body).map_err(io_err)?;
        file.sync_all().map_err(io_err)?;
    }
    fs::rename(&tmp, path).map_err(io_err)?;
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(io_err)?;
    serde_json::from_str(&text)
        .map_err(|e| ServiceError::Processing(format!("invalid json {}: {e}", path.display())))
}

fn io_err(error: std::io::Error) -> ServiceError {
    ServiceError::Processing(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::agent_chat::types::{
        AgentChatOrigin, SessionConfigValueChange, TranscriptEnvelope, TranscriptEvent,
        AGENT_CHAT_SOURCE_MD_LIVE,
    };
    use agent::{
        AgentAskQuestion, AgentEvent, AgentEventEnvelope, AgentPermissionRequest, AgentTool,
        AgentToolKind, AgentToolParams, AgentToolResult, AgentToolStatus, UserMessageKind,
    };

    fn rec(turn_id: impl Into<String>, event: TranscriptEvent) -> TranscriptEnvelope {
        TranscriptEnvelope::new(turn_id, event)
    }

    fn rec_at(
        turn_id: impl Into<String>,
        timestamp: chrono::DateTime<Utc>,
        event: TranscriptEvent,
    ) -> TranscriptEnvelope {
        TranscriptEnvelope::at(turn_id, timestamp, event)
    }

    fn read_tool(
        id: &str,
        status: AgentToolStatus,
        params: AgentToolParams,
        result: Option<AgentToolResult>,
    ) -> ToolCallState {
        AgentTool {
            tool_call_id: id.into(),
            parent_tool_call_id: None,
            name: "Read".into(),
            title: Some("Read file".into()),
            kind: AgentToolKind::Read,
            status,
            params,
            result,
        }
        .into()
    }

    fn store() -> (tempfile::TempDir, AgentChatStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = AgentChatStore::new(dir.path().to_path_buf());
        (dir, store)
    }

    fn create(store: &AgentChatStore, cwd: &str) -> AgentChatMeta {
        store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: cwd.into(),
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
            .unwrap()
    }

    #[test]
    fn save_attachment_stays_in_chat_dir() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let path = store
            .save_attachment(&meta.id, "note.txt", b"hello")
            .unwrap();
        assert!(path.starts_with(store.dir_for(&meta.id).join("attachments")));
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        store
            .validate_attachment_paths(&meta.id, &[path.to_string_lossy().into()])
            .unwrap();
        let escaped = _dir.path().join("outside.txt");
        fs::write(&escaped, b"nope").unwrap();
        assert!(store
            .validate_attachment_paths(&meta.id, &[escaped.to_string_lossy().into()])
            .is_err());
    }

    #[test]
    fn s3_chat_id_is_not_persistence_handle() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        assert!(uuid::Uuid::parse_str(&meta.id).is_ok());
        assert!(meta.persistence_handle.is_none());
        assert_ne!(meta.persistence_handle.as_deref(), Some(meta.id.as_str()));
        let on_disk: AgentChatMeta = serde_json::from_str(
            &fs::read_to_string(store.dir_for(&meta.id).join("meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(on_disk.id, meta.id);
        assert!(on_disk.persistence_handle.is_none());
    }

    #[test]
    fn app069_regression_old_meta_without_rewind_view_or_parent_loads() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let path = store.dir_for(&meta.id).join("meta.json");
        let loaded = store.get_meta(&meta.id).unwrap();
        assert!(loaded.parent_chat_id.is_none());
        assert!(loaded.rewind_view.is_none());
        let raw = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let mut object = value.as_object().cloned().unwrap();
        object.remove("parent_chat_id");
        object.remove("rewind_view");
        object.remove("pending_session_op");
        fs::write(&path, serde_json::to_string(&object).unwrap()).unwrap();
        let again = store.get_meta(&meta.id).unwrap();
        assert!(again.parent_chat_id.is_none());
        assert!(again.rewind_view.is_none());
        assert!(again.pending_session_op.is_none());
    }

    #[test]
    fn app069_s14_rewind_view_omits_turns_after_until_id() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        store
            .append_record(&meta.id, &rec("turn-1", TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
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
        store
            .append_record(&meta.id, &rec("turn-2", TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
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
        store
            .update_meta(&meta.id, |row| {
                row.rewind_view = Some(super::super::types::RewindView {
                    until_turn_id: "turn-1".into(),
                });
            })
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].id, "u1");
        let jsonl = fs::read_to_string(store.dir_for(&meta.id).join("transcript.jsonl")).unwrap();
        assert!(jsonl.contains("second"));
        store
            .update_meta(&meta.id, |row| {
                row.rewind_view = None;
            })
            .unwrap();
        let restored = store.get_snapshot(&meta.id).unwrap();
        assert!(restored.messages.iter().any(|message| message.id == "u1"));
        assert!(restored.messages.iter().any(|message| message.id == "u2"));
        let jsonl_after =
            fs::read_to_string(store.dir_for(&meta.id).join("transcript.jsonl")).unwrap();
        assert_eq!(jsonl, jsonl_after);
    }

    #[test]
    fn old_meta_without_descriptor_deserializes_stub_and_rewrite_drops_legacy_keys() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let path = store.dir_for(&meta.id).join("meta.json");
        fs::write(
            &path,
            serde_json::json!({
                "id": meta.id,
                "created_at": meta.created_at,
                "updated_at": meta.updated_at,
                "cwd": "/tmp/a",
                "provider_id": "claude",
                "supports_steer": true,
                "session_config_options": { "models": [{ "id": "opus", "name": "Opus" }] },
                "selected_model": "opus",
                "selected_thinking": "high",
                "selected_mode": "plan",
                "applied_model": "opus"
            })
            .to_string(),
        )
        .unwrap();
        let loaded = store.get_meta(&meta.id).unwrap();
        assert_eq!(loaded.descriptor.identity.id, "claude");
        assert!(loaded.descriptor.current_config.model.is_none());
        assert!(loaded.descriptor.supported_options.models.is_empty());
        assert_eq!(loaded.applied_model.as_deref(), Some("opus"));
        store.update_meta(&meta.id, |_| {}).unwrap();
        let rewritten = fs::read_to_string(&path).unwrap();
        assert!(!rewritten.contains("selected_model"));
        assert!(!rewritten.contains("supports_steer"));
        assert!(!rewritten.contains("session_config_options"));
        assert!(!rewritten.contains("selected_thinking"));
        assert!(!rewritten.contains("selected_mode"));
        assert!(rewritten.contains("\"descriptor\""));
        let persisted: AgentChatMeta = serde_json::from_str(&rewritten).unwrap();
        assert!(persisted.descriptor.current_config.model.is_none());
    }

    #[test]
    fn fold_skips_jsonl_lines_that_are_not_current_envelopes() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let path = store.dir_for(&meta.id).join("transcript.jsonl");
        let valid = rec(
            "t1",
            TranscriptEvent::UserMessage {
                message_id: "u1".into(),
                kind: UserMessageKind::Normal,
                text: "hello".into(),
                attachments: Vec::new(),
            },
        );
        let valid_line = serde_json::to_string(&valid).unwrap();
        fs::write(
            &path,
            format!(
                "{{\"type\":\"tool_call\",\"turn_id\":\"t1\",\"tool_call\":{{\"tool_call_id\":\"old\"}}}}\n{valid_line}\n{{\"event\":\"truncated\"\n"
            ),
        )
        .unwrap();
        let snapshot = store.get_snapshot(&meta.id).expect("skip bad jsonl lines");
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].role, "user");
        assert!(snapshot.messages[0]
            .parts
            .iter()
            .any(|part| matches!(part, MessagePart::Text { text, .. } if text == "hello")));
    }

    #[test]
    fn legacy_snapshots_fold_into_thinking_and_answer() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let path = store.dir_for(&meta.id).join("transcript.jsonl");
        fs::write(
            &path,
            concat!(
                "{\"event_id\":\"e1\",\"turn_id\":\"t1\",\"timestamp\":\"2026-09-18T02:32:32Z\",\"event\":{\"type\":\"turn_started\"}}\n",
                "{\"event_id\":\"e2\",\"turn_id\":\"t1\",\"timestamp\":\"2026-09-18T02:32:33Z\",\"event\":{\"type\":\"user_message\",\"message_id\":\"u1\",\"kind\":\"normal\",\"text\":\"Reply with exactly: ok\",\"attachments\":[]}}\n",
                "{\"event_id\":\"e3\",\"turn_id\":\"t1\",\"timestamp\":\"2026-09-18T02:32:35Z\",\"event\":{\"type\":\"thinking_snapshot\",\"message_id\":\"th1\",\"text\":\"think\",\"started_at\":\"2026-09-18T02:32:35.170853625Z\",\"duration_ms\":3677}}\n",
                "{\"event_id\":\"e4\",\"turn_id\":\"t1\",\"timestamp\":\"2026-09-18T02:32:36Z\",\"event\":{\"type\":\"assistant_snapshot\",\"message_id\":\"a1\",\"text\":\"ok\"}}\n",
                "{\"event_id\":\"e5\",\"turn_id\":\"t1\",\"timestamp\":\"2026-09-18T02:32:37Z\",\"event\":{\"type\":\"assistant_snapshot\",\"message_id\":\"a1\",\"text\":\"ok\"}}\n",
            ),
        )
        .unwrap();
        let snapshot = store.get_snapshot(&meta.id).expect("legacy snapshots load");
        assert_eq!(snapshot.messages.len(), 2);
        match &snapshot.messages[1].parts[..] {
            [MessagePart::Thinking {
                text, duration_ms, ..
            }, MessagePart::Text { text: answer, .. }] => {
                assert_eq!(text, "think");
                assert_eq!(*duration_ms, Some(3677));
                assert_eq!(answer, "ok");
            }
            other => panic!("expected thinking then answer, got {other:?}"),
        }
    }

    #[test]
    fn available_commands_round_trip_on_meta() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        store
            .update_meta(&meta.id, |row| {
                row.available_commands = vec![agent::AgentAvailableCommand {
                    name: "plan".into(),
                    description: "Create a plan".into(),
                    hint: Some("what to plan".into()),
                }];
            })
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        assert_eq!(snapshot.meta.available_commands.len(), 1);
        assert_eq!(snapshot.meta.available_commands[0].name, "plan");
        assert_eq!(
            snapshot.meta.available_commands[0].hint.as_deref(),
            Some("what to plan")
        );
    }

    #[test]
    fn s4_get_folds_transcript_without_provider() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "turn-1".to_string();
        store
            .append_record(
                &meta.id,
                &rec(turn_id.clone(), TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id.clone(),
                    TranscriptEvent::UserMessage {
                        message_id: "m1".into(),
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
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "m2".into(),
                        message_id: "m2".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "world".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        assert_eq!(snapshot.messages.len(), 2);
        match &snapshot.messages[1].parts[0] {
            MessagePart::Text { text, .. } => assert_eq!(text, "world"),
            other => panic!("expected text part, got {other:?}"),
        }
    }

    #[test]
    fn assistant_snapshot_keeps_tool_parts() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::Read {
                                path: String::new(),
                                offset: None,
                                limit: None,
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "tool-tool-1".to_string(),
                        message_id: "tool-tool-1".to_string(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "done".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let parts = &snapshot.messages[0].parts;
        assert!(
            parts
                .iter()
                .any(|part| matches!(part, MessagePart::ToolCall { tool_call_id, .. } if tool_call_id == "tool-1")),
            "tool part dropped: {parts:?}"
        );
        assert!(
            parts
                .iter()
                .any(|part| matches!(part, MessagePart::Text { text, .. } if text == "done")),
            "text part missing: {parts:?}"
        );
        let tool_index = parts.iter().position(|part| {
            matches!(part, MessagePart::ToolCall { tool_call_id, .. } if tool_call_id == "tool-1")
        });
        let text_index = parts
            .iter()
            .position(|part| matches!(part, MessagePart::Text { text, .. } if text == "done"));
        assert!(
            tool_index.is_some_and(|tool| text_index.is_some_and(|text| tool < text)),
            "process parts should stay above the final answer: {parts:?}"
        );
    }

    #[test]
    fn assistant_snapshot_keeps_mid_turn_text_when_message_id_changes() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "looking".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::Read {
                                path: String::new(),
                                offset: None,
                                limit: None,
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a2".into(),
                        message_id: "a2".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "final".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let kinds: Vec<&str> = snapshot.messages[0]
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::ToolCall { .. } => "tool",
                MessagePart::Text { text, .. } => text.as_str(),
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["looking", "tool", "final"]);
    }

    #[test]
    fn assistant_snapshot_prefix_growth_after_tools_does_not_duplicate() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::SessionLifecycle {
                        message_id: "session-1".into(),
                        action: SessionLifecycleAction::Create,
                        status: SessionLifecycleStatus::Running,
                        duration_ms: None,
                        error: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "先从 tabs 看创建、关闭和重启后恢复时有".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::Read {
                                path: String::new(),
                                offset: None,
                                limit: None,
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "先从 tabs 看创建、关闭和重启后恢复时有没有串数据。".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let texts: Vec<&str> = snapshot.messages[0]
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            ["先从 tabs 看创建、关闭和重启后恢复时有没有串数据。"]
        );
    }

    #[test]
    fn fold_agent_events_keeps_ask_permission_parts() {
        let turns = fold_agent_events(&[
            AgentEventEnvelope::new(
                Some("t1".into()),
                AgentEvent::PermissionRequested {
                    request: AgentPermissionRequest {
                        request_id: "ask-1".into(),
                        tool: "AskUserQuestion".into(),
                        description: "Next?".into(),
                        content_markdown: None,
                        options: Vec::new(),
                        questions: vec![AgentAskQuestion {
                            id: "q1".into(),
                            prompt: "Next?".into(),
                            options: vec!["Plan".into(), "Skill".into()],
                        }],
                        plan_todos: Vec::new(),
                    },
                },
            ),
            AgentEventEnvelope::new(
                Some("t1".into()),
                AgentEvent::PermissionResolved {
                    request_id: "ask-1".into(),
                    option_id: "Plan".into(),
                },
            ),
        ]);
        let (messages, _, _) = flatten_messages(turns);
        let permission = messages
            .iter()
            .find_map(|message| {
                message.parts.iter().find_map(|part| match part {
                    MessagePart::Permission { request } => Some(request),
                    _ => None,
                })
            })
            .expect("permission part");
        assert_eq!(permission.request_id, "ask-1");
        assert_eq!(permission.tool, "AskUserQuestion");
        assert_eq!(permission.status, "resolved");
        assert_eq!(permission.questions[0].prompt, "Next?");
    }

    #[test]
    fn fold_agent_events_uses_prompt_to_complete_timing() {
        let start = chrono::DateTime::parse_from_rfc3339("2026-04-01T10:00:01Z")
            .unwrap()
            .with_timezone(&Utc);
        let end = chrono::DateTime::parse_from_rfc3339("2026-04-01T10:00:09Z")
            .unwrap()
            .with_timezone(&Utc);
        let turns = fold_agent_events(&[
            AgentEventEnvelope::at(
                Some("t1".into()),
                Some(start),
                AgentEvent::UserMessage {
                    turn_id: "t1".into(),
                    message_id: "u1".into(),
                    kind: UserMessageKind::Normal,
                    text: "hi".into(),
                    attachments: Vec::new(),
                },
            ),
            AgentEventEnvelope::at(
                Some("t1".into()),
                Some(end),
                AgentEvent::TextChunk {
                    part_id: "a1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "hello".into(),
                },
            ),
            AgentEventEnvelope::at(
                Some("t1".into()),
                Some(end),
                AgentEvent::PartClosed {
                    part_id: "a1".into(),
                    duration_ms: None,
                },
            ),
            AgentEventEnvelope::at(
                Some("t1".into()),
                Some(end),
                AgentEvent::TurnCompleted {
                    turn_id: "t1".into(),
                    stop: agent::TurnStop::Completed,
                },
            ),
        ]);
        let (messages, _, _) = flatten_messages(turns);
        let assistant = messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        assert_eq!(assistant.worked_ms, Some(8_000));
        assert_eq!(assistant.completed_at, Some(end));
        assert_eq!(messages[0].created_at, start);
    }

    #[test]
    fn fold_agent_events_keeps_later_prompt_after_its_reply() {
        fn at(stamp: &str) -> chrono::DateTime<Utc> {
            chrono::DateTime::parse_from_rfc3339(stamp)
                .unwrap()
                .with_timezone(&Utc)
        }
        fn tool(id: &str, name: &str, kind: AgentToolKind) -> AgentTool {
            AgentTool {
                tool_call_id: id.into(),
                parent_tool_call_id: None,
                name: name.into(),
                title: None,
                kind,
                status: AgentToolStatus::Completed,
                params: AgentToolParams::Read {
                    path: id.into(),
                    offset: None,
                    limit: None,
                },
                result: None,
            }
        }
        let fix_at = at("2026-04-01T10:00:00Z");
        let read_at = at("2026-04-01T10:05:00Z");
        let done_at = at("2026-04-01T10:15:00Z");
        let push_at = at("2026-04-01T10:15:20Z");
        let late_read_at = at("2026-04-01T10:15:22Z");
        let exec_at = at("2026-04-01T10:15:30Z");
        let pushed_at = at("2026-04-01T10:15:40Z");
        let end_at = at("2026-04-01T10:15:45Z");
        let turns = fold_agent_events(&[
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(fix_at),
                AgentEvent::UserMessage {
                    turn_id: "session".into(),
                    message_id: "u-fix".into(),
                    kind: UserMessageKind::Normal,
                    text: "fix".into(),
                    attachments: Vec::new(),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(read_at),
                AgentEvent::ToolCallCompleted {
                    tool_call: tool("read-1", "Read", AgentToolKind::Read),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(done_at),
                AgentEvent::TextChunk {
                    part_id: "a-done".into(),
                    message_id: "a-done".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "done".into(),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(done_at),
                AgentEvent::PartClosed {
                    part_id: "a-done".into(),
                    duration_ms: None,
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(push_at),
                AgentEvent::UserMessage {
                    turn_id: "session".into(),
                    message_id: "u-push".into(),
                    kind: UserMessageKind::Normal,
                    text: "push".into(),
                    attachments: Vec::new(),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(late_read_at),
                AgentEvent::ToolCallCompleted {
                    tool_call: tool("read-1", "Read", AgentToolKind::Read),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(exec_at),
                AgentEvent::ToolCallCompleted {
                    tool_call: tool("exec-1", "Bash", AgentToolKind::Execute),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(pushed_at),
                AgentEvent::TextChunk {
                    part_id: "a-pushed".into(),
                    message_id: "a-pushed".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    offset: 0,
                    text: "pushed".into(),
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(pushed_at),
                AgentEvent::PartClosed {
                    part_id: "a-pushed".into(),
                    duration_ms: None,
                },
            ),
            AgentEventEnvelope::at(
                Some("session".into()),
                Some(end_at),
                AgentEvent::TurnCompleted {
                    turn_id: "session".into(),
                    stop: agent::TurnStop::Completed,
                },
            ),
        ]);
        let (messages, _, _) = flatten_messages(turns);
        let roles: Vec<&str> = messages
            .iter()
            .map(|message| message.role.as_str())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
        let text_of = |message: &FoldedMessage| -> Vec<String> {
            message
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let tools_of = |message: &FoldedMessage| -> Vec<String> {
            message
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::ToolCall { tool_call_id, .. } => Some(tool_call_id.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(text_of(&messages[1]), ["done"]);
        assert_eq!(tools_of(&messages[1]), ["read-1"]);
        assert_eq!(text_of(&messages[3]), ["pushed"]);
        assert_eq!(tools_of(&messages[3]), ["exec-1"]);
        assert_eq!(messages[1].worked_ms, Some(920_000));
        assert_eq!(messages[3].worked_ms, Some(25_000));
    }

    #[test]
    fn tool_call_update_keeps_params_when_later_event_omits_them() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Running,
                            AgentToolParams::Read {
                                path: "/tmp/app/README.md".into(),
                                offset: Some(1),
                                limit: Some(200),
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: ToolCallState {
                            tool_call_id: "tool-1".into(),
                            parent_tool_call_id: None,
                            status: AgentToolStatus::Completed,
                            name: None,
                            title: None,
                            kind: None,
                            params: None,
                            result: Some(AgentToolResult::Text {
                                text: "# hi\n".into(),
                            }),
                        },
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let MessagePart::ToolCall {
            params,
            result,
            status,
            ..
        } = &snapshot.messages[0].parts[0]
        else {
            panic!("expected tool call");
        };
        assert_eq!(*status, AgentToolStatus::Completed);
        match params {
            AgentToolParams::Read { path, .. } => {
                assert_eq!(path, "/tmp/app/README.md");
            }
            other => panic!("expected read params, got {other:?}"),
        }
        match result {
            Some(AgentToolResult::Text { text }) => assert_eq!(text, "# hi\n"),
            other => panic!("expected text result, got {other:?}"),
        }
        let part_json = serde_json::to_value(&snapshot.messages[0].parts[0]).unwrap();
        assert!(part_json.get("input").is_none());
        assert!(part_json.get("output").is_none());
        assert!(part_json.get("content").is_none());
        assert!(part_json.get("native").is_none());
    }

    #[test]
    fn restored_assistant_keeps_process_parts_above_answer() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "early".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::Read {
                                path: String::new(),
                                offset: None,
                                limit: None,
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "think".into(),
                        message_id: "think".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        offset: 0,
                        text: "hmm".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1-final".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 1,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "final answer".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let parts = &snapshot.messages[0].parts;
        let kinds: Vec<&str> = parts
            .iter()
            .map(|part| match part {
                MessagePart::Thinking { .. } => "thinking",
                MessagePart::ToolCall { .. } => "tool",
                MessagePart::Text { text, .. } => text.as_str(),
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["early", "tool", "thinking", "final answer"]);
    }

    #[test]
    fn flatten_stamps_turn_timing_on_assistant() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::UserMessage {
                        message_id: "u1".into(),
                        kind: UserMessageKind::Normal,
                        text: "hi".into(),
                        attachments: Vec::new(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "think".into(),
                        message_id: "think".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        offset: 0,
                        text: "hmm".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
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
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TurnCompleted {
                        status: TurnStatus::Completed,
                        error: None,
                        worked_ms: Some(14_000),
                        thinking_ms: Some(4_000),
                        usage: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        assert_eq!(assistant.worked_ms, Some(14_000));
        assert_eq!(assistant.thinking_ms, Some(4_000));
        assert!(assistant.completed_at.is_some());
    }

    #[test]
    fn restore_thinking_duration_from_snapshot_when_turn_omits_it() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        let started = Utc::now() - chrono::Duration::seconds(12);
        store
            .append_record(
                &meta.id,
                &rec_at(turn_id, started, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(12),
                    TranscriptEvent::PartFinished {
                        part_id: "think".into(),
                        message_id: "think".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        text: "hmm".into(),
                        duration_ms: Some(12_000),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(20),
                    TranscriptEvent::TurnCompleted {
                        status: TurnStatus::Completed,
                        error: None,
                        worked_ms: Some(20_000),
                        thinking_ms: Some(0),
                        usage: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        assert_eq!(assistant.thinking_ms, Some(12_000));
    }

    #[test]
    fn interleaved_thinking_snapshots_keep_their_own_durations() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        let started = Utc::now() - chrono::Duration::seconds(45);
        store
            .append_record(
                &meta.id,
                &rec_at(turn_id, started, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(5),
                    TranscriptEvent::PartFinished {
                        part_id: "think-first".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        text: "first pass".into(),
                        duration_ms: Some(5_000),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(10),
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "tool-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::Read {
                                path: String::new(),
                                offset: None,
                                limit: None,
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(20),
                    TranscriptEvent::PartFinished {
                        part_id: "think-second".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        text: "second pass".into(),
                        duration_ms: Some(8_000),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(45),
                    TranscriptEvent::TurnCompleted {
                        status: TurnStatus::Completed,
                        error: None,
                        worked_ms: Some(45_000),
                        thinking_ms: Some(13_000),
                        usage: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        assert_eq!(assistant.thinking_ms, Some(13_000));
        let thinking: Vec<_> = assistant
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::Thinking {
                    text, duration_ms, ..
                } => Some((text.as_str(), *duration_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(
            thinking,
            vec![("first pass", Some(5_000)), ("second pass", Some(8_000)),]
        );
    }

    #[test]
    fn backdated_answer_stays_after_tools_written_before_it() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        let started = Utc::now() - chrono::Duration::seconds(30);
        store
            .append_record(
                &meta.id,
                &rec_at(turn_id, started, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(1),
                    TranscriptEvent::UserMessage {
                        message_id: "u1".into(),
                        kind: UserMessageKind::Normal,
                        text: "compare".into(),
                        attachments: Vec::new(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(2),
                    TranscriptEvent::PartFinished {
                        part_id: "think".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        text: "look it up".into(),
                        duration_ms: Some(1_000),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(8),
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "search-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::WebSearch {
                                query: "grok vs claude".into(),
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        // Opened before the search, written after it. Timestamp sort used to
        // hoist this answer above the tool.
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(4),
                    TranscriptEvent::PartFinished {
                        part_id: "answer".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 1,
                        kind: TextKind::Answer,
                        text: "final answer".into(),
                        duration_ms: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let kinds: Vec<&str> = assistant
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::Thinking { .. } => "thinking",
                MessagePart::Text { .. } => "text",
                MessagePart::ToolCall { .. } => "tool",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, vec!["thinking", "tool", "text"]);
    }

    #[test]
    fn live_chunks_still_interleave_around_transcript_tools() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        let started = Utc::now() - chrono::Duration::seconds(30);
        store
            .append_record(
                &meta.id,
                &rec_at(turn_id, started, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(1),
                    TranscriptEvent::UserMessage {
                        message_id: "u1".into(),
                        kind: UserMessageKind::Normal,
                        text: "compare".into(),
                        attachments: Vec::new(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(5),
                    TranscriptEvent::TextChunk {
                        part_id: "preamble".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "checking".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(8),
                    TranscriptEvent::ToolCall {
                        tool: read_tool(
                            "search-1",
                            AgentToolStatus::Completed,
                            AgentToolParams::WebSearch {
                                query: "grok vs claude".into(),
                            },
                            None,
                        ),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    started + chrono::Duration::seconds(12),
                    TranscriptEvent::TextChunk {
                        part_id: "answer".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 1,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "done".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let labels: Vec<String> = assistant
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::Text { text, .. } => format!("text:{text}"),
                MessagePart::ToolCall { .. } => "tool".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                "text:checking".to_string(),
                "tool".to_string(),
                "text:done".to_string()
            ]
        );
    }

    #[test]
    fn session_lifecycle_folds_to_one_part_and_stays_first() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t-session";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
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
                &rec(
                    turn_id,
                    TranscriptEvent::SessionLifecycle {
                        message_id: "session-t-session".into(),
                        action: SessionLifecycleAction::Create,
                        status: SessionLifecycleStatus::Running,
                        duration_ms: None,
                        error: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Thinking,
                        offset: 0,
                        text: "hmm".into(),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::SessionLifecycle {
                        message_id: "session-t-session".into(),
                        action: SessionLifecycleAction::Create,
                        status: SessionLifecycleStatus::Completed,
                        duration_ms: Some(2400),
                        error: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let kinds: Vec<&str> = assistant
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::SessionLifecycle { .. } => "session",
                MessagePart::Thinking { .. } => "thinking",
                other => panic!("unexpected part {other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["session", "thinking"]);
        match &assistant.parts[0] {
            MessagePart::SessionLifecycle {
                action,
                status,
                duration_ms,
                ..
            } => {
                assert_eq!(*action, SessionLifecycleAction::Create);
                assert_eq!(*status, SessionLifecycleStatus::Completed);
                assert_eq!(*duration_ms, Some(2400));
            }
            other => panic!("expected session lifecycle, got {other:?}"),
        }
        let jsonl = fs::read_to_string(store.dir_for(&meta.id).join("transcript.jsonl")).unwrap();
        assert_eq!(
            jsonl
                .lines()
                .filter(|line| line.contains("\"type\":\"session_lifecycle\""))
                .count(),
            2
        );
    }

    #[test]
    fn session_config_change_folds_after_session_lifecycle() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t-config";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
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
                &rec(
                    turn_id,
                    TranscriptEvent::SessionLifecycle {
                        message_id: "session-t-config".into(),
                        action: SessionLifecycleAction::Resume,
                        status: SessionLifecycleStatus::Completed,
                        duration_ms: Some(400),
                        error: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::SessionConfigChange {
                        message_id: "config-t-config".into(),
                        model: Some(SessionConfigValueChange {
                            from: Some("opus".into()),
                            to: "grok-4".into(),
                        }),
                        mode: Some(SessionConfigValueChange {
                            from: None,
                            to: "plan".into(),
                        }),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let kinds: Vec<&str> = assistant
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::SessionLifecycle { .. } => "session",
                MessagePart::SessionConfigChange { .. } => "config",
                other => panic!("unexpected part {other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["session", "config"]);
    }

    #[test]
    fn session_hint_folds_after_session_chrome() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t-hint";
        store
            .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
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
                &rec(
                    turn_id,
                    TranscriptEvent::SessionLifecycle {
                        message_id: "session-t-hint".into(),
                        action: SessionLifecycleAction::Create,
                        status: SessionLifecycleStatus::Completed,
                        duration_ms: Some(400),
                        error: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec(
                    turn_id,
                    TranscriptEvent::SessionHint {
                        message_id: "hint-t-hint-model_switch_failed".into(),
                        tone: SessionHintTone::Warning,
                        kind: "model_switch_failed".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let kinds: Vec<&str> = assistant
            .parts
            .iter()
            .map(|part| match part {
                MessagePart::SessionLifecycle { .. } => "session",
                MessagePart::SessionHint { kind, .. } => kind.as_str(),
                other => panic!("unexpected part {other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["session", "model_switch_failed"]);
    }

    fn execute_tool(id: &str) -> ToolCallState {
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
        .into()
    }

    fn part_kinds(turns: &[FoldedTurn]) -> Vec<&'static str> {
        turns
            .iter()
            .flat_map(|turn| turn.messages.iter())
            .filter(|message| message.role == "assistant")
            .flat_map(|message| message.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Thinking { .. } => Some("thinking"),
                MessagePart::ToolCall { .. } => Some("tool"),
                MessagePart::Text { .. } => Some("text"),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn old_message_local_ordinals_recover_opening_tools_and_final_reply() {
        let (_dir, store) = store();
        let chat = create(&store, "/tmp/a");
        let started = Utc::now();
        let record =
            |second, event| rec_at("turn", started + chrono::Duration::seconds(second), event);
        let finished = |id: &str, kind| TranscriptEvent::PartFinished {
            part_id: id.into(),
            message_id: id.into(),
            parent_part_id: None,
            ordinal: 0,
            kind,
            text: id.into(),
            duration_ms: None,
        };
        let tool = |id, ordinal| TranscriptEvent::tool_call_with_ordinal(execute_tool(id), ordinal);
        // Older hosts numbered every new provider message from zero. Finished text
        // may only reach the permanent log at teardown, after later tool events.
        for row in [
            record(0, TranscriptEvent::TurnStarted),
            record(2, tool("read", 1)),
            record(4, tool("search", 2)),
            record(5, finished("a-final", TextKind::Answer)),
            record(3, finished("m-thinking", TextKind::Thinking)),
            record(1, finished("z-opening", TextKind::Answer)),
            record(6, tool("read", 1)),
        ] {
            store.append_record(&chat.id, &row).unwrap();
        }
        let full = store.get_snapshot(&chat.id).unwrap();
        let (page, _) = store.get_snapshot_page(&chat.id, 1, None).unwrap();
        for snapshot in [full, page] {
            let ids: Vec<_> = snapshot.messages[0]
                .parts
                .iter()
                .filter_map(message_part_fold_id)
                .collect();
            assert_eq!(
                ids,
                ["z-opening", "read", "m-thinking", "search", "a-final"]
            );
        }
    }

    #[test]
    fn fold_restores_thinking_tool_order_from_tool_ordinals() {
        let turns = fold_envelopes([
            rec("t1", TranscriptEvent::TurnStarted),
            rec(
                "t1",
                TranscriptEvent::tool_call_with_ordinal(execute_tool("t1"), 1),
            ),
            rec(
                "t1",
                TranscriptEvent::tool_call_with_ordinal(execute_tool("t2"), 3),
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "think-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Thinking,
                    text: "first".into(),
                    duration_ms: None,
                },
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "think-2".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 2,
                    kind: TextKind::Thinking,
                    text: "second".into(),
                    duration_ms: None,
                },
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "think-3".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 4,
                    kind: TextKind::Thinking,
                    text: "third".into(),
                    duration_ms: None,
                },
            ),
        ]);
        assert_eq!(
            part_kinds(&turns),
            ["thinking", "tool", "thinking", "tool", "thinking"]
        );
    }

    #[test]
    fn fold_restores_text_tool_text_thinking_tool_from_recorded_ordinals() {
        let turns = fold_envelopes([
            rec("t1", TranscriptEvent::TurnStarted),
            rec(
                "t1",
                TranscriptEvent::tool_call_with_ordinal(execute_tool("t1"), 1),
            ),
            rec(
                "t1",
                TranscriptEvent::tool_call_with_ordinal(execute_tool("t2"), 4),
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "txt-0".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 0,
                    kind: TextKind::Answer,
                    text: "look".into(),
                    duration_ms: None,
                },
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "txt-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 2,
                    kind: TextKind::Answer,
                    text: "mid".into(),
                    duration_ms: None,
                },
            ),
            rec(
                "t1",
                TranscriptEvent::PartFinished {
                    part_id: "think-1".into(),
                    message_id: "a1".into(),
                    parent_part_id: None,
                    ordinal: 3,
                    kind: TextKind::Thinking,
                    text: "hmm".into(),
                    duration_ms: None,
                },
            ),
        ]);
        assert_eq!(
            part_kinds(&turns),
            ["text", "tool", "text", "thinking", "tool"]
        );
        let texts: Vec<_> = turns
            .iter()
            .flat_map(|turn| turn.messages.iter())
            .filter(|message| message.role == "assistant")
            .flat_map(|message| message.parts.iter())
            .filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["look", "mid"]);
    }

    #[test]
    fn later_plan_updates_do_not_drop_tools() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let turn_id = "t1";
        let now = Utc::now();
        store
            .append_record(
                &meta.id,
                &rec_at(turn_id, now, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    now,
                    TranscriptEvent::ToolCall {
                        tool: execute_tool("t1"),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    now,
                    TranscriptEvent::Plan {
                        ordinal: None,
                        plan: serde_json::json!({ "entries": [{ "content": "one" }] }),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    now,
                    TranscriptEvent::ToolCall {
                        tool: execute_tool("t2"),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    now,
                    TranscriptEvent::Plan {
                        ordinal: None,
                        plan: serde_json::json!({ "entries": [{ "content": "two" }] }),
                    },
                ),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    turn_id,
                    now,
                    TranscriptEvent::ToolCall {
                        tool: execute_tool("t3"),
                        ordinal: None,
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        let tool_ids: Vec<_> = assistant
            .parts
            .iter()
            .filter_map(|part| match part {
                MessagePart::ToolCall { tool_call_id, .. } => Some(tool_call_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(tool_ids, ["t1", "t2", "t3"], "parts={:?}", assistant.parts);
        assert_eq!(
            assistant
                .parts
                .iter()
                .filter(|part| matches!(part, MessagePart::Plan { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn running_turn_snapshot_projects_live_worked_ms() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let started = Utc::now() - chrono::Duration::seconds(14);
        store
            .append_record(
                &meta.id,
                &rec_at("t1", started, TranscriptEvent::TurnStarted),
            )
            .unwrap();
        store
            .append_record(
                &meta.id,
                &rec_at(
                    "t1",
                    started,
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
                &rec_at(
                    "t1",
                    started + chrono::Duration::seconds(1),
                    TranscriptEvent::TextChunk {
                        part_id: "a1".into(),
                        message_id: "a1".into(),
                        parent_part_id: None,
                        ordinal: 0,
                        kind: TextKind::Answer,
                        offset: 0,
                        text: "working".into(),
                    },
                ),
            )
            .unwrap();
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        assert!(snapshot.running_turn_id.is_some());
        assert_eq!(snapshot.running_turn_started_at, Some(started));
        let assistant = snapshot
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .expect("assistant");
        assert!(assistant.streaming);
        let worked = assistant.worked_ms.expect("live worked_ms");
        assert!(
            (14_000..16_000).contains(&worked),
            "expected ~14s live elapsed, got {worked}"
        );
    }

    #[test]
    fn flatten_keeps_assistant_messages_across_turns() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        for (turn_id, user_id, text) in [("t1", "u1", "first"), ("t2", "u2", "second")] {
            store
                .append_record(&meta.id, &rec(turn_id, TranscriptEvent::TurnStarted))
                .unwrap();
            store
                .append_record(
                    &meta.id,
                    &rec(
                        turn_id,
                        TranscriptEvent::UserMessage {
                            message_id: user_id.into(),
                            kind: UserMessageKind::Normal,
                            text: text.into(),
                            attachments: Vec::new(),
                        },
                    ),
                )
                .unwrap();
            store
                .append_record(
                    &meta.id,
                    &rec(
                        turn_id,
                        TranscriptEvent::TextChunk {
                            part_id: format!("a-{turn_id}"),
                            message_id: format!("a-{turn_id}"),
                            parent_part_id: None,
                            ordinal: 0,
                            kind: TextKind::Answer,
                            offset: 0,
                            text: text.into(),
                        },
                    ),
                )
                .unwrap();
            store
                .append_record(
                    &meta.id,
                    &rec(
                        turn_id,
                        TranscriptEvent::TurnCompleted {
                            status: TurnStatus::Completed,
                            error: None,
                            worked_ms: None,
                            thinking_ms: None,
                            usage: None,
                        },
                    ),
                )
                .unwrap();
        }
        let snapshot = store.get_snapshot(&meta.id).unwrap();
        let ids: Vec<_> = snapshot
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect();
        let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "duplicate message ids: {ids:?}");
        assert_eq!(snapshot.messages.len(), 4);
    }

    #[test]
    fn s5_list_groups_by_cwd() {
        let (_dir, store) = store();
        create(&store, "/tmp/a");
        create(&store, "/tmp/b");
        let listed = store.list(AgentChatListFilter::default()).unwrap();
        let mut cwds: Vec<_> = listed.iter().map(|e| e.cwd.as_str()).collect();
        cwds.sort();
        cwds.dedup();
        assert_eq!(cwds, ["/tmp/a", "/tmp/b"]);
        assert_eq!(
            store
                .list(AgentChatListFilter {
                    cwd: Some("/tmp/a"),
                    ..Default::default()
                })
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn unscoped_list_is_scratch_only_until_all() {
        let (_dir, store) = store();
        create(&store, "/tmp/scratch");
        store
            .create(CreateAgentChatRequest {
                workspace_id: Some("ws-1".into()),
                project_id: Some("proj-1".into()),
                space_id: None,
                cwd: "/tmp/workspace".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: Some("Workspace chat".into()),
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        assert_eq!(store.list(AgentChatListFilter::default()).unwrap().len(), 1);
        let all = store
            .list(AgentChatListFilter {
                all: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|entry| entry.cwd == "/tmp/workspace"));
        assert_eq!(
            store
                .list(AgentChatListFilter {
                    workspace_id: Some("ws-1"),
                    ..Default::default()
                })
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn list_can_filter_quick_origin_across_directories() {
        let (_dir, store) = store();
        create(&store, "/tmp/scratch");
        store
            .create(CreateAgentChatRequest {
                workspace_id: Some("ws-1".into()),
                project_id: Some("proj-1".into()),
                space_id: None,
                cwd: "/tmp/workspace".into(),
                origin: AgentChatOrigin::Quick,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: Some("Quick chat".into()),
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        let quick = store
            .list(AgentChatListFilter {
                all: true,
                origin: Some(AgentChatOrigin::Quick),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(quick.len(), 1);
        assert_eq!(quick[0].cwd, "/tmp/workspace");
        assert_eq!(quick[0].origin, AgentChatOrigin::Quick);
        assert_eq!(
            store
                .list(AgentChatListFilter {
                    all: true,
                    origin: Some(AgentChatOrigin::Normal),
                    ..Default::default()
                })
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn s6_rename_and_soft_delete() {
        let (_dir, store) = store();
        let meta = create(&store, "/tmp/a");
        let renamed = store.rename(&meta.id, "My chat").unwrap();
        assert_eq!(renamed.title.as_deref(), Some("My chat"));
        let deleted = store.delete(&meta.id).unwrap();
        assert!(deleted.deleted);
        assert!(store
            .list(AgentChatListFilter::default())
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .list(AgentChatListFilter {
                    include_deleted: true,
                    ..Default::default()
                })
                .unwrap()
                .len(),
            1
        );
        let on_disk: AgentChatMeta = serde_json::from_str(
            &fs::read_to_string(store.dir_for(&meta.id).join("meta.json")).unwrap(),
        )
        .unwrap();
        assert!(on_disk.deleted);
        assert_eq!(on_disk.title.as_deref(), Some("My chat"));
    }

    #[test]
    fn list_default_excludes_md_live_source_and_empty_exclude_includes() {
        let (_dir, store) = store();
        create(&store, "/tmp/normal");
        let live = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp/live".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: Some("Live chat".into()),
                source: Some(AGENT_CHAT_SOURCE_MD_LIVE.into()),
                automation_run_guid: None,
            })
            .unwrap();
        assert_eq!(live.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
        let default_list = store.list(AgentChatListFilter::default()).unwrap();
        assert_eq!(default_list.len(), 1);
        assert_eq!(default_list[0].cwd, "/tmp/normal");
        assert!(default_list[0].source.is_none());
        let included = store
            .list(AgentChatListFilter {
                exclude_sources: Some(&[]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(included.len(), 2);
        let live_row = included
            .iter()
            .find(|entry| entry.id == live.id)
            .expect("md-live row");
        assert_eq!(live_row.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
    }

    #[test]
    fn set_source_if_empty_backfills_without_overwriting() {
        let (_dir, store) = store();
        let unsourced = create(&store, "/tmp/old-live");
        let before = unsourced.updated_at;
        let filled = store
            .set_source_if_empty(&unsourced.id, AGENT_CHAT_SOURCE_MD_LIVE)
            .unwrap();
        assert_eq!(filled.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
        assert_eq!(filled.updated_at, before);
        let listed = store.list(AgentChatListFilter::default()).unwrap();
        assert!(listed.is_empty());
        let kept = store
            .set_source_if_empty(&unsourced.id, "automation")
            .unwrap();
        assert_eq!(kept.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
        let automation = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp/auto".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: None,
                source: Some("automation".into()),
                automation_run_guid: None,
            })
            .unwrap();
        let unchanged = store
            .set_source_if_empty(&automation.id, AGENT_CHAT_SOURCE_MD_LIVE)
            .unwrap();
        assert_eq!(unchanged.source.as_deref(), Some("automation"));
    }

    fn md_live_contract_text() -> String {
        "Read ~/.atmos/skills/.system/atmos-md-live-agent/SKILL.md and follow it.\n\
         You MUST edit Live by HTTP POST http://127.0.0.1:30303/api/md-live/agent/invoke"
            .into()
    }

    fn append_user_text(store: &AgentChatStore, chat_id: &str, text: &str) {
        store
            .append_record(chat_id, &rec("turn-1", TranscriptEvent::TurnStarted))
            .unwrap();
        store
            .append_record(
                chat_id,
                &rec(
                    "turn-1",
                    TranscriptEvent::UserMessage {
                        message_id: "u1".into(),
                        kind: UserMessageKind::Normal,
                        text: text.into(),
                        attachments: Vec::new(),
                    },
                ),
            )
            .unwrap();
    }

    #[test]
    fn list_hydrates_unsourced_md_live_transcript_and_default_excludes() {
        let (_dir, store) = store();
        let normal = create(&store, "/tmp/normal");
        append_user_text(&store, &normal.id, "@file:/tmp/note.md rewrite this");
        let leaked = create(&store, "/tmp/live");
        append_user_text(
            &store,
            &leaked.id,
            &format!("@file:/tmp/note.md\n\n{}", md_live_contract_text()),
        );
        assert!(store.get_meta(&leaked.id).unwrap().source.is_none());
        let default_list = store.list(AgentChatListFilter::default()).unwrap();
        assert_eq!(default_list.len(), 1);
        assert_eq!(default_list[0].id, normal.id);
        assert_eq!(
            store.get_meta(&leaked.id).unwrap().source.as_deref(),
            Some(AGENT_CHAT_SOURCE_MD_LIVE)
        );
        let included = store
            .list(AgentChatListFilter {
                exclude_sources: Some(&[]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(included.len(), 2);
        let live_row = included
            .iter()
            .find(|entry| entry.id == leaked.id)
            .expect("hydrated md-live");
        assert_eq!(live_row.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
    }

    #[test]
    fn list_does_not_tag_unsourced_chats_without_live_markers() {
        let (_dir, store) = store();
        let chat = create(&store, "/tmp/normal");
        append_user_text(&store, &chat.id, "@file:/tmp/note.md please edit");
        let listed = store.list(AgentChatListFilter::default()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, chat.id);
        assert!(store.get_meta(&chat.id).unwrap().source.is_none());
    }

    #[test]
    fn list_hydrates_unsourced_md_live_invoke_without_skill() {
        let (_dir, store) = store();
        let normal = create(&store, "/tmp/normal");
        append_user_text(&store, &normal.id, "@file:/tmp/note.md rewrite this");
        let leaked = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp/live".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: Some("Tighten this paragraph.".into()),
                source: None,
                automation_run_guid: None,
            })
            .unwrap();
        append_user_text(
            &store,
            &leaked.id,
            "You MUST edit Live by HTTP POST http://127.0.0.1:30303/api/md-live/agent/invoke",
        );
        assert!(store.get_meta(&leaked.id).unwrap().source.is_none());
        let default_list = store.list(AgentChatListFilter::default()).unwrap();
        assert_eq!(default_list.len(), 1);
        assert_eq!(default_list[0].id, normal.id);
        assert_eq!(
            store.get_meta(&leaked.id).unwrap().source.as_deref(),
            Some(AGENT_CHAT_SOURCE_MD_LIVE)
        );
    }

    #[test]
    fn create_trims_md_live_source_and_default_list_hides_it() {
        let (_dir, store) = store();
        create(&store, "/tmp/normal");
        let live = store
            .create(CreateAgentChatRequest {
                workspace_id: None,
                project_id: None,
                space_id: None,
                cwd: "/tmp/live".into(),
                origin: AgentChatOrigin::Normal,
                provider_id: "claude".into(),
                model: None,
                thinking: None,
                mode: None,
                permission_mode: None,
                fast: None,
                context: None,
                title: Some("@file:/tmp/note.md".into()),
                source: Some("  md-live  ".into()),
                automation_run_guid: None,
            })
            .unwrap();
        assert_eq!(live.source.as_deref(), Some(AGENT_CHAT_SOURCE_MD_LIVE));
        let default_list = store.list(AgentChatListFilter::default()).unwrap();
        assert_eq!(default_list.len(), 1);
        assert_eq!(default_list[0].cwd, "/tmp/normal");
        let included = store
            .list(AgentChatListFilter {
                exclude_sources: Some(&[]),
                ..Default::default()
            })
            .unwrap();
        assert!(included.iter().any(|entry| entry.id == live.id));
    }
}
