use super::*;
use core_service::service::terminal::{TerminalCandidateSource, WorkspaceTerminalCandidate};
use core_service::{
    CaptureSideContextParams, CreateSessionParams, TerminalKind, TerminalSideChatRecord,
    TerminalSideChatStatus, UpsertTerminalSideChatParams,
};
use uuid::Uuid;

impl WsMessageService {
    /// APP-063: create a terminal session via service API (no browser required).
    pub(super) async fn handle_terminal_session_create(
        &self,
        req: TerminalSessionCreateRequest,
    ) -> Result<Value> {
        let workspace_id = req.workspace_id.trim().to_string();
        if workspace_id.is_empty() {
            return Err(ServiceError::Validation(
                "workspace_id is required".to_string(),
            ));
        }
        let session_id = req
            .session_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let (_rx, _snapshot) = self
            .terminal_service
            .create_session(CreateSessionParams {
                session_id: session_id.clone(),
                workspace_id: workspace_id.clone(),
                shell: req.shell,
                cols: req.cols,
                rows: req.rows,
                project_name: req.project_name,
                workspace_name: req.workspace_name,
                window_name: req.name,
                cwd: req.cwd,
                terminal_kind: TerminalKind::default(),
                side_chat_id: None,
                source_pane_id: None,
                source_tmux_window_name: None,
                origin: req.origin,
                run_guid: req.run_guid,
                automation_guid: req.automation_guid,
                initial_input: req.initial_input,
            })
            .await?;

        let mut detached = false;
        if req.detach_after_create {
            // Keep the tmux window; drop the in-process PTY attach used only to create it.
            self.terminal_service.close_session(&session_id).await?;
            detached = true;
        }

        Ok(json!(TerminalSessionCreateResponse {
            session_id,
            workspace_id,
            detached,
        }))
    }

    pub(super) async fn handle_terminal_session_list(
        &self,
        req: TerminalSessionListRequest,
    ) -> Result<Value> {
        let sessions = self.terminal_service.list_session_details().await;
        let filtered: Vec<_> = match req.workspace_id.as_ref() {
            Some(ws) => sessions
                .into_iter()
                .filter(|s| s.workspace_id == *ws)
                .collect(),
            None => sessions,
        };
        Ok(json!({ "sessions": filtered }))
    }

    pub(super) async fn handle_terminal_session_close(
        &self,
        req: TerminalSessionCloseRequest,
    ) -> Result<Value> {
        self.terminal_service.close_session(&req.session_id).await?;
        Ok(json!({ "success": true, "session_id": req.session_id }))
    }

    pub(super) async fn handle_terminal_session_destroy(
        &self,
        req: TerminalSessionDestroyRequest,
    ) -> Result<Value> {
        self.terminal_service
            .destroy_session(&req.session_id)
            .await?;
        Ok(json!({ "success": true, "session_id": req.session_id }))
    }

    /// APP-055: rotate/open latest Run log and write a start header.
    pub(super) fn handle_run_log_start(&self, req: RunLogStartRequest) -> Result<Value> {
        let latest_path = self.terminal_service.run_log_start(
            &req.project_root,
            &req.window_name,
            req.command.as_deref(),
        )?;
        Ok(json!(RunLogStartResponse { latest_path }))
    }

