#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use tracing::{debug, info};

use super::{home_dir, installed_status_from_content, AgentHookToolStatus, CURRENT_HOOK_VERSION};

const CONFIG_MARKER_PREFIX: &str = "# ATMOS_MANAGED hook:";
const SCRIPT_MARKER: &str = "# Atmos agent hook script";
const HOOK_EVENTS: [&str; 8] = [
    "on_session_start",
    "pre_llm_call",
    "pre_tool_call",
    "post_tool_call",
    "pre_approval_request",
    "post_approval_response",
    "post_llm_call",
    "on_session_end",
];

fn hermes_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HERMES_HOME")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| home_dir().ok().map(|home| home.join(".hermes")))
}

fn config_path() -> Option<std::path::PathBuf> {
    hermes_home().map(|home| home.join("config.yaml"))
}

fn hook_script_path() -> Option<std::path::PathBuf> {
    hermes_home().map(|home| home.join("agent-hooks").join("atmos-hook.sh"))
}

fn hook_url(port: u16) -> String {
    format!("http://localhost:{}/hooks/hermes", port)
}

fn build_hook_script(port: u16) -> String {
    let url = hook_url(port);
    format!(
        r#"#!/bin/sh
# Atmos agent hook script
ATMOS_HOOK_VERSION={hook_version}
[ "${{ATMOS_MANAGED:-}}" = "1" ] || exit 0

curl -sf --max-time 4 -X POST \
  -H 'Content-Type: application/json' \
  -H "X-Atmos-Context: ${{ATMOS_CONTEXT_ID:-}}" \
  -H "X-Atmos-Pane: ${{ATMOS_PANE_ID:-}}" \
  -H "X-Atmos-Terminal-Kind: ${{ATMOS_TERMINAL_KIND:-}}" \
  -H "X-Atmos-Side-Chat-Id: ${{ATMOS_SIDE_CHAT_ID:-}}" \
  -H "X-Atmos-Source-Pane: ${{ATMOS_SOURCE_PANE_ID:-}}" \
  -H "X-Atmos-Hook-Version: $ATMOS_HOOK_VERSION" \
  --data-binary @- \
  '{url}' >/dev/null 2>&1 || true
"#,
        url = url,
        hook_version = CURRENT_HOOK_VERSION,
    )
}

fn build_hook_entry(event: &str, script_path: &std::path::Path, indent: usize) -> Vec<String> {
    let spaces = " ".repeat(indent);
    let command = serde_json::Value::String(shell_quote_str(&script_path.to_string_lossy()));
    vec![
        format!("{spaces}{CONFIG_MARKER_PREFIX} {event}"),
        format!("{spaces}- command: {command}"),
        format!("{spaces}  timeout: 5"),
    ]
}

pub(super) fn install(port: u16) -> AgentHookToolStatus {
    let config_file = match config_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };
    let script_file = match hook_script_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let hermes_dir = config_file.parent().unwrap();
    let has_config = hermes_dir.exists();
    let has_binary = which_exists("hermes");
    if !has_config && !has_binary {
        debug!("Hermes not detected (no config dir, not in PATH), skipping");
        return AgentHookToolStatus::not_detected();
    }

    let path_str = config_file.display().to_string();

    if let Some(script_dir) = script_file.parent() {
        if let Err(e) = std::fs::create_dir_all(script_dir) {
            return AgentHookToolStatus::failed(&path_str, e.to_string());
        }
    }
    if let Err(e) = std::fs::create_dir_all(hermes_dir) {
        return AgentHookToolStatus::failed(&path_str, e.to_string());
    }

    let current_config = if config_file.exists() {
        match std::fs::read_to_string(&config_file) {
            Ok(content) => content,
            Err(e) => return AgentHookToolStatus::failed(&path_str, e.to_string()),
        }
    } else {
        String::new()
    };
    let next_config = match edit_config(&current_config, &script_file, true) {
        Ok(next) => next,
        Err(error) => return AgentHookToolStatus::failed(&path_str, error),
    };

    if let Err(error) = check_script_owner(&script_file) {
        return AgentHookToolStatus::failed(&path_str, error);
    }
    let script = build_hook_script(port);
    if let Err(e) = std::fs::write(&script_file, script) {
        return AgentHookToolStatus::failed(&path_str, e.to_string());
    }
    if let Err(e) = make_executable(&script_file) {
        return AgentHookToolStatus::failed(&path_str, e);
    }

    if next_config != current_config {
        if let Err(e) = std::fs::write(&config_file, next_config) {
            return AgentHookToolStatus::failed(&path_str, e.to_string());
        }
    }

    info!(
        "Hermes shell hooks installed at {} and {}. Restart Hermes to activate.",
        path_str,
        script_file.display()
    );
    AgentHookToolStatus::success(path_str)
}

