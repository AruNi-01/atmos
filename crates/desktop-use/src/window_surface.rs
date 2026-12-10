//! Classify window AX surfaces and attach agent guidance for Electron / empty trees.
//!
//! Pure JSON transforms — unit-tested without a daemon. Uses full
//! `get_window_state` shapes (`elements`, `element_count`, `degraded_reason`).

use serde_json::{json, Value};

/// How usable the accessibility tree is for the requested window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    /// Actionable AX elements present — prefer element_token.
    AxOk,
    /// Empty tree or unresolved AX surface — pixel path only.
    AxEmpty,
    /// Very few elements (shell-only) — try token then fall back to pixel.
    AxSparse,
    /// Huge tree (Electron / Obsidian-style) — cap walk + prefer token carefully.
    AxHeavy,
}

impl SurfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AxOk => "ax_ok",
            Self::AxEmpty => "ax_empty",
            Self::AxSparse => "ax_sparse",
            Self::AxHeavy => "ax_heavy",
        }
    }
}

const HEAVY_THRESHOLD: usize = 800;
const SPARSE_THRESHOLD: usize = 3;

/// Count actionable elements from a `get_window_state` payload.
pub fn element_count(payload: &Value) -> usize {
    if let Some(n) = payload
        .get("element_count")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            payload
                .get("returned_element_count")
                .and_then(|v| v.as_u64())
        })
        .or_else(|| payload.get("total_element_count").and_then(|v| v.as_u64()))
    {
        return n as usize;
    }
    payload
        .get("elements")
        .and_then(|e| e.as_array())
        .map(|a| a.len())
        .unwrap_or(0)
}

pub fn degraded_reason(payload: &Value) -> Option<&str> {
    payload
        .get("degraded_reason")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// True when the engine (or app name) suggests a Chromium/Electron-style surface.
pub fn electron_likely(payload: &Value, app_name: Option<&str>) -> bool {
    if let Some(reason) = degraded_reason(payload) {
        let r = reason.to_ascii_lowercase();
        if r.contains("ax_window_unresolved")
            || r.contains("electron")
            || r.contains("chromium")
            || r.contains("catalyst")
        {
            return true;
        }
    }
    let name = app_name
        .or_else(|| payload.get("app_name").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_ascii_lowercase();
    // Common Electron / Chromium desktop shells (not page CDP targets).
    const HINTS: &[&str] = &[
        "slack",
        "discord",
        "code",
        "visual studio code",
        "cursor",
        "electron",
        "figma",
        "notion",
        "obsidian",
        "spotify",
        "postman",
        "1password",
        "orca",
        "chrome",
        "chromium",
        "edge",
        "brave",
        "arc",
    ];
    HINTS.iter().any(|h| name.contains(h))
}

pub fn classify_surface(payload: &Value) -> SurfaceKind {
    let count = element_count(payload);
    // Empty tree is unusable (often with degraded_reason=ax_window_unresolved).
    if count == 0 {
        return SurfaceKind::AxEmpty;
    }
    if count >= HEAVY_THRESHOLD {
        return SurfaceKind::AxHeavy;
    }
    if count <= SPARSE_THRESHOLD {
        return SurfaceKind::AxSparse;
    }
    SurfaceKind::AxOk
}

fn preferred_path(kind: SurfaceKind) -> &'static str {
    match kind {
        SurfaceKind::AxOk | SurfaceKind::AxSparse | SurfaceKind::AxHeavy => "element_token",
        SurfaceKind::AxEmpty => "pixel",
    }
}

fn next_steps(kind: SurfaceKind, electron: bool) -> Vec<&'static str> {
    match kind {
        SurfaceKind::AxEmpty => vec![
            if electron { "This window exposed no AX controls. Electron apps can render controls inside a canvas." }
            else { "This window exposed no AX controls." },
            "Read window-state --screenshot for this PID and window ID.",
            "Use pixels from that window image with the same PID and window ID. Read the window again to check the effect.",
        ],
        SurfaceKind::AxSparse => vec![
            "Use an element token when the control appears in this window's AX tree.",
            "For canvas content, use window-state --screenshot and window-local pixels.",
        ],
        SurfaceKind::AxHeavy => vec![
            "Limit the AX read with --query, --max-elements or --max-depth.",
            "Use element_token from elements[] and ui_tree_revision from that window snapshot.",
        ],
        SurfaceKind::AxOk => vec![
            "Use element_token and ui_tree_revision from the same window observation.",
            "Read changes with window-state --since <snapshot_id>; after a stale refusal observe again before acting.",
        ],
    }
}

/// First element_token in the payload for agent convenience (if any).
pub fn first_element_token(payload: &Value) -> Option<String> {
    let elements = payload.get("elements")?.as_array()?;
    for el in elements {
        if let Some(t) = el
            .get("element_token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(t.to_string());
        }
    }
    None
}

/// A delta contains only changed rows. An empty delta describes an unchanged
/// view, not an inaccessible window; classify only full reads (including fallback).
pub(crate) fn is_incremental(payload: &Value) -> bool {
    matches!(
        payload.get("since_status").and_then(Value::as_str),
        Some("diff" | "no_change")
    )
}