    /// APP-055: resolve preferred latest Run log path (if any).
    pub(super) fn handle_run_log_resolve_latest(
        &self,
        req: RunLogResolveLatestRequest,
    ) -> Result<Value> {
        let resolved = self
            .terminal_service
            .run_log_resolve_latest(&req.project_root, req.preferred_window.as_deref());
        Ok(json!(RunLogResolveLatestResponse {
            latest_path: resolved
                .as_ref()
                .map(|item| item.path.to_string_lossy().into_owned()),
            reason: resolved
                .as_ref()
                .map(|item| item.reason.as_str().to_string()),
            other_latest_paths: resolved
                .map(|item| {
                    item.other_paths
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default(),
        }))
    }

    pub(super) async fn handle_terminal_workspace_candidates(
        &self,
        req: TerminalWorkspaceCandidatesRequest,
    ) -> Result<Value> {
        let workspace_id = req.workspace_id.trim().to_string();
        if workspace_id.is_empty() {
            return Err(ServiceError::Validation(
                "workspace_id is required".to_string(),
            ));
        }

        let (project_name, workspace_name) = self
            .resolve_terminal_workspace_names(
                &workspace_id,
                req.project_name.as_deref(),
                req.workspace_name.as_deref(),
            )
            .await?;

        let candidates = self
            .terminal_service
            .workspace_candidates(
                &workspace_id,
                project_name.as_deref(),
                workspace_name.as_deref(),
            )
            .await
            .into_iter()
            .map(|candidate| {
                workspace_candidate_to_dto(
                    candidate,
                    &workspace_id,
                    project_name.as_deref(),
                    workspace_name.as_deref(),
                )
            })
            .collect();
        Ok(json!(TerminalWorkspaceCandidatesResponse { candidates }))
    }

    pub(super) async fn handle_terminal_side_context_capture(
        &self,
        req: TerminalSideContextCaptureRequest,
    ) -> Result<Value> {
        let captured = self
            .terminal_service
            .capture_side_context(CaptureSideContextParams {
                workspace_id: req.workspace_id,
                project_name: req.project_name,
                workspace_name: req.workspace_name,
                source_session_id: req.source_session_id,
                source_tmux_window_name: req.source_tmux_window_name,
                max_prompt_bytes: req.max_prompt_bytes,
            })
            .await?;

        Ok(json!(TerminalSideContextCaptureResponse {
            workspace_id: captured.workspace_id,
            project_name: captured.project_name,
            workspace_name: captured.workspace_name,
            tmux_window_name: captured.tmux_window_name,
            tmux_window_index: captured.tmux_window_index,
            captured_lines: captured.captured_lines,
            captured_bytes: captured.captured_bytes,
            prompt_budget_bytes: captured.prompt_budget_bytes,
            omitted_older_bytes: captured.omitted_older_bytes,
            omitted_middle_bytes: captured.omitted_middle_bytes,
            truncated_bytes: captured.truncated_bytes,
            text: captured.text,
        }))
    }

    pub(super) async fn handle_terminal_side_chat_list(
        &self,
        req: TerminalSideChatListRequest,
    ) -> Result<Value> {
        let workspace_id = req.workspace_id.trim().to_string();
        if workspace_id.is_empty() {
            return Err(ServiceError::Validation(
                "workspace_id is required".to_string(),
            ));
        }

        let records = self
            .terminal_service
            .list_side_chat_records(&workspace_id)
            .await?
            .into_iter()
            .map(side_chat_record_to_dto)
            .collect();

        Ok(json!(TerminalSideChatListResponse {
            workspace_id,
            records,
        }))
    }

    pub(super) async fn handle_terminal_side_chat_upsert(
        &self,
        req: TerminalSideChatUpsertRequest,
    ) -> Result<Value> {
        let status = TerminalSideChatStatus::try_from(req.record.status.as_str())
            .map_err(ServiceError::Validation)?;
        let record = self
            .terminal_service
            .upsert_side_chat_record(UpsertTerminalSideChatParams {
                side_chat_id: req.record.side_chat_id,
                workspace_id: req.record.workspace_id,
                project_name: req.record.project_name,
                workspace_name: req.record.workspace_name,
                source_pane_id: req.record.source_pane_id,
                source_tmux_window_name: req.record.source_tmux_window_name,
                source_surface_kind: req.record.source_surface_kind,
                source_surface_ref_json: req.record.source_surface_ref_json,
                side_tmux_window_name: req.record.side_tmux_window_name,
                agent_ref_json: req.record.agent_ref_json,
                color_hex: req.record.color_hex,
                status,
            })
            .await?;
        Ok(json!(side_chat_record_to_dto(record)))
    }

    pub(super) async fn handle_terminal_side_chat_status_update(
        &self,
        req: TerminalSideChatStatusRequest,
    ) -> Result<Value> {
        let status = TerminalSideChatStatus::try_from(req.status.as_str())
            .map_err(ServiceError::Validation)?;
        let record = self
            .terminal_service
            .set_side_chat_status(&req.workspace_id, &req.side_chat_id, status)
            .await?;
        Ok(json!(side_chat_record_to_dto(record)))
    }

    pub(super) async fn handle_terminal_side_chat_close(
        &self,
        req: TerminalSideChatCloseRequest,
    ) -> Result<Value> {
        self.terminal_service
            .close_side_chat(&req.workspace_id, &req.side_chat_id)
            .await?;
        Ok(json!({
            "ok": true,
            "workspace_id": req.workspace_id,
            "side_chat_id": req.side_chat_id,
            "closed": true,
        }))
    }

    async fn resolve_terminal_workspace_names(
        &self,
        workspace_id: &str,
        requested_project_name: Option<&str>,
        requested_workspace_name: Option<&str>,
    ) -> Result<(Option<String>, Option<String>)> {
        let mut project_name = requested_project_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);
        let mut workspace_name = requested_workspace_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned);

        if project_name.is_some() && workspace_name.is_some() {
            return Ok((project_name, workspace_name));
        }

        let Some(workspace) = self
            .workspace_service
            .get_workspace(workspace_id.to_string())
            .await?
        else {
            return Ok((project_name, workspace_name));
        };

        workspace_name.get_or_insert(workspace.model.name.clone());

        if project_name.is_none() {
            if let Some(project) = self
                .project_service
                .get_project(workspace.model.project_guid.clone())
                .await?
            {
                project_name = Some(project.name);
            }
        }

        Ok((project_name, workspace_name))
    }
}

