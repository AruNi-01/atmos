//! Recognize Cursor's active shell decision in tmux's styled viewport.
//! The caller supplies the command from an outstanding native Cursor shell hook.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;

use super::TmuxEngine;
use crate::error::{EngineError, Result};

static SGR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[\d;]*m").unwrap());
static FOREGROUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[(?:3[0-7]|9[0-7]|38;(?:5;\d+|2;\d+;\d+;\d+))m").unwrap());
static BACKGROUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b\[(?:4[0-7]|10[0-7]|48;(?:5;\d+|2;\d+;\d+;\d+))m").unwrap());

struct Row<'a> {
    raw: &'a str,
    text: Cow<'a, str>,
}

fn border(value: &str) -> bool {
    value.len() >= 16 * '─'.len_utf8() && value.chars().all(|c| c == '─')
}

fn preview(rows: &[Row<'_>], command: &str, boxed: bool) -> bool {
    // Ink wraps at words or inside a long token. Consume exact segments of the
    // original command; never normalize quoting or whitespace within a row.
    let mut remaining = command;
    for (i, row) in rows.iter().enumerate() {
        // Split at the style transition, not a literal "in " in the command or cwd.
        let (raw_command, cwd) = match row.raw.split_once("\x1b[2min ") {
            Some((prefix, suffix)) => (prefix, Some(suffix)),
            None => (row.raw, None),
        };
        let text = SGR.replace_all(raw_command, "");
        let content = if boxed {
            if !row.text.trim().ends_with('│') {
                return false;
            }
            let Some(inner) = text.strip_prefix(" │") else {
                return false;
            };
            inner.strip_suffix('│').unwrap_or(inner)
        } else {
            &text
        };
        let gutter = if i == 0 { " $  " } else { "    " };
        let Some(chunk) = content.strip_prefix(gutter) else {
            return false;
        };
        let chunk = chunk.trim_end();
        if i != 0 && remaining.starts_with(' ') && !chunk.starts_with(' ') {
            remaining = &remaining[1..];
        }
        let Some(rest) = remaining.strip_prefix(chunk) else {
            return false;
        };
        remaining = rest;
        if let Some(cwd) = cwd {
            let directory = cwd.split('\x1b').next().unwrap_or("").trim();
            return i + 1 == rows.len() && remaining.is_empty() && !directory.is_empty();
        }
    }
    false
}

const SKIP: &str = "Skip & tell the agent what to do instead (esc or n)";

fn options(rows: &[Row<'_>], approve: &str, accent: &str) -> bool {
    let mut labels: Vec<String> = Vec::new();
    let mut selected = 0;
    for row in rows {
        if let Some(label) = row.text.strip_prefix("  → ") {
            if !row.raw.contains(&format!("{accent}→ \x1b[1m")) {
                return false;
            }
            selected += 1;
            labels.push(label.trim_end().into());
        } else if let Some(label) = row.text.strip_prefix("    ") {
            labels.push(label.trim_end().into());
        } else if let (Some(last), Some(wrapped)) = (labels.last_mut(), row.text.strip_prefix("  "))
        {
            last.push(' ');
            last.push_str(wrapped.trim_end());
        } else {
            return false;
        }
    }
    let Some((first, rest)) = labels.split_first() else {
        return false;
    };
    let Some((last, mut middle)) = rest.split_last() else {
        return false;
    };
    if selected != 1 || first != approve || last != SKIP {
        return false;
    }
    if middle.first().is_some_and(|label| {
        label.starts_with("Add Shell(") && label.ends_with(") to allowlist? (tab)")
    }) {
        middle = &middle[1..];
    }
    middle.is_empty()
        || matches!(middle, [s] if matches!(s.as_str(),
        "Run Everything (shift+tab)" | "Run in Sandbox (shift+tab)" | "Checking Run Everything availability (loading)"))
}

fn menu(rows: &[Row<'_>], command: &str) -> bool {
    let Some(i) = rows.iter().rposition(|r| border(&r.text)) else {
        return false;
    };
    let Some(accent) = FOREGROUND.find(rows[i].raw).map(|m| m.as_str()) else {
        return false;
    };
    let body = &rows[i + 1..];
    let Some(gap) = body.iter().position(|r| r.text.trim().is_empty()) else {
        return false;
    };
    let Some(question) = body.get(gap + 1) else {
        return false;
    };
    let approve = match question.text.as_ref() {
        " Run this command?" => "Run (once) (y)",
        " Run this command outside the sandbox?" => "Run outside sandbox (once) (y)",
        _ => return false,
    };
    if !question
        .raw
        .contains(&format!("\x1b[1m{accent}{}", question.text.trim_start()))
        || !preview(&body[..gap], command, false)
    {
        return false;
    }
    let rest = &body[gap + 2..];
    let Some(start) = rest
        .iter()
        .position(|r| r.text.starts_with("    Run ") || r.text.starts_with("  → Run "))
    else {
        return false;
    };
    // Optional reason between question and dropdown. Cursor renders it dimmed
    // or as a classifier notice. Never skip arbitrary terminal transcript rows.
    if start > 8
        || rest[..start]
            .iter()
            .any(|r| !r.raw.contains("\x1b[2m") && FOREGROUND.find(r.raw).is_none())
    {
        return false;
    }
    options(&rest[start..], approve, accent)
}

fn suggestion_editor(rows: &[Row<'_>], command: &str) -> bool {
    let Some(top) = rows.iter().rposition(|r| {
        r.raw.contains("\x1b[2m┌")
            && r.text
                .trim()
                .strip_prefix('┌')
                .and_then(|s| s.strip_suffix('┐'))
                .is_some_and(border)
    }) else {
        return false;
    };
    let Some(bottom) = rows[top + 1..].iter().position(|r| {
        r.raw.contains("\x1b[2m└")
            && r.text
                .trim()
                .strip_prefix('└')
                .and_then(|s| s.strip_suffix('┘'))
                .is_some_and(border)
    }) else {
        return false;
    };
    let preceding = &rows[..top];
    let Some(end) = preceding.iter().rposition(|r| !r.text.trim().is_empty()) else {
        return false;
    };
    let Some(start) = preceding[..=end]
        .iter()
        .rposition(|r| r.text.starts_with("  $ "))
    else {
        return false;
    };
    // While editing, the dropdown has disappeared. Cursor keeps the dimmed
    // pending caption and matching command card immediately above the editor.
    let pending = &preceding[start..=end];
    let mut caption = String::new();
    for (i, row) in pending.iter().enumerate() {
        let gutter = if i == 0 { "  $ " } else { "    " };
        let Some(text) = row.text.strip_prefix(gutter) else {
            return false;
        };
        caption.push_str(text);
    }
    if caption != format!("{command} Waiting for approval...")
        || !pending.iter().any(|r| r.raw.contains("\x1b[2mWaiting"))
        || !preview(&rows[top + 1..top + 1 + bottom], command, true)
    {
        return false;
    }
    let editor = &rows[top + bottom + 2..];
    let Some(start) = editor.iter().position(|r| !r.raw.trim().is_empty()) else {
        return false;
    };
    let [first, inner @ .., last] = &editor[start..] else {
        return false;
    };
    let Some(background) = BACKGROUND.find(first.raw).map(|m| m.as_str()) else {
        return false;
    };
    first.text.trim().is_empty()
        && last.text.trim().is_empty()
        && inner
            .first()
            .is_some_and(|r| r.text.trim_start().starts_with("→ "))
        && !inner.iter().any(|r| r.text.trim().is_empty())
        && editor[start..]
            .iter()
            .all(|r| r.raw.trim_start().starts_with(background))
        && inner
            .iter()
            .any(|r| r.raw.contains("\x1b[7m") || r.raw.contains("\x1b[0;7m"))
}

pub fn cursor_shell_approval_visible(screen: &str, command: &str, already_visible: bool) -> bool {
    if screen.len() > 512 * 1024
        || command.is_empty()
        || command.len() > 4096
        || command.chars().any(char::is_control)
    {
        return false;
    }
    let lines = screen
        .trim_end_matches(['\n', '\r', ' '])
        .lines()
        .rev()
        .take(64);
    let mut rows: Vec<_> = lines
        .map(|raw| Row {
            raw,
            text: SGR.replace_all(raw, ""),
        })
        .collect();
    rows.reverse();
    menu(&rows, command) || (already_visible && suggestion_editor(&rows, command))
}

impl TmuxEngine {
    /// Capture one styled viewport for all outstanding shell calls on this pane.
    pub fn cursor_shell_approval_screen(&self, pane_id: &str) -> Result<String> {
        if !pane_id
            .strip_prefix('%')
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(EngineError::Tmux("Expected a physical pane ID".into()));
        }
        self.run_tmux_raw(&["capture-pane", "-ep", "-t", pane_id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = "sleep 3 && touch dialog-sample";
    // Control rows from Cursor 2026.12.04 as rendered by tmux capture-pane -ep.
    const MENU: &str = concat!(
        "\x1b[38;2;167;139;250m─────────────────────────────────────────────────────\n",
        "\x1b[39m $  sleep 3 && touch dialog-sample \x1b[2min .\x1b[0m\n\n",
        " \x1b[1m\x1b[38;2;167;139;250mRun this command?\x1b[0m\n",
        " \x1b[2mNot in allowlist: sleep, touch\x1b[0m\n",
        "  \x1b[38;2;167;139;250m→ \x1b[1mRun (once)\x1b[0m\x1b[38;2;167;139;250m (y)\x1b[39m\n",
        "    Add Shell(sleep), Shell(touch) to allowlist? (tab)\n",
        "    Run Everything (shift+tab)\n",
        "    Skip & tell the agent what to do instead (esc or n)\n\n"
    );
    const EDITOR: &str = concat!(
        "  $ sleep 3 && touch dialog-sample \x1b[2mWaiting for approval...\x1b[0m\n\n\n",
        " \x1b[2m┌───────────────────┐\x1b[0m\n",
        " \x1b[2m│\x1b[0m $  sleep 3 && touch dialog-sample \x1b[2min .\x1b[0m    \x1b[2m│\x1b[0m\n",
        " \x1b[2m└───────────────────┘\x1b[0m\n\n",
        " \x1b[48;2;24;24;26m                \x1b[49m\n",
        " \x1b[48;2;24;24;26m → skip this test command\x1b[7m \x1b[0m\x1b[48;2;24;24;26m       \x1b[49m\n",
        " \x1b[48;2;24;24;26m                \x1b[49m\n\n"
    );

    #[test]
    fn accepts_native_dropdown_with_selection_changes_and_visual_wraps() {
        assert!(cursor_shell_approval_visible(MENU, COMMAND, false));
        let down = MENU.replace(
            "  \x1b[38;2;167;139;250m→ \x1b[1mRun (once)\x1b[0m\x1b[38;2;167;139;250m (y)\x1b[39m",
            "    Run (once) (y)",
        ).replace(
            "    Add Shell(sleep), Shell(touch) to allowlist? (tab)",
            "  \x1b[38;2;167;139;250m→ \x1b[1mAdd Shell(sleep), Shell(touch) to allowlist?\x1b[0m\x1b[38;2;167;139;250m (tab)\x1b[39m",
        );
        assert!(cursor_shell_approval_visible(&down, COMMAND, false));
        let narrow = MENU
            .replace("allowlist? (tab)", "allowlist?\n  (tab)")
            .replace("(esc or n)", "(esc or\n  n)");
        assert!(cursor_shell_approval_visible(&narrow, COMMAND, false));
        let wrapped = MENU
            .replace("&& touch dialog-sample", "&& touch\n    dialog-sample")
            .replace("in .", "in Sign in folder");
        assert!(cursor_shell_approval_visible(&wrapped, COMMAND, false));
        assert!(!cursor_shell_approval_visible(
            &wrapped,
            "sleep 3 && touch dialog",
            false
        ));
    }

    #[test]
    fn rejects_transcript_text_truncated_controls_and_following_composer() {
        let plain = SGR.replace_all(MENU, "");
        let command_echo = plain
            .lines()
            .map(|l| format!("    \x1b[2m{l}\x1b[0m\n"))
            .collect::<String>();
        for frame in [
            plain.into_owned(),
            command_echo,
            MENU.replace("→ \x1b[1m", "  \x1b[1m"),
            MENU.replace(
                "    Run Everything",
                "  \x1b[38;2;167;139;250m→ \x1b[1mRun Everything",
            ),
            MENU.replace("Run this command?", "Run a command?"),
            MENU.lines().skip(1).collect::<Vec<_>>().join("\n"),
            MENU.lines()
                .take_while(|l| !l.contains(SKIP))
                .collect::<Vec<_>>()
                .join("\n"),
            format!("{MENU}\n \x1b[48;2;24;24;26m → Add a follow-up\x1b[49m"),
            MENU.replace("\x1b[2min .", "in ."),
            MENU.replace("in .\x1b[0m\n", "in .\x1b[0m\n    unexpected output\n"),
        ] {
            assert!(
                !cursor_shell_approval_visible(&frame, COMMAND, true),
                "{frame:?}"
            );
        }
    }

    #[test]
    fn suggestion_editor_only_extends_the_same_pending_native_decision() {
        assert!(cursor_shell_approval_visible(EDITOR, COMMAND, true));
        assert!(!cursor_shell_approval_visible(EDITOR, COMMAND, false));
        assert!(!cursor_shell_approval_visible(EDITOR, "sleep 3", true));
        assert!(!cursor_shell_approval_visible(
            &EDITOR.replace("Waiting for approval...", "Skipped"),
            COMMAND,
            true,
        ));
        assert!(!cursor_shell_approval_visible(
            &format!("{EDITOR}\n  Composer 2.5 · 6.6%"),
            COMMAND,
            true,
        ));
        let narrow = EDITOR.replace(
            "Waiting for approval...",
            "Waiting for \x1b[0m\n    \x1b[2mapproval...",
        );
        assert!(cursor_shell_approval_visible(&narrow, COMMAND, true));
    }
}
