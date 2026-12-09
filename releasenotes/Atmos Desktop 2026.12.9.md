Atmos Desktop 2026.12.9 keeps Agent Chat replies in order as they stream, lets you review multiple Git repositories in one project, and restores each terminal pane’s Agent status when you reconnect.

## What’s new

- **Multi-repository Changes.** Switch between the project repository, nested checkouts, linked worktrees, and initialized submodules from Changes or its sidebar. Diffs, staging, commits, and history follow the selected repository. [#392](https://github.com/AruNi-01/atmos/pull/392)
- **Agent status in terminal panes.** Reconnecting restores each pane’s Agent name, title, and activity, including for manually launched agents. Devin and Kilo now support status hooks, and supported agents show when a terminal is waiting for approval. [#391](https://github.com/AruNi-01/atmos/pull/391)

## Fixes

- **Agent Chat.** A final reply stays after the progress messages and tools that led to it, even when the provider sends another copy of an earlier text block. Live chat, reopened conversations, and paged history preserve the same order.
- **Workspace panes and tabs.** Files and Changes stay in their own pane when a neighboring pane is empty. The selected tab keeps its highlight while you drag it to a new position.
- **Files and terminal output.** File browsing respects nested `.gitignore` rules, and global search waits until you open its Files tab before scanning the tree. Terminal window renames no longer print stray text in the pane.

## 中文更新

- **Agent Chat 消息顺序。** 最终回复会显示在进度说明和工具调用之后。即使 Agent 重发了先前的文本块，实时聊天、重新打开的会话和分页历史也会保持相同顺序。
- **多仓库 Git 审查。** 在「更改」面板或侧栏切换主仓库、嵌套仓库、关联工作树和已初始化的子模块。差异、暂存、提交和历史都对应当前选中的仓库。
- **终端 Agent 状态。** 重新连接后，每个终端分窗都会恢复自己的 Agent 名称、标题和活动状态。Devin 和 Kilo 新增了状态钩子，支持授权上报的 Agent 也会显示等待授权的状态。
- **工作区和文件浏览。** 相邻分窗为空时，文件和更改面板仍显示在各自的分窗内。拖动标签页时，选中高亮会跟随标签移动。文件树会遵守嵌套的 `.gitignore` 规则，全局搜索在打开文件搜索时才扫描目录。终端窗口改名时不会再出现多余文字。

[Full comparison / 完整变更](https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.11.20...desktop-electron-2026.12.9)

<!-- atmos-desktop-contributors -->

Thanks to @AruNi-01.

<!-- atmos-desktop-download -->
<details>
<summary><strong>Download</strong></summary>

### macOS

- [Apple Silicon](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.9/Atmos_2026.12.9_aarch64.dmg) (recommended)
- [Intel](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.9/Atmos_2026.12.9_x64.dmg)

### Windows

- [64-bit installer](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.9/Atmos_2026.12.9_x64-setup.exe)

### Linux

- [64-bit AppImage](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.9/Atmos_2026.12.9_x64.AppImage)

</details>
