export interface ChangelogItem {
  id: string;
  title: {
    zh: string;
    en: string;
  };
  description: {
    zh: string;
    en: string;
  };
  date: string;
  version?: string;
  releaseUrl?: string;
  tags?: {
    zh: string;
    en: string;
  }[];
  image?: string;
  content: {
    zh: {
      features?: string[];
      improvements?: string[];
      fixes?: string[];
      others?: string[];
    };
    en: {
      features?: string[];
      improvements?: string[];
      fixes?: string[];
      others?: string[];
    };
  };
}

export const changelogData: ChangelogItem[] = [
  {
    id: "desktop-2026.12.9",
    title: {
      zh: "在「更改」面板切换 Git 仓库",
      en: "Switch Git repositories in Changes",
    },
    description: {
      zh: "现在可以在一个项目里审查多个仓库的改动。Agent Chat 的最终回复会排在进度说明和工具调用之后，终端重连时也会恢复每个分窗的 Agent 状态。",
      en: "Review changes across multiple repositories in one project. Agent Chat keeps final replies after progress messages and tool calls, and each terminal pane restores its Agent status when you reconnect.",
    },
    date: "2026-12-09",
    version: "2026.12.9",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.12.9",
    tags: [
      { zh: "Git", en: "Git" },
      { zh: "Agent Chat", en: "Agent Chat" },
      { zh: "终端", en: "Terminal" },
    ],
    content: {
      zh: {
        features: [
          "在**更改**面板或侧栏中，可以选择项目主仓库、嵌套仓库、关联工作树或已初始化的子模块。查看差异、暂存文件、提交和查看历史都在选中的仓库内进行。",
          "重新连接终端后，每个分窗都会恢复 Agent 名称、标题和活动状态，包括手动启动的 Agent。Devin 和 Kilo 新增了状态钩子，支持上报授权状态的 Agent 会在需要批准时显示提示。",
        ],
        fixes: [
          "**Agent Chat** 的最终回复会跟在本轮的进度说明和工具调用之后。即使 Agent 重发了较早的文本块，实时聊天、重新打开的会话和分页加载的历史记录也会保持相同顺序。",
          "相邻分窗为空时，**文件**和**更改**面板会留在各自的分窗内。拖动选中的标签页时，高亮会跟随标签移动。",
          "文件树会遵守子目录中的 `.gitignore` 规则。全局搜索在打开「文件」标签时才扫描文件树。",
          "终端窗口改名时，分窗中会正确显示命令输出，不再混入窗口标题。",
        ],
        others: [
          "[查看自 2026.11.20 以来的全部变更](https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.11.20...desktop-electron-2026.12.9)",
        ],
      },
      en: {
        features: [
          "Select the project repository, a nested checkout, a linked worktree, or an initialized submodule from **Changes** or its sidebar. Diffs, staging, commits, and history follow the selected repository.",
          "Each terminal pane restores its Agent name, title, and activity on reconnect, including for agents you started manually. Devin and Kilo now support status hooks, and supported agents show when they are waiting for approval.",
        ],
        fixes: [
          "**Agent Chat** keeps a final reply after the progress messages and tool calls that led to it. Live chat, reopened conversations, and paged history show the same order, even if the agent resends an earlier text block.",
          "**Files** and **Changes** stay in their own pane when a neighboring pane is empty. The selected tab keeps its highlight as you drag it to a new position.",
          "File browsing respects nested `.gitignore` rules. Global search waits until you open the Files tab before scanning the file tree.",
          "Renaming a terminal window no longer prints its title in the pane’s output.",
        ],
        others: [
          "[Compare all changes since 2026.11.20](https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.11.20...desktop-electron-2026.12.9)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.11.20",
    title: {
      zh: "Agent Chat 会话续接、终端标签隔离与远程流式传输",
      en: "Agent Chat Resume, Terminal Tab Isolation & Remote Streaming",
    },
    description: {
      zh: "Atmos Desktop 2026.11.20 让你更容易继续 Agent Chat 会话，让 Agent 活动留在所属的终端标签，并更准确地显示额度重置时间。通过 Atmos Computer 远程连接时，大文件等数据也能更高效地传输。",
      en: "Atmos Desktop 2026.11.20 makes Agent Chat sessions easier to pick up again, keeps Agent activity in the right terminal tab, and shows more accurate quota reset times. Remote connections through Atmos Computer handle large transfers more efficiently.",
    },
    date: "2026-11-23",
    version: "2026.11.20",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.11.20",
    tags: [
      { zh: "Agent Chat", en: "Agent Chat" },
      { zh: "终端", en: "Terminal" },
      { zh: "Atmos Computer", en: "Atmos Computer" },
    ],
    content: {
      zh: {
        improvements: [
          "**Atmos Computer** — 远程请求和响应通过 Relay 流式传输，不再需要等整段数据缓冲完毕。取消请求时会停止正在进行的处理。受支持的连接可以为客户端与 Computer 之间的 HTTP 内容、应用和终端数据帧加密。",
          "**侧栏与底栏** — 没有工作区的项目只显示空状态提示和新建按钮。项目操作按钮出现时，Agent 状态会向左让位。底栏的 Agent 会话弹窗把 Observer 图标放在标题旁，把清除空闲会话图标放在最右侧。",
        ],
        fixes: [
          "**Agent Chat** — 支持的 Agent 在运行时因空闲而关闭后，发送下一条消息即可接续原会话。提供方断开时不再留下卡在运行中的回合，流式输出的思考和工具活动也会归到正确的回复。",
          "**终端标签** — 即使同时打开多个 Codex 会话，Agent 事件和终端标题也会留在所属标签。滚动遵循当前终端应用的鼠标模式，重连时不会擅自开启鼠标跟踪。",
          "**额度用量** — 更准确地显示 Codex、Claude、Factory Droid 和 OpenCode 报告的额度周期与重置时间。",
          "**启动与工作区面板** — 本地连接检查有了超时，连接时会加载通知偏好，恢复工作区不会重新打开已关闭的中心面板。",
          "**Resource Monitor** — Linux 上，即使启动命令中的名称与系统报告的进程名不同，工作区进程的监听端口也能正确显示。",
          "**安全** — 桌面工作区升级到已修补的 Next.js 16.4.5。Agent 工具解压时会拒绝可能写到目标目录以外的条目。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.11.1...desktop-electron-2026.11.20",
        ],
      },
      en: {
        improvements: [
          "**Atmos Computer** — Remote requests and responses stream through Relay instead of buffering the entire body first. Cancelling a request stops in-flight work. Supported connections can encrypt HTTP payloads and app and terminal frames between the client and Computer.",
          "**Sidebar and footer** — Projects without workspaces show just the empty label and a New button. Project-row Agent status moves aside when actions appear. In the footer’s Agent Sessions popover, the Observer icon sits beside the title and Clear idle sits at the right edge.",
        ],
        fixes: [
          "**Agent Chat** — Supported agents resume the same conversation on the next message after the runtime shuts down while idle. Provider disconnects no longer leave turns stuck running, and streamed thinking and tool activity stay with the right assistant message.",
          "**Terminal tabs** — Agent events and terminal titles stay in their own tabs, even with multiple Codex sessions open. Scrolling respects the active terminal app’s mouse mode, and reconnecting no longer turns on mouse tracking that was disabled.",
          "**Quota usage** — Codex, Claude, Factory Droid, and OpenCode quota displays better reflect the windows and reset times their providers report.",
          "**Startup and workspace panels** — Local connection checks time out instead of waiting indefinitely, notification preferences load on connection, and closed center panels stay closed when a workspace is restored.",
          "**Resource Monitor** — On Linux, workspace processes show listening ports even when the launch command name differs from the kernel’s process name.",
          "**Security** — The desktop workbench uses the patched Next.js 16.4.5 release. Agent tooling rejects archive entries that would write outside the extraction directory.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.11.1...desktop-electron-2026.11.20",
        ],
      },
    },
  },
  {
    id: "desktop-2026.11.1",
    title: {
      zh: "原生 Agent Chat · 会话收件箱 · Observer",
      en: "Native Agent Chat, Session Inbox & Observer",
    },
    description: {
      zh: "Atmos Desktop 2026.11.1 把 Agent Chat 做成日常工作的地方。Claude、Codex、OpenCode、Pi 和 Grok 以宿主运行，可即时调整模型、模式与思考强度。会话收进同一个收件箱，可搜索、筛选和归档；Observer 展示每个 Agent 正在做什么。Live 笔记可以就地呼叫 Agent，Files 与 Changes 停靠在编辑器旁，Automations、设备预览和 Prototype Design 也更进一步。",
      en: "Atmos Desktop 2026.11.1 makes Agent Chat a native place to work. Claude, Codex, OpenCode, Pi, and Grok run as hosts with live model, mode, and effort controls. Sessions share one inbox you can search, filter, and archive, and Observer shows what each agent is doing. Live notes can message an agent in place, Files and Changes dock beside the editor, and Automations, device preview, and Prototype Design go further.",
    },
    date: "2026-11-01",
    version: "2026.11.1",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.11.1",
    tags: [
      { zh: "Agent Chat", en: "Agent Chat" },
      { zh: "Observer", en: "Observer" },
      { zh: "Live 笔记", en: "Live notes" },
      { zh: "设备预览", en: "Device preview" },
    ],
    content: {
      zh: {
        features: [
          "**原生 Agent Chat** — Claude、Codex、OpenCode、Pi 和 Grok 以宿主运行。模式、权限和思考强度来自实时目录探测，新会话会恢复上次的模型与思考强度。Ask、Plan、审批卡片和会话内提问与 composer 放在一起。可用 API token、CLI 或浏览器登录，然后不用离开聊天就能重新加载模型。",
          "**会话收件箱** — 在中心标签、侧栏或独立窗口打开项目、工作区和线程聊天。可从命令面板搜索，按已启用的 Agent 筛选，在 composer 中提及一个会话，并归档或删除宿主会话。",
          "**Agent Observer** — 在图上查看 Agent 的实时步骤，从卡片回应权限请求，折叠或关闭空闲 Agent。聊天抽屉从同一张卡片打开。",
          "**Agent Bridge** — 在这台 Computer 上联系其他 Agent，进行列出、发送或请求。",
          "**Live 笔记** — 为工作区 Markdown 打开 Live 标签，支持表格、折叠、标题，以及 GitHub 或路径嵌入。悬停笔记即可呼叫 Agent；线程可固定或最小化，并始终绑定该文件。",
          "**Files 与 Changes** — 把文件树和变更列表停靠在编辑器与 diff 标签旁边。",
          "**设备预览** — 在 Simulator 标签中选择 iOS 或 Android。每个工作区独占一台设备，并带有主机清单、外观和 Android 相机控制。",
          "**Automations** — 从 setup、侧栏和 Live 标签运行 Terminal 或 Chat 任务，并记住你选择的执行模式。",
          "**中心空间** — 就地预览空间，固定或重命名，并从磁盘恢复 mosaic 分屏。布局快照保留可复用的中心标签，应用空闲时刷新缩略图。",
          "**Prototype Design** — 在交互画布上用 Artist 内描边作画，并在固定的 Excalidraw 构建上重新打开上次的画板。",
          "**Git** — 以中心标签打开 Blame 和 Commit，并在工作区状态中看到新增与删除行数。",
          "**链接预览** — 粘贴的 URL 在 composer 中变成芯片，悬停显示 Open Graph 卡片。",
          "**图片标注** — 在图片预览上绘制并保存回去。",
          "**Hub 登录** — 从头栏、欢迎页和电脑设置用 GitHub 或 Google 登录。",
          "**Desktop Use 捕获** — AppShot 通过 Desktop Use 捕获窗口。",
          "**macOS 权限** — 只有功能需要时才请求辅助功能和屏幕录制，并用拖到列表的方式授权。",
        ],
        fixes: [
          "**归档撤销** — 归档工作区时出现 5 秒撤销胶囊，提交归档前可以恢复。",
          "**Agent Chat** — 记录与 composer 保持对齐，工具更新留在所属消息上，结束的 Grok 回合会封存回答。思考和计划留在助手过程折叠里。停止回合后，排队的后续消息不会自己发出。",
          "**Computer** — Relay 会收回这台机器，而不是再注册一台；本地客户端受到质询时仍会完成操作；Relay 拒绝时会重新登录这台电脑。",
          "**中心舞台** — 切换工作区后 Close all 仍然保持关闭；布局恢复后深层链接优先；空间概览不再挡住正在使用的表面。未固定的预览标签保持未固定。",
          "**会话** — 连接断开后会重试同步，会话列表不再不停重新扫描，恢复聊天后搜索会关闭。",
          "**GitHub** — 讨论按时间线排序，视图使用胶囊标签；Pull Request 的 base 变化时会同时显示两个分支。",
          "**文件** — 树展开后定位仍会滚动；丢弃第一个变更不再清空其余列表。",
          "**工作区文件** — git blob 读取留在工作区之内。",
          "**Shell** — 宿主快捷键扫描不再让应用崩溃；首次设置不再等待虚假的 Chat 进度步骤。",
        ],
        improvements: [
          "**工具活动** — 可选择 Compact、Standard 或 Detailed 密度。子 Agent 工具嵌在记录中，直到子任务结束才收起。搜索查询和换行后的命令显示在卡片上。",
          "**Composer** — Grok Fast 是模型旁的并列开关，收藏分组显示 Agent 图标，大段粘贴保持为芯片。Factory Droid 把 Mode 和权限分开，并按模型记住 Fast。",
          "**记录** — 长线程虚拟化，两侧边缘淡出，滚动时置顶提示保持固定。聊天收藏和 Agent 选择器与 composer 放在一起。",
          "**工作区 setup** — 创建工作区时保留 worktree 选项，终端标题保持实时，隐藏的工作区仍维持终端和查找状态。",
          "**侧栏** — 项目行汇总 Agent 状态，你选中的视图保持选中。",
          "**Settings** — Integrations、Browser 和 Desktop Use 分成独立分区。",
          "**Launchpad** — 首次运行会打开 Terminals 和 Agent Chat。",
          "**Mermaid** — 图表在主线程之外渲染，中日韩标签测量正确。",
          "**安装包** — macOS 磁盘映像使用重绘的卷标图标，并带有 Applications 替身。",
          "**运行时** — 你的用户会话保持一个 Atmos Server，内嵌 Web 运行时包含当前的安全修复。",
          "**Resource Monitor** — 从正在运行的进程跳到对应会话。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.23...desktop-electron-2026.11.1",
        ],
      },
      en: {
        features: [
          "**Native Agent Chat** — Run Claude, Codex, OpenCode, Pi, and Grok as hosts. Mode, permission, and effort come from live catalog probes, and a new chat restores the last model and effort. Ask and Plan, an approval card, and in-session questions sit with the composer. Sign in with an API token, the CLI, or the browser, then reload models without leaving the chat.",
          "**Session inbox** — Open project, workspace, and thread chats as center tabs, from the sidebar, or in a standalone window. Search them from the command palette, filter by the agents you have enabled, mention one session from the composer, and archive or delete a host session.",
          "**Agent Observer** — Watch live agent steps on a graph, answer permission prompts from a card, and fold or dismiss idle agents. The chat drawer opens from the same cards.",
          "**Agent Bridge** — Address other agents on this Computer to list, send, or request.",
          "**Live notes** — Open a Live tab for worktree markdown, with tables, toggles, headings, and GitHub or path embeds. Hover the note to message an agent; the thread can pin or minimize and stays tied to that file.",
          "**Files and Changes** — Dock the file tree and changes list beside editor and diff tabs.",
          "**Device preview** — Pick iOS or Android in the Simulator tab. Each workspace claims a device, with host inventory, appearance, and Android camera controls.",
          "**Automations** — Run Terminal or Chat jobs from setup, the sidebar, and live tabs, and keep the execute mode you chose.",
          "**Center spaces** — Preview a space in place, pin or rename it, and restore mosaic splits from disk. Layout snapshots keep reusable center tabs, and thumbnails refresh while the app is idle.",
          "**Prototype Design** — Draw on an interactive canvas with Artist inner strokes, and reopen the last board on the pinned Excalidraw build.",
          "**Git** — Open Blame and Commit as center tabs, and see added and deleted line counts on workspace status.",
          "**Link previews** — Pasted URLs chip into the composer and show an Open Graph card on hover.",
          "**Image markup** — Draw on an image preview and save it back.",
          "**Hub sign-in** — Sign in with GitHub or Google from the header, the welcome gate, and computer settings.",
          "**Desktop Use capture** — AppShot captures windows through Desktop Use.",
          "**macOS permissions** — Accessibility and Screen Recording are requested only when a feature needs them, with a drag-to-list overlay.",
        ],
        fixes: [
          "**Archive undo** — Archiving a workspace shows a 5-second undo pill so you can restore it before the archive commits.",
          "**Agent Chat** — The transcript stays aligned with the composer, tool updates stay on the owning message, and a finished Grok turn seals its answer. Thinking and plan stay in the assistant process fold. Stopping a turn no longer lets a queued follow-up send on its own.",
          "**Computer** — Relay reclaims this machine instead of registering a duplicate, finishes actions when the local client is challenged, and signs this computer back in when Relay rejects it.",
          "**Center stage** — Close all stays closed when you switch workspaces, deep links win after a layout restore, and the space overview no longer covers the live surface. Unpinned preview tabs stay unpinned.",
          "**Sessions** — A dropped connection retries sync, the session list stops rescanning, and search closes after you resume a chat.",
          "**GitHub** — Discussion stays in timeline order, views use pill tabs, and a pull request shows both branches when its base changes.",
          "**Files** — Locate still scrolls after the tree expands, and discarding the first change no longer clears the rest of the list.",
          "**Workspace files** — Git blob reads stay inside the workspace.",
          "**Shell** — Host-shortcut scans no longer crash the app, and first-run setup no longer waits on a fake Chat progress step.",
        ],
        improvements: [
          "**Tool activity** — Choose Compact, Standard, or Detailed density. Subagent tools nest in the transcript and stay open until the child finishes. Search queries and wrapped commands show on the card.",
          "**Composer** — Grok Fast is a sibling toggle beside the model, favorite groups show agent icons, and large pastes stay chipped. Factory Droid keeps Mode and permission separate and remembers Fast per model.",
          "**Transcript** — Long threads virtualize, both edges fade, and sticky prompts stay pinned while you scroll. Chat favorites and the agent picker sit with the composer.",
          "**Workspace setup** — Creating a workspace keeps worktree options, terminal titles stay live, and a hidden workspace keeps terminals and find state warm.",
          "**Sidebar** — Project rows roll agent status up, and the view you picked stays selected.",
          "**Settings** — Integrations, Browser, and Desktop Use are separate sections.",
          "**Launchpad** — First run turns on Terminals and Agent Chat.",
          "**Mermaid** — Diagrams render off the main thread, and CJK labels measure correctly.",
          "**Installer** — The macOS disk image uses the restyled volume icon and an Applications alias.",
          "**Runtime** — One Atmos Server stays up for your user session, and the embedded web runtime includes current security fixes.",
          "**Resource Monitor** — Jump from a live process to its conversation.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.23...desktop-electron-2026.11.1",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.23",
    title: {
      zh: "Prototype Design · 独立中心空间 · 全屏舞台",
      en: "Prototype Design, Center Spaces & Fullscreen Stage",
    },
    description: {
      zh: "Atmos Desktop 2026.8.23 新增 Prototype Design、可命名的独立中心空间，以及全屏中心舞台。工作区 setup 收进顶栏 jobs chip，Settings 重新分组，Token 用量可按 Computer 查看，系统浏览器登录后可一键回到 Atmos。",
      en: "Atmos Desktop 2026.8.23 adds Prototype Design, named independent center spaces, and a fullscreen center stage. Workspace setup moves into the header jobs chip, Settings is regrouped, Token Usage can be scoped by Computer, and signing in through the system browser now returns you to Atmos.",
    },
    date: "2026-08-23",
    version: "2026.8.23",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.23",
    tags: [
      { zh: "Prototype Design", en: "Prototype Design" },
      { zh: "中心空间", en: "Center Spaces" },
      { zh: "Workspace jobs", en: "Workspace jobs" },
      { zh: "Token 用量", en: "Token Usage" },
    ],
    content: {
      zh: {
        features: [
          "**Prototype Design** — 从 Launchpad、左侧栏或工作区标签打开 Agent 优先的线框画板。从可搜索目录放置组件与区块，本地 Agent 可编辑当前画板，也可邀请他人同画。协作邀请链接可打开全屏访客画板，无需 computer 引导。",
          "**中心空间** — 一个工作区可保留多个命名 mosaic。额外空间从空白开始、共用同一仓库，切换时保持预热。需要关注的工作区会点亮空间切换器；agent hook 打开拥有该会话的空间。",
          "**中心全屏** — 把窗格铺满页脚上方的舞台。应用命名布局前会先确认，避免覆盖当前分屏。",
          "**多窗格中心舞台** — Changes、Review、Files、Run、GitHub 作为中心工具标签。舞台可拆成已保存布局、启动空白窗格，并可通过标题行拖动终端窗格。",
          "**Workspace jobs** — setup 进度改在顶栏 jobs chip，不再占满 overlay。已就绪的工作区仍留在 chip 上，不用离开当前上下文就能打开。",
          "**Settings 分组** — You、Workspace、Agents、System，页内标签覆盖 General、Editor、Workspace、Remote Access、Apps。再次打开 Settings 会回到上次所在分区。",
          "**按 Computer 看 Token 用量** — 选择一台 Computer、经 Relay 查看另一台机器，或看 All computers 合计且不重复计算同一 Cursor 账号。未登录或只有一台 Computer 时，选择槽显示 Sign in / Add Computer。",
          "**Launchpad 布局** — 长按卡片或列表项即可重排，刷新后仍记住位置。",
          "**Back to Atmos** — 系统浏览器 OAuth 完成后，Back to Atmos 会聚焦正在运行的桌面窗口。",
        ],
        fixes: [
          "**Shell 崩溃** — 打开应用不再因侧栏 workspace job id 陷入 React 更新深度循环。",
          "**窗口闪白** — 原生窗口加载时不再闪成浅色。",
          "**Terminal** — 缩放不再闪烁或残留换行；重连 hydration 保持有序；不会因命令名误开 TUI 鼠标；选择工具栏保持单行；grok 的 tmux 检测留在子 PTY。折叠的 AI 输入贴在窗格边缘上方；侧边聊天保留 agent 图标、可点的缩放边与更高 overlay 对比。进程退出后实时标题去掉残留 agent 品牌。Pierre diffs 在绘制前预热并使用 Atmos 主题。",
          "**Mosaic** — 额外空间保留各自的中心上下文、标签 chrome、Run 资源与 tmux 窗格；关闭窗格不再跳回 Overview；dock 忽略来源窗格；文件编辑器仍托管在标签条外；新标签落在条尾。URL 中显式的 Changes 标签不再被持久化的 Files 标签覆盖。",
          "**Plus 菜单** — 悬停仍会打开；切换 Tabs / Layout 需要点击。Layouts 在前，fullscreen 在后。",
          "**Search** — 全局搜索保持 typeahead 焦点，并跟随命令列表中的指针悬停。",
          "**Account** — Account 资料页显示 GitHub 与 Google 头像。",
          "**复制与预览** — 访客 webview 在桌面锁定下可再次使用剪贴板与本地应用预览。",
          "**滚动** — 恢复 macOS overlay bounce；overlay 菜单把滚轮限制在内部；GitHub 抽屉留在中心舞台卡片内。",
          "**Quota 与 Linear** — Cursor 实时额度优先走 usage-summary；过期 Linear token 会刷新，而不再强制重连。",
          "**Folder Kanban 悬停** — 离开悬停列后不再保持淡出。",
          "**Disk Analyzer 扫描** — 扫描进行中，悬停或聚焦控件会显示 Cancel，而不再单独显示 scanning 标签。",
          "**通知** — 系统通知使用当前品牌图标。",
        ],
        improvements: [
          "**Prototype Design chrome** — 画板快捷键、库与主题留在画布上；agent 工具覆盖 layout 与 lint；agent island 与 Canvas 一致。交接会映射到目标项目已有的 UI 库。",
          "**Mosaic chrome** — 从 header 拖动窗格、分屏带动画、空白窗格启动器按 leaf 尺寸、已保存布局含 plus-menu 快照，空间切换器会把点中的 fan 卡片展开到中心。",
          "**应用图标** — Saturn 标志用于产品 UI、Dock 与 Desktop Use 宿主助手，DMG 图标保持连续 squircle 边。",
          "**Token 用量** — 独立加载页、Hub OAuth 后可再打开分享、公开 GitHub 卡片无需 computer、公开分享/排行榜保持最新，以及解释为何需要钥匙串的启用提示。",
          "**Welcome 标题** — 落地提示使用打字机动效与流星背景。",
          "**DMG 卷标** — Finder 卷标图标内缩，底板不再铺满桌面井。",
          "**Canvas** — 出现 tldraw 许可 overlay 时隐藏画板。",
          "**错误页** — 404 与服务器错误页增加 Home 操作。",
          "**Settings** — Browser Use、Desktop Use 与 Atmos Computer 共用实验性烧瓶提示；账户安全保留已关联账号与受信任设备，而不再列出 Hub 会话。",
          "**Chrome** — 交互控件的悬停填充不再带颜色过渡。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.16...desktop-electron-2026.8.23",
        ],
      },
      en: {
        features: [
          "**Prototype Design** — Open an Agent-first wireframe board from Launchpad, the left sidebar, or a workspace-scoped tab. Place components and blocks from a searchable catalog, let a local Agent edit the open board, and optionally invite someone else onto the same canvas. Collab invite links can open a fullscreen guest board without computer onboarding.",
          "**Center spaces** — Keep several named mosaics in one workspace. Extra spaces start empty, reuse the same repo, and stay warm when you switch. Need-attention workspaces ring the space switcher; agent hooks open the space that owns the session.",
          "**Center fullscreen** — Expand a pane over the stage above the footer. Applying a named layout asks before it replaces the current split.",
          "**Multi-pane center stage** — Changes, Review, Files, Run, and GitHub live as center tool tabs. Split the stage into saved layouts, launch empty panes, and drag terminal panes by their title row.",
          "**Workspace jobs** — Setup progress lives in the header jobs chip instead of a full overlay. Ready workspaces stay on the chip so you can open them without leaving the current context.",
          "**Settings groups** — You, Workspace, Agents, and System, with in-page tabs for General, Editor, Workspace, Remote Access, and Apps. Reopening Settings restores the last section.",
          "**Token Usage by Computer** — Pick a Computer, view another machine over Relay, or see an All computers total without double-counting the same Cursor account. When you are signed out or have only one Computer, Sign in / Add Computer is in the select slot.",
          "**Launchpad layout** — Long-press a card or list item to reorder. Placement is remembered across refresh.",
          "**Back to Atmos** — After system-browser OAuth, a Back to Atmos action focuses the running desktop window.",
        ],
        fixes: [
          "**Shell crash** — Opening the app no longer hits a React update-depth loop from sidebar workspace job ids.",
          "**Window flash** — The native window no longer flashes light on load.",
          "**Terminal** — Resize no longer flickers or dumps leftover wraps; reconnect hydration stays ordered; TUI mouse is not enabled from command names; the selection toolbar stays on one line; grok tmux detection stays in the child PTY. Collapsed AI input sits above the pane edge; side chat keeps the agent icon, hittable resize edges, and higher overlay contrast. Live titles drop leftover agent brands after the process exits. Pierre diffs prime before paint and use the Atmos theme.",
          "**Mosaic** — Extra spaces keep their own center context, tab chrome, Run resources, and tmux panes; closing a pane no longer snaps to Overview; docks ignore the source pane; file editors stay hosted outside the tab strip; new tabs land at the end of the strip. An explicit Changes tab in the URL is no longer overwritten by a persisted Files tab.",
          "**Plus menu** — Hover still opens it; switching Tabs / Layout requires a click. Layouts sit first and fullscreen last.",
          "**Search** — Global search keeps focus for typeahead and follows pointer hover in the command list.",
          "**Account** — GitHub and Google avatars show on the Account profile.",
          "**Copy and previews** — Guest webviews can use the clipboard and local app previews again under the desktop lockdown.",
          "**Scroll** — macOS overlay bounce is back, overlay menus keep wheel events inside, and GitHub drawers stay inside the center-stage card.",
          "**Quota and Linear** — Cursor live quota prefers usage-summary; expired Linear tokens refresh instead of forcing a reconnect.",
          "**Folder Kanban hover** — Leaving a hovered column no longer leaves it faded.",
          "**Disk Analyzer scan** — While a scan is running, hover or focus the control to reveal Cancel instead of a separate scanning label.",
          "**Notifications** — System notifications use the current brand mark.",
        ],
        improvements: [
          "**Prototype Design chrome** — Board shortcuts, library, and theme stay with the canvas; agent tools cover layout and lint; the agent island matches Canvas. Handoff maps onto the UI library already in the target project.",
          "**Mosaic chrome** — Drag panes from the header, animated splits, empty-pane launchers sized to the leaf, plus-menu snapshots in saved layouts, and a space switcher that expands the clicked fan card into center.",
          "**App icon** — The Saturn mark is used across product UI, Dock, and the Desktop Use host helper, and the DMG icon keeps a continuous squircle rim.",
          "**Token Usage** — Dedicated loading screen, reopen share after Hub OAuth, public GitHub cards without a computer, public shares / leaderboards that stay current, and a Keychain enable prompt that explains why the key is needed.",
          "**Welcome headline** — Typewriter copy and shooting-stars background on the landing prompt.",
          "**DMG volume** — Finder volume icons are inset so the plate does not fill the desktop well.",
          "**Canvas** — Hide the board when the tldraw license overlay appears.",
          "**Errors** — 404 and server-error screens get a Home action.",
          "**Settings** — Experimental flask notice shared across Browser Use, Desktop Use, and Atmos Computer; account security keeps linked accounts and trusted devices instead of listing Hub sessions.",
          "**Chrome** — Hover fills without color transitions on interactive controls.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.16...desktop-electron-2026.8.23",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.16",
    title: {
      zh: "Graph History · Changes 列表/树 · Skills Launchpad · Automations",
      en: "Graph History, Changes List/Tree, Skills Launchpad & Automations",
    },
    description: {
      zh: "Atmos Desktop 2026.8.16 在中心标签打开 Graph History 提交图，重做 Changes 的列表/树视图与范围批量操作，并统一 Launchpad 在 Settings、Skills 与 Automations 中的滑动动效。",
      en: "Atmos Desktop 2026.8.16 opens Graph History as a center-tab commit graph, restyles Changes around list/tree views and scoped bulk actions, and polishes Launchpad motion across Settings, Skills, and Automations.",
    },
    date: "2026-08-16",
    version: "2026.8.16",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.16",
    tags: [
      { zh: "Graph History", en: "Graph History" },
      { zh: "Changes", en: "Changes" },
      { zh: "Launchpad", en: "Launchpad" },
      { zh: "Automations", en: "Automations" },
    ],
    content: {
      zh: {
        features: [
          "**Graph History** — 从 Changes 范围菜单在中心标签打开拓扑提交图，可搜索提交、调整列宽，点击一行即在 Changes 中查看该提交的 diff。",
          "**Changes 列表/树** — 文件列表可在列表与树之间切换，工具栏更紧凑，支持 Stage all / Unstage all 等范围批量操作。",
          "**Automations 记忆与运行** — 持久保存 `memory.md`，可筛选仪表盘，并在抽屉中查看一次运行的聊天与产物。",
          "**Skills Launchpad** — 用标签与筛选浏览 skills，详情页沿用 Settings 与 Canvas 的推页动效。",
          "**仓库脚本** — 将 setup、run、purge 分成独立阶段审阅，信任提示绑定到 `.atmos/scripts/atmos.json`。",
        ],
        fixes: [
          "**Settings 拖动** — 打开 Settings 时不再从页面 chrome 误触发 Desktop 窗口拖动。",
          "**Browser 地址栏** — 新建 Browser 标签会聚焦 URL 栏，可立即输入。",
          "**扫描选择悬停** — 列表悬停高亮即时跟随指针，不再滞后。",
          "**退出时的 Desktop Use** — 退出 Atmos 会停止 Desktop Use 宿主，避免后台残留。",
        ],
        improvements: [
          "**Launchpad 动效** — Settings、Canvas 与 skill 详情共用同一滑动过渡，Settings 会保留下层上一页。",
          "**Token 用量分享** — 发布入口收进分享菜单，公开 `/tok/@handle` 页不再内嵌排行榜，排名仍在 `/tok/leaderboard`。",
          "**侧边聊天提醒** — 最小化的终端侧边聊天会提示需要你，而不会自动打开输入框。",
          "**抽屉** — Automations、GitHub、Linear 等抽屉共用同一套 overlay 关闭控件。",
          "**Desktop Use 名称** — Activity Monitor 显示 `Atmos Desktop Use`，不再用上游引擎进程名。",
          "**Changes 确认** — 破坏性批量操作会先确认；切换分支或项目会丢掉过期的历史选中。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.15...desktop-electron-2026.8.16",
        ],
      },
      en: {
        features: [
          "**Graph History** — Open a topological commit graph in a center tab from the Changes scope menu. Search commits, resize columns, and click a row to show that commit’s diff in Changes.",
          "**Changes list/tree** — Switch the file list between list and tree, with a denser toolbar for Stage all / Unstage all and other scoped bulk actions.",
          "**Automations memory & runs** — Keep persistent `memory.md`, filter the dashboard, and inspect a run in a drawer with chat and artifacts.",
          "**Skills launchpad** — Browse skills with tabs and filters, then open detail with the same push-page motion as Settings and Canvas.",
          "**Repository scripts** — Review setup, run, and purge as separate phases, with a trust hint bound to `.atmos/scripts/atmos.json`.",
        ],
        fixes: [
          "**Settings drag** — Opening Settings no longer starts a Desktop window drag from the page chrome.",
          "**Browser address bar** — New Browser tabs focus the URL field so you can type immediately.",
          "**Scan-and-select hover** — List hover highlighting updates instantly instead of lagging behind the pointer.",
          "**Desktop Use on quit** — Quitting Atmos stops the Desktop Use host instead of leaving it running in the background.",
        ],
        improvements: [
          "**Launchpad motion** — Settings, Canvas, and skill detail share one slide transition, and Settings keeps the previous page mounted underneath.",
          "**Token Usage share** — Publish lives in the share menu, public `/tok/@handle` pages no longer embed the leaderboard, and `/tok/leaderboard` stays the ranking destination.",
          "**Side chat attention** — Minimized terminal side chats show when they need you, without auto-opening the composer.",
          "**Drawers** — Overlay close chrome is shared across Automations, GitHub, Linear, and similar drawers.",
          "**Desktop Use branding** — Activity Monitor shows `Atmos Desktop Use` instead of the upstream engine process name.",
          "**Changes confirm** — Destructive bulk actions ask before they run, and switching branch or project drops a stale history selection.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.15...desktop-electron-2026.8.16",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.15",
    title: {
      zh: "按 Agent 状态分组 · Disk Analyzer · 仓库脚本信任 · Token 用量公开页",
      en: "Agent Status Groups, Disk Analyzer, Script Trust & Public Token Usage",
    },
    description: {
      zh: "Atmos Desktop 2026.8.15 按实时 Agent 状态分组工作区，扩展 Disk Analyzer 覆盖 Git worktree 与 Agent 会话，运行仓库脚本前先征求信任，自动为未处理的 Agent 写一句摘要，并带来更稳的应用内 Browser、权限访问设置，以及可公开分享的 Token 用量页。",
      en: "Atmos Desktop 2026.8.15 groups workspaces by live Agent status, expands Disk Analyzer to Git worktrees and Agent session data, asks before running repository scripts, auto-summarizes unattended Agents, and ships a more reliable in-app Browser, Permission Access settings, and public Token Usage pages.",
    },
    date: "2026-08-15",
    version: "2026.8.15",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.15",
    tags: [
      { zh: "Agent 状态", en: "Agent Status" },
      { zh: "Disk Analyzer", en: "Disk Analyzer" },
      { zh: "Browser", en: "Browser" },
      { zh: "Token 用量", en: "Token Usage" },
    ],
    content: {
      zh: {
        features: [
          "**按 Agent 状态分组** — 侧栏与 Task 看板分成 Need permission、Need attention、Running、Idle、Done，不用扫遍每个工作区就能找到需要你的 Agent。",
          "**Disk Analyzer worktree 与 Agent 数据** — 默认扫描机器上的 Git worktree 与 Agent 会话目录，按类型分组，并提供 Clear 建议卡片、路径与按时间的清理提示。",
          "**仓库脚本信任** — setup 与 Run 在审阅 `.atmos/scripts/atmos.json` 中的全部命令前不会执行。信任绑定到文件内容，后续拉取或编辑会再次询问。",
          "**Need-attention 自动摘要** — Agent 结束后若未确认，Atmos 会在终端输入框上方写一句回顾和下一步 chips。聚焦 Terminal 后摘要仍在，并可使用终端记录作为上下文。",
          "**应用内 Browser** — 统一状态信封、首次成功快照、选中交接，以及 Settings → Browser 作为放置权威。默认使用应用内 Browser，新标签会开在你正在用的那个 Browser。",
          "**权限访问** — 在 Privacy & Security 中收集浏览器 cookie 同意与 Desktop Use 系统授权，Token 用量解密 cookie 前会先询问。",
          "**Token 用量公开页** — 发布可分享的 `/tok/@handle` 用量页与 `/tok/leaderboard` 排行榜。",
          "**iOS 预览** — 内嵌 serve-sim，可在 Desktop 中预览 iOS 界面。",
        ],
        fixes: [
          "**Need-attention 回顾** — 聚焦 Terminal 后保留摘要，并关掉可能丢掉或恢复错误回顾的竞态。",
          "**不受信任的来源** — 拒绝来自未信任源的浏览器 WebSocket 与 HTTP 请求。",
          "**Disk Analyzer** — 扫描更快；悬停取消与无边框刷新；从 Clear 建议钻入图表；解码会话文件夹名；忽略 git submodule 作为 worktree；删除时注销 worktree。",
          "**侧栏项目组** — 用户折叠 Project 分组后保持收起。",
          "**Canvas 后台请求** — keep-alive 隐藏时停止自动保存与配额拉取。",
          "**Token 用量本地优先** — 先扫描本地文件，在角落提示 cookie 访问，过期的本地刷新不会覆盖 cookie 补全。",
          "**Settings 返回** — 离开 Settings 回到上次工作台路径，而不是只退一步历史。",
        ],
        improvements: [
          "**Code Agent Behaviour** — 可为 attention 自动摘要配置开关、延迟、agent 与模型，Behaviour 设置布局更清晰。",
          "**Tasks** — 预热 GitHub 标签缓存与 Task 来源标签，切换来源更跟手。",
          "**Settings 独立页** — Settings 作为路由页打开，并沿用 Launchpad 推页动效。",
          "**侧边聊天** — 可从 agent hook 导航打开侧边聊天，点击弹层标题时保持焦点。",
          "**Browser 下载** — 下载限制在系统 Downloads 文件夹。",
          "**Atmos Server 名称** — Activity Monitor 与钥匙串提示显示 Atmos Server，而不再用旧的 sidecar 名称。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.11...desktop-electron-2026.8.15",
        ],
      },
      en: {
        features: [
          "**By Agent Status** — Group the sidebar and Task kanban into Need permission, Need attention, Running, Idle, and Done so you can find Agents that need you without scanning every workspace.",
          "**Disk Analyzer worktrees & Agent data** — Default scans now include machine Git worktrees and Agent session folders, grouped by kind, with Clear suggest cards, paths, and time-based cleanup hints.",
          "**Repository script trust** — Setup and Run no longer execute `.atmos/scripts/atmos.json` until you review every command in the file. Trust is bound to the file bytes, so a later pull or edit asks again.",
          "**Need-attention auto-summary** — After an Agent finishes and stays unacknowledged, Atmos writes a one-sentence recap with next-step chips above the terminal input. Summaries stay after you focus Terminal, and can use the terminal transcript as context.",
          "**In-app Browser** — One state envelope, first-success snapshot, pick-as-handoff, and Settings → Browser as the placement authority. In-app Browser is the default; new tabs open in the Browser you are already using.",
          "**Permission Access** — Collect browser-cookie consent and Desktop Use OS grants under Privacy & Security, and ask before Token Usage decrypts cookies.",
          "**Public Token Usage pages** — Publish shareable `/tok/@handle` usage pages and a `/tok/leaderboard` ranking destination.",
          "**iOS preview** — Embed serve-sim so you can preview iOS UI inside Desktop.",
        ],
        fixes: [
          "**Need-attention recap** — Keep the summary after focusing Terminal, and close races that could drop or restore the wrong recap.",
          "**Untrusted origins** — Reject browser WebSocket and HTTP requests from origins that are not trusted.",
          "**Disk Analyzer** — Faster scans; hover-to-cancel and borderless refresh; chart drill-in from Clear suggest; decode session folder names; ignore git submodules as worktrees; unregister worktrees on delete.",
          "**Sidebar project groups** — Keep Project groups collapsed after the user folds them.",
          "**Canvas background work** — Stop autosave and quota fetches while keep-alive is hidden.",
          "**Token Usage local-first** — Scan local files first, prompt cookie access in-corner, and do not let a stale local refresh overwrite cookie enrichment.",
          "**Settings leave** — Leave Settings back to the last workbench path instead of only one history step.",
        ],
        improvements: [
          "**Code Agent Behaviour** — Settings for attention auto-summary (enable, delay, agent, model) plus a clearer Behaviour settings layout.",
          "**Tasks** — Warmer GitHub tab cache and Task source tabs so switching sources feels snappier.",
          "**Settings as a page** — Open Settings as a routed page with the same Launchpad push-page motion.",
          "**Side chat** — Open side chat from agent hook navigation, and keep the overlay focused when you click the modal header.",
          "**Browser downloads** — Confine downloads to the system Downloads folder.",
          "**Atmos Server branding** — Activity Monitor and Keychain prompts show Atmos Server instead of the leftover sidecar name.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.11...desktop-electron-2026.8.15",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.11",
    title: {
      zh: "Hub 账号 · Linear 任务 · 手机扫码配对 · Token 用量总览",
      en: "Hub Account, Linear Tasks, Mobile Pair QR & Token Usage Overview",
    },
    description: {
      zh: "Atmos Desktop 2026.8.11 带来 Atmos Hub 登录与账号安全、Relay 设备凭证、Tasks 中的 Linear 议题集成、手机扫码配对，以及可分享的 Token 用量总览。",
      en: "Atmos Desktop 2026.8.11 ships Atmos Hub sign-in and account security, Relay device credentials for multi-device work, Linear issue integration in Tasks, mobile QR pairing, and a redesigned Token Usage overview with shareable charts.",
    },
    date: "2026-08-11",
    version: "2026.8.11",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.11",
    tags: [
      { zh: "Hub", en: "Hub" },
      { zh: "Linear", en: "Linear" },
      { zh: "移动端", en: "Mobile" },
      { zh: "Token 用量", en: "Token Usage" },
    ],
    content: {
      zh: {
        features: [
          "**Atmos Hub 账号** — 使用 Hub 登录，管理已关联账号与会话，并在设置中使用账号安全（名称、会话、删除账号）。",
          "**Relay 设备身份** — 电脑以 Hub 设备凭证注册，Desktop、Web、Mobile 共用一套设备凭证模型，无需手写 access token。",
          "**Linear 任务** — 通过 OAuth 连接 Linear，在 Tasks 中浏览与筛选议题、打开议题抽屉，并将工作区关联到外部 Linear 议题。",
          "**手机扫码配对** — 在 Atmos Computer 展示配对码/二维码，手机可领取设备凭证并连接，无需粘贴令牌。",
          "**Token 用量总览** — 全页 Token 用量，含 dither 图表、滚动数字、热力图与分享工具，以及紧凑的指标/维度切换。",
          "**共享 Hub 与 Relay 客户端** — Desktop、Web、Mobile 共用认证、设备与 Relay 会话客户端。",
        ],
        fixes: [
          "**Desktop 启动错误** — 拒绝无 UI 的本地服务，并在运行时无法提供应用壳时展示清晰的 HTML 错误页。",
          "**端口回收** — 默认本地 API 端口被占用时自动回收，静态桌面构建包含 hub-auth 路由。",
          "**AppShot 窗口匹配** — 对齐结构测试与宿主窗口匹配，截图更稳。",
          "**Disk Analyzer 路径** — 删除确认中长路径换行，弹层可读。",
          "**Tasks GitHub 搜索** — 首次加载即带默认 open 搜索，列表不再空白。",
          "**Token / 配额数据路径** — token-usage 与 quota-usage 落在规范 data 布局下，而非桌面安装目录。",
        ],
        improvements: [
          "**规范 `~/.atmos` 布局** — 凭证、状态、配置与数据统一在 home 布局下，CLI、Desktop 与运行时共享。",
          "**Token 用量打磨** — 图表 morph、模型图标、加载提示与用量分享导出。",
          "**集成设置** — 设置中 Linear 与 GitHub 集成管理更清晰。",
          "**质量与打包** — TypeScript 7 typecheck 对齐、CI lint/typecheck 修复，以及 Electron 打包稳定性。",
        ],
        others: [
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.10...desktop-electron-2026.8.11",
        ],
      },
      en: {
        features: [
          "**Atmos Hub account** — Sign in with Hub, manage linked accounts and sessions, and use account security settings (name, sessions, delete account) from Settings.",
          "**Relay device identity** — Computers enroll as Hub-backed devices so Desktop, web, and mobile share a consistent device credential model instead of hand-managed access tokens.",
          "**Linear tasks** — Connect Linear via OAuth, browse and filter issues in Tasks, open issue drawers, and link workspaces to external Linear issues.",
          "**Mobile pair QR** — Show a pair code/QR from Atmos Computer so a phone can claim a device credential and connect without pasting tokens.",
          "**Token Usage overview** — Full-page token usage with dither charts, sliding metrics, heatmap/share tooling, and a compact metric/dimension cycle control.",
          "**Shared Hub & Relay clients** — Common client packages for auth, devices, and Relay sessions across Desktop, web, and mobile.",
        ],
        fixes: [
          "**Desktop boot errors** — Reject non-UI servers and show clear HTML error pages when the local runtime cannot serve the app shell.",
          "**Port reclaim** — Reclaim the default local API port when a stale process is holding it, including hub-auth routes in the static desktop build.",
          "**AppShot host matching** — Align structural tests and host-window matching so capture stays reliable.",
          "**Disk Analyzer paths** — Wrap long paths in the delete confirmation so the popover stays readable.",
          "**Task GitHub search** — Hydrate the default open-issue search on first load so lists are not empty until a manual refresh.",
          "**Token / quota data paths** — Keep token-usage and quota-usage under the canonical data layout (not the desktop install tree).",
        ],
        improvements: [
          "**Canonical `~/.atmos` layout** — Credentials, state, config, and data live under a consistent home layout shared by CLI, Desktop, and runtime.",
          "**Token Usage polish** — Morphing charts, model icons, loading tips, and share export for the usage surface.",
          "**Integrations settings** — Clearer Linear and GitHub integration management in Settings.",
          "**Quality & packaging** — TypeScript 7 typecheck alignment, CI lint/typecheck fixes, and packaging stability for the Electron shell.",
        ],
        others: [
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.8.10...desktop-electron-2026.8.11",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.10",
    title: {
      zh: "Tasks 任务台 · 嵌套抽屉 · Launchpad · 中心标签恢复",
      en: "Tasks Surface, Nested Drawers, Launchpad & Center-Tab Restore",
    },
    description: {
      zh: "Atmos Desktop 2026.8.10 带来 Tasks 任务台（Atmos + GitHub）、可嵌套的右侧 Issue/PR 抽屉、Launchpad 命名、中心标签 MRU 恢复，以及更完整的 GitHub PR/Actions 审阅与更简洁的分支/PR 工作区模型。",
      en: "Atmos Desktop 2026.8.10 ships the Tasks surface for Atmos and GitHub work, nested right-drawer issue/PR review, Launchpad naming, center-tab MRU restore, deeper GitHub PR/Actions review, and a simpler branch/PR-oriented workspace model.",
    },
    date: "2026-08-10",
    version: "2026.8.10",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.10",
    tags: [
      { zh: "Tasks", en: "Tasks" },
      { zh: "GitHub", en: "GitHub" },
      { zh: "Launchpad", en: "Launchpad" },
      { zh: "抽屉", en: "Drawer" },
    ],
    content: {
      zh: {
        features: [
          "**Tasks 任务台** — `/tasks` 统一 Atmos 与 GitHub Issues/PRs，支持筛选、排序、分页、Assignees、关联 Issue↔PR，以及带模板与 Markdown 预览的创建 Issue。",
          "**嵌套 GitHub 抽屉** — 在右侧抽屉栈中打开 Issue、PR、Commit 与 Action Run，支持左侧 peek、并行退出恢复，以及可用的设置/选择/弹出菜单。",
          "**从 Tasks 创建 Issue** — 仓库模板、项目/仓库上下文与表单流，发布后刷新列表。",
          "**关联工作区操作** — 在 Issue/PR 抽屉中按匹配情况进入或创建工作区。",
          "**Launchpad** — 管理中心更名为 Launchpad，贯穿侧栏、设置与导航。",
          "**中心标签 MRU 恢复** — 离开某中心表面后，可从最近使用栈恢复上一标签。",
          "**GitHub Actions 步骤日志** — 在 Atmos 内查看 Action Run 的 step 级日志尾部。",
          "**PR 合并态检测** — 扩展 merged 状态识别，列表与详情更准确。",
        ],
        fixes: [
          "**Markdown Agent 标签** — 清理渲染 HTML，避免未知 agent 标签泄漏到页面。",
          "**落地页 Hero 预览** — 宽屏两侧可见，16:9 略增高。",
          "**Token 用量图表** — 收紧趋势轴与画布，读图更清晰。",
          "**嵌套抽屉菜单** — 抽屉与 Dropdown/Popover/Select 同级 z-index，设置等浮层可点。",
          "**工作区 PR 发现** — 缺少 `githubPr` 元数据时仍可按分支发现 PR，侧栏与头部状态一致。",
        ],
        improvements: [
          "**看板卡片与筛选** — 更清晰的工作区看板卡片，侧栏筛选隔离。",
          "**GitHub 时间线** — PR 活动展示更紧凑一致。",
          "**工作区模型** — 移除仅 Issue 工作区与 GitHub Issue 导入，创建/进入以分支与 PR 为主。",
          "**GitHub 搜索可靠性** — 多参数 `gh` 查询、带点仓库名 `--repo`、draft 字段处理与空多仓 REST 回退。",
        ],
      },
      en: {
        features: [
          "**Tasks surface** — `/tasks` unifies Atmos and GitHub issues/PRs with filters, sort, pagination, assignees, linked issue↔PR chips, and create-issue (templates + markdown write/preview).",
          "**Nested GitHub drawers** — Open issues, PRs, commits, and Action runs in a right-drawer stack with left peeks, parallel exit restore, and working portaled menus (settings, selects, popovers).",
          "**Create Issue from Tasks** — Repository templates, project/repo context, and form-backed create flow with list refresh after publish.",
          "**Linked workspace actions** — Enter or Create workspace from issue/PR drawers when a matching workspace exists or should be started.",
          "**Launchpad** — Management Center is renamed Launchpad across the shell, settings, and navigation.",
          "**Center-tab MRU restore** — Return to the previous center surface from a most-recently-used activation stack.",
          "**GitHub Actions job log tails** — Read step-level job log tails from Action runs without leaving Atmos.",
          "**PR merged-state checks** — Expanded merged-state detection so open vs merged stays accurate in list and detail chrome.",
        ],
        fixes: [
          "**Markdown agent tags** — Sanitize rendered markdown HTML so unknown agent tags do not leak into the page.",
          "**Landing hero preview** — Keep hero preview sides visible on wide screens and stretch the preview slightly taller at 16:9.",
          "**Token Usage charts** — Tighten trend chart axes and page canvas so usage graphs read more cleanly.",
          "**Nested drawer menus** — Keep drawer z-index aligned with DropdownMenu / Popover / Select so settings and other portaled controls work inside nested sheets.",
          "**Workspace PR detection** — Discover branch PRs even when stored `githubPr` metadata is missing so sidebar and header status stay in sync.",
        ],
        improvements: [
          "**Kanban cards & filters** — Clearer workspace kanban cards with isolated sidebar filters.",
          "**GitHub timeline chrome** — Denser, more consistent PR timeline presentation.",
          "**Workspace model** — Issue-only workspaces and the GitHub issue import path are removed so create/enter flows stay branch- and PR-oriented.",
          "**GitHub search reliability** — Multi-arg `gh` queries, dotted repo names via `--repo`, draft-field handling, and empty multi-repo REST fallback.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.9",
    title: {
      zh: "Token 用量总览 · AppShot 飞入 · Desktop Use 引擎 · Canvas Agent 状态",
      en: "Token Usage Overview, AppShot Fly-In, Desktop Use Engine & Canvas Agent Status",
    },
    description: {
      zh: "Atmos Desktop 2026.8.9 带来完整 Token 用量总览（Tokens/Cost、Agent/Model 拆分与可分享卡片）、更稳的 AppShot 双 Shift 捕获与飞入反馈、Desktop Use 控制引擎 0.19.2 应用内自动更新、更丰富的 Browser Use 操控，以及与马赛克窗格一致的 Canvas 终端 Agent 状态，并补充 GitHub 用户悬停卡片。",
      en: "Atmos Desktop 2026.8.9 brings a full Token Usage overview (tokens/cost, agent and model breakdowns, shareable cards), harder AppShot dual-shift capture with fly-in feedback, pinned Desktop Use control engine 0.19.2 with in-app auto-update, richer Browser Use control, canvas terminal agent status that matches mosaic panes, and GitHub hover user cards with contribution context.",
    },
    date: "2026-08-09",
    version: "2026.8.9",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.9",
    tags: [
      { zh: "Token 用量", en: "Token Usage" },
      { zh: "AppShot", en: "AppShot" },
      { zh: "Desktop Use", en: "Desktop Use" },
      { zh: "Canvas", en: "Canvas" },
    ],
    content: {
      zh: {
        features: [
          "**Token 用量总览** — 全页本地会话看板，支持 Tokens/Cost 与 Agent/Model 切换，含 dither 热力图/趋势/堆叠 Agent/Token 构成，以及将页面截图为圆角 Atmos 卡片的分享与保存。",
          "**AppShot 飞入** — 双 Shift 捕获后，缩略图从源窗口弧线飞入右上角 Appshots 区域，形成完整视觉闭环。",
          "**CG 前台窗口几何** — 当 Accessibility 树为空时，通过原生 CGWindowList 解析 Electron 类与自定义 UI 应用的内容窗口边界。",
          "**Desktop Use 引擎固定版本** — 桌面包随附 `engine-manifest.json`，从应用资源/内置 `atmos` 解析固定版本；已安装引擎落后时在后台强制对齐（首次安装仍由用户触发）。",
          "**Browser Use 操控面** — CLI、crate 后端与 Electron browser-use 控制路径上更完整的页面操作 / ref / xy 能力。",
          "**Canvas 终端 Agent 状态** — Canvas 上的 Agent 终端复用与马赛克窗格相同的关注/状态条，运行中与 need-attention 表现一致。",
          "**GitHub 用户悬停卡片** — 在 GitHub 相关界面查看协作者时展示资料与贡献上下文。",
        ],
        fixes: [
          "**AppShot 窗口裁剪** — 双 Shift 先取宿主全屏 PNG 再裁到聚焦窗口；按进程 ID 匹配宿主列表几何，避免本地化应用名导致整屏截图或动画丢失。",
          "**Desktop Use 宿主下的双 Shift** — 左⇧+右⇧ 注入 Atmos Desktop Use，辅助功能/屏幕录制保持同一产品身份；宿主重启后套接字可重连。",
          "**AppShot 身份与噪音** — 允许捕获 Atmos 自身；成功出图后不再误报「需要权限」；减少嘈杂捕获日志。",
          "**边框闪烁与飞入** — 边界解析成功后恢复动画；更亮的边框闪烁与更快的飞入时长。",
          "**管理中心** — 打开 New Workspace 或 Canvas 时仅该覆盖项保持高亮，下方路由项不再残留选中态。",
        ],
        improvements: [
          "Desktop Use 控制引擎固定至 **0.19.2**，并更新配套与打包。",
          "AppShot 热路径延迟优化，双 Shift 预检日志更清晰。",
          "远程访问设置分组与分区标题打磨。",
          "Agent 岛屿胶囊视觉与 ocean BorderBeam 打磨。",
          "基于 tokscale 的 Token 用量扫描覆盖更多客户端，定价数据更新。",
        ],
      },
      en: {
        features: [
          "**Token Usage overview** — Full-page local session dashboard with Tokens/Cost and Agent/Model tabs, dither charts (heatmap, trend, stacked agents, token mix), agent brand icons, and a share flow that screenshots the page into a rounded Atmos card for social export or save.",
          "**AppShot fly-in** — After dual-shift capture, a thumbnail arcs from the source window into the Appshots chrome for a closed visual loop.",
          "**CG frontmost geometry** — Native CGWindowList helper resolves content-window bounds for Electron-style and custom-UI apps when Accessibility trees are empty.",
          "**Desktop Use engine pin** — Ships `engine-manifest.json` with the Desktop build, resolves pin via app resources / bundled `atmos`, and background force-ensures when an installed engine lags the pin (first-time install stays user-initiated).",
          "**Browser Use control surface** — Richer page-action / ref / xy control paths across CLI, crate backends, and Electron browser-use control.",
          "**Canvas terminal agent status** — Canvas agent terminals reuse the same agent attention/status chrome as mosaic panes so running and need-attention state stay consistent.",
          "**GitHub hover user card** — Profile hover card with server-side contribution context when reviewing people on GitHub surfaces.",
        ],
        fixes: [
          "**AppShot window crop** — Dual-shift uses host-engine full-display PNG then crops to the focused window; match host list geometry by process id so localization no longer forces full-desktop shots or drops animations.",
          "**AppShot dual-shift under Desktop Use host** — Left⇧+Right⇧ injects into Atmos Desktop Use so Accessibility/Screen Recording stay on one product identity; socket reconnects after host restart.",
          "**AppShot identity & noise** — Allow capturing Atmos itself; stop false “Permissions required” after a successful host PNG; drop noisy capture spam.",
          "**Border flash & fly** — Restore animation when bounds resolve; brighter border flash; faster fly-in duration.",
          "**Management Center** — When New Workspace or Canvas is open, only that overlay item stays active so route-backed items do not remain highlighted underneath.",
        ],
        improvements: [
          "Desktop Use control engine pin **0.19.2** with updated fixtures and packaging.",
          "AppShot hot path latency cuts; clearer bounds preflight logging for dual-shift diagnostics.",
          "Remote access settings grouping and section header polish.",
          "Agent island capsule visual polish with ocean BorderBeam.",
          "Tokscale-backed token usage scanning with broader client coverage and fresher pricing data.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.8.7",
    title: {
      zh: "内嵌浏览器 · Desktop Use · 管理中心布局 · GitHub 工作台",
      en: "Browser Use, Desktop Use, Management Center Layout & GitHub Workbench",
    },
    description: {
      zh: "Atmos Desktop 2026.8.7 带来内嵌 Browser Use 与 Desktop Use、可配置的管理中心 Outside/Inside 布局、更完整的 GitHub Issues/Actions/Checks 工作台、Run 终端项目日志，以及更稳的终端与 Agent 关注体验——浏览、操控系统、跟进 PR 与运行输出都可留在桌面壳内完成。",
      en: "Atmos Desktop 2026.8.7 ships embedded Browser Use and Desktop Use, a flexible Management Center layout, deeper GitHub Issues/Actions/Checks workbench, Run terminal project logs, and a steadier terminal and agent attention experience—so you can browse, drive the OS, and stay oriented without leaving the shell.",
    },
    date: "2026-08-07",
    version: "2026.8.7",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.8.7",
    tags: [
      { zh: "Browser Use", en: "Browser Use" },
      { zh: "Desktop Use", en: "Desktop Use" },
      { zh: "管理中心", en: "Management Center" },
      { zh: "GitHub", en: "GitHub" },
    ],
    content: {
      zh: {
        features: [
          "**Browser Use** — 应用内浏览器打开站点，支持多标签、宿主选择、Composer 斜杠命令与 Agent 页面操作；标签支持拖拽排序与溢出滚动。",
          "**Desktop Use** — 设置分组、CLI、AppShot 捕获路径、置顶控制引擎、CDP/AX 阶梯，以及屏幕录制与辅助功能权限就绪流程。",
          "**管理中心布局** — 各入口可在设置 → 布局中选择 Outside / Inside：Outside 在左侧栏顶部全宽，Inside 留在中心网格；看板以普通中心页（`/kanban`）打开。",
          "**GitHub 工作台** — Issues 侧栏与详情、Actions 工作流图与提交详情、PR Checks（合并与 Agent Fix）、可编辑 Assignees/Labels、本地 merge-tree 冲突文件、从 Reviewer 跳到 Files 行评论。",
          "**Run 终端项目日志** — 在桌面壳内流式查看项目运行输出。",
          "**终端标题与 TUI** — 原生 OSC 0/2 标题作为窗格后缀；鼠标模式观察/恢复、比例滚轮、重连与 detached-watch。",
          "**Agent 关注** — 需要关注的通知、粘性 attention latch、空闲/关闭钩子与可配置活动指示；中心标签可显示会话中的 Agent 名称。",
          "中心标签固定、拖拽排序与统一右键菜单；工作区侧栏显示 Agent 与 PR 状态；Changes 支持内联编辑 worktree diff 与实时 git gutter。",
          "Canvas 空白框选打开紧凑添加组件；Onboarding Agent 检测；YOLO 模式与内置 Agent 升级；共享 ColorPicker；更可靠的本地事件队列。",
        ],
        fixes: [
          "**浏览器** — 黑屏 / 多标签挂载 / 主题同步；正式版可再次打开页面 DevTools（应用壳 DevTools 仍禁用）；红绿灯与标签轨边距打磨。",
          "**Desktop Use** — 更清晰的辅助功能授权层；缺少屏幕录制时快速失败；恢复窗口坐标与会话。",
          "**终端** — 重启后恢复 TUI；重连不再堆叠滚动缓冲；减少 Grok 热切换闪烁；挂载失败时提供新建会话路径。",
          "**管理中心** — 设置加载重试避免导航永久隐藏；切换电脑保留未落盘状态；折叠侧栏边缘悬停 peek。",
          "**Run Script / 看板** — 启动滞后时正确解析项目；看板中心设置加载不再死循环。",
          "**GitHub / Composer / 编辑器** — PR Open 徽章大小写、冲突列表与 Reviewer 跳转；`@` 文件搜索与面包屑兄弟加载。",
          "macOS Dock 可见性；减少 Cookie 助手 Keychain 重复提示；配额刷新尊重提供商切换。",
        ],
        improvements: [
          "Outside 管理中心项以干净的图标+名称列表呈现。",
          "桌面设置显示正确的版本通道与应用版本。",
          "Desktop Use 设置重组成可折叠卡片，并完善中英文案。",
          "Appshots 历史与 Agent 活动指示选择器体验打磨。",
          "Electron 桌面发布同步到 Homebrew 与 R2 最新安装包；落地页下载 CTA 指向桌面安装流程。",
        ],
      },
      en: {
        features: [
          "**Browser Use** — Open sites in the in-app browser with multi-tab chrome, host selection, Composer slash command, and agent page-action controls. Morphing tabs support drag reorder and overflow scroll.",
          "**Desktop Use** — Settings group, CLI, AppShot capture path, pinned control engine, CDP/AX ladder, and readiness/permissions for Screen Recording and Accessibility.",
          "**Management Center layout** — Each center entry has Outside / Inside placement under Settings → Layout. Outside items sit full-width at the top of the left sidebar; Inside items stay in the center grid. Kanban opens as a normal center-stage page (`/kanban`).",
          "**GitHub workbench** — Issues sidebar and detail; Actions workflow graph and commit detail; PR Checks with merge controls and Agent Fix; editable assignees/labels; conflict files via local merge-tree; jump from reviewers to Files line comments.",
          "**Run terminal project logs** — Stream and inspect project run output from the desktop shell.",
          "**Terminal titles & TUI** — Native OSC 0/2 titles as pane suffixes; mouse-mode observe/restore, proportional wheel, reattach, and detached-watch for interactive TUIs.",
          "**Agent attention** — Need-attention notifications, sticky attention latches, idle/dismiss hooks, and configurable activity indicators; center-tab titles surface agent names from session metadata.",
          "Center-stage tab pin, drag reorder, and unified context menus; workspace sidebar agent/PR status; inline edit of worktree diffs in Changes with live git gutters.",
          "Canvas empty marquee opens compact add-widget UI; onboarding agent detection; YOLO mode and builtin upgrades; shared ColorPicker; durable local event queue.",
        ],
        fixes: [
          "**Browser** — Black screen / multi-tab attach / theme sync; page DevTools open again in release builds (shell DevTools stay blocked); traffic-light and tab-rail inset polish.",
          "**Desktop Use** — Clearer Accessibility grant overlay; fail fast when Screen Recording is missing; recover window coordinates and sessions.",
          "**Terminal** — TUI sessions restore after restart; no stacked reattach frames in scrollback; reduced Grok warm-switch flash; reconnect loops offer a clear New path.",
          "**Management Center** — Retry settings load so nav is not permanently hidden; keep unsettled state across computer switch; left-sidebar edge-hover peek when collapsed.",
          "**Run Script / Kanban** — Resolve project when bootstrap lags; Kanban center-stage settings load no longer loops.",
          "**GitHub / Composer / editor** — PR Open badge casing, conflict listing, and reviewer jump; `@` file search and breadcrumb siblings without requiring the file tree.",
          "macOS Dock visibility; fewer Keychain re-prompts for cookie helpers; quota usage refresh honors provider switches.",
        ],
        improvements: [
          "Outside Management Center items render as a clean icon+name list.",
          "Desktop Settings shows the correct version channel and app version.",
          "Desktop Use settings regrouped into collapsible cards with en/zh i18n.",
          "Appshots history popover and agent activity indicator picker polish.",
          "Electron desktop releases sync to Homebrew and R2 latest installers; landing download CTA points at the desktop install flow.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.29",
    title: {
      zh: "生产桌面切到 Electron · AppShot 双 Shift · 二进制安全 Diff",
      en: "Production Desktop Moves to Electron, AppShot Dual-Shift & Binary-Safe Diffs",
    },

    description: {
      zh: "Atmos Desktop 2026.7.29 将生产桌面切换到 Electron 壳（产品名仍为 Atmos / `com.atmos.desktop`），并带来内置 Server 运行时、原生 AppShot 双 Shift 截图、二进制安全的 Git Diff 与图片预览、安装包打磨，以及 Skills、终端与刷新链路的可靠性修复。",
      en: "Atmos Desktop 2026.7.29 moves production Desktop to the Electron shell (product identity remains Atmos / `com.atmos.desktop`) and ships bundled Server runtime, native AppShot dual-shift capture, binary-safe git diffs with image previews, packaging polish, and reliability fixes across skills, terminal, and refresh flows.",
    },
    date: "2026-07-28",
    version: "2026.7.29",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-electron-2026.7.29",
    tags: [
      { zh: "Electron 切换", en: "Electron Cutover" },
      { zh: "生产桌面", en: "Production Desktop" },
      { zh: "AppShot", en: "AppShot" },
      { zh: "二进制 Diff", en: "Binary Diffs" },
    ],
    content: {
      zh: {
        features: [
          "**生产桌面引擎切换（Tauri → Electron）** — 正式桌面发布改为 Electron 生产壳（`apps/desktop-electron`），产品身份仍为 `Atmos` / `com.atmos.desktop`；原先 Tauri 桌面路径退出产品发布，后续请安装 `desktop-electron-*` 渠道。",
          "**生产 Atmos 桌面包** — 打包桌面应用内置 Atmos Server 运行时，统一磁盘约定（`~/.atmos/appshots`、`~/.atmos/desktop`、隧道网关与 entry token）。",
          "**原生 AppShot 双 Shift** — 支持双 Shift 触发截图、实时 TCC 权限处理、更准确的前台应用识别，以及更顺滑的捕获体验 / CLI 检测。",
          "**二进制安全文件 Diff** — 将内容分类为 text / binary / too-large，不再通过 Git Diff WebSocket 传输二进制字节，并以宿主 `BinaryDiffCard` 展示预览（含图片前后对比与点击放大）。",
          "**安全 Git Blob 预览** — 新增 `GET /api/system/git-blob`，支持本地与 index blob 预览，并做严格 rev/path 校验与大小上限。",
          "**精简 macOS DMG 布局** — 自定义更干净的安装磁盘镜像布局。",
        ],
        fixes: [
          "**Skills / Wiki YAML 块标量** — 正确解析折叠/字面量 block scalar 描述，多行字段不再显示 `>-` 等指示符。",
          "**终端鼠标悬停** — 修复重连后 TUI 鼠标悬停失效（APP-046）。",
          "**手动 Refresh** — 用户点击 Refresh 时强制重新拉取 files / git / PRs，避免陈旧快照。",
          "**禁用 Skill 图标** — 禁用的 skill agent 图标正确置灰，不再看起来像可点状态。",
          "**Windows 技能打包** — 修复 skill 符号链接打包，并在 symlink-safe 复制后恢复二进制拷贝。",
          "**macOS Gatekeeper 安装提示** — 对封包资源做 ad-hoc codesign，缓解“已损坏”提示。",
          "**二进制 Diff UI** — 左右 Previous/Current 面板、文件列表紧凑二进制图标，以及嵌入 Pierre CodeView 的预览。",
        ],
        improvements: [
          "**产物命名** — 本地包使用干净的 `Atmos.*` 名称；CI 再按版本与架构重命名为多架构 GitHub 资源。",
          "**AppShot 日志** — 减少主进程冗长 debug 噪音。",
          "**隧道与 Cookie 助手** — 改进生产桌面壳中的隧道网关处理与 cookie helper 解析。",
        ],
        others: [
          "发布标签：`desktop-electron-2026.7.29`。",
          "完整对比：https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.7.27-beta.1...desktop-electron-2026.7.29",
        ],
      },
      en: {
        features: [
          "**Production desktop engine cutover (Tauri → Electron)** — Production Desktop now ships from the Electron shell (`apps/desktop-electron`) with product identity `Atmos` / `com.atmos.desktop`. The previous Tauri desktop path is deprecated for product releases; install the `desktop-electron-*` channel going forward.",
          "**Production Atmos desktop package** — Packaged desktop app with bundled Atmos Server runtime and shared on-disk contracts (`~/.atmos/appshots`, `~/.atmos/desktop`, tunnel gateway + entry token).",
          "**Native AppShot dual-shift** — Dual-shift capture with live TCC permission handling, improved frontmost-app detection, and polished capture UX / CLI detection.",
          "**Binary-safe file diffs** — Classify content as text, binary, or too-large; never ship binary bytes over the git-diff WebSocket path; and render host `BinaryDiffCard` previews (including image before/after with click-to-zoom).",
          "**Secure git-blob previews** — `GET /api/system/git-blob` for local and index blobs, with strict rev/path validation and size caps.",
          "**Minimal macOS DMG layout** — Cleaner custom install packaging.",
        ],
        fixes: [
          "**Skills / wiki YAML block scalars** — Parse folded and literal block scalar descriptions so multi-line fields no longer show indicators like `>-`.",
          "**Terminal mouse hover** — Restored TUI mouse hover after reattach (APP-046).",
          "**Manual Refresh** — User Refresh re-fetches files, git status, and PRs instead of serving stale snapshots.",
          "**Disabled skill icons** — Disabled skill agent icons render grayed out instead of looking active.",
          "**Windows skills packaging** — Fixed skill symlink packaging and restored binary copy after symlink-safe skill packaging.",
          "**macOS Gatekeeper install prompts** — Ad-hoc codesign of sealed resources to reduce “damaged” package prompts.",
          "**Binary diff UI** — Left/right Previous/Current panels, compact binary icons in file lists, and previews embedded inside Pierre CodeView items.",
        ],
        improvements: [
          "**Artifact naming** — Local packages use clean `Atmos.*` names; CI renames multi-arch GitHub assets with version and architecture.",
          "**AppShot logging** — Dropped verbose main-process debug noise.",
          "**Tunnel & cookie helper** — Improved tunnel gateway handling and cookie-helper resolution in the production desktop shell.",
        ],
        others: [
          "Release tag: `desktop-electron-2026.7.29`.",
          "Full comparison: https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.7.27-beta.1...desktop-electron-2026.7.29",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.27",
    title: {
      zh: "项目/工作区分组 · 热缓存 · 磁盘分析 · Canvas 与协议芯片",
      en: "Project Groups, Warm Workspace Cache, Disk Analyzer & Protocol Chips",
    },
    description: {
      zh: "Atmos Desktop 2026.7.27 带来项目/工作区分组与多模式看板、热工作区表面缓存、磁盘分析器、浏览器 Cookie 同步、Dynamic Skills 关闭、新手引导向导，以及更强的 Canvas 与 Composer 上下文工作流（含 AI 协议芯片与浏览器元素选区）。",
      en: "Atmos Desktop 2026.7.27 ships Project/Workspace Groups with Kanban boards, warm workspace surface caching, Disk Analyzer, browser cookie sync, Dynamic Skills disable, a first-run onboarding wizard, and a stronger Canvas + composer context workflow — including protocol chips for AI context paste and browser element selections.",
    },
    date: "2026-07-27",
    version: "2026.7.27",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-2026.7.27",
    tags: [
      { zh: "工作区分组", en: "Workspace Groups" },
      { zh: "热缓存", en: "Warm Cache" },
      { zh: "磁盘分析", en: "Disk Analyzer" },
      { zh: "Canvas", en: "Canvas" },
      { zh: "上下文芯片", en: "Context Chips" },
    ],
    content: {
      zh: {
        features: [
          "**本地 Canvas 文档** — 支持自动草稿、文档管理、自动保存，以及用于交互式 Canvas 工具的文档脚本。",
          "**Canvas GitHub 小组件** — 新增 GitHub PR 与 Actions 小组件，并改进 Agent 图示、跟随控件与截图预览。",
          "**中心舞台浏览器** — Desktop 支持中心舞台浏览器标签，以及并发的隔离浏览器窗口。",
          "**工作区笔记摘要** — 新增工作区笔记摘要，并更清晰地区分 Canvas Agent 对话。",
          "**项目 / 工作区分组** — 将项目与工作区组织为顶层分组，支持多模式看板、拖拽排序与 adopt/follow 对话框。",
          "**工作区表面缓存** — 在保持终端与面板存活的同时，在热工作区之间即时切换，并提高热工作区上限。",
          "**磁盘分析器** — 在管理中心浏览磁盘占用，支持 Atmos 范围扫描、树图/旭日图、清理操作与面包屑导航。",
          "**浏览器 Cookie 与站点数据** — 将浏览器 Cookie 同步到应用内浏览器，并从工具栏溢出菜单清除缓存/站点数据。",
          "**Dynamic Skills 关闭** — 可在 Prompt Composer 与终端 AI 输入中临时关闭 Skills，之后仍可恢复。",
          "**新手引导向导** — 首次运行引导流程，包含依赖检查、安装指引与临时 Atmos 终端。",
          "**原生文件夹选择器** — Desktop 导入项目时使用系统文件夹对话框。",
          "**终端 `/spawn`** — 生成复用当前 Agent 上下文的新 Agent 终端。",
          "**Canvas 浮层保活** — 关闭的 Canvas 浮层在一小时内保持温热，重新打开更快。",
          "**统一 AI 上下文协议芯片** — 在 Prompt Composer 中粘贴或插入上下文（含 Preview 的浏览器元素选区）时，以结构化芯片呈现，而非纯文本。",
        ],
        fixes: [
          "**Canvas 文档可靠性** — 修复文档写入、重命名、删除、自动保存、键盘输入作用域与替换文档，保证内容隔离可靠。",
          "**Canvas 中文标签** — 修复近期 Canvas 控件的中文标签，包括复制悬停样式、框选与页面菜单控件。",
          "**工作区与终端细节** — 修复过期工作区笔记更新、重连后终端鼠标跟踪、过长浏览器标签名，以及变换后的文件树上下文菜单。",
          "**分组竞态** — 修复分组创建/删除竞态、成员清理、重排序竞态，以及侧边栏菜单打开/重命名可靠性。",
          "**工作区切换** — 修复工作区切换阻塞、热帧终端预算，以及切换后中心标签页恢复。",
          "**磁盘分析器** — 修复图表过渡、列表下钻面包屑、树图悬停与断连时扫描会话清理；并修复 Windows 桌面运行时身份与已分配大小查询构建。",
          "**浏览器站点数据** — 修复 Cookie 备份/错误传播与 CHIPS 分区检测。",
          "**Skills 项目上下文** — 项目模式 Skills 使用真实项目 GUID，而不再误用工作区 id。",
          "**新手引导** — 修复安装命名空间 i18n、创建工作区更新循环与首次运行门禁校验。",
          "**终端交互** — 修复选区工具栏夹持、分屏子菜单关闭，以及 shell shim 标题状态下的 Run/Stop。",
          "**生产构建与计费** — 生产 Desktop 构建禁用 DevTools；修复 Factory Droid 多窗口计费限制。",
          "**Agent Hook 进度** — 修复空闲后延迟进度，并在面板被杀死时清除进度。",
          "**Preview 遮挡** — 修复原生 Preview webview 遮挡，使浏览器内容在侧边栏 peek 与最大化浏览器布局下正确隐藏。",
        ],
        improvements: [
          "**Canvas 体验** — 改进视口焦点、固定终端定位、GitHub 小组件详情与文档脚本能力处理。",
          "**侧边栏工作区列表** — 增加分页控件，并更清晰地区分浏览器标签分隔。",
          "**热工作区默认** — 热工作区默认上限提升至 8，并缓存会话列表快照，加速头部/侧边栏切换。",
          "**分组侧边栏** — 改进分组 chrome、计数/菜单槽位行为，以及重排与错误状态的可访问性。",
          "**磁盘分析器 UX** — 默认 Atmos 范围扫描、详情清理体验与图表打磨。",
          "**新手引导布局** — 表单与插画在一屏内居中排布。",
          "**关闭确认** — 关闭仍有运行中面板的终端标签页时先确认。",
        ],
        others: [
          "优化端到端报告保留与 GitHub Pages 报告行为。",
          "Agent Hook 配置文件重命名为 `atmos-hooks.json`。",
          "更新 Mole 推荐链接与桌面对话框 capability 接线。",
          "刷新 Landing 功能展示演示与 README 功能呈现。",
        ],
      },
      en: {
        features: [
          "**Local Canvas documents** — Automatic drafts, document management, autosave, and document scripts for interactive Canvas tools.",
          "**Canvas GitHub widgets** — Widgets for GitHub pull requests and Actions, plus improved agent diagrams, follow controls, and screenshot previews.",
          "**Center-stage browser** — Center-stage browser tabs and concurrent isolated browser windows for Desktop.",
          "**Workspace note summaries** — Workspace note summaries and clearer separation between Canvas agent chats.",
          "**Project / Workspace Groups** — Organize projects and workspaces into top-level groups with multi-mode Kanban boards, drag reorder, and adopt/follow dialogs.",
          "**Workspace surface cache** — Switch between warm workspaces instantly while keeping terminals and panes alive, with higher warm-workspace limits.",
          "**Disk Analyzer** — Browse disk usage from the Management Center with Atmos-scoped scans, treemap/sunburst views, cleanup actions, and breadcrumb navigation.",
          "**Browser cookie sync & site data** — Sync browser cookies into the in-app browser and clear cache/site data from a toolbar overflow menu.",
          "**Dynamic Skills disable** — Turn skills off from the prompt composer and terminal AI input without losing them for later restore.",
          "**Onboarding wizard** — Guided first-run flow with dependency checks, install guides, and temporary Atmos terminals for setup.",
          "**Native folder picker** — Use the OS folder dialog when importing projects on Desktop.",
          "**Terminal `/spawn`** — Spawn a new agent terminal that reuses the current agent context.",
          "**Canvas overlay keep-alive** — Keep closed Canvas overlays warm for an hour so reopen feels instant.",
          "**Unified AI context protocol chips** — Paste or insert context in the prompt composer (including browser element selections from Preview) as structured chips instead of raw text.",
        ],
        fixes: [
          "**Canvas document reliability** — Fixed document writes, renames, deletes, autosave, keyboard input scopes, and replacement documents so content remains isolated and reliable.",
          "**Canvas Chinese labels** — Fixed Chinese labels for recent Canvas controls, including copying hovered styles, framing selections, and page-menu controls.",
          "**Workspace & terminal details** — Fixed stale workspace note updates, terminal mouse tracking after reattachment, long browser-tab labels, and transformed file-tree context menus.",
          "**Group races** — Fixed group create/delete races, membership cleanup, reorder races, and sidebar menu open/rename reliability.",
          "**Workspace switching** — Fixed workspace switch blocking, warm-frame terminal budgets, and restore of center tabs after hops.",
          "**Disk Analyzer** — Fixed chart transitions, list drill-in breadcrumbs, treemap hover, and scan-session cleanup on disconnect; fixed Windows desktop runtime identity and allocated-size queries.",
          "**Browser site data** — Fixed cookie backup/error propagation and CHIPS partition detection for site data.",
          "**Skills project context** — Project-mode skills now use the real project GUID instead of a workspace id.",
          "**Onboarding** — Fixed install-namespace i18n, create-workspace update loops, and first-run gate validation.",
          "**Terminal interactions** — Fixed selection toolbar clamping, split-submenu dismissal, and Run/Stop from shell shim title state.",
          "**Production builds & billing** — Disabled DevTools in production Desktop builds; fixed Factory Droid multi-window billing limits.",
          "**Agent-hook progress** — Fixed late progress after idle and cleared progress when a pane is killed.",
          "**Preview occlusion** — Fixed native Preview webview occlusion so browser content stays hidden under sidebar peek and maximized browser layouts.",
        ],
        improvements: [
          "**Canvas experience** — Improved viewport focus, pinned terminal targeting, GitHub widget details, and document-script capability handling.",
          "**Sidebar workspace list** — Pagination controls and clearer browser-tab separators.",
          "**Warm-workspace defaults** — Defaults up to 8 warm workspaces and session-list snapshot caching for faster header/sidebar hops.",
          "**Group sidebar** — Improved chrome, count/menu slot behavior, and a11y for reorder and error states.",
          "**Disk Analyzer UX** — Default Atmos-scoped scans, details cleanup UX, and chart polish.",
          "**Onboarding layout** — Form and art fit one screen as a centered cluster.",
          "**Close confirmation** — Confirm before closing terminal tabs that still have running panes.",
        ],
        others: [
          "Refined end-to-end report retention and GitHub Pages reporting behavior.",
          "Renamed agent-hook config file to `atmos-hooks.json`.",
          "Updated Mole referral link and desktop dialog capability wiring.",
          "Refreshed the landing-page feature showcase demos and README feature presentation.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.16",
    title: {
      zh: "Grok Build 终端 Agent · TanStack Query · GitHub 中心标签页",
      en: "Grok Build Terminal Agent, TanStack Query & GitHub Center Tabs",
    },
    description: {
      zh: "Atmos Desktop 2026.7.16 新增一等公民的 Grok Build 终端支持，并引入 TanStack Query 数据层、GitHub 中心标签页、工作区分组，以及 TypeScript 7 工具链与大量终端/编辑器可靠性修复。",
      en: "Atmos Desktop 2026.7.16 adds first-class Grok Build terminal support and ships the TanStack Query data layer, GitHub center tabs, workspace grouping, TypeScript 7 tooling, and a wave of terminal and editor reliability fixes.",
    },
    date: "2026-07-16",
    version: "2026.7.16",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-2026.7.16",
    tags: [
      { zh: "Grok Build", en: "Grok Build" },
      { zh: "数据层", en: "Data Layer" },
      { zh: "GitHub", en: "GitHub" },
      { zh: "工作区分组", en: "Workspace Grouping" },
    ],
    content: {
      zh: {
        features: [
          "**Grok Build 终端 Agent** — 一等公民支持 Grok Build CLI（`grok`）作为内置终端 Agent，覆盖 Agent 选择、运行配置、自动化、streaming-json 解析（文本 + thinking）以及主题配套图标。",
          "**Grok Build 用量与 Hooks** — Grok Build / SuperGrok 订阅额度显示在 AI 用量中；状态类 Grok hooks 安装到 `~/.grok/hooks/`（尊重 opt-out），在检测到 `grok` 时于 API 启动自动安装；CLI 身份探测可正确解析冲突的 `agent` 标题。",
          "**TanStack Query 数据层** — 核心应用数据获取从 Zustand store 迁移到 TanStack Query，缓存与刷新语义更可预期。覆盖项目与工作区、文件系统、Git 快照、Agent 注册表与自定义 Agent、本地服务、Review 会话、GitHub PR 缓存，以及 CI 运行列表 / 文件 diff 视图。",
          "**GitHub 中心标签页** — PR 详情、CI 检查与文件 diff 改为在中心标签页打开（不再用模态框），并改进标签持久化与交互体验。",
          "**工作区分组** — 侧边栏可按标签与优先级对工作区分组，跨项目作用域行为一致，设置中提供优先级/标签分组的双列开关。",
        ],
        fixes: [
          "**语法高亮缓存** — 修复 FileContents 与 CodeViewItem 之间的缓存 key 冲突，避免渲染出过期的高亮结果。",
          "**工作区分组拖拽** — 修复拖拽过程中分组意外折叠的问题，并加固分组设置在边界场景下的行为。",
          "**多行 Agent 命令启动** — 长命令以单次 bracketed-paste 写入终端；多行 shell 参数使用 ANSI-C 引号，避免截断或误执行。",
          "**Agent Fix 与文件树** — 长 prompt 改为写入工作区文件而非内联嵌入；加固文件树路径回退逻辑。",
          "**刷新图标方向** — 修复 Atmos Computer / 远程访问面板刷新图标旋转方向错误。",
          "**侧边栏设置启动重试** — 加固侧边栏设置 bootstrap 重试逻辑，可在应用启动时的瞬时失败后恢复。",
          "**编辑器 Minimap** — 修复 minimap 随文档滚动而移动的问题，保持固定位置。",
          "**终端焦点** — 隐藏 AI 输入后焦点正确回到终端。",
          "**用量面板页脚** — 修复全局搜索中嵌入式用量面板页脚与可滚动内容重叠。",
          "**Grok 终端身份** — 加固 Grok 相关终端标题匹配（管道符、Windows 路径、平台打包的 `grok-*` 二进制），并在 Grok 会话中禁用不兼容的外部 hooks。",
          "**发布与 Landing 构建** — 修复桌面发布后 R2 同步的 CI 触发；修复 Landing 在 Bun 1.3 / 1.4 lockfile 下的 Vercel 构建，以及 Next.js 内联脚本 hydration 警告。",
        ],
        improvements: [
          "**TypeScript 7 工具链** — 采用双包工具链：原生 `tsc`（TS 7）负责 typecheck，TypeScript 6 继续服务 ESLint。",
          "**WebSocket 优先收敛** — 将重复的 REST 端点收敛为 WebSocket actions，缩小传输面并与 WebSocket-first 规则对齐。",
          "**终端搜索与字体** — 字体缩放时保留终端滚动位置；关闭搜索浮层时隐藏搜索匹配选区。",
          "**Cursor 启动命令** — 内置 Cursor 启动改用 `cursor-agent` 而非裸 `agent` 命令，在同时安装 Grok 时身份更清晰。",
          "**Agent Hooks 状态卡** — 不再展示嘈杂的版本号；Grok 及其他 Agent 的 hooks 安装与标注更清晰。",
        ],
        others: [
          "将 GitHub 详情模态相关文件重构并入中心标签页模块。",
          "补充编辑器工具依赖，为后续编辑器增强做准备。",
        ],
      },
      en: {
        features: [
          "**Grok Build terminal agent** — First-class support for the Grok Build CLI (`grok`) as a built-in terminal agent, including agent select, run configuration, automations, streaming-json parsing (text + thinking), and theme-paired icons.",
          "**Grok Build usage & hooks** — Grok Build / SuperGrok subscription credits appear in AI usage. Status-only Grok hooks install under `~/.grok/hooks/` (opt-out respected), auto-install on API startup when `grok` is detected, and a CLI identity probe correctly resolves contested `agent` titles.",
          "**TanStack Query data layer** — Core application data fetching migrated from Zustand stores to TanStack Query for more predictable caching, refresh semantics, and consistency. Covers project and workspace data, filesystem operations, Git snapshots, agent registry and custom agents, local services, review sessions, GitHub PR cache, and CI run list / file diff views, with query options, hooks, and an event bridge across extended domains.",
          "**GitHub center tabs** — Pull request details, CI checks, and file diffs open in center tabs instead of modal dialogs, with improved tab persistence and UX.",
          "**Workspace grouping** — Workspaces group by label and priority in the sidebar, with consistent behavior across project scopes and two-column settings toggles for priority and label grouping.",
        ],
        fixes: [
          "**Syntax highlighting cache** — Fixed cache key collisions across FileContents and CodeViewItem that caused stale rendered output.",
          "**Workspace grouping drag** — Fixed workspace groups collapsing unexpectedly during drag operations and hardened grouping settings against edge cases.",
          "**Multiline agent launches** — Long commands are delivered as a single bracketed-paste write; multiline shell arguments use ANSI-C quoting.",
          "**Agent-fix & file tree** — Long prompts are stored to a workspace file instead of embedded inline; hardened file-tree path fallbacks.",
          "**Refresh icon direction** — Fixed refresh icon spin direction on Atmos Computer and remote access panels.",
          "**Sidebar settings bootstrap** — Fixed sidebar settings bootstrap retry logic to survive transient failures during app startup.",
          "**Editor minimap** — Fixed the editor minimap so it stays fixed while the document scrolls.",
          "**Terminal focus** — Fixed terminal focus returning to the terminal when AI input is hidden.",
          "**Usage panel footer** — Fixed the usage panel embedded footer overlapping scrollable content in global search.",
          "**Grok terminal identity** — Hardened Grok-related terminal title matching (pipes, Windows paths, platform-packaged `grok-*` binaries) and disabled incompatible foreign hooks for Grok sessions.",
          "**Release & landing builds** — Fixed CI workflow triggering for R2 sync after desktop releases; fixed landing page Vercel builds for Bun 1.3 and 1.4 lockfile formats, and resolved a Next.js inline script hydration warning.",
        ],
        improvements: [
          "**TypeScript 7 toolchain** — Adopted TypeScript 7 with a dual-package toolchain, keeping TypeScript 6 for ESLint while using native `tsc` for typechecking.",
          "**WebSocket-first consolidation** — Consolidated duplicate REST endpoints into WebSocket actions, reducing transport surface area.",
          "**Terminal search & font** — Preserve terminal scroll position on font resize and hide search match selections when the search overlay is dismissed.",
          "**Cursor launch command** — Cursor built-in launches now use `cursor-agent` instead of the bare `agent` command so identity stays unambiguous when Grok is also installed.",
          "**Agent hooks status card** — No longer surfaces noisy version numbers; hooks install and labeling are clearer for Grok and other agents.",
        ],
        others: [
          "Refactored GitHub detail modal files into the center-tab module.",
          "Added editor utility dependencies for upcoming editor enhancements.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.9",
    title: {
      zh: "终端缓存控制 · 侧边栏与头部配置 · AI 选区上下文",
      en: "Terminal Cache Control, Layout Toggles & AI Selection Context",
    },

    description: {
      zh: "Atmos Desktop 2026.7.9 强化终端体验与稳定性：新增终端缓存策略、自定义终端标签名称、AI 选区上下文交互，并全面提升性能与应用内打磨。",
      en: "Atmos Desktop 2026.7.9 strengthens terminal UX and stability with robust terminal caching strategies, custom terminal tab names, instant AI selection context, and broad performance polish.",
    },
    date: "2026-07-09",
    version: "2026.7.9",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-2026.7.9",
    tags: [
      { zh: "终端缓存", en: "Terminal Cache" },
      { zh: "UI 定制", en: "UI Customization" },
      { zh: "工作流", en: "Workflow" },
    ],
    content: {
      zh: {
        features: [
          "**终端缓存策略** — 引入全面的终端缓存机制，支持面板缓存限制、新增专属缓存配置界面，并通过最大终端数限制策略实现更优的资源管理。",
          "**自定义终端标签与面板名称** — 现在可以为终端标签页和面板命名，以便更好地区分工作流。修改名称时上下文菜单将保持非模态交互，带来更顺畅的编辑体验。",
          "**头部与侧边栏功能定制** — 为头部按钮和右侧边栏功能区新增了可见性开关，可以按需隐藏不需要的入口。",
          "**终端 AI 选区上下文** — 在终端中选中文本时，可通过选区弹出层快捷将其加入 AI 上下文。",
          "**终端选择工具栏增强** — 在终端选区悬浮栏新增带自动消失反馈的复制按钮；新增 `Cmd+Shift+G` 快捷键，用于将 AI 输入面板固定在终端。",
          "**Landing 演示视频** — Landing 首页头图已替换为全屏演示视频对话框，更直观展示 Agent 交互。",
          "**目录滚动导航** — Changelog 页面新增了基于滚动驱动的 `ScrollToc` 组件，优化了阅读较长日志时的导航体验。",
        ],
        fixes: [
          "**终端稳定性** — 解决了由缓存驱逐导致的状态错误、HMR 内存泄漏以及 React 协调 Bug，确保在发生缓存淘汰时已有的标签页能被正确保留。",
          "**Review 差异视图** — 修复了在代码差异视图中添加评论时页面发生异常滚动跳转的问题，Tab 标签悬停也会正确显示被截断的文件名。",
          "**终端交互细节** — 修复了将终端选区填入 AI 输入时由于光标位置错误导致芯片排序倒置的问题，以及 Prompt Composer 斜杠命令的解析失效问题。",
          "**Agent 启动流程** — 修复了 TUI Agent 的交互启动命令执行失效问题，以及重连时刷新按钮导致的状态冲突。",
        ],
        improvements: [
          "**并发 WebSocket 消息处理** — API 现已支持并发处理 WebSocket 消息，避免队头阻塞，大幅提升了操作密集型场景下的桌面端响应速度。",
          "**扫描器与引擎性能优化** — 采用并发执行和本地缓存来优化本地服务端口扫描器；为内核引擎中的 `git` 和 `gh` CLI 执行命令增加超时控制以确保资源不会被挂起命令锁死。",
          "**UI 与布局动效打磨** — 将终端发送命令时的扫光动效内嵌至输入框内；重构了 Toast 通知，通知栏操作更加清晰且带有弹出动画；优化了工作区进入时的浮层遮罩性能。",
          "**设置面板与国际化配置** — 改进了设置弹窗，增强了侧边栏和模块区块标题的多语言动态切换能力；全局日期格式化默认采用 UTC，避免由于时区读取失败产生的后备渲染错误。",
        ],
        others: [
          "内容安全策略 (CSP) 现已允许 `blob:` 资源加载。",
          "移除了过时的工作区 Notes 面板以保持工作区整洁；“Atmos Computer”概念重命名为“Remote Access / 远程访问”。",
        ],
      },
      en: {
        features: [
          "**Terminal Caching Strategy** — Implemented a comprehensive terminal caching strategy with panel-based limits, a dedicated settings UI, and max-terminal-count eviction for reliable resource management.",
          "**Custom Terminal Tab & Pane Naming** — You can now assign custom names to terminal tabs and panes. Tab context menus have been rebuilt as non-modal popovers to ensure smooth inline renaming.",
          "**Header & Sidebar Visibility Toggles** — Added per-feature visibility toggles for workspace header buttons and right sidebar tabs to clean up your layout.",
          "**Selection-based AI Context Chips** — When text is selected in the terminal, you can instantly turn it into an AI context chip from the selection toolbar.",
          "**Terminal Toolbar Enhancements** — Added a copy button to the terminal selection toolbar with transient auto-dismiss feedback, and a `Cmd+Shift+G` hotkey to pin the AI input overlay.",
          "**Landing Demo Video** — Replaced the landing page hero image with a full-screen video dialog showing a compressed agent terminal demo.",
          "**Scroll-driven TOC** — Added a scroll-driven `ScrollToc` component to improve table of contents navigation on the changelog page.",
        ],
        fixes: [
          "**Terminal Stability** — Resolved cache eviction bugs, HMR memory leaks, and React reconciliation issues so that previous context tabs are properly preserved during aggressive transitions.",
          "**Review Diff View** — Fixed page jump and scrolling bugs when adding comments in a review diff. Diff view tab tooltips now show full paths on hover.",
          "**Terminal Input Positioning** — Fixed terminal caret position and chip order when inserting selection AI context, and addressed prompt composer slash command parsing failures.",
          "**Agent Launch Flow** — Restored interactive agent launches with TUI follow-up and fixed empty launch states along with header refresh button conflicts.",
        ],
        improvements: [
          "**Concurrent WebSocket Handling** — The core API now handles incoming WebSocket messages concurrently, avoiding head-of-line blocking and speeding up desktop responsiveness during high-volume events.",
          "**Scanner & Engine Optimizations** — Sped up the local services scanner with concurrency and caching support, and added timeout limits for `git` and `gh` CLI executions so hung commands won't lock up backend workers.",
          "**UI & Layout Polish** — Moved the terminal AI send sweep animation inside the input frame, improved toast alerts with outward dismissal animations, and optimized the new workspace overlay entry transitions.",
          "**Settings & i18n Resilience** — Enhanced the Settings modal with dynamically translated sidebars and headers, and configured UTC as the default fallback timezone to prevent hydration mismatches.",
        ],
        others: [
          "Added support for `blob:` resources in the desktop Content Security Policy (CSP).",
          "Removed the obsolete workspace notes surface to clean up the interface, and renamed the 'Atmos Computer' concept to 'Remote Access / 远程访问' in navigation flows.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.3",
    title: {
      zh: "终端侧聊 · Appshots 工作流 · 预览检查增强",
      en: "Terminal Side Chats, Appshots Workflow & Preview Inspection",
    },
    description: {
      zh: "Atmos Desktop 2026.7.3 带来终端侧聊、更丰富的预览检查、更清晰的 Agent hook 上下文、Appshots 工作流打磨，以及桌面运行时可靠性更新。",
      en: "Atmos Desktop 2026.7.3 adds terminal side chats, richer preview inspection, cleaner agent hook context, Appshots workflow polish, and desktop runtime reliability updates.",
    },
    date: "2026-07-03",
    version: "2026.7.3",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-2026.7.3",
    tags: [
      { zh: "终端侧聊", en: "Side Chats" },
      { zh: "Appshots", en: "Appshots" },
      { zh: "预览", en: "Preview" },
      { zh: "Agent Hooks", en: "Agent Hooks" },
    ],
    content: {
      zh: {
        features: [
          "**Tmux 支持的终端侧聊** — 可从终端 AI Input 使用 `/side` 启动一个独立 Agent 对话，并带入受限的终端上下文，而不会把旁支任务发送回原终端。",
          "**侧聊持久化与恢复** — 隐藏的侧聊现在会保留恢复 handle，只要底层 tmux window 还存在，就能从来源终端表面恢复。",
          "**侧聊 Agent 选择器** — 当父终端还没有检测到 Agent 时，侧聊会显示明确的 Agent selector，并复用 welcome composer 的 Agent 选择和运行配置流程。",
          "**预览悬停标签** — Preview overlay/runtime 新增 follow-cursor hover labels，用更轻量的方式识别当前悬停的页面元素。",
          "**带终端上下文的 Agent Hooks** — 版本管理的 Agent hooks 现在能把终端上下文带入 hook 通知和状态导航，包括侧聊终端。",
          "**独立错误页面** — 新增应用级错误和 not-found 状态的专用 breakout pages。",
        ],
        fixes: [
          "**macOS Appshots 焦点回传** — 修复全局快捷键截图完成后主 Atmos 窗口没有重新前置的问题。",
          "**终端 AI Input 交互** — 修复 canvas 和侧聊 modal 中的 Cmd/Ctrl+G、hover-to-focus、`/` 与 `@` popover 键盘选择，以及侧聊 modal resize 行为。",
          "**终端快捷键与焦点** — 修复全局应用快捷键、quick-open surface 和终端网格焦点抢占常用终端输入流程的问题。",
          "**桌面运行时启动配置** — 修复 Desktop browser web runtime launch configuration，确保桌面 shell 刷新并使用预期运行时设置。",
          "**Agent 与运行时显示** — 修复 Cursor 内置 Agent launch 的 interactive yolo mode、Atmos Server 运行时命名、技能 Agent 图标映射和 workspace overview 文本约束。",
        ],
        improvements: [
          "**Appshots 捕获体验** — 捕获 popover 倒计时加入 hover-to-pause、animated badge expansion，并保持未暂停时的紧凑倒计时状态。",
          "**终端侧聊状态处理** — 改进 scoped record merges、scoped status updates、本地 modal 状态保留、split terminal side chat workflow 和 stale side chat registry cleanup。",
          "**侧聊动作与 WebSocket 流程** — 补齐更多 terminal side chat action wiring，并继续打磨终端 UX 和桌面 launcher integration。",
          "**应用交互打磨** — 改进 workspace header controls、workspace/sidebar cards、usage badges、review/chat surfaces 和 prompt composer Appshot paste coverage。",
          "**Atmos Computer 与预览传输** — 改进本地 Atmos Computer 切换、connection hydration、connected computer copy，以及 same-origin/extension-backed preview sessions 的 hover label 支持。",
          "**启动、发布与文档** — 稳定桌面启动和发布检查路径，并刷新当前 app、CLI、功能和 workflow 文档布局。",
        ],
        others: [
          "新增 terminal side chats 和 architecture review work 的 specs 与架构记录。",
          "更新内部 docs-writing/spec-visualization skills，并刷新 landing changelog 内容。",
          "移除 release line 中过时的 review CLI 引用。",
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-2026.7.2...desktop-2026.7.3)",
        ],
      },
      en: {
        features: [
          "**Tmux-backed terminal side chats** — Use `/side` from terminal AI Input to start a separate agent conversation seeded with bounded terminal context, without sending the tangent into the source terminal.",
          "**Side chat persistence and restore handles** — Hidden side chats can be restored from their source terminal surface while the underlying tmux window still exists.",
          "**Side chat Agent selector** — When the parent terminal has not detected an Agent, side chat now shows an explicit Agent selector and reuses the welcome composer Agent selector and run configuration flow.",
          "**Preview hover labels** — Follow-cursor preview hover labels across the preview overlay/runtime make hovered elements easier to identify with a lighter inspection flow.",
          "**Agent hooks with terminal context** — Version-managed agent hooks now carry terminal context into hook notifications and status navigation, including side chat terminals.",
          "**Dedicated breakout error pages** — Added dedicated breakout pages for app-level errors and not-found states.",
        ],
        fixes: [
          "**macOS Appshots focus handoff** — Restored the focus handoff after global shortcut captures so the main Atmos window is brought forward again when a capture completes.",
          "**Terminal AI Input interactions** — Fixed Cmd/Ctrl+G handling, hover-to-focus input behavior, `/` and `@` popover keyboard selection, and side chat modal resizing in canvas and side chat modal surfaces.",
          "**Terminal shortcuts and focus** — Fixed global app shortcuts, quick-open surfaces, and terminal grid focus stealing common terminal input flows.",
          "**Desktop runtime launch configuration** — Fixed Desktop browser web runtime launch configuration so the desktop shell refreshes and uses the expected runtime settings.",
          "**Agent and runtime display** — Fixed Cursor built-in Agent launches, Atmos Server runtime labeling, skill Agent icon mapping, and workspace overview text constraints.",
        ],
        improvements: [
          "**Appshots capture experience** — Smoothed the capture popover countdown with hover-to-pause behavior and animated badge expansion while keeping the compact countdown state tight when it is not paused.",
          "**Terminal side chat state handling** — Improved scoped record merges, scoped status updates, local modal state preservation, split terminal side chat workflow support, and stale side chat registry cleanup.",
          "**Side chat actions and WebSocket flow** — Finished more terminal side chat action wiring through the WebSocket flow and refined the surrounding terminal UX and desktop launcher integration.",
          "**App interaction polish** — Improved workspace header controls, workspace/sidebar cards, usage badges, review/chat surfaces, and prompt composer Appshot paste coverage.",
          "**Atmos Computer and preview transport** — Improved local Atmos Computer switching, connection hydration, connected computer copy, and hover label support for same-origin and extension-backed preview sessions.",
          "**Startup, release checks, and docs** — Stabilized desktop startup and release checks, then refreshed product docs and documentation layout for current app, CLI, feature, and workflow coverage.",
        ],
        others: [
          "Added specs and architecture notes for terminal side chats and architecture review work.",
          "Updated internal docs-writing/spec-visualization skills and refreshed landing changelog content.",
          "Removed an obsolete review CLI reference from the release line.",
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-2026.7.2...desktop-2026.7.3)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.7.2",
    title: {
      zh: "Canvas 工作台 · 预览窗口 · Agent Chat 稳定性",
      en: "Canvas Workspaces, Preview Windows & Agent Chat Stability",
    },
    description: {
      zh: "Atmos Desktop 2026.7.2 更新了 Canvas 工作台、桌面预览与独立窗口、Agent Chat 历史、Git/GitHub 流程，以及本地运行时与发布基础设施。",
      en: "Atmos Desktop 2026.7.2 updates Canvas workspaces, desktop preview and standalone windows, Agent Chat history, Git/GitHub workflows, local runtime distribution, and release infrastructure.",
    },
    date: "2026-07-02",
    version: "2026.7.2",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-2026.7.2",
    tags: [
      { zh: "Canvas", en: "Canvas" },
      { zh: "预览", en: "Preview" },
      { zh: "Agent Chat", en: "Agent Chat" },
      { zh: "工作台", en: "Workbench" },
    ],
    content: {
      zh: {
        features: [
          "**桌面预览与独立窗口** — 新增桌面预览 DevTools、专用预览浏览器窗口、原生预览遮挡处理和独立浏览器标签页状态保留，让预览可以在嵌入视图和独立窗口之间切换。",
          "**Canvas 工作台** — 新增 Canvas workspace surfaces、Canvas widgets、Canvas 内共享 changes UI、更安全的 widget navigation 和更稳定的 widget placement。",
          "**Scoped Changes 与 Git diff** — 新增 scoped changes diff views、branch validation、remote branch qualification、renamed-path diff 处理和 stale commit scope cleanup。",
          "**Agent Chat 独立窗口与历史** — 增强 standalone Agent Chat handoff、全局 ACP chat history、chat history 中的 cwd 展示、紧凑历史 metadata 和 tool output rendering。",
          "**GitHub 与 relay 工作流** — 新增更顺滑的 Atmos Computer relay setup、多值 GitHub trigger filters、GitHub modal 交互改进和 automation limit hardening。",
          "**终端与技能入口** — 新增 terminal agent input shortcut，刷新 settings skills、terminal panels，并加入 text-to-Lottie skill 支持。",
          "**Landing 与验证资产** — 新增 landing i18n、刷新 feature showcase、加入 Atmos intro video，并补上分层 Playwright E2E、smoke suites 和验证 harness。",
        ],
        improvements: [
          "**运行时 locale** — 工作台 i18n 改为跟随 runtime locale，减少 Desktop、Web 和 local runtime 入口之间的不一致。",
          "**预览与 Canvas 性能** — 降低 Canvas browser viewport 延迟，并打磨 preview fullscreen 交互。",
          "**工作台体验** — 改进 canvas、automation、review、editor preview、repository workflow、app shell、connection 和 agent workflow surfaces。",
          "**搜索与设置** — 改进 global search matching、settings highlighting、workspace welcome、shared utilities 和 feature showcase layout。",
          "**本地运行时与 CLI 分发** — 本地运行时发布迁移到 `atmos-land` scope，移除旧的 local runtime npm installer path，并把 CLI update logic 收敛到 runtime-manager。",
          "**安装与更新可靠性** — 强化 CLI updater asset selection、checked release installation、manual-only desktop update GitHub links 和 R2/Homebrew 发布同步。",
          "**CI 与验证速度** — 优化 E2E setup runtime usage、setup mocks、cached web translators、changed-path web CI 和 web lint source scoping。",
        ],
        fixes: [
          "**预览稳定性** — 修复 desktop preview chrome、picker、fullscreen interactions、preview metadata sync、standalone preview windows，以及 overlay/loading 状态下的 native preview 遮挡问题。",
          "**右侧栏与文件操作** — 修复 right-sidebar file reveal 行为、file-tree context menu positioning 和 canvas overlay 下的相关问题。",
          "**GitHub setup 稳定性** — 修复 locale-free GitHub setup return URL、setup completion、installation-token parsing、stale installation selection、callback authorization fallback、trigger setup refresh 和 hosted access key display。",
          "**Git 与 changes scope** — 修复 shallow fetch targets、renamed-path diffs、stale commit scope data、missing scope cleanup 和 workspace branch validation。",
          "**Agent Chat 与 ACP** — 修复 agent chat review feedback、follow-up review feedback、session persistence、ACP chat panel history UX 和 terminal history metadata。",
          "**项目导入与启动** — 修复 empty imported projects visibility、mobile project import visibility 和 desktop startup error routing。",
          "**CLI 更新链路** — 修复 CLI updater asset selection、invalid CLI install result、checked CLI release install 和 runtime-manager CLI update parsing。",
          "**CI/E2E 回归** — 修复 Rust CI、Linux/diagnostics/token-usage clippy、infra migration test、Bun setup、web lint/typecheck、E2E startup/readiness、static export root、API prebuild/startup、missing client session 和 smoke assertions。",
        ],
        others: [
          "本条目覆盖上一条稳定版到 2026.7.2 之间的完整变更范围，共 134 个 non-merge commit。",
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v2.0.0...desktop-2026.7.2)",
        ],
      },
      en: {
        features: [
          "**Desktop preview and standalone windows** — Added desktop preview DevTools, a dedicated preview browser window, native preview occlusion handling, and standalone browser tab state preservation.",
          "**Canvas workspaces** — Added Canvas workspace surfaces, Canvas widgets, shared changes UI inside Canvas, safer widget navigation, and more stable widget placement.",
          "**Scoped Changes and Git diffs** — Added scoped changes diff views, branch validation, remote branch qualification, renamed-path diff handling, and stale commit-scope cleanup.",
          "**Agent Chat windows and history** — Improved standalone Agent Chat handoff, global ACP chat history, cwd visibility in chat history, compact history metadata, and tool output rendering.",
          "**GitHub and relay workflows** — Added a smoother Atmos Computer relay setup, multi-value GitHub trigger filters, GitHub modal interaction improvements, and automation-limit hardening.",
          "**Terminal and skill entry points** — Added a terminal agent input shortcut, refreshed settings skills and terminal panels, and added text-to-Lottie skill support.",
          "**Landing and verification assets** — Added landing i18n, refreshed the feature showcase, added an Atmos intro video, and expanded layered Playwright E2E, smoke suites, and verification harnesses.",
        ],
        improvements: [
          "**Runtime locale** — The workbench i18n flow now follows runtime locale configuration, reducing mismatches across Desktop, Web, and local runtime entry points.",
          "**Preview and Canvas performance** — Reduced Canvas browser viewport lag and refined preview fullscreen interactions.",
          "**Workbench experience** — Improved canvas, automation, review, editor preview, repository workflow, app shell, connection, and agent workflow surfaces.",
          "**Search and settings** — Improved global search matching, settings highlighting, workspace welcome content, shared utilities, and feature showcase layout.",
          "**Local runtime and CLI distribution** — Moved local runtime publishing under the `atmos-land` scope, removed the older local runtime npm installer path, and moved CLI update logic into runtime-manager.",
          "**Install and update reliability** — Hardened CLI updater asset selection, checked release installation, manual-only desktop update GitHub links, and R2/Homebrew release sync.",
          "**CI and validation speed** — Optimized E2E setup runtime usage, setup mocks, cached web translators, changed-path web CI, and web lint source scoping.",
        ],
        fixes: [
          "**Preview stability** — Fixed desktop preview chrome, picker behavior, fullscreen interactions, preview metadata sync, standalone preview windows, and native preview occlusion while overlays or loading states are active.",
          "**Right sidebar and file actions** — Fixed right-sidebar file reveal behavior, file-tree context menu positioning, and related canvas overlay issues.",
          "**GitHub setup stability** — Fixed locale-free GitHub setup return URLs, setup completion, installation-token parsing, stale installation selection, callback authorization fallback, trigger setup refresh, and hosted access-key display.",
          "**Git and changes scope** — Fixed shallow fetch targets, renamed-path diffs, stale commit scope data, missing scope cleanup, and workspace branch validation.",
          "**Agent Chat and ACP** — Fixed agent chat review feedback, follow-up review feedback, session persistence, ACP chat panel history UX, and terminal history metadata.",
          "**Project import and startup** — Fixed empty imported project visibility, mobile project import visibility, and desktop startup error routing.",
          "**CLI update path** — Fixed CLI updater asset selection, invalid CLI install results, checked CLI release installation, and runtime-manager CLI update parsing.",
          "**CI/E2E regressions** — Fixed Rust CI, Linux/diagnostics/token-usage clippy, infra migration tests, Bun setup, web lint/typecheck, E2E startup/readiness, static export roots, API prebuild/startup, missing client sessions, and smoke assertions.",
        ],
        others: [
          "This entry covers the full change range from the previous stable release to 2026.7.2, spanning 134 non-merge commits.",
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v2.0.0...desktop-2026.7.2)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.6.23",
    title: {
      zh: "Kanban 工作区 · Code Review · 远程连接 · 自动化 · 独立 CLI",
      en: "Kanban Workspaces, Code Review, Remote Access, Automations & Standalone CLI",
    },
    description: {
      zh: "Atmos Desktop 2026.6.23 带来可拖拽 Kanban 与 GitHub Issue 导入、支持内联评论与 revision 线程的 Code Review、Atmos Computer / Hosted Web 远程连接，以及本地模型运行时、Canvas/Appshots、自动化和移动端 MVP；同时 CLI 与 Local Web Runtime 解耦为独立安装和更新路径。",
      en: "Atmos Desktop 2026.6.23 ships drag-and-drop Kanban and GitHub Issue import, Code Review with inline comments and revision threads, Atmos Computer and Hosted Web remote access, plus local model runtime, Canvas/Appshots, automations, and the mobile MVP. CLI and Local Web Runtime are also decoupled into standalone install and update paths.",
    },
    date: "2026-06-23",
    version: "2026.6.23",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v2.0.0",
    tags: [
      { zh: "工作区", en: "Workspace" },
      { zh: "远程运行时", en: "Remote Runtime" },
      { zh: "自动化", en: "Automations" },
      { zh: "CLI", en: "CLI" },
    ],
    content: {
      zh: {
        features: [
          "**Workspace Kanban 与创建流程** — 新增可拖拽 Kanban、GitHub Issue 导入、工作区创建向导、分组/置顶侧边栏，以及更完整的 issue/PR 关联流程，让项目管理直接进入 Atmos 工作区。",
          "**Code Review 全面升级** — Review 支持 diff header/gutter 内联评论、跨 revision 继承的讨论线程、独立 Review 侧栏、revision 快照、终端修复 runner 和更清晰的 diff 树视图。",
          "**Atmos Computer 与 Hosted Web** — 新增 relay 驱动的远程电脑连接、Cloudflare Pages 托管 Web 入口、本地/远程 Atmos Server 连接流程，以及更稳定的 relay keepalive 和重连体验。",
          "**本地模型运行时与更多 Agent** — 引入托管的本地 llama 运行时、自定义 Hugging Face GGUF 导入、统一 `context_window` 截断策略，并扩展 Cursor、Gemini CLI、Factory Droid、Kiro、Devin、Windsurf 等 Agent 支持。",
          "**Canvas、Appshots 与移动端 MVP** — Canvas Agent 获得活动流、布局命令和更稳定的 tldraw v5 基础；Appshots 打通桌面截图到 Web 历史；首个 Expo 移动端 MVP 支持通过 relay 访问工作区终端。",
          "**本地自动化与 GitHub Issue Automation** — 新增本地自动化运行面板、计划/手动运行、终端 Agent 执行、运行产物、桌面/Web 通知，以及基于 GitHub issue label 的自动化评估与执行流程。",
        ],
        improvements: [
          "**独立 CLI 与 Local Web Runtime 分发** — Desktop、Local Web Runtime 和直接 CLI 安装统一收敛到 `~/.atmos/bin/atmos`，并通过 R2 release manifest 获取最新兼容 CLI，减少对 GitHub API 的依赖。",
          "**终端与连接可靠性** — Run terminal tabs 通过 tmux 持久化并切换到 control mode；终端 WebSocket URL 现在跟随 runtime config，跨 Desktop、Hosted Web 和本地 API 模式更稳定。",
          "**首屏与 Hosted Web 体验** — 启动时预取 bootstrap、WebSocket、project/workspace 数据；欢迎页和侧边栏加入 skeleton loading，Hosted Web 的 onboarding 与连接恢复也更稳。",
          "**导航与信息架构打磨** — 新增分组 center-stage tabs、全局搜索入口、AI Usage footer carousel、右侧栏/文件树布局设置、设置页入口扩展和更清晰的管理中心。",
        ],
        fixes: [
          "**工作区与 Review 稳定性** — 修复 workspace setup 可能因 PTY EOF 缺失而挂起的问题，区分 PR/Issue setup 路径，并修复 Review、metadata、label source 和 workspace 导航相关回归。",
          "**终端输入与重连问题** — 修复 Tauri paste、Shift+Enter、图片剪贴板、scrollback resync、隐藏关闭按钮和 reconnect 后 agent status 识别等终端问题。",
          "**Canvas 与预览稳定性** — 修复 canvas 点击后视口空白、camera/zoom 异常、preview selection、fullscreen layering 和本地服务 loopback URL 相关问题。",
          "**更新与本地服务探测** — CLI 更新改用 R2 manifest 并选择兼容平台资产；IPv6 本地服务探测 URL 正确加括号；Hosted/local 检测和 retry 布局也更可靠。",
        ],
        others: [
          "本条目覆盖 2026.4.6 之后进入主线的主要桌面能力更新。",
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v1.0.0...desktop-v2.0.0)",
        ],
      },
      en: {
        features: [
          "**Workspace Kanban & creation flow** — Added drag-and-drop Kanban, GitHub Issue import, the workspace creation wizard, grouped and pinned sidebars, and fuller issue/PR linking directly inside Atmos workspaces.",
          "**Code Review overhaul** — Review now supports inline comments in diff headers and gutters, threaded conversations inherited across revisions, a dedicated Review sidebar, revision snapshots, a terminal fix runner, and clearer diff tree navigation.",
          "**Atmos Computer & Hosted Web** — Added relay-powered remote computer access, a Cloudflare Pages hosted web entry point, local/remote Atmos Server connection flows, and more reliable relay keepalive and reconnect behavior.",
          "**Local model runtime & more agents** — Introduced the managed local llama runtime, custom Hugging Face GGUF imports, a unified `context_window` truncation strategy, and expanded support for Cursor, Gemini CLI, Factory Droid, Kiro, Devin, and Windsurf.",
          "**Canvas, Appshots & mobile MVP** — Canvas Agent gained activity feeds, layout commands, and a more stable tldraw v5 foundation; Appshots connects desktop captures to web history; the first Expo mobile MVP can reach workspace terminals through the relay.",
          "**Local automations & GitHub Issue Automation** — Added local automation surfaces, scheduled and manual runs, terminal-agent execution, run artifacts, desktop/web notifications, and GitHub issue label based judging and execution.",
        ],
        improvements: [
          "**Standalone CLI & Local Web Runtime distribution** — Desktop, Local Web Runtime, and direct CLI installs now converge on `~/.atmos/bin/atmos`, with R2 release manifests used to resolve the latest compatible CLI and reduce dependence on GitHub API availability.",
          "**Terminal and connection reliability** — Run terminal tabs persist through tmux and use control mode; terminal WebSocket URLs now follow runtime config for steadier Desktop, Hosted Web, and local API connections.",
          "**First-screen and Hosted Web experience** — Startup prefetches bootstrap, WebSocket, project, and workspace data while the splash screen is visible; the welcome surface and sidebar now show skeleton loading, and Hosted Web onboarding/recovery is less fragile.",
          "**Navigation and information architecture polish** — Added grouped center-stage tabs, broader global search, the AI Usage footer carousel, right-sidebar/file-tree layout settings, expanded settings entries, and a clearer management center.",
        ],
        fixes: [
          "**Workspace and Review stability** — Fixed workspace setup hangs caused by missing PTY EOF, clarified PR vs Issue setup paths, and addressed Review, metadata, label-source, and workspace navigation regressions.",
          "**Terminal input and reconnect issues** — Fixed Tauri paste, Shift+Enter, clipboard image handling, scrollback resync, hidden close buttons, and agent status identification after reconnect.",
          "**Canvas and preview stability** — Fixed canvas viewport blanking after clicks, camera/zoom recovery, preview selection, fullscreen layering, and local-service loopback URL handling.",
          "**Updates and local service probing** — CLI updates now use the R2 manifest and choose compatible platform assets; IPv6 local-service probe URLs are bracketed correctly; hosted/local detection and retry layout are more reliable.",
        ],
        others: [
          "This entry covers the major desktop capabilities that landed after 2026.4.6.",
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v1.0.0...desktop-v2.0.0)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.4.6",
    title: {
      zh: "首个正式大版本：隧道连接器 · Agent 实时同步 · 文件树 Git 状态",
      en: "Tunnel Connector, Real-Time Agent Sync & Live Git File Tree",
    },
    description: {
      zh: "Atmos 2026.4.6 是首个正式大版本。本次发布带来了桌面隧道连接器、全 UI 实时 Agent 状态同步、带 Git 状态的实时文件树、顶栏分支同步显示，以及大量稳定性和交互打磨。",
      en: "Atmos 2026.4.6 is our first major release. It brings Tunnel Connector to your desktop, real-time agent state tracking across the entire UI, a live file tree with Git status, branch sync visibility in the top bar, and a range of reliability and polish improvements.",
    },
    date: "2026-04-06",
    version: "2026.4.6",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v1.0.0",
    image: "/changelog/v1.0.0_img.png",
    tags: [
      { zh: "隧道连接器", en: "Tunnel Connector" },
      { zh: "Agent", en: "Agent" },
      { zh: "文件树", en: "File Tree" },
      { zh: "Git", en: "Git" },
    ],
    content: {
      zh: {
        features: [
          "**隧道连接器** — 通过 Tailscale、Cloudflare Tunnel 或 ngrok 从任意位置连接你的 Atmos 桌面端，支持互联网访问和局域网可信 API。([#67](https://github.com/AruNi-01/atmos/pull/67)，关闭 [#26](https://github.com/AruNi-01/atmos/issues/26))",
          "**Agent Hooks 与实时状态同步** — Claude Code、Codex、OpenCode 的 Agent 生命周期事件（运行中、空闲、等待权限、完成）现在通过 hooks 实时同步到侧边栏、底栏和终端标签页。Agent 等待权限时会显示动态铃铛图标。([#63](https://github.com/AruNi-01/atmos/pull/63)，关闭 [#24](https://github.com/AruNi-01/atmos/issues/24)、[#25](https://github.com/AruNi-01/atmos/issues/25))",
          "**实时文件树与 Git 状态** — 文件树实时更新，并展示每个文件的 Git 状态标识（已修改、已新增、已删除），无需离开编辑器即可掌握改动全貌。",
          "**顶栏分支同步状态** — 顶栏实时显示当前分支是否领先、落后或与远程同步，随时掌握 Git 状态。([#66](https://github.com/AruNi-01/atmos/pull/66))",
          "**技能面板全面改版** — 技能面板与设置弹窗采用全新布局，支持列表与详情视图的平滑切换动画、自定义 Agent SVG 图标及新增的 SkillAgentBadge 组件。([#67](https://github.com/AruNi-01/atmos/pull/67))",
        ],
        fixes: [
          "**PTY 泄漏修复** — 修复页面刷新时终端 PTY 会话未正确释放的问题，现在使用稳定分组名称防止跨刷新积累。([#68](https://github.com/AruNi-01/atmos/pull/68)，关闭 [#64](https://github.com/AruNi-01/atmos/issues/64))",
          "**Agent 权限响应延迟与卡死** — 修复用户授权后 Claude Code 仍显示卡住的问题，权限回复处理更可靠，Agent 能及时恢复运行。",
          "**隧道连接器 HTTPS 隧道连通性** — 修复 HTTPS 隧道连接问题，并新增 session 续期，在网络条件不佳时保持隧道连接器会话存活。",
          "**阻塞异步执行器与硬编码 Sidecar 端口** — 修复 sidecar 阻塞异步执行器的问题，并移除导致部分环境无法启动的硬编码端口。",
          "**Agent 对话面板透明度** — 恢复因重构误删的 Agent 对话面板透明度控制。",
          "**旋转图标对齐** — 修复用量和计时 UI 中旋转图标错位的问题。([#38](https://github.com/AruNi-01/atmos/issues/38))",
          "**桌面端终端拖放** — 修复桌面端终端面板的拖放行为异常。",
          "**终端标签页 Hydration** — 修复桌面端启动时终端标签页 hydration 失败的问题。",
        ],
        improvements: [
          "**空闲会话徽章** — 在侧边栏悬停空闲 Agent 会话时，会以滑入动画展示 CLEAR 操作，无需跳转页面即可快速清理已完成的会话。",
          "**Agent 状态指示器尺寸** — 侧边栏和终端标签页中的紧凑 Agent 状态指示器适当放大，在小尺寸下更易辨识。",
          "**桌面端应用图标刷新** — 更新桌面端应用图标，在 macOS 上呈现更精致的外观。",
          "**Landing Changelog 页面** — Landing 站点正式上线 Changelog 页面及共享 CTA 组件。([#69](https://github.com/AruNi-01/atmos/pull/69))",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.6...desktop-v1.0.0)",
        ],
      },
      en: {
        features: [
          "**Tunnel Connector** — Connect to your Atmos desktop from anywhere using Tailscale, Cloudflare Tunnel, or ngrok. Enable the built-in web service and share access over the internet or your local network, with opt-in LAN trust for the API. ([#67](https://github.com/AruNi-01/atmos/pull/67), closes [#26](https://github.com/AruNi-01/atmos/issues/26))",
          "**Agent Hooks & Real-Time State Sync** — Agent lifecycle events (running, idle, waiting for permission, complete) now flow through hooks for Claude Code, Codex, and OpenCode, keeping the sidebar, footer, and terminal tabs in sync in real time. An animated bell icon appears when an agent is waiting for your permission. ([#63](https://github.com/AruNi-01/atmos/pull/63), closes [#24](https://github.com/AruNi-01/atmos/issues/24), [#25](https://github.com/AruNi-01/atmos/issues/25))",
          "**Live File Tree with Git Status** — The file tree updates in real time and shows live Git status indicators so you can see which files have been modified, added, or deleted without leaving the editor pane.",
          "**Branch Sync Status in Top Bar** — The top bar now shows whether your current branch is ahead, behind, or in sync with its remote, giving you a quick read on your Git state at all times. ([#66](https://github.com/AruNi-01/atmos/pull/66))",
          "**Skills UI Overhaul** — The skills panel and settings modal have been redesigned with a refreshed layout, smooth view transitions between list and detail views, custom agent SVG icons, and a new SkillAgentBadge component. ([#67](https://github.com/AruNi-01/atmos/pull/67))",
        ],
        fixes: [
          "**PTY Leak on Page Refresh** — Fixed a leak where terminal PTY sessions were not properly released on page refresh. Sessions now use stable grouped names to prevent accumulation across reloads. ([#68](https://github.com/AruNi-01/atmos/pull/68), closes [#64](https://github.com/AruNi-01/atmos/issues/64))",
          "**Agent Permission Latency & Stuck State** — Resolved a bug where Claude Code would appear stuck after the user granted a permission prompt. Permission reply handling is now more reliable and the agent resumes promptly.",
          "**Tunnel Connector HTTPS Tunnel Connectivity** — Fixed connectivity issues with HTTPS tunnels and added session renewal to keep Tunnel Connector sessions alive under adverse network conditions.",
          "**Blocking Async Executor & Hardcoded Sidecar Port** — Fixed a case where the sidecar was blocking the async executor and removed a hardcoded port that prevented the sidecar from starting in some environments.",
          "**Agent Chat Panel Opacity** — Restored opacity control for the agent chat panel that was inadvertently removed in a prior refactor.",
          "**Spinning Icon Alignment** — Corrected misaligned spinner icons in the usage and timer UI. ([#38](https://github.com/AruNi-01/atmos/issues/38))",
          "**Desktop Terminal Pane Drag and Drop** — Fixed drag-and-drop behavior in the desktop terminal pane.",
          "**Terminal Tab Hydration** — Fixed an issue where terminal tabs would fail to hydrate correctly on desktop app startup.",
        ],
        improvements: [
          "**Idle Session Badge** — Hovering over an idle agent session in the sidebar now reveals a CLEAR action with a slide animation, making it easier to dismiss finished sessions without navigating away.",
          "**Agent State Indicator Sizing** — The compact agent state indicator in the sidebar and terminal tab is now slightly larger for better visibility at a glance.",
          "**Desktop App Icons Refresh** — Updated desktop app icons for a more polished look on macOS.",
          "**Landing Changelog Page** — A changelog page and shared CTA components are now live on the Atmos landing site. ([#69](https://github.com/AruNi-01/atmos/pull/69))",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.6...desktop-v1.0.0)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.26",
    title: {
      zh: "Landing 页面打磨与预览检查器",
      en: "Landing Polish & Preview Inspector",
    },
    description: {
      zh: "发布 `2026.3.26`，主要带来 landing 页面细节打磨，以及新的跨域预览元素检查能力。",
      en: "Release `2026.3.26` focuses on landing page polish plus a new cross-origin preview element inspector.",
    },
    date: "2026-03-26",
    version: "2026.3.26",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.6",
    tags: [
      { zh: "Landing", en: "Landing" },
      { zh: "预览", en: "Preview" },
    ],
    content: {
      zh: {
        features: [
          "优化 landing 页面组件，并新增 latest changes 区块。[#58](https://github.com/AruNi-01/atmos/pull/58)",
          "新增跨域预览元素检查器。[#59](https://github.com/AruNi-01/atmos/pull/59)",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.5...desktop-v0.2.6)",
        ],
      },
      en: {
        features: [
          "Refined landing page components and added a latest changes section. [#58](https://github.com/AruNi-01/atmos/pull/58)",
          "Added a cross-origin preview element inspector. [#59](https://github.com/AruNi-01/atmos/pull/59)",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.5...desktop-v0.2.6)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.22",
    title: {
      zh: "更顺滑的工作区删除体验",
      en: "Smoother Workspace Deletion",
    },
    description: {
      zh: "发布 `2026.3.22`，把工作区删除改成非阻塞流程，并加入进度 toast。",
      en: "Release `2026.3.22` makes workspace deletion non-blocking and adds progress toasts.",
    },
    date: "2026-03-22",
    version: "2026.3.22",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.5",
    tags: [
      { zh: "工作区", en: "Workspace" },
      { zh: "反馈", en: "Feedback" },
    ],
    content: {
      zh: {
        fixes: [
          "工作区删除现在采用非阻塞流程，并在过程中显示进度 toast。[#57](https://github.com/AruNi-01/atmos/pull/57)",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.4...desktop-v0.2.5)",
        ],
      },
      en: {
        fixes: [
          "Workspace deletion is now non-blocking and shows progress toasts while it runs. [#57](https://github.com/AruNi-01/atmos/pull/57)",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.4...desktop-v0.2.5)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.21",
    title: {
      zh: "预览体验与桌面工作区行为优化",
      en: "Preview UX & Workspace Behavior",
    },
    description: {
      zh: "发布 `2026.3.21`，重点改善预览交互体验，以及桌面端工作区相关行为。",
      en: "Release `2026.3.21` improves preview UX and desktop workspace behavior.",
    },
    date: "2026-03-21",
    version: "2026.3.21",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.4",
    tags: [
      { zh: "预览", en: "Preview" },
      { zh: "桌面端", en: "Desktop" },
    ],
    content: {
      zh: {
        improvements: [
          "改善预览体验，并优化桌面端工作区行为。[#56](https://github.com/AruNi-01/atmos/pull/56)",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.3...desktop-v0.2.4)",
        ],
      },
      en: {
        improvements: [
          "Improved preview UX and desktop workspace behavior. [#56](https://github.com/AruNi-01/atmos/pull/56)",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.3...desktop-v0.2.4)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.20",
    title: {
      zh: "终端链接与更新体验升级",
      en: "Terminal Links & Update Flow",
    },
    description: {
      zh: "发布 `2026.3.20`，新增终端链接打开偏好、编辑器跳转和文件树高亮，同时继续打磨更新检查与终端链接体验。",
      en: "Release `2026.3.20` adds terminal link preferences, editor jump-to-line, file-tree reveal, and continued polish for update checks and link handling.",
    },
    date: "2026-03-20",
    version: "2026.3.20",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.3",
    tags: [
      { zh: "终端", en: "Terminal" },
      { zh: "更新", en: "Updates" },
    ],
    content: {
      zh: {
        features: [
          "新增终端链接打开偏好，可选择使用 Atmos、Finder 或特定应用打开，并支持 quick-open 应用选项。",
          "编辑器支持跳转到指定行和列。",
          "文件树支持自动定位并短暂高亮目标文件。",
        ],
        improvements: [
          "更新检查改用 toast 展示发布说明、安装进度和重启提示。",
          "改进终端链接识别与项目相对路径解析。",
          "细化 macOS 窗口红绿灯按钮的位置。",
        ],
        fixes: [
          "修复桌面端发布与更新流程，并改进终端链接处理。[#55](https://github.com/AruNi-01/atmos/pull/55)",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.2...desktop-v0.2.3)",
        ],
      },
      en: {
        features: [
          "Terminal link opening preferences now let you choose Atmos, Finder, or a specific app, with quick-open app options.",
          "Jump to a specific line and column in the editor.",
          "Auto-reveal and transient highlight of files in the file tree.",
        ],
        improvements: [
          "Update checks now use toasts that show release notes, install progress, and restart messaging.",
          "Improved terminal link detection and project-relative path resolution.",
          "Refined macOS window traffic-light positioning.",
        ],
        fixes: [
          "Fixed the desktop release/update flow and improved terminal link handling. [#55](https://github.com/AruNi-01/atmos/pull/55)",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.2...desktop-v0.2.3)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.19",
    title: {
      zh: "终端搜索与设置面板刷新",
      en: "Terminal Search & Settings Refresh",
    },
    description: {
      zh: "发布 `2026.3.19`，围绕终端搜索、图片支持、设置面板和启动体验做了一轮集中更新。",
      en: "Release `2026.3.19` bundles terminal search, image support, settings refresh, and splashscreen polish.",
    },
    date: "2026-03-19",
    version: "2026.3.19",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.2",
    tags: [
      { zh: "终端", en: "Terminal" },
      { zh: "设置", en: "Settings" },
    ],
    content: {
      zh: {
        features: [
          "新增终端内搜索界面，以及 web terminal 的图片 addon 支持。[#49](https://github.com/AruNi-01/atmos/pull/49)",
        ],
        improvements: [
          "升级 Next.js 依赖，并刷新设置面板体验。[#48](https://github.com/AruNi-01/atmos/pull/48)",
        ],
        fixes: [
          "修复 ACP 聊天折叠行为，并统一桌面端 splashscreen 主题表现。[#50](https://github.com/AruNi-01/atmos/pull/50)",
        ],
        others: [
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.1...desktop-v0.2.2)",
        ],
      },
      en: {
        features: [
          "Added in-terminal search UI and image addon support for web terminals. [#49](https://github.com/AruNi-01/atmos/pull/49)",
        ],
        improvements: [
          "Upgraded Next.js dependencies and refreshed the settings modal. [#48](https://github.com/AruNi-01/atmos/pull/48)",
        ],
        fixes: [
          "Fixed ACP chat collapse behavior and aligned desktop splashscreen theming. [#50](https://github.com/AruNi-01/atmos/pull/50)",
        ],
        others: [
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.1...desktop-v0.2.2)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.18-updates",
    title: {
      zh: "自动更新正式上线",
      en: "Automatic Updates Arrive",
    },
    description: {
      zh: "发布 `2026.3.18`，带来应用内更新、设置面板和 Homebrew tap，同时补齐桌面端发布基础设施。",
      en: "Release `2026.3.18` introduces in-app updates, a settings modal, Homebrew distribution, and the supporting release infrastructure.",
    },
    date: "2026-03-18",
    version: "2026.3.18-2",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.1",
    tags: [
      { zh: "更新", en: "Updates" },
      { zh: "发布", en: "Release" },
    ],
    content: {
      zh: {
        features: [
          "新增应用内更新器，Atmos Desktop 会自动检查新版本，并在设置面板中显示更新通知。",
          "新增设置面板，用于管理应用偏好和更新配置。",
          "新增 Homebrew tap 支持，macOS 用户可通过 `brew` 安装和升级。",
        ],
        fixes: [
          "修复 `streamdown` 升级到 2.5.0 后，`@streamdown/code` 的 `HighlightOptions.themes` 类型不兼容问题。",
          "修复 reasoning 组件里 `CollapsibleContent` 向 `<Streamdown>` 透传无效 props 导致的 `dir` 类型构建错误。",
        ],
        others: [
          "新增桌面端发布 CI 工作流，支持 macOS arm64/x86_64、Linux 和 Windows 多平台构建。",
          "新增 Homebrew tap 自动同步工作流，在每次桌面端发布后自动触发。",
          "改进构建脚本和桌面端 capability 配置。",
          "[完整变更对比](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.0...desktop-v0.2.1)",
        ],
      },
      en: {
        features: [
          "Added an in-app updater so Atmos Desktop checks for new versions automatically and shows an update notification in the Settings modal.",
          "Added a new settings modal for managing app preferences and update configuration.",
          "Added Homebrew tap support so macOS users can install and upgrade via `brew`.",
        ],
        fixes: [
          "Fixed the `HighlightOptions.themes` type mismatch in `@streamdown/code` after upgrading `streamdown` to 2.5.0.",
          "Fixed invalid props spread from `CollapsibleContent` into `<Streamdown>` in the reasoning component, which caused a build-time `dir` type error.",
        ],
        others: [
          "Added desktop release CI with multi-platform builds for macOS arm64/x86_64, Linux, and Windows.",
          "Added a Homebrew tap auto-sync workflow triggered on each desktop release.",
          "Improved build scripts and desktop capability configuration.",
          "[Full changelog comparison](https://github.com/AruNi-01/atmos/compare/desktop-v0.2.0...desktop-v0.2.1)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.18-terminal",
    title: {
      zh: "桌面终端体验大升级",
      en: "Desktop Terminal Overhaul",
    },
    description: {
      zh: "发布 `2026.3.18`，重点升级桌面终端滚动与性能体验，同时加入 AI token 成本估算和 Cursor 会话同步。",
      en: "Release `2026.3.18` overhauls desktop terminal behavior and adds AI token cost estimates plus Cursor usage sync.",
    },
    date: "2026-03-18",
    version: "2026.3.18-1",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.2.0",
    tags: [
      { zh: "终端", en: "Terminal" },
      { zh: "AI", en: "AI" },
    ],
    content: {
      zh: {
        features: [
          "在编辑器中新增内联 token 成本估算。",
          "新增 Cursor 会话的增量 token 使用量同步。",
        ],
        improvements: [
          "终端改用 xterm.js 原生滚动回溯，替代 tmux copy-mode，滚动更顺畅且带可见滚动条。",
          "消除终端窗口 resize 时的闪烁和内容重复。",
          "通过 `requestAnimationFrame` 批量输出，提升高频输出场景下的流畅度。",
          "终端 scrollback 历史可跨页面刷新保留。",
          "为 Claude API provider 新增 OAuth token 刷新与重试逻辑。",
        ],
        fixes: [
          "修复终端 resize 闪烁与 scrollback 问题。",
          "修复 Claude provider 的 OAuth token 刷新问题。",
        ],
        others: [
          "完整变更包括：`feat(terminal): support persistent terminal layout`、`fix(terminal): resize flicker and scrollback issues`、`fix(ai-usage): OAuth token refresh for Claude provider`、`feat(ai): inline cost estimates in editor`、`feat(cursor): incremental token usage sync`。",
        ],
      },
      en: {
        features: [
          "Added inline token cost estimates in the editor.",
          "Added incremental token usage sync for Cursor sessions.",
        ],
        improvements: [
          "Replaced tmux copy-mode with xterm.js native scrollback for smoother terminal scrolling with a visible scrollbar.",
          "Eliminated flicker and content duplication when resizing the terminal window.",
          "Added output batching via `requestAnimationFrame` for smoother high-frequency output.",
          "Terminal scrollback is now preserved across page refreshes.",
          "Added OAuth token refresh and retry logic for the Claude API provider.",
        ],
        fixes: [
          "Fixed terminal resize flicker and scrollback issues.",
          "Fixed OAuth token refresh behavior for the Claude provider.",
        ],
        others: [
          "Full change list: `feat(terminal): support persistent terminal layout`, `fix(terminal): resize flicker and scrollback issues`, `fix(ai-usage): OAuth token refresh for Claude provider`, `feat(ai): inline cost estimates in editor`, `feat(cursor): incremental token usage sync`.",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.15",
    title: {
      zh: "GitHub Issue 关联工作流上线",
      en: "GitHub Issue Workflow Lands",
    },
    description: {
      zh: "早期预览版 `2026.3.15` 把 GitHub Issue 关联、LLM 生成 TODO 和更稳的工作区创建流程一起带进了桌面端。",
      en: "Early preview `2026.3.15` brings GitHub Issue linking, LLM-generated TODOs, and a more resilient workspace creation flow to the desktop app.",
    },
    date: "2026-03-15",
    version: "2026.3.15",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.1.5",
    tags: [
      { zh: "GitHub", en: "GitHub" },
      { zh: "工作区", en: "Workspace" },
    ],
    content: {
      zh: {
        features: [
          "工作区现在可以关联 GitHub Issue，保存 issue 元数据，并在 Overview 中展示，同时支持通过 WebSocket 列表与读取 issue。",
          "全新 Create Workspace 流程：可选择 issue、设置显示名称、用 LLM 自动提取 TODO 并确认，还会重新生成 branch suffix。",
          "工作区创建上下文支持跨重连和重试恢复。",
          "LLM 配置新增按功能设置输出语言，可分别控制 git commit 与工作区 issue TODO 的语言。",
          "大量 UI 细节打磨：更顺滑的 project menu hover、更长名称 tooltip、provider usage 顺序拖拽持久化、setup 阶段隐藏旧路径和 wiki、关闭对话框时重置 branch suffix 等。",
        ],
        improvements: [
          "后端更新包含更安全的 worktree 管理、基于 `reqwest` 的 GitHub issue helper，以及新的 WebSocket-only 工作区创建事件流。",
          "TODO markdown 规范化逻辑只再切分编号列表，减少误拆。",
        ],
        others: [
          "迁移说明：需要运行数据库迁移以新增工作区 `display_name`、GitHub issue 字段以及 `auto_extract_todos`。",
          "可选配置：在 LLM providers 文件中设置 `features.git_commit_language` 与 `features.workspace_issue_todo_language`。",
          "使用 GitHub issue 列表与读取前，请确保已经配置 GitHub token。",
          "变更对应 PR：[feat(workspace): integrate github issue flow fixes #43](https://github.com/AruNi-01/atmos/pull/43)",
        ],
      },
      en: {
        features: [
          "Workspaces can now link to GitHub Issues, store issue metadata, show it on the Overview screen, and list/get issues over WebSocket.",
          "The Create Workspace flow was revamped to let you pick an issue, set a display name, auto-extract TODOs via LLM with confirmation, and regenerate the branch suffix.",
          "Workspace setup context now persists across reconnects and retries.",
          "LLM config now supports per-feature output language for git commits and workspace issue TODOs.",
          "UI polish includes smoother project menu hover, tooltips for long names, persistent provider usage drag-reorder, hiding stale paths and wiki during setup, and resetting branch suffix when the dialog closes.",
        ],
        improvements: [
          "Backend updates include safer worktree management, GitHub issue helpers using `reqwest`, and a WebSocket-only workspace creation flow.",
          "TODO markdown normalization now only splits numbered lists.",
        ],
        others: [
          "Migration: run DB migrations to add workspace `display_name`, GitHub issue fields, and `auto_extract_todos`.",
          "Optional config: set `features.git_commit_language` and `features.workspace_issue_todo_language` in your LLM providers file.",
          "Ensure a GitHub token is configured before using issue list/get.",
          "Change PR: [feat(workspace): integrate github issue flow fixes #43](https://github.com/AruNi-01/atmos/pull/43)",
        ],
      },
    },
  },
  {
    id: "desktop-2026.3.13",
    title: {
      zh: "首个桌面版发布",
      en: "First Desktop App Release",
    },
    description: {
      zh: "这是 `2026.3.13` 的首个桌面版发布，当时仅提供 macOS ARM 构建。",
      en: "This was the first desktop app release under `2026.3.13`, initially shipping only a macOS ARM build.",
    },
    date: "2026-03-13",
    version: "2026.3.13",
    releaseUrl: "https://github.com/AruNi-01/atmos/releases/tag/desktop-v0.1.4",
    tags: [
      { zh: "桌面端", en: "Desktop" },
      { zh: "首发", en: "Launch" },
    ],
    content: {
      zh: {
        features: ["首个桌面版正式发布，仅包含 macOS ARM 构建。"],
      },
      en: {
        features: ["First desktop app release, shipping only a macOS ARM build."],
      },
    },
  },
];
