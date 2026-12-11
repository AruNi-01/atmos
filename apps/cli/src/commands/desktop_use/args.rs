//! Clap argument types for `atmos desktop-use`.

use clap::{Args, Subcommand};

#[derive(Debug, Subcommand)]
pub enum DesktopUseCommand {
    /// Show Desktop Use capture + control-engine status.
    Status,
    /// Permission doctor for Atmos Desktop Use host (unified TCC surface).
    Doctor,
    /// Manage the optional desktop control engine.
    Driver {
        #[command(subcommand)]
        command: DriverCommand,
    },
    /// Capture the frontmost window (screenshot + identity).
    Capture(CaptureArgs),
    /// Read windows, execute actions or checked batches, and manage session displays.
    Drive {
        /// Reuse this session for snapshots, actions, and display ownership.
        #[arg(long, global = true)]
        session: Option<String>,
        #[command(subcommand)]
        command: Box<DriveCommand>,
    },
    /// Read or update Desktop Use user prefs (operation border, idle clear).
    Prefs {
        #[command(subcommand)]
        command: PrefsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum PrefsCommand {
    /// Show current prefs.
    Get,
    /// Update prefs (only provided flags are changed).
    Set(PrefsSetArgs),
}

#[derive(Debug, Args)]
pub struct PrefsSetArgs {
    /// Show blinking operation border while driving (true/false).
    #[arg(long)]
    pub operation_border: Option<String>,
    /// Auto-clear border after this many ms of idle (0 = never).
    #[arg(long)]
    pub highlight_idle_ms: Option<u64>,
}

#[derive(Debug, Subcommand)]
pub enum DriverCommand {
    /// Install or refresh the pinned control engine. Downloads via the API default to a two-hour deadline.
    Ensure(EnsureArgs),
    /// Show control-engine status only.
    Status,
    /// Stop the control engine daemon (does not delete the binary).
    Stop,
    /// Restart the control engine daemon (stop then start).
    Restart,
    /// Probe live daemon health without starting it.
    Check,
    /// Remove the installed control engine binary.
    Uninstall,
    /// Open OS permission grant flow for Atmos Desktop Use host.
    GrantPermissions(GrantPermissionsArgs),
}

#[derive(Debug, Args)]
pub struct GrantPermissionsArgs {
    /// Which Privacy pane to open: accessibility | screen_recording | all
    #[arg(long, default_value = "all")]
    pub target: String,
}

#[derive(Debug, Args)]
pub struct EnsureArgs {
    /// Re-install even if a control engine is already present.
    #[arg(long, default_value_t = false)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Write PNG to this path instead of embedding base64 only.
    #[arg(long)]
    pub out: Option<String>,
    /// Always include base64 in JSON (default when --out is omitted).
    #[arg(long, default_value_t = false)]
    pub base64: bool,
}

#[derive(Debug, Subcommand)]
pub enum DriveCommand {
    /// Capture a screenshot via Desktop Use.
    Screenshot(ScreenshotArgs),
    /// Click at screen coordinates or AX element (requires control engine).
    Click(ClickArgs),
    /// Double-click (Phase 1).
    #[command(name = "double-click")]
    DoubleClick(ClickArgs),
    /// Right-click (Phase 1).
    #[command(name = "right-click")]
    RightClick(ClickArgs),
    /// Drag from --from-x/y to --to-x/y (Phase 1).
    Drag(DragArgs),
    /// Scroll a window, an element, or the focused scroller of an explicit background PID.
    Scroll(ScrollArgs),
    /// Send a key chord to a window, element, or the focused control of a background PID.
    Hotkey(HotkeyArgs),
    /// Send a key to a window, element, or the focused control of a background PID.
    Key(KeyArgs),
    /// Move the session cursor. An explicit desktop foreground move uses the OS pointer.
    Move(MoveArgs),
    /// List apps (Phase 1).
    Apps,
    /// Launch app by bundle id or name (Phase 1).
    Launch(LaunchArgs),
    /// Terminate process by pid (Phase 1).
    Quit(QuitArgs),
    /// Clipboard get/set (Phase 1).
    Clipboard {
        #[command(subcommand)]
        command: ClipboardCommand,
    },
    /// Screen size (Phase 1).
    Screen,
    /// Cursor position (Phase 1).
    Cursor,
    /// Invoke application menu path (Phase 1).
    Menu(MenuArgs),
    /// Lightweight desktop accessibility tree (Phase 1).
    #[command(name = "ax-tree")]
    AxTree,
    /// Type into a window, element, or the focused control of an explicit background PID.
    Type(TypeArgs),
    /// Verify engine is live (list windows).
    Verify,
    /// Snapshot one window's AX elements (background-friendly; prefer for element clicks).
    WindowState(WindowStateArgs),
    /// Run ordered steps with optional wait_for and expect checks. Stop at the first failure.
    RunSteps(RunStepsArgs),
    /// Manage a named session's virtual displays on macOS. Requires --session.
    Display {
        #[command(subcommand)]
        command: DisplayCommand,
    },
    /// Show/clear target window or desktop border highlight.
    Highlight(HighlightArgs),
    /// End drive session: clear operation border and agent cursor session.
    SessionEnd,
    /// Bring app/window to front (Phase 2 — explicit only).
    Front(FrontArgs),
    /// Set AX value on an element (Phase 2).
    #[command(name = "set-value")]
    SetValue(SetValueArgs),
    /// Set window frame (Phase 2).
    #[command(name = "window-frame")]
    WindowFrame(WindowFrameArgs),
    /// Zoom/crop window region (Phase 2).
    Zoom(ZoomArgs),
    /// Verify structured window predicates (Phase 2).
    #[command(name = "verify-state")]
    VerifyState(VerifyStateArgs),
}

#[derive(Debug, Args)]
pub struct RunStepsArgs {
    /// JSON array of 1 to 64 steps, e.g. '[{"click":{"role":"button","name":"Save"}}]'.
    #[arg(long, value_name = "JSON")]
    pub steps: String,
    /// Window observation after the batch. Pass '{}' for changes in the last window.
    #[arg(long, value_name = "JSON")]
    pub observe: Option<String>,
    /// Default process for steps without their own target.
    #[arg(long, requires = "window_id")]
    pub pid: Option<i32>,
    /// Default window for steps without their own target.
    #[arg(long, requires = "pid")]
    pub window_id: Option<i64>,
    /// Input delivery for batch actions.
    #[arg(long, default_value = "background", value_parser = ["background", "foreground"])]
    pub delivery_mode: String,
}

#[derive(Debug, Subcommand)]
pub enum DisplayCommand {
    /// Create a virtual display and return its ID and desktop bounds.
    Create {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        width: Option<i32>,
        #[arg(long)]
        height: Option<i32>,
    },
    /// List displays owned by this session.
    List,
    /// Remove a display created by this session.
    Remove {
        #[arg(long)]
        display_id: u32,
    },
}

#[derive(Debug, Args)]
pub struct RevisionGuard {
    /// Refuse input if a subsequent window read has superseded this UI tree revision.
    #[arg(long, value_name = "REVISION")]
    pub ui_tree_revision: Option<u64>,
}

#[derive(Debug, Subcommand)]
pub enum ClipboardCommand {
    Get(ClipboardGetArgs),
    Set(ClipboardSetArgs),
}

#[derive(Debug, Args)]
pub struct ClipboardGetArgs {}

#[derive(Debug, Args)]
pub struct ClipboardSetArgs {
    #[arg(long)]
    pub text: String,
}

#[derive(Debug, Args)]
pub struct DragArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    #[arg(long)]
    pub from_x: i32,
    #[arg(long)]
    pub from_y: i32,
    #[arg(long)]
    pub to_x: i32,
    #[arg(long)]
    pub to_y: i32,
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
}

#[derive(Debug, Args)]
pub struct ScrollArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    #[arg(long)]
    pub direction: String,
    #[arg(long)]
    pub amount: Option<i32>,
    #[arg(long)]
    pub by: Option<String>,
    #[arg(long, allow_negative_numbers = true)]
    pub x: Option<i32>,
    #[arg(long, allow_negative_numbers = true)]
    pub y: Option<i32>,
    /// Background scrolling without coordinates can target this process's focused control.
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    #[arg(long)]
    pub element_token: Option<String>,
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
    /// PNG pixels or absolute logical screen points for the scroll position.
    #[arg(long, default_value = "png")]
    pub coord_space: String,
}

