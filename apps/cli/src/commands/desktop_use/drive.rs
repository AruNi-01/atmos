//! Map CLI drive subcommands → `DriveRequest` and invoke the crate.

use super::args::*;
use desktop_use::{drive, CoordSpace, DesktopUseManager, DriveAction, DriveRequest, HighlightMode};
use serde_json::{json, Value};

pub(super) fn drive_cmd(command: DriveCommand, session: Option<String>) -> Result<Value, String> {
    let request = drive_request(command, session)?;
    let result = drive(&DesktopUseManager::new(), request);
    serde_json::to_value(result).map_err(|e| e.to_string())
}

fn drive_request(command: DriveCommand, session: Option<String>) -> Result<DriveRequest, String> {
    let mut req = match command {
        DriveCommand::Screenshot(a) => DriveRequest {
            action: DriveAction::Screenshot,
            out_path: a.out.map(Into::into),
            ..Default::default()
        },
        DriveCommand::Click(a) => click_like(DriveAction::Click, a)?,
        DriveCommand::DoubleClick(a) => click_like(DriveAction::DoubleClick, a)?,
        DriveCommand::RightClick(a) => click_like(DriveAction::RightClick, a)?,
        DriveCommand::Drag(a) => DriveRequest {
            action: DriveAction::Drag,
            ui_tree_revision: a.guard.ui_tree_revision,
            from_x: Some(a.from_x),
            from_y: Some(a.from_y),
            to_x: Some(a.to_x),
            to_y: Some(a.to_y),
            pid: a.pid,
            window_id: a.window_id,
            delivery_mode: Some(a.delivery_mode),
            highlight: HighlightMode::Auto,
            ..Default::default()
        },
        DriveCommand::Scroll(a) => DriveRequest {
            action: DriveAction::Scroll,
            ui_tree_revision: a.guard.ui_tree_revision,
            direction: Some(a.direction),
            amount: a.amount,
            scroll_by: a.by,
            coord_space: CoordSpace::parse(&a.coord_space)
                .ok_or_else(|| format!("invalid --coord-space {:?}", a.coord_space))?,
            x: a.x,
            y: a.y,
            pid: a.pid,
            window_id: a.window_id,
            element_token: a.element_token,
            delivery_mode: Some(a.delivery_mode),
            highlight: HighlightMode::Auto,
            ..Default::default()
        },
        DriveCommand::Hotkey(a) => {
            let keys: Vec<String> = a
                .keys
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            DriveRequest {
                action: DriveAction::Hotkey,
                ui_tree_revision: a.guard.ui_tree_revision,
                keys: Some(json!(keys)),
                pid: a.pid,
                window_id: a.window_id,
                element_token: a.element_token,
                delivery_mode: Some(a.delivery_mode),
                highlight: HighlightMode::Off,
                ..Default::default()
            }
        }
        DriveCommand::Key(a) => DriveRequest {
            action: DriveAction::PressKey,
            ui_tree_revision: a.guard.ui_tree_revision,
            key: Some(a.key),
            pid: a.pid,
            window_id: a.window_id,
            element_token: a.element_token,
            delivery_mode: Some(a.delivery_mode),
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Move(a) => {
            let coord_space = match a.coord_space.as_deref() {
                Some(unit) => CoordSpace::parse(unit)
                    .ok_or_else(|| format!("invalid --coord-space {unit:?}"))?,
                None if a.window_id.is_none() && a.delivery_mode == "background" => {
                    CoordSpace::Points
                }
                None => CoordSpace::Png,
            };
            DriveRequest {
                action: DriveAction::MoveCursor,
                x: Some(a.x),
                y: Some(a.y),
                coord_space,
                pid: a.pid,
                window_id: a.window_id,
                delivery_mode: Some(a.delivery_mode),
                highlight: HighlightMode::Off,
                ..Default::default()
            }
        }
        DriveCommand::Apps => DriveRequest {
            action: DriveAction::ListApps,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Launch(a) => DriveRequest {
            action: DriveAction::LaunchApp,
            bundle_id: a.bundle_id,
            app_name: a.name,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Quit(a) => DriveRequest {
            action: DriveAction::KillApp,
            pid: Some(a.pid),
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Clipboard { command } => match command {
            ClipboardCommand::Get(_) => DriveRequest {
                action: DriveAction::ClipboardRead,
                highlight: HighlightMode::Off,
                ..Default::default()
            },
            ClipboardCommand::Set(a) => DriveRequest {
                action: DriveAction::ClipboardWrite,
                text: Some(a.text),
                highlight: HighlightMode::Off,
                ..Default::default()
            },
        },
        DriveCommand::Screen => DriveRequest {
            action: DriveAction::GetScreenSize,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Cursor => DriveRequest {
            action: DriveAction::GetCursorPosition,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Menu(a) => {
            let path: serde_json::Value = serde_json::from_str(&a.path)
                .map_err(|e| format!("menu --path must be JSON array: {e}"))?;
            DriveRequest {
                action: DriveAction::InvokeMenu,
                pid: Some(a.pid),
                window_id: a.window_id,
                menu_path: Some(path),
                highlight: HighlightMode::Auto,
                ..Default::default()
            }
        }
        DriveCommand::AxTree => DriveRequest {
            action: DriveAction::GetAccessibilityTree,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Type(a) => {
            let highlight = HighlightMode::parse(&a.highlight).ok_or_else(|| {
                format!(
                    "invalid --highlight {:?} (use auto, desktop, clear, off)",
                    a.highlight
                )
            })?;
            let coord_space = CoordSpace::parse(&a.coord_space)
                .ok_or_else(|| format!("invalid --coord-space {:?}", a.coord_space))?;
            DriveRequest {
                action: DriveAction::Type,
                ui_tree_revision: a.guard.ui_tree_revision,
                text: Some(a.text),
                x: a.x,
                y: a.y,
                pid: a.pid,
                window_id: a.window_id,
                delivery_mode: Some(a.delivery_mode),
                coord_space,
                element_token: a.element_token,
                element_index: a.element_index,
                snapshot_id: a.snapshot_id,
                highlight,
                status_label: a.status,
                agent_name: a.agent_name,
                ..Default::default()
            }
        }
        DriveCommand::Verify => DriveRequest {
            action: DriveAction::Verify,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::WindowState(a) => DriveRequest {
            action: DriveAction::WindowState,
            pid: Some(a.pid),
            window_id: Some(a.window_id),
            include_screenshot: a.screenshot,
            since: a.since,
            max_elements: a.max_elements,
            max_depth: a.max_depth,
            query: a.query,
            highlight: HighlightMode::Auto,
            ..Default::default()
        },
        DriveCommand::RunSteps(a) => {
            let steps: Vec<Value> = serde_json::from_str(&a.steps)
                .map_err(|e| format!("--steps must be a JSON array: {e}"))?;
            let observe: Option<serde_json::Map<String, Value>> = a
                .observe
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|e| format!("--observe must be a JSON object: {e}"))?;
            DriveRequest {
                action: DriveAction::RunSteps,
                steps,
                observe: observe.map(Value::Object),
                pid: a.pid,
                window_id: a.window_id,
                delivery_mode: Some(a.delivery_mode),
                highlight: HighlightMode::Off,
                ..Default::default()
            }
        }
        DriveCommand::Display { command } => match command {
            DisplayCommand::Create {
                name,
                width,
                height,
            } => DriveRequest {
                action: DriveAction::DisplayCreate,
                display_name: name,
                width,
                height,
                ..Default::default()
            },
            DisplayCommand::List => DriveRequest {
                action: DriveAction::DisplayList,
                ..Default::default()
            },
            DisplayCommand::Remove { display_id } => DriveRequest {
                action: DriveAction::DisplayRemove,
                display_id: Some(display_id),
                ..Default::default()
            },
        },
        DriveCommand::Highlight(a) => {
            let mode = a.mode.to_ascii_lowercase();
            let highlight = match mode.as_str() {
                "clear" | "off" => HighlightMode::Clear,
                "desktop" => HighlightMode::Desktop,
                "window" | "auto" => HighlightMode::Auto,
                other => {
                    return Err(format!(
                        "invalid highlight --mode {:?} (use desktop, window, clear)",
                        other
                    ));
                }
            };
            DriveRequest {
                action: DriveAction::Highlight,
                x: a.x,
                y: a.y,
                width: a.width,
                height: a.height,
                window_id: a.window_id,
                highlight,
                status_label: a.status,
                agent_name: a.agent_name,
                ..Default::default()
            }
        }
        DriveCommand::SessionEnd => DriveRequest {
            action: DriveAction::SessionEnd,
            highlight: HighlightMode::Clear,
            ..Default::default()
        },
        DriveCommand::Front(a) => DriveRequest {
            action: DriveAction::BringToFront,
            pid: Some(a.pid),
            window_id: a.window_id,
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::SetValue(a) => DriveRequest {
            action: DriveAction::SetValue,
            ui_tree_revision: a.guard.ui_tree_revision,
            text: Some(a.text),
            pid: a.pid,
            window_id: a.window_id,
            element_token: a.element_token,
            element_index: a.element_index,
            snapshot_id: a.snapshot_id,
            highlight: HighlightMode::Auto,
            ..Default::default()
        },
        DriveCommand::WindowFrame(a) => DriveRequest {
            action: DriveAction::SetWindowFrame,
            pid: Some(a.pid),
            window_id: Some(a.window_id),
            x: Some(a.x),
            y: Some(a.y),
            width: Some(a.width),
            height: Some(a.height),
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::Zoom(a) => DriveRequest {
            action: DriveAction::Zoom,
            window_id: Some(a.window_id),
            pid: a.pid,
            x1: Some(a.x1),
            y1: Some(a.y1),
            x2: Some(a.x2),
            y2: Some(a.y2),
            highlight: HighlightMode::Off,
            ..Default::default()
        },
        DriveCommand::VerifyState(a) => {
            let expect_json = match a.expect.as_ref() {
                Some(s) => Some(
                    serde_json::from_str(s)
                        .map_err(|e| format!("verify-state --expect JSON: {e}"))?,
                ),
                None => None,
            };
            DriveRequest {
                action: DriveAction::VerifyState,
                pid: Some(a.pid),
                window_id: Some(a.window_id),
                expect_json,
                highlight: HighlightMode::Off,
                ..Default::default()
            }
        }
    };
    req.session = session;
    Ok(req)
}

fn click_like(action: DriveAction, a: ClickArgs) -> Result<DriveRequest, String> {
    let coord_space = CoordSpace::parse(&a.coord_space).ok_or_else(|| {
        format!(
            "invalid --coord-space {:?} (use png or points)",
            a.coord_space
        )
    })?;
    let highlight = HighlightMode::parse(&a.highlight).ok_or_else(|| {
        format!(
            "invalid --highlight {:?} (use auto, desktop, clear, off)",
            a.highlight
        )
    })?;
    Ok(DriveRequest {
        action,
        x: a.x,
        y: a.y,
        pid: a.pid,
        window_id: a.window_id,
        delivery_mode: Some(a.delivery_mode),
        coord_space,
        ui_tree_revision: a.guard.ui_tree_revision,
        element_token: a.element_token,
        element_index: a.element_index,
        snapshot_id: a.snapshot_id,
        highlight,
        status_label: a.status,
        agent_name: a.agent_name,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Commands};
    use clap::Parser;

    fn request(args: &[&str]) -> DriveRequest {
        let cli = Cli::try_parse_from(
            ["atmos", "desktop-use", "drive", "--session", "work-23"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        let Some(Commands::DesktopUse {
            command: DesktopUseCommand::Drive { command, session },
        }) = cli.command
        else {
            panic!("expected drive command");
        };
        drive_request(*command, session).unwrap()
    }

    #[test]
    fn every_guarded_action_forwards_the_revision_and_session() {
        let actions: &[&[&str]] = &[
            &["click"],
            &["double-click"],
            &["right-click"],
            &[
                "drag", "--from-x", "1", "--from-y", "2", "--to-x", "3", "--to-y", "4",
            ],
            &["scroll", "--direction", "down"],
            &["type", "--text", "hello"],
            &["key", "--key", "Return"],
            &["hotkey", "--keys", "cmd,c"],
            &["set-value", "--text", "hello"],
        ];
        for args in actions {
            let req = request(&[&args[..], &["--ui-tree-revision", "83"]].concat());
            assert_eq!(req.ui_tree_revision, Some(83), "{args:?}");
            assert_eq!(req.session.as_deref(), Some("work-23"), "{args:?}");
        }
    }

    #[test]
    fn pid_focus_and_visual_cursor_use_distinct_native_routes() {
        for args in [
            &["type", "--text", "abc"][..],
            &["key", "--key", "return"],
            &["hotkey", "--keys", "shift,tab"],
            &["scroll", "--direction", "down"],
        ] {
            let missing = request(args);
            assert!(desktop_use::build_engine_call(&missing)
                .unwrap_err()
                .contains("--pid"));
            let req = request(&[args, &["--pid", "33"]].concat());
            let (_, wire) = desktop_use::build_engine_call(&req).unwrap();
            assert_eq!(wire["pid"], 33);
            assert_eq!(wire["delivery_mode"], "background");
        }
        let cursor = request(&["move", "--x", "90", "--y", "-10"]);
        assert_eq!(cursor.coord_space, CoordSpace::Points);
        let (_, wire) = desktop_use::build_engine_call(&cursor).unwrap();
        assert!(wire.get("target").is_none());
        for args in [
            &["key", "--key", "return"][..],
            &["hotkey", "--keys", "shift,tab"],
        ] {
            assert_eq!(
                request(&[args, &["--element-token", "s2:7"]].concat())
                    .element_token
                    .as_deref(),
                Some("s2:7")
            );
        }
    }

    #[test]
    fn displays_and_window_frames_share_the_named_session_and_allow_left_hand_displays() {
        let create = request(&[
            "display", "create", "--name", "Reports", "--width", "1440", "--height", "900",
        ]);
        assert_eq!(create.action, DriveAction::DisplayCreate);
        assert_eq!(create.display_name.as_deref(), Some("Reports"));
        assert_eq!((create.width, create.height), (Some(1440), Some(900)));
        assert_eq!(
            request(&["display", "list"]).action,
            DriveAction::DisplayList
        );
        let remove = request(&["display", "remove", "--display-id", "12"]);
        assert_eq!(remove.action, DriveAction::DisplayRemove);
        assert_eq!(remove.display_id, Some(12));
        let frame = request(&[
            "window-frame",
            "--pid",
            "44",
            "--window-id",
            "81",
            "--x",
            "-1440",
            "--y",
            "-8",
            "--width",
            "1000",
            "--height",
            "680",
        ]);
        assert_eq!((frame.x, frame.y), (Some(-1440), Some(-8)));
        for mut args in [
            vec!["click"],
            vec!["type", "--text", "Hi"],
            vec!["move"],
            vec!["scroll", "--direction", "down"],
        ] {
            args.extend([
                "--coord-space",
                "points",
                "--x",
                "-1200",
                "--y",
                "-3",
                "--pid",
                "44",
                "--window-id",
                "81",
            ]);
            let req = request(&args);
            assert_eq!(
                (req.x, req.y, req.coord_space),
                (Some(-1200), Some(-3), CoordSpace::Points)
            );
        }
        for req in [create, remove, frame, request(&["session-end"])] {
            assert_eq!(req.session.as_deref(), Some("work-23"));
        }
    }
}