pub(super) fn uninstall() -> AgentHookToolStatus {
    let config_file = match config_path() {
        Some(p) if p.exists() => p,
        _ => return AgentHookToolStatus::not_detected(),
    };

    let path_str = config_file.display().to_string();
    let config = match std::fs::read_to_string(&config_file) {
        Ok(content) => content,
        Err(e) => return AgentHookToolStatus::failed(&path_str, e.to_string()),
    };

    let script_file = config_file
        .parent()
        .unwrap()
        .join("agent-hooks/atmos-hook.sh");
    if let Err(error) = check_script_owner(&script_file) {
        return AgentHookToolStatus::failed(&path_str, error);
    }
    let next_config = match edit_config(&config, &script_file, false) {
        Ok(next) => next,
        Err(error) => return AgentHookToolStatus::failed(&path_str, error),
    };
    if next_config != config {
        if let Err(e) = std::fs::write(&config_file, next_config) {
            return AgentHookToolStatus::failed(&path_str, e.to_string());
        }
    }

    if let Some(script_file) = hook_script_path() {
        if script_file.exists() {
            let should_remove = std::fs::read_to_string(&script_file)
                .map(|content| content.lines().nth(1) == Some(SCRIPT_MARKER))
                .unwrap_or(false);
            if should_remove {
                let _ = std::fs::remove_file(script_file);
            }
        }
    }

    AgentHookToolStatus::detected_uninstalled(path_str)
}

pub(super) fn check() -> AgentHookToolStatus {
    let config_file = match config_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let hermes_dir = config_file.parent().unwrap();
    let has_config = hermes_dir.exists();
    let has_binary = which_exists("hermes");
    if !has_config && !has_binary {
        return AgentHookToolStatus::not_detected();
    }

    let path_str = config_file.display().to_string();
    let Some(script_file) = hook_script_path() else {
        return AgentHookToolStatus::not_detected();
    };
    let config_installed = std::fs::read_to_string(&config_file).is_ok_and(|content| {
        // Use the same scoped command matcher as uninstall, without writing.
        edit_config(&content, &script_file, false).is_ok_and(|without| without != content)
    });
    let script_content = std::fs::read_to_string(script_file).ok();
    let script_installed = script_content
        .as_deref()
        .map(|content| content.lines().nth(1) == Some(SCRIPT_MARKER))
        .unwrap_or(false);

    installed_status_from_content(
        path_str,
        config_installed && script_installed,
        script_content.as_deref().unwrap_or_default(),
    )
}