#[derive(Debug, Args)]
pub struct HotkeyArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    /// Comma-separated keys, e.g. cmd,c or ctrl,shift,t
    #[arg(long)]
    pub keys: String,
    /// Target this process's focused control in background mode.
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    /// Target an element from a recent window-state read.
    #[arg(long)]
    pub element_token: Option<String>,
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
}

#[derive(Debug, Args)]
pub struct KeyArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    #[arg(long)]
    pub key: String,
    /// Target this process's focused control in background mode.
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    /// Target an element from a recent window-state read.
    #[arg(long)]
    pub element_token: Option<String>,
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
}

#[derive(Debug, Args)]
pub struct MoveArgs {
    #[arg(long, requires = "window_id")]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    #[arg(long, default_value = "background", value_parser = ["background", "foreground"])]
    pub delivery_mode: String,
    #[arg(long, allow_negative_numbers = true)]
    pub x: i32,
    #[arg(long, allow_negative_numbers = true)]
    pub y: i32,
    /// Defaults to screen points for an unscoped background session cursor, or PNG pixels for a window or foreground desktop.
    #[arg(long)]
    pub coord_space: Option<String>,
}

#[derive(Debug, Args)]
pub struct LaunchArgs {
    #[arg(long)]
    pub bundle_id: Option<String>,
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct QuitArgs {
    #[arg(long)]
    pub pid: i32,
}

#[derive(Debug, Args)]
pub struct MenuArgs {
    #[arg(long)]
    pub pid: i32,
    /// JSON array path, e.g. '["File","New"]'
    #[arg(long)]
    pub path: String,
    #[arg(long)]
    pub window_id: Option<i64>,
}

#[derive(Debug, Args)]
pub struct FrontArgs {
    #[arg(long)]
    pub pid: i32,
    #[arg(long)]
    pub window_id: Option<i64>,
}

#[derive(Debug, Args)]
pub struct SetValueArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    #[arg(long)]
    pub text: String,
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    #[arg(long)]
    pub element_token: Option<String>,
    #[arg(long)]
    pub element_index: Option<i32>,
    #[arg(long)]
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct WindowFrameArgs {
    #[arg(long)]
    pub pid: i32,
    #[arg(long)]
    pub window_id: i64,
    #[arg(long, allow_negative_numbers = true)]
    pub x: i32,
    #[arg(long, allow_negative_numbers = true)]
    pub y: i32,
    #[arg(long)]
    pub width: i32,
    #[arg(long)]
    pub height: i32,
}

#[derive(Debug, Args)]
pub struct ZoomArgs {
    #[arg(long)]
    pub window_id: i64,
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub x1: f64,
    #[arg(long)]
    pub y1: f64,
    #[arg(long)]
    pub x2: f64,
    #[arg(long)]
    pub y2: f64,
}

#[derive(Debug, Args)]
pub struct VerifyStateArgs {
    #[arg(long)]
    pub pid: i32,
    #[arg(long)]
    pub window_id: i64,
    /// Optional JSON array for expect predicates.
    #[arg(long)]
    pub expect: Option<String>,
}

#[derive(Debug, Args)]
pub struct ScreenshotArgs {
    #[arg(long)]
    pub out: Option<String>,
}

#[derive(Debug, Args)]
pub struct ClickArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    /// X coordinate (top-left origin). Default: PNG pixels from `drive screenshot`. With --window-id: window-local image pixels. Not required with --element-token.
    #[arg(long, allow_negative_numbers = true)]
    pub x: Option<i32>,
    /// Y coordinate (top-left origin). Default: PNG pixels from `drive screenshot`. With --window-id: window-local image pixels. Not required with --element-token.
    #[arg(long, allow_negative_numbers = true)]
    pub y: Option<i32>,
    /// Process that owns the target window. Omit for desktop coordinates.
    #[arg(long)]
    pub pid: Option<i32>,
    /// Optional window id for window-local coordinates / foreground delivery / window border highlight.
    #[arg(long)]
    pub window_id: Option<i64>,
    /// background (default, no persistent fronting) or foreground (brief front→act→restore).
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
    /// Desktop-scope coord space: `png` (default, screenshot pixels, often 2× on Retina) or `points` (logical screen / AX / list_windows bounds).
    #[arg(long, default_value = "png")]
    pub coord_space: String,
    /// AX element token from `drive window-state` (true background path; preferred).
    #[arg(long)]
    pub element_token: Option<String>,
    /// AX element index (requires --snapshot-id). Prefer --element-token.
    #[arg(long)]
    pub element_index: Option<i32>,
    /// Snapshot id from `drive window-state` (with --element-index).
    #[arg(long)]
    pub snapshot_id: Option<String>,
    /// Border highlight: auto (default) | desktop | clear | off
    #[arg(long, default_value = "auto")]
    pub highlight: String,
    /// Under-arrow operation text. Combined as "{agent} - {status}". Also used alone when already prefixed.
    #[arg(long)]
    pub status: Option<String>,
    /// Agent display name for "{name} - …". Also reads ATMOS_DESKTOP_USE_AGENT_NAME / AGENT_NAME.
    #[arg(long)]
    pub agent_name: Option<String>,
}

