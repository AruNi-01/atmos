#![allow(dead_code)]

use serde::{Deserialize, Serialize};

fn deserialize_nullable_update_field<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}
use serde_json::Value;

mod agent_bridge;
mod agent_chat;
mod agents;
mod disk_analyzer;
mod fs;
mod git;
mod github;
mod host_session;
mod linear;
mod link_preview;
mod resource_monitor;
mod review;
mod skills;
mod terminal;
mod workspace;

pub use agent_bridge::*;
pub use agent_chat::*;
pub use agents::*;
pub use disk_analyzer::*;
pub use fs::*;
pub use git::*;
pub use github::*;
pub use host_session::*;
pub use linear::*;
pub use link_preview::*;
pub use resource_monitor::*;
pub use review::*;
pub use skills::*;
pub use terminal::*;
pub use workspace::*;

/// WebSocket 消息协议
/// 所有 WebSocket 通信都使用此枚举类型
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
#[serde(rename_all = "snake_case")]
pub enum WsMessage {
    // ===== 控制消息 =====
    /// 心跳 ping
    Ping,
    /// 心跳 pong
    Pong,

    // ===== 通用消息 =====
    /// 通用消息（保留向后兼容）
    Message(MessagePayload),
    /// 通用请求
    Request(WsRequest),
    /// 通用响应
    Response(WsResponse),
    /// 错误响应
    Error(WsErrorPayload),
    /// 服务端主动通知
    Notification(WsNotification),
}

/// 发送至客户端的主动通知 (Unsolicited notification)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsNotification {
    pub event: WsEvent,
    pub data: Value,
}

/// 通用消息体（向后兼容）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagePayload {
    pub id: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// 通用请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsRequest {
    /// 请求 ID（用于关联响应）
    pub request_id: String,
    /// 操作类型
    pub action: WsAction,
    /// 请求数据
    #[serde(default)]
    pub data: Value,
}

/// 通用响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsResponse {
    /// 关联的请求 ID
    pub request_id: String,
    /// 是否成功
    pub success: bool,
    /// 响应数据
    #[serde(default)]
    pub data: Value,
}

