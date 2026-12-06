use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use super::agent_status::{AgentAttentionReason, AgentStatusUpdate, AgentToolType};

fn notification_settings_path() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".atmos")
        .join("config")
        .join("notification_settings.json")
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSettings {
    #[serde(default)]
    pub browser_notification: bool,
    #[serde(default)]
    pub desktop_notification: bool,
    #[serde(default)]
    pub app_toast_notification: bool,
    /// When false (default), browser/desktop system notifications are only
    /// delivered while the app is unfocused/backgrounded. When true, system
    /// notifications fire even while the user is actively using Atmos.
    #[serde(default)]
    pub system_notification_when_focused: bool,
    #[serde(default = "default_true")]
    pub notify_on_permission_request: bool,
    #[serde(default = "default_true")]
    pub notify_on_task_complete: bool,
    #[serde(default = "default_true")]
    pub notify_on_automation_outcome: bool,
    #[serde(default)]
    pub push_automation_outcomes: bool,
    #[serde(default)]
    pub push_servers: Vec<PushServerConfig>,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            browser_notification: false,
            desktop_notification: false,
            app_toast_notification: false,
            system_notification_when_focused: false,
            notify_on_permission_request: true,
            notify_on_task_complete: true,
            notify_on_automation_outcome: true,
            push_automation_outcomes: false,
            push_servers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushServerConfig {
    pub id: String,
    pub enabled: bool,
    #[serde(rename = "type")]
    pub server_type: PushServerType,
    pub url: String,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub device_key: Option<String>,
    #[serde(default)]
    pub custom_body_template: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PushServerType {
    Ntfy,
    Bark,
    Gotify,
    CustomWebhook,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationPayload {
    pub title: String,
    pub body: String,
    pub tool: String,
    pub state: String,
    pub session_id: String,
    #[serde(default)]
    pub project_path: Option<String>,
    /// Navigation targets for client click-to-jump (desktop/browser notifications).
    #[serde(default)]
    pub context_id: Option<String>,
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub side_chat_id: Option<String>,
    #[serde(default)]
    pub source_pane_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Occupancy notify intent. Absent on automation / test payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentAttentionReason>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationNotificationPayload {
    pub title: String,
    pub body: String,
    pub automation_guid: String,
    pub automation_display_name: String,
    pub run_guid: String,
    pub status: String,
    #[serde(default)]
    pub result_path: Option<String>,
}

pub struct NotificationService {
    settings: RwLock<NotificationSettings>,
    client_notification_tx: broadcast::Sender<NotificationPayload>,
    http_client: reqwest::Client,
}

impl NotificationService {
    pub fn new() -> Self {
        let settings = load_settings().unwrap_or_default();
        let (client_notification_tx, _) = broadcast::channel(64);
        Self {
            settings: RwLock::new(settings),
            client_notification_tx,
            http_client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub fn subscribe_client_notifications(&self) -> broadcast::Receiver<NotificationPayload> {
        self.client_notification_tx.subscribe()
    }

    pub fn get_settings(&self) -> NotificationSettings {
        self.settings.read().clone()
    }

    pub fn update_settings(&self, new_settings: NotificationSettings) -> Result<(), String> {
        let mut guard = self.settings.write();
        save_settings(&new_settings)?;
        *guard = new_settings;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn replace_settings_for_test(&self, settings: NotificationSettings) {
        *self.settings.write() = settings;
    }

    pub fn on_agent_notify_intent(
        self: &Arc<Self>,
        update: &AgentStatusUpdate,
        reason: AgentAttentionReason,
    ) {
        let settings = self.settings.read().clone();
        let allowed = match reason {
            AgentAttentionReason::PermissionRequest => settings.notify_on_permission_request,
            AgentAttentionReason::TaskComplete => settings.notify_on_task_complete,
        };
        if !allowed {
            return;
        }

        let tool_name = format!("{}", update.tool);
        let (title, body) = match reason {
            AgentAttentionReason::PermissionRequest => (
                format!("{} - Permission Required", tool_display_name(&update.tool)),
                format!(
                    "{} is requesting permission to proceed.",
                    tool_display_name(&update.tool)
                ),
            ),
            AgentAttentionReason::TaskComplete => (
                format!("{} - Task Complete", tool_display_name(&update.tool)),
                format!("{} has finished running.", tool_display_name(&update.tool)),
            ),
        };

        let payload = NotificationPayload {
            title: title.clone(),
            body: body.clone(),
            tool: tool_name,
            state: format!("{}", update.state),
            session_id: update.session_id.clone(),
            project_path: update.project_path.clone(),
            context_id: update.context_id.clone(),
            pane_id: update.pane_id.clone(),
            side_chat_id: update.side_chat_id.clone(),
            source_pane_id: update.source_pane_id.clone(),
            surface: Some(update.surface.as_str().to_string()),
            surface_id: update.surface_id.clone(),
            space_id: update.space_id.clone(),
            provider_id: update.provider_id.clone(),
            reason: Some(reason),
        };

        if settings.browser_notification
            || settings.desktop_notification
            || settings.app_toast_notification
        {
            self.broadcast_client_notification(&payload);
        }

        if !settings.push_servers.is_empty() {
            let service = Arc::clone(self);
            let servers = settings.push_servers.clone();
            tokio::spawn(async move {
                for server in servers {
                    if server.enabled {
                        if let Err(e) = service.send_push_notification(&server, &payload).await {
                            warn!("Failed to send push notification to {}: {}", server.url, e);
                        }
                    }
                }
            });
        }
    }

    pub fn on_automation_run_outcome(
        self: &Arc<Self>,
        automation_guid: impl Into<String>,
        automation_display_name: impl Into<String>,
        run_guid: impl Into<String>,
        status: impl Into<String>,
        result_path: Option<String>,
    ) -> Option<AutomationNotificationPayload> {
        let status = status.into();
        let status_label = automation_terminal_status_label(&status)?;
        let automation_display_name = automation_display_name.into();
        let payload = AutomationNotificationPayload {
            title: format!("Automation {status_label}"),
            body: format!("{automation_display_name} {status_label}."),
            automation_guid: automation_guid.into(),
            automation_display_name,
            run_guid: run_guid.into(),
            status,
            result_path,
        };

        let settings = self.settings.read().clone();
        let should_notify_client = settings.notify_on_automation_outcome
            && (settings.browser_notification || settings.desktop_notification);

        if settings.push_automation_outcomes {
            let servers: Vec<PushServerConfig> = settings
                .push_servers
                .into_iter()
                .filter(|server| server.enabled)
                .collect();
            if !servers.is_empty() {
                let service = Arc::clone(self);
                let push_payload = automation_push_payload(&payload);
                tokio::spawn(async move {
                    for server in servers {
                        if let Err(e) = service.send_push_notification(&server, &push_payload).await
                        {
                            warn!(
                                "Failed to send automation push notification to {}: {}",
                                server.url, e
                            );
                        }
                    }
                });
            }
        }

        should_notify_client.then_some(payload)
    }

    fn broadcast_client_notification(&self, payload: &NotificationPayload) {
        if let Err(error) = self.client_notification_tx.send(payload.clone()) {
            warn!("Failed to publish agent notification: {}", error);
        }
    }

    pub async fn test_push(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        self.send_push_notification(server, payload).await
    }

    async fn send_push_notification(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        match server.server_type {
            PushServerType::Ntfy => self.send_ntfy(server, payload).await,
            PushServerType::Bark => self.send_bark(server, payload).await,
            PushServerType::Gotify => self.send_gotify(server, payload).await,
            PushServerType::CustomWebhook => self.send_custom_webhook(server, payload).await,
        }
    }

    async fn send_ntfy(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        let topic = server.topic.as_deref().unwrap_or("atmos");
        let url = format!("{}/{}", server.url.trim_end_matches('/'), topic);

        let mut req = self
            .http_client
            .post(&url)
            .header("Title", &payload.title)
            .header("Priority", "default")
            .header("Tags", "robot")
            .body(payload.body.clone());

        if let Some(ref token) = server.token {
            req = req.header("Authorization", format!("Bearer {}", token));
        }

        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("ntfy returned status {}", resp.status()));
        }
        debug!("ntfy notification sent to {}", url);
        Ok(())
    }

    async fn send_bark(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        let device_key = server
            .device_key
            .as_deref()
            .ok_or_else(|| "Bark device key is required".to_string())?;

        let url = format!(
            "{}/{}/{}/{}",
            server.url.trim_end_matches('/'),
            device_key,
            urlencoding::encode(&payload.title),
            urlencoding::encode(&payload.body)
        );

        let resp = self
            .http_client
            .get(&url)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Bark returned status {}", resp.status()));
        }
        debug!("Bark notification sent to {}", server.url);
        Ok(())
    }

    async fn send_gotify(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        let url = format!("{}/message", server.url.trim_end_matches('/'));
        let token = server
            .token
            .as_deref()
            .ok_or_else(|| "Gotify token is required".to_string())?;

        let body = serde_json::json!({
            "title": payload.title,
            "message": payload.body,
            "priority": 5
        });

        let resp = self
            .http_client
            .post(&url)
            .header("X-Gotify-Key", token)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Gotify returned status {}", resp.status()));
        }
        debug!("Gotify notification sent to {}", url);
        Ok(())
    }

    async fn send_custom_webhook(
        &self,
        server: &PushServerConfig,
        payload: &NotificationPayload,
    ) -> Result<(), String> {
        let body = if let Some(ref template) = server.custom_body_template {
            let rendered = template
                .replace("{{title}}", &payload.title)
                .replace("{{body}}", &payload.body)
                .replace("{{tool}}", &payload.tool)
                .replace("{{state}}", &payload.state)
                .replace("{{session_id}}", &payload.session_id)
                .replace(
                    "{{project_path}}",
                    payload.project_path.as_deref().unwrap_or(""),
                );
            rendered
        } else {
            serde_json::to_string(payload).map_err(|e| e.to_string())?
        };

        let mut req = self
            .http_client
            .post(&server.url)
            .header("Content-Type", "application/json")
            .body(body);

        if let Some(ref token) = server.token {
            req = req.header("Authorization", format!("Bearer {}", token));
        }

        let resp = req.send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Webhook returned status {}", resp.status()));
        }
        debug!("Custom webhook notification sent to {}", server.url);
        Ok(())
    }
}

impl Default for NotificationService {
    fn default() -> Self {
        Self::new()
    }
}

fn automation_terminal_status_label(status: &str) -> Option<&'static str> {
    match status {
        "completed" => Some("completed"),
        "failed" => Some("failed"),
        "cancelled" => Some("cancelled"),
        "interrupted" => Some("interrupted"),
        _ => None,
    }
}

fn automation_push_payload(payload: &AutomationNotificationPayload) -> NotificationPayload {
    NotificationPayload {
        title: payload.title.clone(),
        body: payload.body.clone(),
        tool: "automation".to_string(),
        state: payload.status.clone(),
        session_id: payload.run_guid.clone(),
        project_path: None,
        context_id: None,
        pane_id: None,
        side_chat_id: None,
        source_pane_id: None,
        surface: None,
        surface_id: None,
        space_id: None,
        provider_id: None,
        reason: None,
    }
}

fn tool_display_name(tool: &AgentToolType) -> &'static str {
    match tool {
        AgentToolType::ClaudeCode => "Claude Code",
        AgentToolType::Codex => "Codex",
        AgentToolType::Cursor => "Cursor",
        AgentToolType::Gemini => "Gemini CLI",
        AgentToolType::Antigravity => "Antigravity",
        AgentToolType::FactoryDroid => "Factory Droid",
        AgentToolType::Kiro => "Kiro",
        AgentToolType::Devin => "Devin",
        AgentToolType::Kilocode => "Kilo Code",
        AgentToolType::Opencode => "OpenCode",
        AgentToolType::Ampcode => "AMP",
        AgentToolType::Pi => "Pi",
        AgentToolType::Hermes => "Hermes",
        AgentToolType::GrokBuild => "Grok Build",
        AgentToolType::Agent => "Agent",
    }
}

fn load_settings() -> Result<NotificationSettings, String> {
    let path = notification_settings_path();
    if !path.exists() {
        return Ok(NotificationSettings::default());
    }
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    serde_json::from_str(&content).map_err(|e| e.to_string())
}

fn save_settings(settings: &NotificationSettings) -> Result<(), String> {
    let path = notification_settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let content = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, content).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&path, perms).map_err(|e| e.to_string())?;
    }
    info!("Notification settings saved to {:?}", path);
    Ok(())
}