#[derive(Debug, Args)]
pub struct TypeArgs {
    #[command(flatten)]
    pub guard: RevisionGuard,
    #[arg(long)]
    pub text: String,
    /// Optional pixel focus before typing, using the same coordinates as `drive click`.
    #[arg(long, allow_negative_numbers = true)]
    pub x: Option<i32>,
    #[arg(long, allow_negative_numbers = true)]
    pub y: Option<i32>,
    /// Background typing without coordinates can target this process's focused control.
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub window_id: Option<i64>,
    /// background (default) or foreground.
    #[arg(long, default_value = "background")]
    pub delivery_mode: String,
    /// Desktop/window coord space for --x/--y: `png` (default) or `points` (screen/AX logical).
    #[arg(long, default_value = "png")]
    pub coord_space: String,
    /// AX element token from `drive window-state` (preferred for focused fields).
    #[arg(long)]
    pub element_token: Option<String>,
    /// AX element index (requires --snapshot-id + --window-id). Prefer --element-token.
    #[arg(long)]
    pub element_index: Option<i32>,
    /// Snapshot id from `drive window-state` (with --element-index).
    #[arg(long)]
    pub snapshot_id: Option<String>,
    #[arg(long, default_value = "auto")]
    pub highlight: String,
    #[arg(long)]
    pub status: Option<String>,
    #[arg(long)]
    pub agent_name: Option<String>,
}