fn workspace_candidate_to_dto(
    candidate: WorkspaceTerminalCandidate,
    workspace_id: &str,
    project_name: Option<&str>,
    workspace_name: Option<&str>,
) -> TerminalWorkspaceCandidate {
    let (program_status, session_title, dynamic_title, osc_title) = candidate
        .title
        .map(|title| {
            (
                title.program_status,
                title.session_title,
                title.dynamic_title,
                title.osc_title,
            )
        })
        .unwrap_or_default();
    let revision = candidate.revision;
    match candidate.source {
        TerminalCandidateSource::Active(session) => TerminalWorkspaceCandidate {
            id: format!("session:{}", session.session_id),
            label: session
                .terminal_name
                .clone()
                .or_else(|| session.cwd.clone())
                .unwrap_or_else(|| "Active terminal".to_string()),
            workspace_id: session.workspace_id,
            session_id: Some(session.session_id),
            tmux_session: session.tmux_session,
            tmux_window_name: session.terminal_name.clone(),
            tmux_window_index: session.tmux_window_index,
            tmux_window_id: session.tmux_window_id,
            session_type: Some(format!("{:?}", session.session_type).to_lowercase()),
            project_name: session
                .project_name
                .or_else(|| project_name.map(str::to_owned)),
            workspace_name: session
                .workspace_name
                .or_else(|| workspace_name.map(str::to_owned)),
            terminal_name: session.terminal_name,
            cwd: session.cwd,
            terminal_kind: Some(session.terminal_kind.as_str().to_owned()),
            side_chat_id: session.side_chat_id,
            source_pane_id: session.source_pane_id,
            source_tmux_window_name: session.source_tmux_window_name,
            active: true,
            revision,
            program_status,
            session_title,
            dynamic_title,
            osc_title,
        },
        TerminalCandidateSource::Detached {
            master,
            window,
            metadata,
        } => TerminalWorkspaceCandidate {
            id: format!("tmux:{}:{}", master, window.index),
            workspace_id: workspace_id.to_owned(),
            label: window.name.clone(),
            session_id: Some(format!("{workspace_id}:tmux:{}", window.id)),
            tmux_session: Some(master),
            tmux_window_name: Some(window.name.clone()),
            tmux_window_index: Some(window.index),
            tmux_window_id: Some(window.id),
            session_type: Some("tmux".into()),
            project_name: project_name.map(str::to_owned),
            workspace_name: workspace_name.map(str::to_owned),
            terminal_name: Some(window.name),
            cwd: None,
            terminal_kind: metadata.terminal_kind,
            side_chat_id: metadata.side_chat_id,
            source_pane_id: metadata.source_pane_id,
            source_tmux_window_name: metadata.source_tmux_window_name,
            active: false,
            revision,
            program_status,
            session_title,
            dynamic_title,
            osc_title,
        },
    }
}

fn side_chat_record_to_dto(record: TerminalSideChatRecord) -> TerminalSideChatRecordDto {
    TerminalSideChatRecordDto {
        side_chat_id: record.side_chat_id,
        workspace_id: record.workspace_id,
        project_name: record.project_name,
        workspace_name: record.workspace_name,
        source_pane_id: record.source_pane_id,
        source_tmux_window_name: record.source_tmux_window_name,
        source_surface_kind: record.source_surface_kind,
        source_surface_ref_json: record.source_surface_ref_json,
        side_tmux_window_name: record.side_tmux_window_name,
        agent_ref_json: record.agent_ref_json,
        color_hex: record.color_hex,
        status: record.status.as_str().to_string(),
        created_at: Some(record.created_at.and_utc().to_rfc3339()),
        updated_at: Some(record.updated_at.and_utc().to_rfc3339()),
    }
}
