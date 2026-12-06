use serde_json::{json, Value};
use tracing::debug;

use super::{
    atmos_context_curl_headers, atmos_managed_guard, home_dir, hook_version_assignment,
    hook_version_header_shell, installed_status_from_versions, parse_hook_version_from_json,
    AgentHookToolStatus,
};

fn hooks_json_path() -> Option<std::path::PathBuf> {
    home_dir()
        .ok()
        .map(|h| h.join(".cursor").join("hooks.json"))
}

fn hook_url(port: u16) -> String {
    // Cursor strips double-slash comments even inside JSON strings.
    // curl uses HTTP for this loopback address without a scheme.
    format!("127.0.0.1:{port}/hooks/cursor")
}

fn hook_path_marker() -> &'static str {
    "ATMOS_MANAGED"
}

fn is_atmos_hook(hook_entry: &Value) -> bool {
    let marker = hook_path_marker();
    if let Some(cmd) = hook_entry.get("command").and_then(|c| c.as_str()) {
        return cmd.contains(marker);
    }
    false
}

fn build_stdin_cmd(port: u16, event_name: &str) -> String {
    let url = hook_url(port);
    let hook_version = hook_version_assignment();
    let hook_version_header = hook_version_header_shell();
    format!(
        r#"sh -c '{guard} && {hook_version} && curl -sf --max-time 4 -H "Content-Type: application/json" {context_headers} {hook_version_header} -H "X-Atmos-Hook-Event: {event_name}" --data-binary @- "{url}" >/dev/null 2>&1; printf "{{}}"'"#,
        guard = atmos_managed_guard(),
        hook_version = hook_version,
        context_headers = atmos_context_curl_headers(),
        hook_version_header = hook_version_header,
        url = url,
    )
}

fn build_hook_entries(port: u16) -> Value {
    json!({
        "sessionStart": [{
            "command": build_stdin_cmd(port, "sessionStart")
        }],
        "beforeSubmitPrompt": [{
            "command": build_stdin_cmd(port, "beforeSubmitPrompt")
        }],
        "preToolUse": [{
            "command": build_stdin_cmd(port, "preToolUse"),
            "matcher": "*"
        }],
        "postToolUse": [{
            "command": build_stdin_cmd(port, "postToolUse"),
            "matcher": "*"
        }],
        "postToolUseFailure": [{
            "command": build_stdin_cmd(port, "postToolUseFailure"),
            "matcher": "*"
        }],
        "subagentStart": [{
            "command": build_stdin_cmd(port, "subagentStart")
        }],
        "subagentStop": [{
            "command": build_stdin_cmd(port, "subagentStop")
        }],
        "stop": [{
            "command": build_stdin_cmd(port, "stop"),
            "loop_limit": 5
        }],
        "sessionEnd": [{
            "command": build_stdin_cmd(port, "sessionEnd")
        }]
    })
}

pub(super) fn install(port: u16) -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let cursor_dir = path.parent().unwrap();

    let detected = cursor_dir.exists() || which_exists("cursor-agent") || which_exists("cursor");
    if !detected {
        debug!("Cursor not detected (no config dir, not in PATH), skipping");
        return AgentHookToolStatus::not_detected();
    }

    if !cursor_dir.exists() {
        if let Err(e) = std::fs::create_dir_all(cursor_dir) {
            return AgentHookToolStatus::failed(path.display().to_string(), e.to_string());
        }
    }

    let path_str = path.display().to_string();

    let mut settings: Value = if path.exists() {
        match std::fs::read_to_string(&path) {
            Ok(content) => match serde_json::from_str(&content) {
                Ok(settings) => settings,
                Err(error) => return AgentHookToolStatus::failed(&path_str, error.to_string()),
            },
            Err(e) => return AgentHookToolStatus::failed(&path_str, e.to_string()),
        }
    } else {
        json!({"version": 1})
    };

    let new_hooks = build_hook_entries(port);
    let Some(settings_obj) = settings.as_object_mut() else {
        return AgentHookToolStatus::failed(
            &path_str,
            "Cursor hook configuration must be an object",
        );
    };
    let hooks_obj = settings_obj.entry("hooks").or_insert_with(|| json!({}));

    if !hooks_obj.is_object() {
        return AgentHookToolStatus::failed(&path_str, "Cursor hooks must be an object");
    }
    if let Some(hooks_map) = hooks_obj.as_object_mut() {
        if let Some(new_map) = new_hooks.as_object() {
            for (event_name, new_entries) in new_map {
                let event_arr = hooks_map.entry(event_name).or_insert_with(|| json!([]));

                if let Some(arr) = event_arr.as_array_mut() {
                    arr.retain(|entry| !is_atmos_hook(entry));
                    if let Some(new_arr) = new_entries.as_array() {
                        arr.extend(new_arr.iter().cloned());
                    }
                }
            }
        }
    }

    match write_json(&path, &settings) {
        Ok(()) => AgentHookToolStatus::success(&path_str),
        Err(e) => AgentHookToolStatus::failed(&path_str, e),
    }
}