fn check_script_owner(path: &std::path::Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta)
            if meta.file_type().is_file()
                && std::fs::read_to_string(path)
                    .is_ok_and(|s| s.lines().nth(1) == Some(SCRIPT_MARKER)) =>
        {
            Ok(())
        }
        Ok(_) => Err(format!("Another script already uses {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn matches_key(line: &str, indent: usize, key: &str) -> bool {
    indentation(line) == indent
        && line
            .split_once(':')
            .is_some_and(|(name, _)| decode_scalar(name.trim()) == key)
}

// Keep comments, unrelated settings and user hooks verbatim. Hermes may save its
// lists at the mapping key's indentation and strip Atmos's marker comments.
fn edit_config(current: &str, script: &std::path::Path, install: bool) -> Result<String, String> {
    let mut lines: Vec<String> = current.lines().map(str::to_owned).collect();
    if lines.iter().any(|line| {
        is_content(line)
            && indentation(line) == 0
            && (line.starts_with(['{', '[', '?', '&', '*', '!', '%']) || line.trim() == "...")
    }) {
        return Err("Expected a YAML block mapping for the Hermes configuration".into());
    }
    let hooks = lines.iter().position(|line| matches_key(line, 0, "hooks"));
    let start = match hooks {
        Some(i) => {
            if install {
                expand_empty_block(&mut lines[i], "hooks")?;
            }
            i + 1
        }
        None if !install => return Ok(current.to_owned()),
        None => {
            lines.push("hooks:".into());
            lines.len()
        }
    };
    let end = lines[start..]
        .iter()
        .position(|s| is_content(s) && !s.starts_with(' '))
        .map_or(lines.len(), |i| start + i);
    let mut section: Vec<String> = lines.drain(start..end).collect();
    let key_indent = section
        .iter()
        .find(|s| is_content(s))
        .map_or(2, |s| indentation(s));
    let shell_command = shell_quote_str(&script.to_string_lossy());
    let mut removed_any = false;
    for event in HOOK_EVENTS {
        let prefix = format!("{}{}:", " ".repeat(key_indent), event);
        let Some(key) = section
            .iter()
            .position(|s| matches_key(s, key_indent, event))
        else {
            if install {
                section.push(prefix);
                section.extend(build_hook_entry(event, script, key_indent + 2));
            }
            continue;
        };
        if install {
            expand_empty_block(&mut section[key], event)?;
        }
        let end = section[key + 1..]
            .iter()
            .position(|s| {
                is_content(s) && indentation(s) <= key_indent && !s.trim_start().starts_with('-')
            })
            .map_or(section.len(), |n| key + 1 + n);

        let mut entries = Vec::new();
        let mut i = key + 1;
        let mut removed = false;
        while i < end {
            let marked = section[i].trim() == format!("{CONFIG_MARKER_PREFIX} {event}");
            let command_index = i + usize::from(marked);
            if command_index < end {
                let line = &section[command_index];
                let owned = line
                    .trim_start()
                    .strip_prefix("- command:")
                    .is_some_and(|value| {
                        let command = decode_scalar(value.trim());
                        command == shell_command
                            || (marked && command.ends_with("/agent-hooks/atmos-hook.sh'"))
                    });
                if owned {
                    removed = true;
                    removed_any = true;
                    i = command_index + 1;
                    if i < end
                        && indentation(&section[i]) > indentation(line)
                        && section[i].trim() == "timeout: 5"
                    {
                        i += 1;
                    }
                    continue;
                }
            }
            entries.push(section[i].clone());
            i += 1;
        }
        if install {
            let indent = entries
                .iter()
                .find(|s| is_content(s))
                .map_or(key_indent + 2, |s| indentation(s));
            entries.splice(0..0, build_hook_entry(event, script, indent));
        }
        if !install && removed && entries.is_empty() {
            section.drain(key..end);
        } else {
            section.splice(key + 1..end, entries);
        }
    }
    if !install && !removed_any {
        return Ok(current.to_owned());
    }
    lines.splice(start..start, section);
    let ending = if current.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = lines.join(ending);
    if current.is_empty() || current.ends_with('\n') {
        text.push_str(ending);
    }
    Ok(text)
}

fn is_content(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && !trimmed.starts_with('#')
}

fn indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn expand_empty_block(line: &mut String, name: &str) -> Result<(), String> {
    let (key, value) = line.split_once(':').expect("matched key");
    let (value, comment) = value
        .split_once('#')
        .map_or((value, None), |(v, c)| (v, Some(c)));
    match value.trim() {
        "" => Ok(()),
        "{}" | "[]" | "null" | "~" => {
            *line = format!(
                "{key}:{}",
                comment.map_or(String::new(), |c| format!(" #{c}"))
            );
            Ok(())
        }
        _ => Err(format!(
            "Cannot add Atmos hooks to inline YAML in {name} without changing existing entries"
        )),
    }
}

fn decode_scalar(raw: &str) -> String {
    if let Ok(decoded) = serde_json::from_str::<String>(raw) {
        return decoded;
    }
    if let Some(single) = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return single.replace("''", "'");
    }
    raw.to_owned()
}

#[cfg(unix)]
fn make_executable(path: &std::path::Path) -> std::result::Result<(), String> {
    let mut perms = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .permissions();
    perms.set_mode(perms.mode() | 0o700);
    std::fs::set_permissions(path, perms).map_err(|error| error.to_string())
}