/// Serializable error payload sent to WebSocket clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsErrorPayload {
    pub request_id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaOverviewRequest {
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub provider_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaProviderSwitchRequest {
    pub provider_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaProviderFooterCarouselRequest {
    pub provider_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaAllProvidersSwitchRequest {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaProviderVisibilityPref {
    pub provider_id: String,
    pub switch_enabled: bool,
    pub footer_carousel_show: bool,
}

/// Batch-apply provider switch + footer carousel visibility (onboarding).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaApplyProviderVisibilityRequest {
    pub providers: Vec<QuotaProviderVisibilityPref>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaProviderManualSetupRequest {
    pub provider_id: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaAddProviderApiKeyRequest {
    pub provider_id: String,
    #[serde(default)]
    pub region: Option<String>,
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaDeleteProviderApiKeyRequest {
    pub provider_id: String,
    pub key_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaAutoRefreshRequest {
    #[serde(default)]
    pub interval_minutes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaProviderOrderRequest {
    pub provider_order: Vec<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct TokenUsageOverviewRequest {
    #[serde(default)]
    pub refresh: bool,
    #[serde(default)]
    pub try_cookies: bool,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub group_by: Option<token_usage::TokenUsageGroupBy>,
    #[serde(default)]
    pub clients: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenUsageBrowserCookieConsentRequest {
    pub provider_id: String,
    pub granted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionAccessSetRequest {
    pub resource_id: String,
    #[serde(default)]
    pub capability: Option<String>,
    pub granted: bool,
}

/// 操作类型枚举
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WsAction {
    // ===== 文件系统操作 =====
    /// 获取用户主目录
    FsGetHomeDir,
    /// 列出目录内容
    FsListDir,
    /// 搜索目录（按名称）
    FsSearchDirs,
    /// 验证 Git 仓库路径
    FsValidateGitPath,
    /// 读取文件内容
    FsReadFile,
    /// 批量读取文件内容
    FsReadFiles,
    /// 写入文件内容
    FsWriteFile,
    /// 创建目录
    FsCreateDir,
    /// 重命名文件或目录
    FsRenamePath,
    /// 删除文件或目录
    FsDeletePath,
    /// 复制文件或目录
    FsDuplicatePath,
    /// 列出项目文件树
    FsListProjectFiles,
    /// 搜索文件内容（使用 ripgrep）
    FsSearchContent,

    // ===== 应用程序操作 =====
    /// 使用外部应用打开路径
    AppOpen,

    // ===== Canvas 操作 =====
    /// Register this browser tab as a terminal-agent bridge target (APP-015)
    CanvasBridgeRegister,
    /// Unregister this browser tab from the terminal-agent bridge (APP-015)
    CanvasBridgeUnregister,
    /// Browser uplink for a previously dispatched canvas-agent command (APP-015)
    CanvasAgentDispatchResult,
    /// Register this browser tab as a PT Design agent-bridge target
    PtDesignBridgeRegister,
    /// Unregister this browser tab from the PT Design agent bridge
    PtDesignBridgeUnregister,
    /// Browser uplink for a previously dispatched PT Design agent tool
    PtDesignAgentDispatchResult,
    /// Register this browser tab as a Live markdown agent-bridge target
    MdLiveBridgeRegister,
    /// Unregister this browser tab from the Live markdown agent bridge
    MdLiveBridgeUnregister,
    /// Browser uplink for a previously dispatched Live markdown agent tool
    MdLiveAgentDispatchResult,

    // ===== Git 操作 =====
    GitDiscoverRepositories,
    /// 获取 Git 状态（未提交/未推送的更改）
    GitGetStatus,
    /// 批量获取 Git 状态
    GitGetStatusBatch,
    /// 获取 HEAD 提交 hash
    GitGetHeadCommit,
    /// 获取 base..head 之间的提交数量
    GitGetCommitCount,
    /// 列出仓库的所有分支
    GitListBranches,
    /// 列出仓库的所有远程分支
    GitListRemoteBranches,
    /// 重命名 Git 分支
    GitRenameBranch,
    /// 获取变更文件列表
    GitChangedFiles,
    /// 获取单个文件的 diff
    GitFileDiff,
    /// 批量获取文件 diff
    GitFilesDiff,
    /// 将补丁块应用到暂存区（index）
    GitStagePatchChunk,
    /// 逆向应用补丁块到工作区（撤销该块的未暂存改动）
    GitRestorePatchChunk,
    /// 生成 git commit message
    GitGenerateCommitMessage,
    /// 提交更改
    GitCommit,
    /// 推送更改
    GitPush,
    /// 暂存文件
    GitStage,
    /// 取消暂存
    GitUnstage,
    /// 放弃工作区更改
    GitDiscardUnstaged,
    /// 放弃未追踪文件
    GitDiscardUntracked,
    /// 拉取变更
    GitPull,
    /// 获取远程更改
    GitFetch,
    /// 同步 (fetch + pull)
    GitSync,
    /// 获取当前分支的提交记录列表
    GitLog,
    /// 获取带 parent/ref 的拓扑历史（center-tab graph）
    GitHistory,
    /// Per-file git blame ranges (APP-074)
    GitFileBlame,
    /// Lazy git show --shortstat for a blamed SHA (APP-074)
    GitCommitDetail,

    // ===== Usage 操作 =====
    /// 获取 usage 概览
    QuotaGetOverview,
    /// 更新单个 provider 的刷新开关
    QuotaSetProviderSwitch,
    /// 更新单个 provider 是否显示在 footer usage 轮播中
    QuotaSetProviderFooterCarousel,
    /// 更新全部 provider 的刷新开关
    QuotaSetAllProvidersSwitch,
    /// 批量更新 provider switch + footer carousel（onboarding 对齐 Agent）
    QuotaApplyProviderVisibility,
    /// 更新 provider 的手动配置
    QuotaSetProviderManualSetup,
    /// 添加 provider API key
    QuotaAddProviderApiKey,
    /// 删除 provider API key
    QuotaDeleteProviderApiKey,
    /// 更新 ALL usage 的自动刷新周期
    QuotaSetAutoRefresh,
    /// Saved provider switch-list order, shared by web and mobile
    QuotaSetProviderOrder,
    /// 获取本地 token usage 概览
    TokenUsageOverviewGet,
    /// Persist Token Usage browser-cookie / Keychain consent
    TokenUsageSetBrowserCookieConsent,
    /// List Privacy & Security → Permission Access statuses
    PermissionAccessList,
    /// Persist Permission Access consent
    PermissionAccessSet,

    // ===== Project 操作 =====
    /// 获取项目/标签/工作区启动数据
    ProjectWorkspaceBootstrap,
    /// 获取所有项目
    ProjectList,
    /// 创建项目
    ProjectCreate,
    /// 更新项目
    ProjectUpdate,
    /// 更新项目目标分支（用于 merge/PR）
    ProjectUpdateTargetBranch,
    /// 更新项目排序
    ProjectUpdateOrder,
    /// 删除项目
    ProjectDelete,
    /// 验证项目路径
    ProjectValidatePath,
    /// 记录 Project 最近访问时间
    ProjectMarkVisited,

    // ===== Group 操作 (APP-044) =====
    /// 列出所有 Group
    GroupList,
    /// 创建 Group
    GroupCreate,
    /// 更新 Group（重命名等）
    GroupUpdate,
    /// 更新 Group 排序
    GroupUpdateOrder,
    /// 删除 Group
    GroupDelete,
    /// 将 Project/Workspace 加入（或移动到）Group
    GroupSetMember,
    /// 从 Group 移除成员
    GroupRemoveMember,
    /// 更新 Group 内成员排序
    GroupUpdateMemberOrder,

    // ===== Script 操作 =====
    /// 获取项目脚本配置
    ScriptGet,
    /// 保存项目脚本配置
    ScriptSave,
    /// 信任当前项目脚本内容（按内容 hash 确认）
    ProjectScriptTrust,

    // ===== Workspace 操作 =====
    /// 获取项目下的 Workspace 列表
    WorkspaceList,
    /// 创建 Workspace
    WorkspaceCreate,
    /// 更新 Workspace 名称
    WorkspaceUpdateName,
    /// 更新 Workspace 分支
    WorkspaceUpdateBranch,
    /// 更新 Workspace 流程状态
    WorkspaceUpdateWorkflowStatus,
    /// 更新 Workspace 优先级
    WorkspaceUpdatePriority,
    /// 获取可复用 Workspace 标签
    WorkspaceLabelList,
    /// 创建可复用 Workspace 标签
    WorkspaceLabelCreate,
    /// 更新可复用 Workspace 标签
    WorkspaceLabelUpdate,
    /// 删除可复用 Workspace 标签
    WorkspaceLabelDelete,
    /// 恢复可复用 Workspace 标签
    WorkspaceLabelRestore,
    /// 更新 Workspace 标签关联
    WorkspaceUpdateLabels,
    /// 更新 Workspace 排序
    WorkspaceUpdateOrder,
    /// 记录 Workspace 最近访问时间
    WorkspaceMarkVisited,
    /// 删除 Workspace
    WorkspaceDelete,
    /// 置顶 Workspace
    WorkspacePin,
    /// 取消置顶 Workspace
    WorkspaceUnpin,
    /// 更新置顶工作区顺序
    WorkspaceUpdatePinOrder,
    /// 归档 Workspace
    WorkspaceArchive,
    /// 取消归档 Workspace
    WorkspaceUnarchive,
    /// 获取已归档的 Workspace 列表
    WorkspaceListArchived,
    /// 重试 Workspace 设置 (脚本执行)
    WorkspaceRetrySetup,
    /// 跳过失败的 Workspace 设置步骤，继续执行后续步骤
    WorkspaceSkipSetupStep,
    /// 跳过失败的 setup script，直接完成 workspace 初始化
    WorkspaceSkipSetupScript,
    /// 确认 LLM 生成的 TODO 并继续 setup
    WorkspaceConfirmTodos,
    /// 检查项目是否可以删除（从归档模态）
    ProjectCheckCanDelete,

    // ===== Terminal 操作 =====
    /// 列出指定 Workspace 的可附着 terminal/tmux window 候选
    TerminalWorkspaceCandidates,
    /// APP-063: create a headless terminal session (tmux window; no browser PTY required)
    TerminalSessionCreate,
    /// APP-063: list in-process terminal session ids (and optional workspace filter via data)
    TerminalSessionList,
    /// APP-063: close (detach) a terminal session; keeps tmux window
    TerminalSessionClose,
    /// APP-063: destroy a terminal session (kills tmux window)
    TerminalSessionDestroy,
    /// APP-055: rotate/open latest Run log and write start header
    RunLogStart,
    /// APP-055: resolve preferred latest Run log path under a project root
    RunLogResolveLatest,
    /// Capture bounded plain terminal context for /side side chats
    TerminalSideContextCapture,
    /// List/reconcile active side chat records for a workspace
    TerminalSideChatList,
    /// Upsert side chat registry metadata
    TerminalSideChatUpsert,
    /// Update side chat open/hidden/closing status
    TerminalSideChatStatusUpdate,
    /// Close one side chat and cleanup its registry record
    TerminalSideChatClose,

    // ===== Review 操作 =====
    /// 列出 Workspace 下的 review sessions
    ReviewSessionList,
    /// 获取单个 review session
    ReviewSessionGet,
    /// 创建 review session
    ReviewSessionCreate,
    /// 关闭 review session
    ReviewSessionClose,
    /// 归档 review session
    ReviewSessionArchive,
    /// 恢复 review session 为 active
    ReviewSessionActivate,
    /// 重命名 review session
    ReviewSessionRename,
    /// 列出 revision 下的 review files
    ReviewFileList,
    /// 读取 review file snapshot 内容
    ReviewFileContentGet,
    /// 批量读取 review file snapshot 内容
    ReviewFileContentGetBatch,
    /// 更新文件 reviewed 状态
    ReviewFileSetReviewed,
    /// 列出 review comments
    ReviewCommentList,
    /// 创建 review comment
    ReviewCommentCreate,
    /// 更新 review comment 状态
    ReviewCommentUpdateStatus,
    /// 添加 review message
    ReviewMessageAdd,
    /// 更新 review message
    ReviewMessageUpdate,
    /// 删除 review message
    ReviewMessageDelete,
    /// 列出 review agent runs
    ReviewAgentRunList,
    /// 创建 review agent run
    ReviewAgentRunCreate,
    /// 读取 review agent run artifact
    ReviewAgentRunArtifactGet,
    /// finalize review agent run into a new revision
    ReviewAgentRunFinalize,
    /// Set review agent run status
    ReviewAgentRunSetStatus,

    // ===== Skills 操作 =====
    /// 获取已安装的 Skills 列表
    SkillsList,
    /// 获取单个 Skill 详情
    SkillsGet,
    /// Enable or disable a managed skill across all placements
    SkillsSetEnabled,
    /// Scan skills under a single project/workspace root (composer freshness)
    SkillsScanRoot,
    /// Delete a managed skill across all placements
    SkillsDelete,
    /// 安装 Project Wiki skill 到 ~/.atmos/skills/.system/project-wiki
    WikiSkillInstall,
    /// 检查 system 目录是否有 project-wiki skill
    WikiSkillSystemStatus,
    /// 检查 system 目录是否有所有 code review skills
    CodeReviewSkillSystemStatus,
    /// 检查 system 目录是否有 git-commit skill
    GitCommitSkillSystemStatus,
    /// 按名称同步单个系统 skill
    SyncSingleSystemSkill,
    /// 手动触发同步所有系统 skills
    SkillsSystemSync,
    /// 列出 code review skills（系统目录扫描）
    ReviewSkillsList,
    /// 脚手架创建自定义 code review skill
    ReviewSkillsScaffold,

    // ===== Agent 操作 =====
    /// 获取 Agent 管理状态
    AgentList,
    /// 安装指定 Agent
    AgentInstall,
    /// 获取 Agent 配置状态
    AgentConfigGet,
    /// 设置 Agent API Key
    AgentConfigSet,
    /// Persist an agent's last-used model/thinking/mode to disk.
    AgentDefaultConfigSet,
    /// 列出 ACP Registry agents
    AgentRegistryList,
    /// 从 ACP Registry 安装 agent
    AgentRegistryInstall,
    /// 从 ACP Registry 卸载 agent
    AgentRegistryRemove,

    /// 列出自定义 ACP agents
    CustomAgentList,
    /// 添加自定义 ACP agent
    CustomAgentAdd,
    /// 删除自定义 ACP agent
    CustomAgentRemove,
    /// 获取自定义 agents 的原始 JSON（用于手动编辑）
    CustomAgentGetJson,
    /// 设置自定义 agents 的原始 JSON（保存手动编辑）
    CustomAgentSetJson,
    /// 获取 acp_servers.json 文件路径
    CustomAgentGetManifestPath,
    /// 开关内置 / 自定义 ACP agent（内置默认关）
    CustomAgentSetEnabled,
    /// 预下载内置 custom agent 的 npx 包（拉完即退出）
    CustomAgentPreload,
    /// 列出 Chat native 主机（始终五家；开关默认关）
    NativeAgentList,
    /// 开关 Chat native 主机（默认关；不走 ACP 安装）
    NativeAgentSetEnabled,
    /// 开关 ACP registry agent 是否出现在 Chat 选择器
    AgentRegistrySetEnabled,

    AgentChatCreate,
    AgentChatList,
    AgentChatGet,
    AgentChatMessages,
    AgentChatRename,
    AgentChatConfigure,
    AgentChatDelete,
    AgentChatSubscribe,
    AgentChatBackfill,
    AgentChatToolGet,
    AgentChatUnsubscribe,
    AgentChatSend,
    AgentChatSteer,
    AgentChatQueueAdd,
    AgentChatQueueUpdate,
    AgentChatQueueReorder,
    AgentChatQueueDelete,
    AgentChatCancel,
    AgentChatPermissionRespond,
    AgentChatSessionOpRespond,
    AgentOptionsGet,
    AgentChatPrefsGet,
    AgentChatPrefsSet,
    HostSessionList,
    HostSessionGet,
    HostSessionResumeChat,
    HostSessionResumeTui,
    HostSessionSetArchived,
    HostSessionDelete,
    HostSessionKeysForChat,

    // ===== Automation 操作 =====
    AutomationList,
    AutomationGet,
    AutomationCreate,
    AutomationUpdate,
    AutomationDelete,
    AutomationRunNow,
    AutomationPause,
    AutomationResume,
    AutomationCancelRun,
    AutomationRunList,
    AutomationRunGet,
    AutomationArtifactGet,
    AutomationContinueInTerminal,
    AutomationAgentCapabilities,
    AutomationSchedulePreview,
    AutomationGithubSetupSession,
    AutomationGithubInstallations,
    AutomationGithubRepositories,
    AutomationGithubEventRouteUpsert,
    AutomationGithubEventRouteDelete,
    AutomationRunComplete,
    AutomationRunPaths,
    AutomationRunStaleDismiss,

    // ===== GitHub 操作 =====
    /// 获取分支关联的所有 PR 列表
    GithubPrList,
    /// 分页获取分支关联的 PR
    GithubPrBranchPage,
    /// 获取单个 PR 详情（核心数据，快速返回）
    GithubPrDetail,
    /// 获取 PR 详情侧边栏数据（review comments, participants, closing issues）
    GithubPrDetailSidebar,
    /// 创建 PR
    GithubPrCreate,
    /// 合并 PR
    GithubPrMerge,
    /// 关闭 PR
    GithubPrClose,
    /// 重新打开 PR
    GithubPrReopen,
    /// 评论 PR
    GithubPrComment,
    /// 将 PR 设置为 Ready for Review
    GithubPrReady,
    /// 在浏览器中打开 PR
    GithubPrOpenBrowser,
    /// 将 PR 转换为 Draft
    GithubPrDraft,
    /// 列出仓库 labels（供 PR 侧栏选择）
    GithubRepoLabels,
    /// 列出仓库可指派用户（供 PR 侧栏选择）
    GithubRepoAssignees,
    /// GitHub 用户卡片（profile + contribution calendar，供 hover 预览）
    GithubUserCard,
    /// GitHub API rate limits（REST core / Search / GraphQL，本地 gh token）
    GithubRateLimit,

    // ===== Linear (APP-056) =====
    /// Linear connection status (global)
    LinearStatus,
    /// Connect with personal API key
    LinearConnectApiKey,
    /// Start OAuth (PKCE) — returns authorize_url
    LinearOauthStart,
    /// Finish OAuth with authorization code
    LinearOauthFinish,
    /// Disconnect Linear (keeps association snapshots)
    LinearDisconnect,
    /// Request + complexity rate limit buckets
    LinearRateLimit,
    /// On-demand issue list with filters
    LinearIssueList,
    /// Teams/projects for filter pickers
    LinearFilterOptions,
    /// Link Linear issue snapshot to workspace
    LinearLinkIssue,
    /// Unlink Linear issue from workspace
    LinearUnlinkIssue,
    /// List Linear links for a workspace
    LinearLinksForWorkspace,
    /// 更新 PR labels（add/remove）
    GithubPrUpdateLabels,
    /// 更新 PR assignees（add/remove）
    GithubPrUpdateAssignees,
    /// 更新 PR 关联的关闭 issue
    GithubPrUpdateLinkedIssues,
    /// 分页获取 PR timeline
    GithubPrTimelinePage,
    /// 列出仓库 issue
    GithubIssueList,
    /// Multi-repo issue/PR search (Task surface)
    GithubSearch,
    /// List `.github/ISSUE_TEMPLATE` files for a repo (Task create-issue)
    GithubIssueTemplates,
    /// Create a GitHub issue
    GithubIssueCreate,
    /// 分页获取仓库 issue
    GithubIssuePage,
    /// 更新 issue labels（add/remove）
    GithubIssueUpdateLabels,
    /// 更新 issue assignees（add/remove）
    GithubIssueUpdateAssignees,
    /// Add a comment to an issue
    GithubIssueComment,
    /// Close an issue
    GithubIssueClose,
    /// Reopen an issue
    GithubIssueReopen,
    /// 获取单个 issue 详情或通过 URL 解析 issue
    GithubIssueGet,
    /// 分页获取 issue timeline
    GithubIssueTimelinePage,
    /// 获取关联到 issue 的 pull request
    GithubIssueLinkedPrs,
    /// 列出仓库的 PR（不依赖分支过滤）
    GithubPrListRepo,
    /// 获取单个 PR 详情或通过 URL 解析 PR
    GithubPrGet,
    /// 获取最新 CI 运行状态
    GithubCiStatus,
    /// 在浏览器中打开 CI run
    GithubCiOpenBrowser,
    /// 列出所有的 workflow runs
    GithubActionsList,
    /// 获取 workflow run 详情
    GithubActionsDetail,
    /// 获取单个 job 的日志尾部（用于失败 job 快速预览）
    GithubActionsJobLogs,
    /// Rerun workflow
    GithubActionsRerun,
    GithubPrFiles,
    /// List PR merge-conflict file paths via local git merge-tree
    GithubPrConflictFiles,
    /// 获取 commit 详情 (metadata + changed files with patches)
    GithubCommitDetail,

    // ===== Function Settings =====
    /// Read settings needed by the Settings UI in one payload
    SettingsBootstrapGet,
    /// Read ~/.atmos/function_settings.json
    FunctionSettingsGet,
    /// Update a field in ~/.atmos/function_settings.json
    FunctionSettingsUpdate,
    /// Read ~/.atmos/data/layout/center/{hostId}/space-layout.json
    CenterLayoutGet,
    /// Overwrite ~/.atmos/data/layout/center/{hostId}/space-layout.json
    CenterLayoutPut,
    /// Probe a terminal agent's live model catalog
    TerminalAgentModelsGet,
    /// Read ~/.atmos/config/agent/terminal_prefs.json
    TerminalAgentPrefsGet,
    /// Update Terminal Agent favorites or one agent's last model and effort
    TerminalAgentPrefsSet,
    /// Read the merged GitIgnore-dirs compensation config (built-ins + user customs)
    WorkspaceGitignoreDirsGet,
    /// Overwrite the GitIgnore-dirs compensation config
    WorkspaceGitignoreDirsUpdate,
    /// Read ~/.atmos/llm/providers.json
    LlmProvidersGet,
    /// Overwrite ~/.atmos/llm/providers.json
    LlmProvidersUpdate,
    /// Test an LLM provider with streaming output
    LlmProviderTest,

    // ===== Code Agent Custom Settings =====
    /// Read ~/.atmos/agent/terminal_code_agent.json
    CodeAgentCustomGet,
    /// Get agent behaviour settings (idle timeout, etc.)
    AgentBehaviourSettingsGet,
    /// Update agent behaviour settings
    AgentBehaviourSettingsUpdate,
    /// Overwrite ~/.atmos/agent/terminal_code_agent.json
    CodeAgentCustomUpdate,

    // ===== Notification Settings =====
    /// Read ~/.atmos/notification_settings.json
    NotificationSettingsGet,
    /// Overwrite ~/.atmos/notification_settings.json
    NotificationSettingsUpdate,
    /// Send a test push notification
    NotificationTestPush,

    // ===== Local Services =====
    /// Scan Project/Workspace-attributed local services
    LocalServicesScan,
    /// Stop a strongly attributed local service
    LocalServicesStop,

    // ===== Local Model =====
    /// Fetch the remote model manifest and return available models + current state
    LocalModelList,
    /// Force refresh the manifest from remote (bypass cache)
    LocalModelRefresh,
    /// Download the llama-server runtime binary
    LocalModelRuntimeDownload,
    /// Download a model GGUF (streams state via LocalModelStateChanged)
    LocalModelDownload,
    /// Start the llama-server for a given model
    LocalModelStart,
    /// Stop the running llama-server
    LocalModelStop,
    /// Delete a downloaded model file
    LocalModelDelete,
    /// Delete the llama-server runtime binary
    LocalModelDeleteRuntime,
    /// Get the current runtime state
    LocalModelStatus,
    /// Resolve metadata from a Hugging Face GGUF URL
    LocalModelResolveHfUrl,
    /// Add a custom Hugging Face GGUF model
    LocalModelCustomAdd,
    /// Remove a custom Hugging Face GGUF model
    LocalModelCustomDelete,

    // ===== Disk Analyzer (APP-042) =====
    /// Start a disk usage scan (progress via DiskAnalyzerScanProgress)
    DiskAnalyzerStartScan,
    /// Cancel an in-progress disk usage scan
    DiskAnalyzerCancelScan,
    /// Fetch a (sub)tree from a completed scan session
    DiskAnalyzerGetTree,
    /// Recompute cleanup suggestions from the current scan tree
    DiskAnalyzerGetSuggestions,
    /// Move a path to trash or permanently delete it
    DiskAnalyzerDelete,
    /// Read volume total/available bytes for a path
    DiskAnalyzerDiskInfo,

    // ===== Workspace Simulator (APP-060) =====
    /// Probe this Server host for Xcode / helper / devices
    SimulatorProbe,
    /// Download (if needed) and start serve-sim; embed its preview URL
    SimulatorStart,
    /// Stop the serve-sim process this Server started
    SimulatorStop,
    /// Current claim for a workspace, if any
    SimulatorStatus,
    /// Live Device Preview claims on this Computer
    SimulatorList,
    /// Screenshot the resolved Device Preview claim
    SimulatorScreenshot,
    /// Tap normalized coordinates on the resolved claim
    SimulatorTap,
    /// Swipe between normalized coordinates on the resolved claim
    SimulatorSwipe,
    /// Type text into the resolved claim
    SimulatorType,
    /// Press a hardware key on the resolved claim
    SimulatorPress,
    /// Host simulator/emulator inventory (catalogs + VMs, not live claims)
    SimulatorInventory,
    /// Create an iOS simulator or Android AVD
    SimulatorCreate,
    /// Power on a VM without claiming Device Preview
    SimulatorBoot,
    /// Power off a VM (stops our claim first)
    SimulatorShutdown,
    /// Delete a VM
    SimulatorDelete,
    /// Get light/dark appearance on the resolved claim
    SimulatorAppearanceGet,
    /// Set light/dark appearance on the resolved claim
    SimulatorAppearanceSet,
    /// Inject a camera PNG into a claimed Android emulator
    SimulatorCameraInject,
    /// Clear an injected camera PNG on a claimed Android emulator
    SimulatorCameraClear,

    // ===== Resource Monitor (APP-066) =====
    /// One-shot Computer resource snapshot
    ResourceMonitorGet,
    /// Subscribe this connection to live resource snapshots
    ResourceMonitorSubscribe,
    /// Stop live updates for this connection
    ResourceMonitorUnsubscribe,
    /// Kill leftover Chrome-for-Testing / agent-browser trees
    ResourceMonitorKillLeaked,

    // ===== Link preview =====
    /// Fetch Open Graph / HTML metadata for a public http(s) URL
    LinkPreview,

    // ===== Per-session inbox =====
    /// Live occupancy merged with the inbox catalog. Default page is 100, newest
    /// first. Optional `group_key` / `context_id` filter that page. `counts`
    /// and `total` stay catalog-wide unless `provider_ids` is set, which narrows
    /// both the page and the totals. `agents` is the enabled terminal-agent
    /// catalog and does not depend on the page. Each chat row includes its title.
    AgentSessionStatusList,
    /// Set archived_at. Unknown id is success.
    AgentSessionArchive,

    // ===== Agent Bridge (APP-084) =====
    /// Send a Bridge envelope (optional explicit target list)
    AgentBridgeSend,
    /// Request with correlation id
    AgentBridgeRequest,
    /// Reply to a Bridge request
    AgentBridgeReply,
    /// Read-only presence, message, or context bag (may drain idle mail)
    AgentBridgeStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionStatusListRequest {
    /// Page size. Missing or zero means 100. Values above 100 are clamped.
    #[serde(default)]
    pub limit: u32,
    /// Previous page's last `updated_at` and `session_id`, separated by a newline.
    #[serde(default)]
    pub cursor: Option<String>,
    /// Bucket filter. Blank means every bucket. Unknown values return an empty page.
    /// `idle` is an alias of `done`.
    #[serde(default)]
    pub group_key: Option<String>,
    /// Exact workspace id. Blank means every workspace.
    #[serde(default)]
    pub context_id: Option<String>,
    /// Enabled agent ids (`claude`, `codex`, …). Empty means every agent.
    /// Narrows the page and `counts` / `total`.
    #[serde(default)]
    pub provider_ids: Vec<String>,
    /// Return the enabled-agent catalog only. The filter sheet asks for this
    /// after it opens, instead of scanning the live session list.
    #[serde(default)]
    pub agents_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionArchiveRequest {
    pub session_id: String,
}

/// 服务端主动推送的事件类型
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WsEvent {
    /// 工作区安装/初始化进度
    WorkspaceSetupProgress,
    /// GitIgnore compensation failed after workspace creation
    WorkspaceGitignoreSyncFailed,
    /// Quota usage overview changed and should be refreshed on all clients
    QuotaOverviewUpdated,
    /// Local token usage overview changed and should be refreshed on all clients
    TokenUsageUpdated,
    /// Local services scan snapshot changed (job tick or post-stop refresh)
    LocalServicesUpdated,
    /// Git commit message 流式生成 chunk
    GitCommitMessageChunk,
    /// LLM provider test 流式输出 chunk
    LlmProviderTestChunk,
    /// 工作区删除进度
    WorkspaceDeleteProgress,
    /// 项目删除进度
    ProjectDeleteProgress,
    /// Agent occupancy changed
    AgentStatusChanged,
    /// Idle agent occupancy rows were cleared; payload contains removed session IDs
    AgentStatusCleared,
    /// Fine-grained Observer activity (turns/tools/todos/children)
    AgentActivityUpdated,
    /// Observer activity records dropped (explicit clear / pane destroy)
    AgentActivityCleared,
    /// Sticky need-attention latch raised (permission / task complete)
    AgentAttentionRaised,
    /// Sticky need-attention latch(es) cleared after user acknowledge
    AgentAttentionCleared,
    /// Unattended task-complete auto-summary lifecycle update
    AgentAttentionSummaryUpdated,
    /// Unattended auto-summary cleared with the attention latch
    AgentAttentionSummaryCleared,
    /// Agent notification (permission request, task complete, etc.)
    AgentNotification,
    /// Current branch PR status should be refreshed
    GithubBranchPrStatusRefreshed,
    /// Latest terminal shim / OSC title for one tmux window
    TerminalTitleUpdated,
    /// Review comment changed
    ReviewCommentUpdated,
    /// Review message created
    ReviewMessageCreated,
    /// Review file state updated
    ReviewFileUpdated,
    /// Review agent run changed
    ReviewAgentRunUpdated,
    /// Local model state changed (download progress, started, stopped, error)
    LocalModelStateChanged,
    /// Server → browser: terminal-agent command dispatch (APP-015)
    CanvasAgentDispatch,
    /// Server → browser: PT Design agent tool dispatch
    PtDesignAgentDispatch,
    /// Server → browser: Live markdown agent tool dispatch
    MdLiveAgentDispatch,
    /// Automation definition changed
    AutomationDefinitionUpdated,
    /// Automation run changed
    AutomationRunUpdated,
    /// Automation run output chunk
    AutomationRunOutput,
    /// Automation outcome notification
    AutomationNotification,
    AutomationStalePrompt,
    /// Disk analyzer scan progress / completion (APP-042)
    DiskAnalyzerScanProgress,
    /// serve-sim helper download progress (APP-060)
    SimulatorDownloadProgress,
    /// Host inventory changed after create/boot/shutdown/delete
    SimulatorDevicesChanged,
    /// Connection-scoped Computer resource snapshot (APP-066)
    ResourceMonitorUpdated,
    AgentChatEvent,
    AgentOptionsUpdated,
    HostSessionIndexUpdated,
}

/// 项目删除进度通知数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDeleteProgressNotification {
    pub project_id: String,
    /// 当前步骤: "cleaning_workspaces", "removing_worktree", "completed", "error"
    pub step: String,
    pub message: String,
    pub success: bool,
}

// ===== Project 操作数据结构 =====

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectCreateRequest {
    pub name: String,
    pub main_file_path: String,
    #[serde(default)]
    pub sidebar_order: i32,
    pub border_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectUpdateRequest {
    pub guid: String,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_nullable_update_field")]
    pub border_color: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_nullable_update_field")]
    pub logo_path: Option<Option<String>>,
    pub sidebar_order: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDeleteRequest {
    pub guid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectMarkVisitedRequest {
    pub guid: String,
}

#[cfg(test)]
mod tests {
    use super::{
        FsReadFilesRequest, FsReadFilesResponse, FsReadFilesResult, GitFilesDiffRequest,
        GitFilesDiffResponse, GitFilesDiffResult, GitGetStatusBatchRequest,
        GitGetStatusBatchResponse, GitGetStatusBatchResult, ProjectUpdateRequest,
        ReviewFileContentGetBatchRequest, ReviewFileContentGetBatchResponse,
        ReviewFileContentGetBatchResult, WsAction,
    };
    use serde_json::json;

    #[test]
    fn project_update_nullable_fields_distinguish_missing_null_and_value() {
        let missing: ProjectUpdateRequest =
            serde_json::from_value(json!({ "guid": "project-1" })).unwrap();
        assert_eq!(missing.border_color, None);
        assert_eq!(missing.logo_path, None);

        let cleared: ProjectUpdateRequest = serde_json::from_value(json!({
            "guid": "project-1",
            "border_color": null,
            "logo_path": null
        }))
        .unwrap();
        assert_eq!(cleared.border_color, Some(None));
        assert_eq!(cleared.logo_path, Some(None));

        let updated: ProjectUpdateRequest = serde_json::from_value(json!({
            "guid": "project-1",
            "border_color": "#ef4444",
            "logo_path": "/tmp/logo.png"
        }))
        .unwrap();
        assert_eq!(updated.border_color, Some(Some("#ef4444".to_string())));
        assert_eq!(updated.logo_path, Some(Some("/tmp/logo.png".to_string())));
    }

    #[test]
    fn batch_action_variants_use_expected_wire_names() {
        let cases = [
            (WsAction::GitGetStatusBatch, "git_get_status_batch"),
            (WsAction::GitFilesDiff, "git_files_diff"),
            (WsAction::FsReadFiles, "fs_read_files"),
            (
                WsAction::ReviewFileContentGetBatch,
                "review_file_content_get_batch",
            ),
        ];

        for (action, wire_name) in cases {
            assert_eq!(serde_json::to_value(&action).unwrap(), json!(wire_name));
            assert_eq!(
                serde_json::from_value::<WsAction>(json!(wire_name)).unwrap(),
                action
            );
        }
    }

    #[test]
    fn resource_monitor_action_and_event_use_expected_wire_names() {
        use super::WsEvent;

        let actions = [
            (WsAction::ResourceMonitorGet, "resource_monitor_get"),
            (
                WsAction::ResourceMonitorSubscribe,
                "resource_monitor_subscribe",
            ),
            (
                WsAction::ResourceMonitorUnsubscribe,
                "resource_monitor_unsubscribe",
            ),
            (
                WsAction::ResourceMonitorKillLeaked,
                "resource_monitor_kill_leaked",
            ),
        ];
        for (action, wire_name) in actions {
            assert_eq!(serde_json::to_value(&action).unwrap(), json!(wire_name));
            assert_eq!(
                serde_json::from_value::<WsAction>(json!(wire_name)).unwrap(),
                action
            );
        }

        assert_eq!(
            serde_json::to_value(&WsEvent::ResourceMonitorUpdated).unwrap(),
            json!("resource_monitor_updated")
        );
    }

    #[test]
    fn batch_requests_and_null_results_match_wire_shapes() {
        let status_request: GitGetStatusBatchRequest =
            serde_json::from_value(json!({ "paths": ["/repo-a", "/repo-b"] })).unwrap();
        assert_eq!(status_request.paths, ["/repo-a", "/repo-b"]);

        let diff_request: GitFilesDiffRequest = serde_json::from_value(json!({
            "path": "/repo",
            "file_paths": ["a.rs", "b.rs"]
        }))
        .unwrap();
        assert_eq!(diff_request.file_paths, ["a.rs", "b.rs"]);
        assert_eq!(diff_request.base_branch, None);
        assert_eq!(diff_request.base_ref, None);
        assert_eq!(diff_request.commit_ref, None);
        assert!(!diff_request.against_index);

        let fs_request: FsReadFilesRequest =
            serde_json::from_value(json!({ "paths": ["/tmp/a"] })).unwrap();
        assert_eq!(fs_request.paths, ["/tmp/a"]);

        let review_request: ReviewFileContentGetBatchRequest =
            serde_json::from_value(json!({ "file_snapshot_guids": ["snapshot-1"] })).unwrap();
        assert_eq!(review_request.file_snapshot_guids, ["snapshot-1"]);

        assert_eq!(
            serde_json::to_value(GitGetStatusBatchResponse {
                results: vec![GitGetStatusBatchResult {
                    path: "/repo-a".into(),
                    status: None,
                    error: Some("failed".into()),
                }],
            })
            .unwrap(),
            json!({
                "results": [{
                    "path": "/repo-a",
                    "status": null,
                    "error": "failed"
                }]
            })
        );
        assert_eq!(
            serde_json::to_value(GitFilesDiffResponse {
                results: vec![GitFilesDiffResult {
                    file_path: "a.rs".into(),
                    diff: None,
                    error: Some("failed".into()),
                }],
            })
            .unwrap(),
            json!({
                "results": [{
                    "file_path": "a.rs",
                    "diff": null,
                    "error": "failed"
                }]
            })
        );
        assert_eq!(
            serde_json::to_value(FsReadFilesResponse {
                results: vec![FsReadFilesResult {
                    path: "/tmp/a".into(),
                    file: None,
                    error: Some("failed".into()),
                }],
            })
            .unwrap(),
            json!({
                "results": [{
                    "path": "/tmp/a",
                    "file": null,
                    "error": "failed"
                }]
            })
        );
        assert_eq!(
            serde_json::to_value(ReviewFileContentGetBatchResponse {
                results: vec![ReviewFileContentGetBatchResult {
                    file_snapshot_guid: "snapshot-1".into(),
                    content: None,
                    error: Some("failed".into()),
                }],
            })
            .unwrap(),
            json!({
                "results": [{
                    "file_snapshot_guid": "snapshot-1",
                    "content": null,
                    "error": "failed"
                }]
            })
        );
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectUpdateTargetBranchRequest {
    pub guid: String,
    pub target_branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectUpdateOrderRequest {
    pub guid: String,
    pub sidebar_order: i32,
}

// ===== Script 操作数据结构 =====

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptGetRequest {
    pub project_guid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptSaveRequest {
    pub project_guid: String,
    pub scripts: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectScriptTrustRequest {
    pub project_guid: String,
    /// Hash of the script content the user reviewed. The server rejects a
    /// mismatch so a file that changed since is not trusted unseen.
    pub hash: String,
    /// Set when a workspace setup is parked waiting for this confirmation, so
    /// the setup can resume once the script is accepted.
    #[serde(default)]
    pub workspace_id: Option<String>,
}

// ===== WsMessage 工厂方法 =====

impl WsMessage {
    pub fn ping() -> Self {
        Self::Ping
    }

    pub fn pong() -> Self {
        Self::Pong
    }

    pub fn message(id: impl Into<String>, content: impl Into<String>) -> Self {
        Self::Message(MessagePayload {
            id: id.into(),
            content: content.into(),
            metadata: None,
        })
    }

    pub fn message_with_metadata(
        id: impl Into<String>,
        content: impl Into<String>,
        metadata: Value,
    ) -> Self {
        Self::Message(MessagePayload {
            id: id.into(),
            content: content.into(),
            metadata: Some(metadata),
        })
    }

    /// 创建成功响应
    pub fn success(request_id: impl Into<String>, data: Value) -> Self {
        Self::Response(WsResponse {
            request_id: request_id.into(),
            success: true,
            data,
        })
    }

    /// 创建失败响应
    pub fn error(
        request_id: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self::Error(WsErrorPayload {
            request_id: request_id.into(),
            code: code.into(),
            message: message.into(),
        })
    }

    /// 创建主动通知
    pub fn notification(event: WsEvent, data: Value) -> Self {
        Self::Notification(WsNotification { event, data })
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Update a single key path inside ~/.atmos/function_settings.json.
/// `function_name` is the top-level key (e.g. "git_commit"), `key` is
/// the nested field (e.g. "acp_new_session_switch"), `value` is the JSON value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionSettingsUpdateRequest {
    pub function_name: String,
    pub key: String,
    pub value: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CenterLayoutPutRequest {
    pub document: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalAgentModelsGetRequest {
    pub agent_id: String,
    #[serde(default)]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmProvidersUpdateRequest {
    pub config: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmProviderTestRequest {
    pub stream_id: String,
    pub provider_id: Option<String>,
    pub provider: serde_json::Value,
}

/// Overwrite the entire terminal_code_agent.json with the provided JSON value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeAgentCustomUpdateRequest {
    pub agents: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBehaviourSettingsUpdateRequest {
    pub idle_session_timeout_mins: u64,
    /// Absent on older clients. Leave the stored observer timeout untouched.
    #[serde(default)]
    pub observer_session_timeout_mins: Option<u64>,
    #[serde(default)]
    pub attention_summary_enabled: Option<bool>,
    #[serde(default)]
    pub attention_summary_delay_mins: Option<u64>,
    #[serde(default)]
    pub attention_summary_agent_id: Option<String>,
    #[serde(default)]
    pub attention_summary_model: Option<String>,
    /// Absent on older clients. Leave the stored effort untouched.
    #[serde(default)]
    pub attention_summary_effort: Option<String>,
    /// Absent on older clients. Leave the stored extra args untouched.
    #[serde(default)]
    pub attention_summary_extra_args: Option<Vec<String>>,
    #[serde(default)]
    pub followup_policy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSingleSystemSkillRequest {
    pub skill_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSettingsUpdateRequest {
    pub settings: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationTestPushRequest {
    pub server_index: usize,
}

// ===== Local Model Request Structures =====

/// Request to download (and optionally start) a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelDownloadRequest {
    /// Model id from the manifest, e.g. "qwen2.5-0.5b-instruct".
    pub model_id: String,
}

/// Request to start the llama-server for a specific model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelStartRequest {
    pub model_id: String,
}

/// Request to delete a downloaded model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelDeleteRequest {
    pub model_id: String,
}

/// Request to delete the llama-server runtime binary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelDeleteRuntimeRequest {}

/// Request to resolve a Hugging Face model or GGUF file URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelResolveHfUrlRequest {
    pub url: String,
}

/// Request to add a custom Hugging Face GGUF model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelCustomAddRequest {
    pub url: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub ram_footprint_mb: Option<u64>,
}

/// Request to remove a custom Hugging Face GGUF model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelCustomDeleteRequest {
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorStartRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorWorkspaceRequest {
    pub workspace_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorListRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorScreenshotRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
    #[serde(default)]
    pub out: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorTapRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorSwipeRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    #[serde(default)]
    pub duration_ms: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorTypeRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorPressRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
    pub key: core_service::PressKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorInventoryRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorCreateRequest {
    pub platform: core_engine::DevicePlatform,
    pub device_type: String,
    pub runtime: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorDeviceOpRequest {
    pub workspace_id: String,
    pub udid: String,
    pub platform: core_engine::DevicePlatform,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorAppearanceGetRequest {
    pub workspace_id: String,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorAppearanceSetRequest {
    pub workspace_id: String,
    pub appearance: core_service::Appearance,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorCameraInjectRequest {
    pub workspace_id: String,
    pub lens: core_service::CameraLens,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub png_base64: Option<String>,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulatorCameraClearRequest {
    pub workspace_id: String,
    pub lens: core_service::CameraLens,
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub platform: Option<core_engine::DevicePlatform>,
}

// ===== Local Model Notification Payload =====

/// Notification payload pushed via WsEvent::LocalModelStateChanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelStateNotification {
    /// Serialized `LocalModelState` (flattened as JSON object).
    pub state: serde_json::Value,
}
