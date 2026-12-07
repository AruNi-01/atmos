//! Per-pane inbox snapshot. One object per session, merged from memory and the catalog.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use infra::db::repo::AgentSessionCatalogRow;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};

use super::catalog::{CatalogBridge, SqliteAgentSessionCatalog};
use super::{
    parse_chat_status_session_id, resolve_workspace_agent_group_key, AgentAttentionLatch,
    AgentOccupancy, AgentStatusRecord, AgentStatusService, AgentSurface, AgentToolType,
    WorkspaceAgentGroupKey,
};
use crate::service::terminal::TerminalProgramStatus;
use crate::{Result, ServiceError};

/// A chat that still exists on disk. The session list includes it even before
/// the first status hook, and drops it once the chat is deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionChatRef {
    pub id: String,
    pub context_id: String,
    pub provider_id: String,
    pub cwd: String,
    pub updated_at: String,
    pub title: Option<String>,
}

/// Live backing objects for the agent session list.
///
/// `open_terminal_panes` is `None` when the terminal inventory could not be
/// read. In that case terminal rows are kept. `Some` is the set of stable
/// pane ids (`{context}:{window}`) that still exist.
#[derive(Debug, Clone, Default)]
pub struct AgentSessionLiveSet {
    pub chats: Vec<AgentSessionChatRef>,
    pub open_terminal_panes: Option<HashSet<String>>,
    /// Open windows whose dynamic title is a shell, not an agent command.
    /// The catalog row stays so the session returns when an agent starts again.
    pub shell_terminal_panes: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionStatusSnapshot {
    pub session_id: String,
    pub context_id: Option<String>,
    pub surface: AgentSurface,
    pub surface_id: Option<String>,
    pub tool: Option<AgentToolType>,
    /// Chat provider or the registered terminal agent id for a reporting program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_status: Option<TerminalProgramStatus>,
    /// Current occupancy from a live session. An attention latch can outlive it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<AgentOccupancy>,
    pub group_key: WorkspaceAgentGroupKey,
    pub updated_at: String,
    pub project_path: Option<String>,
    /// Chat title from the chat index. Terminal rows leave this empty.
    pub title: Option<String>,
}

pub const AGENT_SESSION_PAGE_LIMIT: usize = 100;

/// Optional page filter. Blank fields mean the full catalog.
/// `counts` and `total` stay catalog-wide for bucket and workspace filters.
/// A non-empty `provider_ids` narrows both the page and those totals to the
/// matching agents. The enabled-agent catalog is not part of this filter.
#[derive(Debug, Clone, Copy)]
pub struct AgentSessionListFilter<'a> {
    pub group_key: Option<&'a str>,
    pub context_id: Option<&'a str>,
    pub provider_ids: &'a [&'a str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AgentSessionStatusCounts {
    pub permission: u32,
    pub attention: u32,
    pub running: u32,
    pub done: u32,
}

pub struct AgentSessionStatusPage {
    pub sessions: Vec<AgentSessionStatusSnapshot>,
    pub next_cursor: Option<String>,
    pub total: u64,
    pub counts: AgentSessionStatusCounts,
}

/// Newest first. `cursor` is the previous page's last `updated_at` and `session_id`.
/// A non-blank `group_key` or `context_id` filters the page after totals are counted.
/// `provider_ids` is applied first and changes `counts` / `total`.
/// An unknown group returns no rows. `idle` matches `done`.
pub fn page_agent_sessions(
    sessions: Vec<AgentSessionStatusSnapshot>,
    cursor: Option<&str>,
    limit: usize,
    filter: AgentSessionListFilter<'_>,
) -> AgentSessionStatusPage {
    let mut ordered = sessions;
    let providers: Vec<&str> = filter
        .provider_ids
        .iter()
        .copied()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    if !providers.is_empty() {
        ordered.retain(|row| {
            row.provider_id.as_ref().is_some_and(|provider| {
                providers
                    .iter()
                    .any(|filter| filter.eq_ignore_ascii_case(provider))
            }) || session_matches_providers(row.tool, &providers)
        });
    }
    let counts = count_agent_sessions(&ordered);
    let total = ordered.len() as u64;
    if let Some(context_id) = nonempty_filter(filter.context_id) {
        ordered.retain(|row| row.context_id.as_deref() == Some(context_id));
    }
    if let Some(group_key) = nonempty_filter(filter.group_key) {
        match parse_list_group_key(group_key) {
            Some(key) => ordered.retain(|row| row.group_key == key),
            None => ordered.clear(),
        }
    }
    ordered.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.session_id.cmp(&left.session_id))
    });
    if let Some((updated_at, session_id)) = cursor.and_then(split_session_cursor) {
        ordered.retain(|row| {
            row.updated_at.as_str() < updated_at
                || (row.updated_at == updated_at && row.session_id.as_str() < session_id)
        });
    }
    let limit = limit.clamp(1, AGENT_SESSION_PAGE_LIMIT);
    let has_more = ordered.len() > limit;
    let sessions: Vec<_> = ordered.into_iter().take(limit).collect();
    let next_cursor = if has_more {
        sessions.last().map(session_cursor)
    } else {
        None
    };
    AgentSessionStatusPage {
        sessions,
        next_cursor,
        total,
        counts,
    }
}

fn session_matches_providers(tool: Option<super::AgentToolType>, providers: &[&str]) -> bool {
    let Some(tool) = tool else {
        return false;
    };
    providers.iter().any(|id| {
        if tool.to_string().eq_ignore_ascii_case(id) {
            return true;
        }
        let mapped = super::provider_to_tool(id);
        if mapped == super::AgentToolType::Agent {
            return tool == super::AgentToolType::Agent && id.eq_ignore_ascii_case("agent");
        }
        mapped == tool
    })
}

fn nonempty_filter(value: Option<&str>) -> Option<&str> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn parse_list_group_key(raw: &str) -> Option<WorkspaceAgentGroupKey> {
    match raw {
        "permission" => Some(WorkspaceAgentGroupKey::Permission),
        "attention" => Some(WorkspaceAgentGroupKey::Attention),
        "running" => Some(WorkspaceAgentGroupKey::Running),
        "done" | "idle" => Some(WorkspaceAgentGroupKey::Done),
        _ => None,
    }
}