#[cfg(not(unix))]
fn make_executable(path: &std::path::Path) -> std::result::Result<(), String> {
    std::fs::metadata(path)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn shell_quote_str(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

fn which_exists(cmd: &str) -> bool {
    std::process::Command::new("which")
        .arg(cmd)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_config_entries_preserves_existing_hooks() {
        let current = "model: hermes\nhooks:\n  post_tool_call:\n    - command: old\n";

        let next = edit_config(current, std::path::Path::new("/tmp/atmos-hook.sh"), true).unwrap();

        assert!(next.contains(CONFIG_MARKER_PREFIX));
        assert!(next.contains("    - command: old"));
        assert_eq!(next.matches("hooks:").count(), 1);
        assert_eq!(next.matches("post_tool_call:").count(), 1);
    }

    #[test]
    fn install_config_entries_creates_hooks_section() {
        let next = edit_config(
            "model: hermes\n",
            std::path::Path::new("/tmp/atmos-hook.sh"),
            true,
        )
        .unwrap();

        assert!(next.contains("hooks:\n"));
        assert!(next.contains(CONFIG_MARKER_PREFIX));
    }

    #[test]
    fn repairs_legacy_duplicates_and_preserves_indentless_user_hooks() {
        let script = std::path::Path::new("/opt/hermes/agent-hooks/atmos-hook.sh");
        let before = r#"nested:
  hooks:
    untouched: []
hooks:
  pre_tool_call:
    # ATMOS_MANAGED hook: pre_tool_call
    - command: "'/opt/hermes/agent-hooks/atmos-hook.sh'"
      timeout: 5
  - command: '''/opt/hermes/agent-hooks/atmos-hook.sh'''
    timeout: 5
  - command: user-hook
    timeout: 30
    matcher: terminal
# keep this comment
other: 7
"#;
        let next = edit_config(before, script, true).unwrap();
        assert!(
            next.contains("  pre_tool_call:\n  # ATMOS_MANAGED hook: pre_tool_call\n  - command:")
        );
        assert_eq!(next.matches("atmos-hook.sh").count(), HOOK_EVENTS.len());
        assert_eq!(edit_config(&next, script, true).unwrap(), next);
        let removed = edit_config(&next, script, false).unwrap();
        assert!(!removed.contains("atmos-hook.sh"));
        assert!(removed.contains(
            "  pre_tool_call:\n  - command: user-hook\n    timeout: 30\n    matcher: terminal"
        ));
        assert!(removed.contains("nested:\n  hooks:\n    untouched: []"));
        assert!(removed.contains("# keep this comment"));
    }

    #[test]
    fn quoted_yaml_keys_and_existing_user_scripts_survive_refresh() {
        let input = "\"hooks\":\n  'pre_tool_call':\n  - command: keep-this-hook\n";
        let script = std::path::Path::new("/opt/hermes/agent-hooks/atmos-hook.sh");
        let next = edit_config(input, script, true).unwrap();
        assert_eq!(next.matches("hooks\":").count(), 1);
        assert!(!next
            .lines()
            .any(|line| line == "hooks:" || line == "  pre_tool_call:"));
        assert_eq!(edit_config(&next, script, false).unwrap(), input);
        let root = tempfile::tempdir().unwrap();
        let foreign = root.path().join("atmos-hook.sh");
        std::fs::write(&foreign, "#!/bin/sh\necho mine").unwrap();
        assert!(check_script_owner(&foreign).is_err());
        assert_eq!(
            std::fs::read_to_string(&foreign).unwrap(),
            "#!/bin/sh\necho mine"
        );
    }

    #[test]
    fn stale_script_mentions_outside_registered_hook_commands_are_untouched() {
        let script = std::path::Path::new("/opt/hermes/agent-hooks/atmos-hook.sh");
        let config = "# ATMOS_MANAGED hook: pre_tool_call\r\nother: /opt/hermes/agent-hooks/atmos-hook.sh\nhooks:\n  pre_tool_call:\n    - command: echo /opt/hermes/agent-hooks/atmos-hook.sh\n";
        assert_eq!(edit_config(config, script, false).unwrap(), config);
    }

    #[test]
    fn hook_script_forwards_stdin_payload() {
        let script = build_hook_script(4310);
        assert!(script.contains(r#"--data-binary @-"#), "{script}");
        assert!(!script.contains(r#"{"hook_event_name""#), "{script}");
    }

    #[test]
    fn remove_config_block_is_idempotent() {
        let current = edit_config(
            "hooks:\n  post_tool_call:\n    - command: old\n",
            std::path::Path::new("/tmp/atmos-hook.sh"),
            true,
        )
        .unwrap();

        let once =
            edit_config(&current, std::path::Path::new("/tmp/atmos-hook.sh"), false).unwrap();
        let twice = edit_config(&once, std::path::Path::new("/tmp/atmos-hook.sh"), false).unwrap();

        assert_eq!(once, twice);
        assert!(!once.contains(CONFIG_MARKER_PREFIX));
        assert!(once.contains("    - command: old"));
    }
}