#[derive(Debug, Args)]
pub struct WindowStateArgs {
    #[arg(long)]
    pub pid: i32,
    #[arg(long)]
    pub window_id: i64,
    /// Include window screenshot (heavier; default false). Use when AX is empty (pixel path).
    #[arg(long, default_value_t = false)]
    pub screenshot: bool,
    /// Limit the number of accessibility nodes read.
    #[arg(long)]
    pub max_elements: Option<i32>,
    /// Limit the depth of the accessibility tree.
    #[arg(long)]
    pub max_depth: Option<i32>,
    /// Case-insensitive substring filter over role / name / text (engine `query`).
    #[arg(long)]
    pub query: Option<String>,
    /// Return changes since this snapshot ID (or latest) for the same window and query.
    #[arg(long)]
    pub since: Option<String>,
}

#[derive(Debug, Args)]
pub struct HighlightArgs {
    /// auto | desktop | clear | window (window needs --x --y --width --height)
    #[arg(long, default_value = "desktop")]
    pub mode: String,
    #[arg(long, allow_negative_numbers = true)]
    pub x: Option<i32>,
    #[arg(long, allow_negative_numbers = true)]
    pub y: Option<i32>,
    #[arg(long)]
    pub width: Option<i32>,
    #[arg(long)]
    pub height: Option<i32>,
    /// Target CGWindowID — border stacks just above this window (covered when app is covered).
    #[arg(long)]
    pub window_id: Option<i64>,
    /// Under-arrow / border status text.
    #[arg(long)]
    pub status: Option<String>,
    #[arg(long)]
    pub agent_name: Option<String>,
}