fn count_agent_sessions(sessions: &[AgentSessionStatusSnapshot]) -> AgentSessionStatusCounts {
    let mut counts = AgentSessionStatusCounts {
        permission: 0,
        attention: 0,
        running: 0,
        done: 0,
    };
    for session in sessions {
        match session.group_key {
            WorkspaceAgentGroupKey::Permission => counts.permission += 1,
            WorkspaceAgentGroupKey::Attention => counts.attention += 1,
            WorkspaceAgentGroupKey::Running => counts.running += 1,
            WorkspaceAgentGroupKey::Done => counts.done += 1,
        }
    }
    counts
}

fn session_cursor(row: &AgentSessionStatusSnapshot) -> String {
    format!("{}\n{}", row.updated_at, row.session_id)
}

fn split_session_cursor(cursor: &str) -> Option<(&str, &str)> {
    let (updated_at, session_id) = cursor.split_once('\n')?;
    if updated_at.is_empty() || session_id.is_empty() {
        return None;
    }
    Some((updated_at, session_id))
}

impl AgentStatusService {
    pub fn with_db(db: Arc<DatabaseConnection>) -> Self {
        Self::with_catalog(Arc::new(SqliteAgentSessionCatalog::new(db)))
    }

    pub(super) fn with_catalog(store: Arc<dyn super::catalog::AgentSessionCatalogStore>) -> Self {
        let mut service = Self::new();
        service.catalog = Some(CatalogBridge::new(store));
        service
    }

    pub async fn list_agent_session_statuses(&self) -> Result<Vec<AgentSessionStatusSnapshot>> {
        let (rows, archived_workspaces, archived_sessions) = if let Some(catalog) = &self.catalog {
            let rows = catalog
                .list_open()
                .await
                .map_err(ServiceError::Repository)?;
            let archived_workspaces = catalog
                .archived_workspace_ids()
                .await
                .map_err(ServiceError::Repository)?;
            let archived_sessions = catalog
                .archived_session_ids()
                .await
                .map_err(ServiceError::Repository)?;
            (rows, archived_workspaces, archived_sessions)
        } else {
            (Vec::new(), HashSet::new(), HashSet::new())
        };
        Ok(self.merge_agent_session_statuses(rows, &archived_workspaces, &archived_sessions))
    }

    pub async fn archive_agent_session(&self, session_id: &str) -> Result<()> {
        let Some(catalog) = &self.catalog else {
            return Ok(());
        };
        catalog
            .archive(session_id)
            .await
            .map_err(ServiceError::Repository)?;
        Ok(())
    }