/// Attach `atmos_surface` guidance onto a window-state engine payload (mutates object).
pub fn enrich_window_state(payload: &mut Value, app_name: Option<&str>) {
    if is_incremental(payload) {
        return;
    }
    let kind = classify_surface(payload);
    let electron = electron_likely(payload, app_name);
    let count = element_count(payload);
    let degraded = degraded_reason(payload).map(|s| s.to_string());
    let snapshot_id = payload
        .get("snapshot_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let sample_token = first_element_token(payload);
    let steps = next_steps(kind, electron);

    let guidance = json!({
        "kind": kind.as_str(),
        "element_count": count,
        "electron_likely": electron,
        "preferred_path": preferred_path(kind),
        "degraded_reason": degraded,
        "snapshot_id": snapshot_id,
        "sample_element_token": sample_token,
        "action_ladder": [
            "background AX element_token (when elements non-empty)",
            "re-snapshot / re-screenshot",
            "background pixel (window on-screen)",
            "foreground for the exact window only when explicitly requested"
        ],
        "next_steps": steps,
        "cli_examples": match kind {
            SurfaceKind::AxEmpty => json!([
                "atmos desktop-use drive window-state --pid <pid> --window-id <id> --screenshot",
                "atmos desktop-use drive click --x <window_png_x> --y <window_png_y> --pid <pid> --window-id <id> --ui-tree-revision <revision>"
            ]),
            _ => json!([
                "atmos desktop-use drive window-state --pid <pid> --window-id <id>",
                "atmos desktop-use drive click --element-token '<token>' --pid <pid> --window-id <id>",
                "atmos desktop-use drive type --text '…' --element-token '<token>' --pid <pid> --window-id <id>"
            ]),
        },
    });

    if let Some(obj) = payload.as_object_mut() {
        obj.insert("atmos_surface".into(), guidance);
    }
}

/// Soft note for successful pixel-path clicks so agents remember the ladder.
pub fn pixel_path_note() -> Value {
    json!({
        "path": "pixel",
        "note": "Observe the target again to confirm the effect. For a window, use an element token or coordinates from its own screenshot.",
        "action_ladder": [
            "background AX element_token",
            "background pixel",
            "foreground for the exact window only when explicitly requested"
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_ax_electron_orca() {
        let mut v = json!({
            "degraded": true,
            "degraded_reason": "ax_window_unresolved: window_id 93163 …",
            "element_count": 0,
            "elements": [],
            "pid": 1,
            "window_id": 2,
        });
        assert_eq!(classify_surface(&v), SurfaceKind::AxEmpty);
        assert!(electron_likely(&v, Some("Orca")));
        enrich_window_state(&mut v, Some("Orca"));
        let s = &v["atmos_surface"];
        assert_eq!(s["kind"], "ax_empty");
        assert_eq!(s["preferred_path"], "pixel");
        assert_eq!(s["electron_likely"], true);
        assert!(s["next_steps"].as_array().unwrap().len() >= 3);
    }

    #[test]
    fn ax_ok_with_token() {
        let mut v = json!({
            "element_count": 12,
            "snapshot_id": "snap-1",
            "elements": [
                {"element_index": 0, "element_token": "tok-abc", "role": "button", "label": "OK"}
            ]
        });
        assert_eq!(classify_surface(&v), SurfaceKind::AxOk);
        enrich_window_state(&mut v, Some("Finder"));
        assert_eq!(v["atmos_surface"]["preferred_path"], "element_token");
        assert_eq!(v["atmos_surface"]["sample_element_token"], "tok-abc");
        assert_eq!(v["atmos_surface"]["snapshot_id"], "snap-1");
        assert_eq!(v["atmos_surface"]["electron_likely"], false);
    }

    #[test]
    fn classify_full_fallbacks_but_never_a_partial_tree() {
        for status in ["diff", "no_change"] {
            let mut delta = json!({"since_status":status,"tree_diff":"no change","elements":[],"ui_tree_revision":4});
            let original = delta.clone();
            enrich_window_state(&mut delta, None);
            assert_eq!(delta, original);
        }
        let mut full =
            json!({"since_status":"unknown_snapshot","elements":[{"element_token":"s00000012:7"}]});
        enrich_window_state(&mut full, None);
        assert_eq!(full["atmos_surface"]["sample_element_token"], "s00000012:7");
    }

    #[test]
    fn heavy_tree() {
        let elements: Vec<Value> = (0..900)
            .map(|i| json!({"element_index": i, "element_token": format!("t{i}")}))
            .collect();
        let v = json!({ "elements": elements, "element_count": 900 });
        assert_eq!(classify_surface(&v), SurfaceKind::AxHeavy);
        assert!(electron_likely(&v, Some("Visual Studio Code")));
    }

    #[test]
    fn sparse_shell() {
        let v = json!({
            "element_count": 2,
            "elements": [
                {"element_token": "a"},
                {"element_token": "b"}
            ]
        });
        assert_eq!(classify_surface(&v), SurfaceKind::AxSparse);
    }
}