pub(super) fn uninstall() -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) if p.exists() => p,
        _ => return AgentHookToolStatus::not_detected(),
    };

    let path_str = path.display().to_string();

    let mut settings: Value = match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str(&content) {
            Ok(settings) => settings,
            Err(error) => return AgentHookToolStatus::failed(&path_str, error.to_string()),
        },
        Err(e) => return AgentHookToolStatus::failed(&path_str, e.to_string()),
    };

    if let Some(hooks_map) = settings.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        let event_names: Vec<String> = hooks_map.keys().cloned().collect();
        for event_name in event_names {
            if let Some(arr) = hooks_map
                .get_mut(&event_name)
                .and_then(|v| v.as_array_mut())
            {
                arr.retain(|entry| !is_atmos_hook(entry));
                if arr.is_empty() {
                    hooks_map.remove(&event_name);
                }
            }
        }
        if hooks_map.is_empty() {
            settings.as_object_mut().unwrap().remove("hooks");
        }
    }

    match write_json(&path, &settings) {
        Ok(()) => AgentHookToolStatus::detected_uninstalled(&path_str),
        Err(e) => AgentHookToolStatus::failed(&path_str, e),
    }
}

pub(super) fn check() -> AgentHookToolStatus {
    let path = match hooks_json_path() {
        Some(p) => p,
        None => return AgentHookToolStatus::not_detected(),
    };

    let cursor_dir = path.parent().unwrap();
    let detected = cursor_dir.exists() || which_exists("cursor-agent") || which_exists("cursor");
    if !detected {
        return AgentHookToolStatus::not_detected();
    }

    let path_str = path.display().to_string();

    if !path.exists() {
        return AgentHookToolStatus::detected_uninstalled(path_str);
    }

    let settings: Value = match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str(&content) {
            Ok(settings) => settings,
            Err(error) => return AgentHookToolStatus::failed(&path_str, error.to_string()),
        },
        Err(e) => return AgentHookToolStatus::failed(&path_str, e.to_string()),
    };

    let installed_versions = settings
        .get("hooks")
        .and_then(|h| h.get("stop"))
        .and_then(|arr| arr.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|entry| is_atmos_hook(entry))
                .map(parse_hook_version_from_json)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    installed_status_from_versions(path_str, installed_versions)
}

fn write_json(path: &std::path::Path, value: &Value) -> std::result::Result<(), String> {
    let content = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(path, content).map_err(|e| e.to_string())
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

    #[cfg(unix)]
    #[test]
    fn cursor_here_document_is_delivered_to_the_hook_and_returns_neutral_json() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let curl = dir.path().join("curl");
        std::fs::write(&curl, "#!/bin/sh\ncat > \"$CAPTURED_INPUT\"\n").unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o700)).unwrap();
        let captured = dir.path().join("input");
        let json = r#"{"hook_event_name":"stop","status":"completed"}"#;
        let shell = format!(
            "{} <<'CURSOR_HOOK_EOF'\n{json}\nCURSOR_HOOK_EOF",
            build_stdin_cmd(4310, "stop")
        );
        let result = Command::new("/bin/sh")
            .arg("-c")
            .arg(shell)
            .env("ATMOS_MANAGED", "1")
            .env("CAPTURED_INPUT", &captured)
            .env("PATH", format!("{}:/bin:/usr/bin", dir.path().display()))
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, b"{}");
        assert_eq!(std::fs::read_to_string(captured).unwrap().trim_end(), json);
    }

    #[test]
    fn all_hooks_survive_cursors_jsonc_comment_stripping() {
        let config = json!({ "version": 1, "hooks": build_hook_entries(4310) });
        let raw = serde_json::to_string_pretty(&config).unwrap();
        let parsed_as_cursor_reads_it = raw
            .lines()
            .map(|line| line.split("//").next().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            serde_json::from_str::<Value>(&parsed_as_cursor_reads_it).unwrap(),
            config
        );
    }

    #[test]
    fn prompt_and_tool_hooks_forward_stdin() {
        let entries = build_hook_entries(4310);
        for event in ["beforeSubmitPrompt", "preToolUse", "postToolUse"] {
            let cmd = entries[event][0]["command"].as_str().unwrap();
            assert!(cmd.starts_with("sh -c "), "{event}: {cmd}");
            assert!(cmd.contains("--data-binary @-"), "{event}: {cmd}");
            assert!(
                !cmd.contains(&format!(r#"{{"hook_event_name":"{event}"}}"#)),
                "{event}: {cmd}"
            );
        }
    }
}
