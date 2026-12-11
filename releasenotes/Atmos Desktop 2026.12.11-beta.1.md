Atmos Desktop upgrades the Desktop Use engine to 0.73.7. Agents can run checked batches of desktop actions, read incremental window snapshots, use session-owned virtual displays on macOS, and drive an isolated Chrome session. [#393](https://github.com/AruNi-01/atmos/pull/393)

## What’s new

- **Checked desktop actions.** Run a batch with conditions before and after each action. If a step fails, the result shows which steps ran and where the batch stopped.
- **Incremental window reads.** Read changes since a previous snapshot. Pass the snapshot’s revision with an input action to stop it if the UI has changed.
- **macOS virtual displays.** Create a display for an agent session, move a task window onto it, and release the display by ending the session.
- **Isolated Chrome.** Browser Use can launch Chrome with its own profile. Agents can read page content by reference, continue long snapshots across pages, and keep each task bound to its intended tab. The bundled skills include examples for both desktop and browser workflows.

## Installation

Desktop Use requires Atmos CLI 2026.12.10 or later. In Settings → Desktop Use, update the CLI if prompted, then install or update the control engine. On macOS, grant Accessibility and Screen Recording when requested. [Atmos CLI 2026.12.10](https://github.com/AruNi-01/atmos/releases/tag/cli-2026.12.10)

## 中文更新

- **桌面批量操作。** Agent 可以按顺序执行动作并检查结果。如果某一步失败，会返回已执行的步骤和失败位置。
- **增量窗口快照。** Agent 可以只读取上次快照以来的变化。点击和输入可以指定界面版本，界面变化时会拒绝执行。
- **macOS 虚拟显示器。** Agent 可以为当前会话创建虚拟显示器，把任务窗口移过去，并在结束会话时回收显示器。
- **隔离 Chrome。** Browser Use 可以启动独立 Chrome，按内容引用读取页面、继续翻页，并为各任务保留各自的标签页绑定。两份内置 skill 都提供了操作示例。
- **安装。** Desktop Use 需要 Atmos CLI 2026.12.10 或更新版本。打开「设置 → Desktop Use」，按提示更新 CLI 并安装或更新控制引擎。macOS 上请按需授予辅助功能和屏幕录制权限。

[Full comparison / 完整变更](https://github.com/AruNi-01/atmos/compare/desktop-electron-2026.12.9...desktop-electron-2026.12.11-beta.1)

<!-- atmos-desktop-contributors -->

Thanks to @AruNi-01.

<!-- atmos-desktop-download -->
<details>
<summary><strong>Download</strong></summary>

### macOS

- [Apple Silicon](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.11-beta.1/Atmos_2026.12.11-beta.1_aarch64.dmg) (recommended)
- [Intel](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.11-beta.1/Atmos_2026.12.11-beta.1_x64.dmg)

### Windows

- [64-bit installer](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.11-beta.1/Atmos_2026.12.11-beta.1_x64-setup.exe)

### Linux

- [64-bit AppImage](https://github.com/AruNi-01/atmos/releases/download/desktop-electron-2026.12.11-beta.1/Atmos_2026.12.11-beta.1_x64.AppImage)

</details>