    pub(super) fn sync_inbox_catalog(&self, session_id: &str) {
        if session_id.trim().is_empty() {
            return;
        }
        let Some(catalog) = &self.catalog else {
            return;
        };
        let Some((group_key, upsert)) = self.inbox_catalog_change(session_id) else {
            return;
        };
        let previous = {
            let mut last = self.inbox_buckets.write();
            let previous = last.get(session_id).copied();
            if previous == Some(group_key) {
                return;
            }
            last.insert(session_id.to_string(), group_key);
            previous
        };
        if catalog.enqueue_upsert(upsert).is_err() {
            let mut last = self.inbox_buckets.write();
            match previous {
                Some(bucket) => {
                    last.insert(session_id.to_string(), bucket);
                }
                None => {
                    last.remove(session_id);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn catalog_upsert_count(&self) -> u64 {
        self.catalog
            .as_ref()
            .map(CatalogBridge::upsert_count)
            .unwrap_or(0)
    }

    #[cfg(test)]
    pub(super) async fn flush_catalog(&self) {
        if let Some(catalog) = &self.catalog {
            catalog.flush().await;
        }
    }

    fn inbox_catalog_change(
        &self,
        session_id: &str,
    ) -> Option<(WorkspaceAgentGroupKey, AgentSessionCatalogRow)> {
        let session = self.sessions.read().get(session_id).cloned();
        let latch = {
            let attention = self.attention.read();
            attention.get(session_id).cloned().or_else(|| {
                session.as_ref().and_then(|row| {
                    row.pane_id
                        .as_ref()
                        .and_then(|pane| attention.get(pane).cloned())
                })
            })
        };
        let group_key = match (&session, &latch) {
            (Some(row), latch) => row.group_key(latch.as_ref().map(|item| item.reason)),
            (None, Some(item)) => {
                resolve_workspace_agent_group_key(AgentOccupancy::Idle, Some(item.reason))
            }
            (None, None) => return None,
        };
        let updated_at = session
            .as_ref()
            .map(|row| row.timestamp.clone())
            .or_else(|| latch.as_ref().map(|item| item.raised_at.clone()))?;
        let surface = session.as_ref().map(|row| row.surface).unwrap_or_else(|| {
            if parse_chat_status_session_id(session_id).is_some() {
                AgentSurface::Chat
            } else {
                AgentSurface::Terminal
            }
        });
        let context_id = none_if_empty(session.as_ref().and_then(|row| row.context_id.clone()))
            .or_else(|| {
                latch
                    .as_ref()
                    .and_then(|item| none_if_empty(Some(item.context_id.clone())))
            });
        let project_path = none_if_empty(session.as_ref().and_then(|row| row.project_path.clone()))
            .or_else(|| latch.as_ref().and_then(|item| item.project_path.clone()));
        let tool = session
            .as_ref()
            .map(|row| row.tool.to_string())
            .or_else(|| {
                latch
                    .as_ref()
                    .and_then(|item| item.tool.map(|tool| tool.to_string()))
            });
        Some((
            group_key,
            AgentSessionCatalogRow {
                session_id: session_id.to_string(),
                context_id,
                surface: surface.as_str().to_string(),
                tool,
                project_path,
                updated_at,
            },
        ))
    }

    fn merge_agent_session_statuses(
        &self,
        catalog: Vec<AgentSessionCatalogRow>,
        archived_workspaces: &HashSet<String>,
        archived_sessions: &HashSet<String>,
    ) -> Vec<AgentSessionStatusSnapshot> {
        let sessions: Vec<AgentStatusRecord> = self.sessions.read().values().cloned().collect();
        let latches: Vec<AgentAttentionLatch> = self.attention.read().values().cloned().collect();
        let mut latch_by_pane: HashMap<String, AgentAttentionLatch> = HashMap::new();
        for latch in latches {
            latch_by_pane.insert(latch.stable_pane_id.clone(), latch);
        }

        let mut live_ids: HashSet<String> = HashSet::new();
        for session in &sessions {
            live_ids.insert(session.session_id.clone());
            if let Some(pane) = session
                .pane_id
                .as_ref()
                .map(|pane| pane.trim())
                .filter(|pane| !pane.is_empty())
            {
                live_ids.insert(pane.to_string());
            }
        }

        let mut merged: HashMap<String, AgentSessionStatusSnapshot> = HashMap::new();
        for row in catalog {
            let context_id = none_if_empty(row.context_id.clone());
            if is_archived_context(&context_id, archived_workspaces) {
                continue;
            }
            let surface = parse_surface(&row.surface);
            merged.insert(
                row.session_id.clone(),
                AgentSessionStatusSnapshot {
                    session_id: row.session_id.clone(),
                    context_id,
                    surface,
                    surface_id: surface_id_for(&row.session_id, surface, None),
                    tool: row.tool.as_deref().and_then(parse_tool),
                    provider_id: None,
                    program_status: None,
                    state: None,
                    group_key: WorkspaceAgentGroupKey::Done,
                    updated_at: row.updated_at,
                    project_path: none_if_empty(row.project_path),
                    title: None,
                },
            );
        }

        for session in &sessions {
            if archived_sessions.contains(&session.session_id) {
                merged.remove(&session.session_id);
                continue;
            }
            let latch = latch_for(session, &latch_by_pane);
            let previous = merged.get(&session.session_id).cloned();
            let context_id = none_if_empty(session.context_id.clone())
                .or_else(|| latch.and_then(|item| none_if_empty(Some(item.context_id.clone()))))
                .or_else(|| previous.as_ref().and_then(|row| row.context_id.clone()));
            if is_archived_context(&context_id, archived_workspaces) {
                merged.remove(&session.session_id);
                continue;
            }
            let surface = session.surface;
            let project_path = none_if_empty(session.project_path.clone())
                .or_else(|| latch.and_then(|item| item.project_path.clone()))
                .or_else(|| previous.as_ref().and_then(|row| row.project_path.clone()));
            let tool = Some(session.tool).or_else(|| latch.and_then(|item| item.tool));
            merged.insert(
                session.session_id.clone(),
                AgentSessionStatusSnapshot {
                    session_id: session.session_id.clone(),
                    context_id,
                    surface,
                    surface_id: surface_id_for(
                        &session.session_id,
                        surface,
                        if surface == AgentSurface::Terminal {
                            session
                                .pane_id
                                .clone()
                                .or_else(|| session.surface_id.clone())
                        } else {
                            session.surface_id.clone()
                        },
                    ),
                    tool,
                    provider_id: session
                        .provider_id
                        .clone()
                        .or_else(|| previous.as_ref().and_then(|row| row.provider_id.clone())),
                    program_status: session.program_status.clone(),
                    state: Some(session.state),
                    group_key: session.group_key(latch.map(|item| item.reason)),
                    updated_at: session.timestamp.clone(),
                    project_path,
                    title: None,
                },
            );
        }

        for latch in latch_by_pane.values() {
            if archived_sessions.contains(&latch.stable_pane_id)
                || live_ids.contains(&latch.stable_pane_id)
            {
                if archived_sessions.contains(&latch.stable_pane_id) {
                    merged.remove(&latch.stable_pane_id);
                }
                continue;
            }
            let context_id = none_if_empty(Some(latch.context_id.clone())).or_else(|| {
                merged
                    .get(&latch.stable_pane_id)
                    .and_then(|row| row.context_id.clone())
            });
            if is_archived_context(&context_id, archived_workspaces) {
                merged.remove(&latch.stable_pane_id);
                continue;
            }
            let previous = merged.get(&latch.stable_pane_id).cloned();
            let surface = previous.as_ref().map(|row| row.surface).unwrap_or_else(|| {
                if parse_chat_status_session_id(&latch.stable_pane_id).is_some() {
                    AgentSurface::Chat
                } else {
                    AgentSurface::Terminal
                }
            });
            let project_path = latch
                .project_path
                .clone()
                .or_else(|| previous.as_ref().and_then(|row| row.project_path.clone()));
            let tool = latch
                .tool
                .or_else(|| previous.as_ref().and_then(|row| row.tool));
            merged.insert(
                latch.stable_pane_id.clone(),
                AgentSessionStatusSnapshot {
                    session_id: latch.stable_pane_id.clone(),
                    context_id,
                    surface,
                    surface_id: surface_id_for(&latch.stable_pane_id, surface, None),
                    tool,
                    provider_id: previous.as_ref().and_then(|row| row.provider_id.clone()),
                    program_status: None,
                    state: None,
                    group_key: resolve_workspace_agent_group_key(
                        AgentOccupancy::Idle,
                        Some(latch.reason),
                    ),
                    updated_at: latch.raised_at.clone(),
                    project_path: none_if_empty(project_path),
                    title: None,
                },
            );
        }

        let mut rows: Vec<_> = merged.into_values().collect();
        rows.sort_by(|left, right| left.session_id.cmp(&right.session_id));
        rows
    }

    /// Sessions that still have a chat or an open terminal window.
    /// Closed ones are removed from the catalog so the next read stays empty.
    pub async fn list_live_agent_sessions(
        &self,
        live: AgentSessionLiveSet,
    ) -> Result<Vec<AgentSessionStatusSnapshot>> {
        let archived_sessions = if let Some(catalog) = &self.catalog {
            catalog
                .archived_session_ids()
                .await
                .map_err(ServiceError::Repository)?
        } else {
            HashSet::new()
        };
        let archived_workspaces = if let Some(catalog) = &self.catalog {
            catalog
                .archived_workspace_ids()
                .await
                .map_err(ServiceError::Repository)?
        } else {
            HashSet::new()
        };
        let chats: HashMap<String, AgentSessionChatRef> = live
            .chats
            .into_iter()
            .filter(|chat| !chat.id.trim().is_empty() && !chat.context_id.trim().is_empty())
            .map(|chat| (chat.id.clone(), chat))
            .collect();
        let merged = self.list_agent_session_statuses().await?;
        let mut stale = Vec::new();
        let mut kept_chats = HashSet::new();
        let mut rows = Vec::new();

        for mut row in merged {
            if row.surface == AgentSurface::Chat {
                let chat_id = parse_chat_status_session_id(&row.session_id)
                    .map(str::to_string)
                    .or_else(|| row.surface_id.clone());
                let Some(chat_id) = chat_id.filter(|id| chats.contains_key(id)) else {
                    stale.push(row.session_id);
                    continue;
                };
                let chat = &chats[&chat_id];
                if is_archived_context(&Some(chat.context_id.clone()), &archived_workspaces) {
                    continue;
                }
                if row.context_id.is_none() {
                    row.context_id = Some(chat.context_id.clone());
                }
                if row.surface_id.is_none() {
                    row.surface_id = Some(chat.id.clone());
                }
                kept_chats.insert(chat.id.clone());
                row.provider_id = Some(chat.provider_id.clone());
                row.title = chat.title.clone();
                rows.push(row);
                continue;
            }

            let pane = terminal_pane_id(&row);
            if live
                .open_terminal_panes
                .as_ref()
                .is_some_and(|open| pane.as_ref().is_none_or(|id| !open.contains(id)))
            {
                stale.push(row.session_id);
                continue;
            }
            if pane
                .as_ref()
                .is_some_and(|id| live.shell_terminal_panes.contains(id))
            {
                continue;
            }
            if row.context_id.is_none() {
                if let Some(context) = pane.as_deref().and_then(context_from_pane_id) {
                    row.context_id = Some(context);
                }
            }
            if row
                .context_id
                .as_ref()
                .is_none_or(|id| id.trim().is_empty())
                || is_archived_context(&row.context_id, &archived_workspaces)
            {
                if row
                    .context_id
                    .as_ref()
                    .is_none_or(|id| id.trim().is_empty())
                {
                    stale.push(row.session_id);
                }
                continue;
            }
            rows.push(row);
        }

        for chat in chats.values() {
            if kept_chats.contains(&chat.id) {
                continue;
            }
            let session_id = super::chat_status_session_id(&chat.id);
            if archived_sessions.contains(&session_id) {
                continue;
            }
            if is_archived_context(&Some(chat.context_id.clone()), &archived_workspaces) {
                continue;
            }
            rows.push(AgentSessionStatusSnapshot {
                session_id,
                context_id: Some(chat.context_id.clone()),
                surface: AgentSurface::Chat,
                surface_id: Some(chat.id.clone()),
                tool: Some(super::provider_to_tool(&chat.provider_id)),
                provider_id: Some(chat.provider_id.clone()),
                program_status: None,
                state: None,
                group_key: WorkspaceAgentGroupKey::Done,
                updated_at: chat.updated_at.clone(),
                project_path: none_if_empty(Some(chat.cwd.clone())),
                title: chat.title.clone(),
            });
        }

        self.forget_catalog_ids(&stale);
        rows.sort_by(|left, right| left.session_id.cmp(&right.session_id));
        Ok(rows)
    }

    pub(super) fn remember_open_chat(
        &self,
        session_id: &str,
        context_id: &str,
        tool: &str,
        cwd: &str,
        updated_at: &str,
    ) {
        let Some(catalog) = &self.catalog else {
            return;
        };
        let _ = catalog.enqueue_upsert(AgentSessionCatalogRow {
            session_id: session_id.to_string(),
            context_id: Some(context_id.to_string()),
            surface: AgentSurface::Chat.as_str().to_string(),
            tool: Some(tool.to_string()),
            project_path: none_if_empty(Some(cwd.to_string())),
            updated_at: updated_at.to_string(),
        });
    }

    pub(super) fn forget_catalog_ids(&self, session_ids: &[String]) {
        if session_ids.is_empty() {
            return;
        }
        {
            let mut last = self.inbox_buckets.write();
            for session_id in session_ids {
                last.remove(session_id);
            }
        }
        let Some(catalog) = &self.catalog else {
            return;
        };
        let mut seen = HashSet::new();
        for session_id in session_ids {
            let session_id = session_id.trim();
            if session_id.is_empty() || !seen.insert(session_id.to_string()) {
                continue;
            }
            let _ = catalog.enqueue_delete(session_id);
        }
    }
}

fn terminal_pane_id(row: &AgentSessionStatusSnapshot) -> Option<String> {
    if let Some(id) = row
        .surface_id
        .as_deref()
        .map(str::trim)
        .filter(|id| id.contains(':') && !id.starts_with("chat:"))
    {
        return Some(id.to_string());
    }
    let session_id = row.session_id.trim();
    if session_id.contains(':') && !session_id.starts_with("chat:") {
        return Some(session_id.to_string());
    }
    None
}

fn context_from_pane_id(pane_id: &str) -> Option<String> {
    let (context, window) = pane_id.split_once(':')?;
    let context = context.trim();
    if context.is_empty() || window.trim().is_empty() {
        None
    } else {
        Some(context.to_string())
    }
}

fn none_if_empty(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn is_archived_context(context_id: &Option<String>, archived: &HashSet<String>) -> bool {
    context_id.as_ref().is_some_and(|id| archived.contains(id))
}

fn parse_surface(raw: &str) -> AgentSurface {
    if raw == AgentSurface::Chat.as_str() {
        AgentSurface::Chat
    } else {
        AgentSurface::Terminal
    }
}

fn parse_tool(raw: &str) -> Option<AgentToolType> {
    serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
}

fn surface_id_for(
    session_id: &str,
    surface: AgentSurface,
    explicit: Option<String>,
) -> Option<String> {
    if let Some(id) = none_if_empty(explicit) {
        return Some(id);
    }
    if surface == AgentSurface::Chat {
        return parse_chat_status_session_id(session_id).map(str::to_string);
    }
    None
}

fn latch_for<'a>(
    session: &AgentStatusRecord,
    latches: &'a HashMap<String, AgentAttentionLatch>,
) -> Option<&'a AgentAttentionLatch> {
    latches
        .get(&session.session_id)
        .or_else(|| session.pane_id.as_ref().and_then(|pane| latches.get(pane)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::time::Duration;

    use infra::db::repo::{
        AgentSessionCatalogRepo, AgentSessionCatalogRow, ProjectRepo, WorkspaceCreateSource,
        WorkspaceRepo,
    };
    use parking_lot::Mutex;
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;
    use tokio::sync::oneshot;

    use crate::service::agent_status::{
        AgentStatusContext, AgentSurface, AgentToolType, OccupancyUpdateKind,
        WorkspaceAgentGroupKey,
    };

    use super::super::catalog::AgentSessionCatalogStore;

    struct TestDb {
        db: Arc<DatabaseConnection>,
        _file: tempfile::NamedTempFile,
    }

    async fn setup_db() -> TestDb {
        let file = tempfile::NamedTempFile::new().expect("temp sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.path().display());
        let db = Database::connect(&url).await.expect("connect sqlite");
        infra::Migrator::up(&db, None).await.expect("migrate");
        TestDb {
            db: Arc::new(db),
            _file: file,
        }
    }

    fn pane_ctx(context_id: &str, pane: &str) -> AgentStatusContext {
        AgentStatusContext {
            context_id: Some(context_id.to_string()),
            pane_id: Some(pane.to_string()),
            surface: AgentSurface::Terminal,
            ..AgentStatusContext::default()
        }
    }

    fn session_by_id<'a>(
        rows: &'a [AgentSessionStatusSnapshot],
        session_id: &str,
    ) -> &'a AgentSessionStatusSnapshot {
        rows.iter()
            .find(|row| row.session_id == session_id)
            .unwrap_or_else(|| panic!("missing session {session_id}"))
    }

    #[tokio::test]
    async fn session_agent_two_panes_same_context_are_not_rolled_up() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        service.update_state(
            "ws-mix:run",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/run".into()),
            &pane_ctx("ws-mix", "ws-mix:run"),
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "ws-mix:perm",
            AgentToolType::Codex,
            AgentOccupancy::PermissionRequest,
            Some("/tmp/perm".into()),
            &pane_ctx("ws-mix", "ws-mix:perm"),
            OccupancyUpdateKind::Permission,
        );

        let sessions = service
            .list_agent_session_statuses()
            .await
            .expect("list sessions");
        assert_eq!(sessions.len(), 2);
        assert_eq!(
            session_by_id(&sessions, "ws-mix:run").group_key,
            WorkspaceAgentGroupKey::Running
        );
        assert_eq!(
            session_by_id(&sessions, "ws-mix:perm").group_key,
            WorkspaceAgentGroupKey::Permission
        );
        assert!(sessions
            .iter()
            .all(|row| row.context_id.as_deref() == Some("ws-mix")));
        assert!(sessions.iter().all(|row| !row.updated_at.is_empty()));

        let groups = service.list_workspace_agent_groups();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].context_id, "ws-mix");
        assert_eq!(groups[0].group_key, WorkspaceAgentGroupKey::Permission);
        assert!(groups
            .iter()
            .all(|row| row.group_key != WorkspaceAgentGroupKey::Done));
    }

    #[tokio::test]
    async fn session_agent_permission_bucket_only_restores_a_live_request_at_its_stable_pane() {
        let service = AgentStatusService::new();
        let pane = "ws-review:7";
        let session_id = "hook-session";
        let ctx = pane_ctx("ws-review", pane);
        service.update_state(
            session_id,
            AgentToolType::Codex,
            AgentOccupancy::PermissionRequest,
            None,
            &ctx,
            OccupancyUpdateKind::Permission,
        );
        let live = AgentSessionLiveSet {
            open_terminal_panes: Some(HashSet::from([pane.to_string()])),
            ..AgentSessionLiveSet::default()
        };
        let rows = service
            .list_live_agent_sessions(live.clone())
            .await
            .expect("live sessions");
        let row = session_by_id(&rows, session_id);
        assert_eq!(row.surface_id.as_deref(), Some(pane));
        assert_eq!(row.state, Some(AgentOccupancy::PermissionRequest));
        assert_eq!(row.group_key, WorkspaceAgentGroupKey::Permission);

        // Retiring the live record leaves an independently retained reminder.
        service.sessions.write().remove(session_id);
        let rows = service
            .list_agent_session_statuses()
            .await
            .expect("latches");
        let latch = session_by_id(&rows, pane);
        assert_eq!(latch.group_key, WorkspaceAgentGroupKey::Permission);
        assert_eq!(latch.state, None);

        // The next session in this pane has its own live occupancy.
        service.update_state(
            "new-hook",
            AgentToolType::Codex,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::Progress,
        );
        let rows = service
            .list_live_agent_sessions(live)
            .await
            .expect("new session");
        let row = session_by_id(&rows, "new-hook");
        assert_eq!(row.group_key, WorkspaceAgentGroupKey::Permission);
        assert_eq!(row.state, Some(AgentOccupancy::Running));
    }

    #[tokio::test]
    async fn session_agent_idle_clear_keeps_attention_then_done_catalog() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let pane = "ws-done:agent";
        let ctx = pane_ctx("ws-done", pane);
        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::TerminalIdle,
        );
        service.flush_catalog().await;

        let stored = AgentSessionCatalogRepo::new(&test_db.db)
            .get(pane)
            .await
            .expect("read catalog")
            .expect("catalog row");
        let stored_at = stored.updated_at.clone();
        assert!(stored.archived_at.is_none());

        service.clear_idle_older_than(0);
        service.clear_idle_sessions();
        let after_clear = AgentSessionCatalogRepo::new(&test_db.db)
            .get(pane)
            .await
            .expect("read catalog")
            .expect("catalog row remains");
        assert_eq!(after_clear.updated_at, stored_at);
        assert!(service.get_all_sessions().is_empty());
        assert!(!service.get_all_attention().is_empty());

        let listed = service
            .list_agent_session_statuses()
            .await
            .expect("list sessions");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].group_key, WorkspaceAgentGroupKey::Attention);
        assert!(!listed[0].updated_at.is_empty());

        let writes_before_ack = service.catalog_upsert_count();
        service.clear_attention_for_pane(pane);
        service.flush_catalog().await;
        assert_eq!(service.catalog_upsert_count(), writes_before_ack);
        assert!(service.get_all_sessions().is_empty());

        let done = service
            .list_agent_session_statuses()
            .await
            .expect("list sessions");
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].group_key, WorkspaceAgentGroupKey::Done);
        assert_eq!(done[0].updated_at, stored_at);
        let row = AgentSessionCatalogRepo::new(&test_db.db)
            .get(pane)
            .await
            .expect("read catalog")
            .expect("catalog row remains");
        assert_eq!(row.updated_at, stored_at);
        assert!(row.archived_at.is_none());
    }

    #[tokio::test]
    async fn session_agent_same_bucket_skips_and_updated_at_does_not_move_backwards() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let pane = "ws-order:agent";
        let ctx = pane_ctx("ws-order", pane);

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        assert_eq!(service.catalog_upsert_count(), 1);
        service.update_state(
            pane,
            AgentToolType::Codex,
            AgentOccupancy::Running,
            Some("/tmp/p2".into()),
            &ctx,
            OccupancyUpdateKind::Progress,
        );
        assert_eq!(service.catalog_upsert_count(), 1);

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::ForcedIdle,
        );
        assert_eq!(service.catalog_upsert_count(), 2);
        let done_at = service
            .get_all_sessions()
            .into_iter()
            .find(|row| row.session_id == pane)
            .expect("idle session")
            .timestamp;

        tokio::time::sleep(Duration::from_millis(5)).await;
        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/p".into()),
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        assert_eq!(service.catalog_upsert_count(), 3);
        let running_at = service
            .get_all_sessions()
            .into_iter()
            .find(|row| row.session_id == pane)
            .expect("running session")
            .timestamp;
        assert!(running_at > done_at);

        service.flush_catalog().await;
        let row = AgentSessionCatalogRepo::new(&test_db.db)
            .get(pane)
            .await
            .expect("read catalog")
            .expect("catalog row");
        assert_eq!(row.updated_at, running_at);
        assert!(row.updated_at > done_at);
    }

    #[tokio::test]
    async fn session_agent_direct_older_upsert_does_not_regress() {
        let test_db = setup_db().await;
        let repo = AgentSessionCatalogRepo::new(&test_db.db);
        let newer = catalog_row("pane-1", "2026-01-02T00:00:00+00:00");
        let older = catalog_row("pane-1", "2026-01-01T00:00:00+00:00");
        repo.upsert(&newer).await.expect("newer");
        repo.upsert(&older).await.expect("older");
        let row = repo.get("pane-1").await.expect("get").expect("row");
        assert_eq!(row.updated_at, newer.updated_at);
        assert_eq!(row.tool.as_deref(), Some("claude-code"));
    }

    #[tokio::test]
    async fn session_agent_slower_done_write_does_not_land_after_running() {
        let (release_tx, release_rx) = oneshot::channel();
        let store = Arc::new(GateStore::new(release_rx));
        let service = AgentStatusService::with_catalog(
            Arc::clone(&store) as Arc<dyn AgentSessionCatalogStore>
        );
        let pane = "ws-slow:agent";
        let ctx = pane_ctx("ws-slow", pane);

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        wait_until(|| store.entered.load(AtomicOrdering::SeqCst) >= 1).await;
        assert_eq!(store.entered.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(service.catalog_upsert_count(), 1);

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::Progress,
        );
        assert_eq!(service.catalog_upsert_count(), 1);

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Idle,
            None,
            &ctx,
            OccupancyUpdateKind::ForcedIdle,
        );
        let done_at = service
            .get_all_sessions()
            .into_iter()
            .find(|row| row.session_id == pane)
            .expect("done session")
            .timestamp;
        tokio::time::sleep(Duration::from_millis(5)).await;
        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            None,
            &ctx,
            OccupancyUpdateKind::NewTurn,
        );
        assert_eq!(service.catalog_upsert_count(), 3);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            store.entered.load(AtomicOrdering::SeqCst),
            1,
            "later writes stay queued behind the in-flight upsert"
        );
        let running_at = service
            .get_all_sessions()
            .into_iter()
            .find(|row| row.session_id == pane)
            .expect("running session")
            .timestamp;
        assert!(running_at > done_at);

        release_tx.send(()).expect("release");
        service.flush_catalog().await;
        assert_eq!(store.entered.load(AtomicOrdering::SeqCst), 3);
        assert_eq!(store.updated_at(pane).as_deref(), Some(running_at.as_str()));
        assert!(store.updated_at(pane).as_deref().unwrap() > done_at.as_str());
    }

    #[tokio::test]
    async fn session_agent_archive_hides_row() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let pane = "ws-arch:agent";
        service.update_state(
            pane,
            AgentToolType::Cursor,
            AgentOccupancy::Running,
            None,
            &pane_ctx("ws-arch", pane),
            OccupancyUpdateKind::NewTurn,
        );
        service.flush_catalog().await;
        assert_eq!(
            service
                .list_agent_session_statuses()
                .await
                .expect("list")
                .len(),
            1
        );

        service.archive_agent_session(pane).await.expect("archive");
        let listed = service.list_agent_session_statuses().await.expect("list");
        assert!(listed.iter().all(|row| row.session_id != pane));
        let row = AgentSessionCatalogRepo::new(&test_db.db)
            .get(pane)
            .await
            .expect("get")
            .expect("row kept");
        assert!(row.archived_at.is_some());

        service
            .archive_agent_session("missing-session")
            .await
            .expect("unknown id");
        assert!(AgentSessionCatalogRepo::new(&test_db.db)
            .get("missing-session")
            .await
            .expect("get")
            .is_none());
        assert!(service
            .list_agent_session_statuses()
            .await
            .expect("list")
            .iter()
            .all(|row| row.session_id != pane));
    }

    #[tokio::test]
    async fn session_agent_restart_without_live_map_is_done() {
        let test_db = setup_db().await;
        let pane = "ws-restart:agent";
        let stored_at = "2026-03-01T00:00:00+00:00";
        AgentSessionCatalogRepo::new(&test_db.db)
            .upsert(&catalog_row(pane, stored_at))
            .await
            .expect("seed");

        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let listed = service.list_agent_session_statuses().await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].group_key, WorkspaceAgentGroupKey::Done);
        assert_eq!(listed[0].updated_at, stored_at);
        assert!(service.get_all_sessions().is_empty());

        service.update_state(
            pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            None,
            &pane_ctx("ws-restart", pane),
            OccupancyUpdateKind::NewTurn,
        );
        let live = service.list_agent_session_statuses().await.expect("list");
        assert_eq!(live[0].group_key, WorkspaceAgentGroupKey::Running);
        assert_ne!(live[0].updated_at, stored_at);
    }

    #[tokio::test]
    async fn session_agent_archived_workspace_is_omitted() {
        let test_db = setup_db().await;
        let project = ProjectRepo::new(&test_db.db)
            .create(
                "session-agent".into(),
                "/tmp/session-agent".into(),
                0,
                None,
                None,
            )
            .await
            .expect("project");
        let workspace = WorkspaceRepo::new(&test_db.db)
            .create(
                project.guid,
                "ws".into(),
                None,
                "feature".into(),
                "main".into(),
                0,
                None,
                None,
                None,
                None,
                false,
                None,
                None,
                None,
                WorkspaceCreateSource::Manual,
            )
            .await
            .expect("workspace");
        WorkspaceRepo::new(&test_db.db)
            .archive_workspace(&workspace.guid)
            .await
            .expect("archive workspace");

        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let archived_pane = format!("{}:agent", workspace.guid);
        service.update_state(
            &archived_pane,
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            None,
            &pane_ctx(&workspace.guid, &archived_pane),
            OccupancyUpdateKind::NewTurn,
        );
        service.update_state(
            "project-ctx:agent",
            AgentToolType::Codex,
            AgentOccupancy::Running,
            None,
            &pane_ctx("project-ctx", "project-ctx:agent"),
            OccupancyUpdateKind::NewTurn,
        );
        service.flush_catalog().await;

        let listed = service.list_agent_session_statuses().await.expect("list");
        assert!(listed.iter().all(|row| row.session_id != archived_pane));
        assert!(listed
            .iter()
            .any(|row| row.session_id == "project-ctx:agent"));
    }

    #[tokio::test]
    async fn live_list_follows_open_chats_and_terminal_windows() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        service.update_state(
            "ws-live:open",
            AgentToolType::ClaudeCode,
            AgentOccupancy::Running,
            Some("/tmp/open".into()),
            &pane_ctx("ws-live", "ws-live:open"),
            OccupancyUpdateKind::NewTurn,
        );
        AgentSessionCatalogRepo::new(&test_db.db)
            .upsert(&catalog_row("ws-live:closed", "2026-01-01T00:00:00+00:00"))
            .await
            .expect("seed closed pane");
        service.flush_catalog().await;

        let listed = service
            .list_live_agent_sessions(AgentSessionLiveSet {
                chats: vec![AgentSessionChatRef {
                    id: "chat-1".into(),
                    context_id: "ws-live".into(),
                    provider_id: "codex".into(),
                    cwd: "/tmp/chat".into(),
                    updated_at: "2026-04-01T00:00:00+00:00".into(),
                    title: Some("Fix login".into()),
                }],
                open_terminal_panes: Some(HashSet::from(["ws-live:open".to_string()])),
                shell_terminal_panes: HashSet::new(),
            })
            .await
            .expect("live list");
        let ids: Vec<_> = listed.iter().map(|row| row.session_id.as_str()).collect();
        assert_eq!(ids, vec!["chat:chat-1", "ws-live:open"]);
        assert_eq!(
            session_by_id(&listed, "chat:chat-1").surface_id.as_deref(),
            Some("chat-1")
        );
        assert_eq!(
            session_by_id(&listed, "chat:chat-1").context_id.as_deref(),
            Some("ws-live")
        );
        assert_eq!(
            session_by_id(&listed, "chat:chat-1").title.as_deref(),
            Some("Fix login")
        );
        assert_eq!(
            session_by_id(&listed, "chat:chat-1").provider_id.as_deref(),
            Some("codex")
        );

        service.flush_catalog().await;
        assert!(AgentSessionCatalogRepo::new(&test_db.db)
            .get("ws-live:closed")
            .await
            .expect("read")
            .is_none());
        assert!(AgentSessionCatalogRepo::new(&test_db.db)
            .get("ws-live:open")
            .await
            .expect("read")
            .is_some());
    }

    #[tokio::test]
    async fn live_list_keeps_terminals_when_inventory_is_unavailable() {
        let test_db = setup_db().await;
        AgentSessionCatalogRepo::new(&test_db.db)
            .upsert(&catalog_row("ws-1:kept", "2026-01-01T00:00:00+00:00"))
            .await
            .expect("seed");
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        let listed = service
            .list_live_agent_sessions(AgentSessionLiveSet {
                chats: Vec::new(),
                open_terminal_panes: None,
                shell_terminal_panes: HashSet::new(),
            })
            .await
            .expect("live list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "ws-1:kept");
    }

    #[tokio::test]
    async fn live_list_hides_shell_title_and_restores_when_agent_returns() {
        let test_db = setup_db().await;
        let service = AgentStatusService::with_db(Arc::clone(&test_db.db));
        AgentSessionCatalogRepo::new(&test_db.db)
            .upsert(&catalog_row("ws-1:agent", "2026-01-01T00:00:00+00:00"))
            .await
            .expect("seed");

        let hidden = service
            .list_live_agent_sessions(AgentSessionLiveSet {
                chats: Vec::new(),
                open_terminal_panes: Some(HashSet::from(["ws-1:agent".to_string()])),
                shell_terminal_panes: HashSet::from(["ws-1:agent".to_string()]),
            })
            .await
            .expect("hide shell");
        assert!(hidden.is_empty());
        service.flush_catalog().await;
        assert!(AgentSessionCatalogRepo::new(&test_db.db)
            .get("ws-1:agent")
            .await
            .expect("read")
            .is_some());

        let restored = service
            .list_live_agent_sessions(AgentSessionLiveSet {
                chats: Vec::new(),
                open_terminal_panes: Some(HashSet::from(["ws-1:agent".to_string()])),
                shell_terminal_panes: HashSet::new(),
            })
            .await
            .expect("restore agent");
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].session_id, "ws-1:agent");
    }

    fn catalog_row(session_id: &str, updated_at: &str) -> AgentSessionCatalogRow {
        AgentSessionCatalogRow {
            session_id: session_id.to_string(),
            context_id: Some("ws-1".into()),
            surface: "terminal".into(),
            tool: Some("claude-code".into()),
            project_path: Some("/tmp/p".into()),
            updated_at: updated_at.to_string(),
        }
    }

    async fn wait_until(mut ready: impl FnMut() -> bool) {
        for _ in 0..50 {
            if ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    struct GateStore {
        rows: Mutex<HashMap<String, AgentSessionCatalogRow>>,
        entered: AtomicUsize,
        release: Mutex<Option<oneshot::Receiver<()>>>,
        archived: Mutex<HashSet<String>>,
    }

    impl GateStore {
        fn new(release: oneshot::Receiver<()>) -> Self {
            Self {
                rows: Mutex::new(HashMap::new()),
                entered: AtomicUsize::new(0),
                release: Mutex::new(Some(release)),
                archived: Mutex::new(HashSet::new()),
            }
        }

        fn updated_at(&self, session_id: &str) -> Option<String> {
            self.rows
                .lock()
                .get(session_id)
                .map(|row| row.updated_at.clone())
        }
    }

    #[async_trait::async_trait]
    impl AgentSessionCatalogStore for GateStore {
        async fn upsert(&self, row: AgentSessionCatalogRow) -> std::result::Result<(), String> {
            self.entered.fetch_add(1, AtomicOrdering::SeqCst);
            let release = self.release.lock().take();
            if let Some(release) = release {
                let _ = release.await;
            }
            let mut rows = self.rows.lock();
            if let Some(existing) = rows.get(&row.session_id) {
                if row.updated_at < existing.updated_at {
                    return Ok(());
                }
            }
            if self.archived.lock().contains(&row.session_id) {
                return Ok(());
            }
            rows.insert(row.session_id.clone(), row);
            Ok(())
        }

        async fn list_open(&self) -> std::result::Result<Vec<AgentSessionCatalogRow>, String> {
            let archived = self.archived.lock().clone();
            Ok(self
                .rows
                .lock()
                .values()
                .filter(|row| !archived.contains(&row.session_id))
                .cloned()
                .collect())
        }

        async fn archived_session_ids(&self) -> std::result::Result<HashSet<String>, String> {
            Ok(self.archived.lock().clone())
        }

        async fn delete(&self, session_id: &str) -> std::result::Result<(), String> {
            self.rows.lock().remove(session_id);
            Ok(())
        }

        async fn archive(&self, session_id: &str) -> std::result::Result<(), String> {
            self.archived.lock().insert(session_id.to_string());
            Ok(())
        }

        async fn archived_workspace_ids(&self) -> std::result::Result<HashSet<String>, String> {
            Ok(HashSet::new())
        }
    }

    fn status_snapshot(
        session_id: &str,
        context_id: Option<&str>,
        group_key: WorkspaceAgentGroupKey,
        updated_at: &str,
    ) -> AgentSessionStatusSnapshot {
        AgentSessionStatusSnapshot {
            session_id: session_id.to_string(),
            context_id: context_id.map(str::to_string),
            surface: AgentSurface::Chat,
            surface_id: None,
            tool: None,
            provider_id: None,
            program_status: None,
            state: None,
            group_key,
            updated_at: updated_at.to_string(),
            project_path: None,
            title: None,
        }
    }

    #[test]
    fn page_agent_sessions_filters_group_and_context_without_changing_totals() {
        let snaps = vec![
            status_snapshot(
                "a",
                Some("ws-1"),
                WorkspaceAgentGroupKey::Running,
                "2026-01-03T00:00:00Z",
            ),
            status_snapshot(
                "b",
                Some("ws-1"),
                WorkspaceAgentGroupKey::Done,
                "2026-01-02T00:00:00Z",
            ),
            status_snapshot(
                "c",
                Some("ws-2"),
                WorkspaceAgentGroupKey::Running,
                "2026-01-01T00:00:00Z",
            ),
            status_snapshot(
                "d",
                Some("ws-1"),
                WorkspaceAgentGroupKey::Running,
                "2026-01-04T00:00:00Z",
            ),
        ];
        let running = AgentSessionListFilter {
            group_key: Some("running"),
            context_id: Some("ws-1"),
            provider_ids: &[],
        };
        let page = page_agent_sessions(snaps.clone(), None, 1, running);
        assert_eq!(page.sessions.len(), 1);
        assert_eq!(page.sessions[0].session_id, "d");
        assert_eq!(page.total, 4);
        assert_eq!(page.counts.running, 3);
        assert_eq!(page.counts.done, 1);
        assert_eq!(page.counts.permission, 0);
        assert_eq!(page.counts.attention, 0);
        let cursor = page.next_cursor.expect("older running row");

        let next = page_agent_sessions(snaps.clone(), Some(&cursor), 1, running);
        assert_eq!(
            next.sessions
                .iter()
                .map(|row| row.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["a"]
        );
        assert!(next.next_cursor.is_none());
        assert_eq!(next.total, 4);

        let unknown = page_agent_sessions(
            snaps.clone(),
            None,
            20,
            AgentSessionListFilter {
                group_key: Some("nope"),
                context_id: Some("ws-1"),
                provider_ids: &[],
            },
        );
        assert!(unknown.sessions.is_empty());
        assert_eq!(unknown.total, 4);
        assert!(unknown.next_cursor.is_none());

        let idle = page_agent_sessions(
            snaps.clone(),
            None,
            20,
            AgentSessionListFilter {
                group_key: Some("idle"),
                context_id: Some("ws-1"),
                provider_ids: &[],
            },
        );
        assert_eq!(idle.sessions.len(), 1);
        assert_eq!(idle.sessions[0].session_id, "b");

        let blank = page_agent_sessions(
            snaps.clone(),
            None,
            1,
            AgentSessionListFilter {
                group_key: Some("  "),
                context_id: None,
                provider_ids: &[],
            },
        );
        assert_eq!(blank.sessions[0].session_id, "d");
        assert_eq!(blank.total, 4);
    }

    #[tokio::test]
    async fn live_report_reaches_filtered_inbox_with_its_registered_provider_and_block_reason() {
        let service = AgentStatusService::new();
        let pane = "ws:1";
        service.update_state(
            pane,
            AgentToolType::Agent,
            AgentOccupancy::Idle,
            None,
            &pane_ctx("ws", pane),
            OccupancyUpdateKind::QuietIdle,
        );
        let reported = TerminalProgramStatus {
            app: Some("my-cli".to_string()),
            state: crate::service::terminal::ProgramState::Blocked,
            kind: Some(crate::service::terminal::ProgramBlockKind::Question),
        };
        {
            let mut sessions = service.sessions.write();
            let record = sessions.get_mut(pane).unwrap();
            record.provider_id = Some("configured-agent".to_string());
            record.program_status = Some(reported.clone());
        }
        let rows = service.list_agent_session_statuses().await.unwrap();
        let page = page_agent_sessions(
            rows,
            None,
            10,
            AgentSessionListFilter {
                group_key: Some("attention"),
                context_id: Some("ws"),
                provider_ids: &["configured-agent"],
            },
        );
        assert_eq!(page.counts.attention, 1);
        assert_eq!(page.sessions[0].program_status.as_ref(), Some(&reported));
    }

    #[test]
    fn page_agent_sessions_provider_filter_narrows_counts() {
        let mut claude = status_snapshot(
            "claude-row",
            Some("ws-1"),
            WorkspaceAgentGroupKey::Running,
            "2026-01-02T00:00:00Z",
        );
        claude.tool = Some(super::AgentToolType::ClaudeCode);
        let mut codex = status_snapshot(
            "codex-row",
            Some("ws-1"),
            WorkspaceAgentGroupKey::Done,
            "2026-01-03T00:00:00Z",
        );
        codex.tool = Some(super::AgentToolType::Codex);
        let snaps = vec![claude, codex];
        let page = page_agent_sessions(
            snaps,
            None,
            20,
            AgentSessionListFilter {
                group_key: None,
                context_id: None,
                provider_ids: &["claude"],
            },
        );
        assert_eq!(
            page.sessions
                .iter()
                .map(|row| row.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude-row"]
        );
        assert_eq!(page.total, 1);
        assert_eq!(page.counts.running, 1);
        assert_eq!(page.counts.done, 0);
    }
}
