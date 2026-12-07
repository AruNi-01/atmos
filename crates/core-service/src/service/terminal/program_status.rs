use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramState {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramBlockKind {
    Permission,
    Question,
    Auth,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalProgramStatus {
    pub app: Option<String>,
    pub state: ProgramState,
    pub kind: Option<ProgramBlockKind>,
}

#[derive(Debug)]
pub(super) struct ProgramReport {
    id: String,
    /// None represents an explicit clear (including descendants).
    value: Option<TerminalProgramStatus>,
}

impl ProgramReport {
    pub fn parse(body: &str) -> Option<Self> {
        let mut id = "";
        let mut app = None;
        let mut state = None;
        let mut kind = None;
        for pair in body.split(':') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key.len() > 16 {
                return None;
            }
            if !key.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            if key == "id" && !valid_id(value) {
                return None;
            }
            // An invalid encoded text field invalidates the whole update.
            match key {
                "title" => {
                    validate_text(value, 256, 192)?;
                    continue;
                }
                "msg" => {
                    validate_text(value, 2732, 2048)?;
                    continue;
                }
                _ => {}
            }
            if !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
            {
                continue;
            }
            match key {
                "state" => state = Some(value),
                "app" => {
                    if value.len() > 32 {
                        return None;
                    }
                    app = valid_segment(value).then_some(value);
                }
                "kind" => {
                    kind = match value {
                        "permission" => Some(ProgramBlockKind::Permission),
                        "question" => Some(ProgramBlockKind::Question),
                        "auth" => Some(ProgramBlockKind::Auth),
                        _ => None,
                    };
                }
                "id" => id = value,
                _ => {}
            }
        }
        let state = match state? {
            "idle" => ProgramState::Idle,
            "working" => ProgramState::Working,
            "blocked" => ProgramState::Blocked,
            "done" => ProgramState::Done,
            "error" => ProgramState::Error,
            "clear" => {
                return Some(Self {
                    id: id.to_owned(),
                    value: None,
                })
            }
            _ => return None,
        };
        Some(Self {
            id: id.to_owned(),
            value: Some(TerminalProgramStatus {
                app: app.map(str::to_owned),
                state,
                kind: if state == ProgramState::Blocked {
                    kind
                } else {
                    None
                },
            }),
        })
    }
}

fn validate_text(value: &str, encoded_limit: usize, decoded_limit: usize) -> Option<()> {
    if value.len() > encoded_limit {
        return None;
    }
    let engine = if value.ends_with('=') {
        STANDARD
    } else {
        STANDARD_NO_PAD
    };
    let bytes = engine.decode(value).ok()?;
    if bytes.len() > decoded_limit
        || std::str::from_utf8(&bytes)
            .ok()?
            .chars()
            .any(char::is_control)
    {
        return None;
    }
    Some(())
}

fn valid_segment(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

fn valid_id(id: &str) -> bool {
    id.len() <= 128 && id.split('/').count() <= 8 && id.split('/').all(valid_segment)
}

/// A small LRU in report order. The protocol caps a pane at 256 records.
#[derive(Default)]
pub(super) struct ProgramRecords {
    entries: Vec<ProgramEntry>,
}

struct ProgramEntry {
    id: String,
    status: TerminalProgramStatus,
    // Last explicit identity for this record's lifetime, separate from its wire fields.
    last_app: Option<String>,
}

impl ProgramRecords {
    pub fn apply(&mut self, report: ProgramReport) {
        let Some(status) = report.value else {
            self.entries.retain(|entry| {
                !report.id.is_empty()
                    && entry.id != report.id
                    && !entry
                        .id
                        .strip_prefix(&report.id)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            });
            return;
        };
        let previous_app =
            if let Some(at) = self.entries.iter().position(|entry| entry.id == report.id) {
                self.entries.remove(at).last_app
            } else {
                if self.entries.len() == 256 {
                    self.entries.remove(0);
                }
                None
            };
        self.entries.push(ProgramEntry {
            id: report.id,
            last_app: status.app.clone().or(previous_app),
            status,
        });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn prompt(&mut self) {
        self.entries
            .retain(|entry| matches!(entry.status.state, ProgramState::Done | ProgramState::Error));
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Return the wire projection and the identity established by this record or its lineage.
    pub fn current(&self) -> Option<(TerminalProgramStatus, Option<String>)> {
        let root = self.entries.iter().find(|entry| entry.id.is_empty());
        // A child awaiting input must stay visible even when the main agent is working.
        let selected = self
            .entries
            .iter()
            .rev()
            .find(|e| e.status.state == ProgramState::Blocked)
            .or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find(|e| e.status.state == ProgramState::Working)
            })
            .or(root)
            .or_else(|| self.entries.last())?;
        let mut result = selected.status.clone();
        // The latest wire record remains a whole replacement. Remembered names
        // are used only by the host's Agent projection, never added to that record.
        let mut last_app = selected.last_app.as_ref();
        if let Some(app) = root.and_then(|e| e.status.app.as_ref()) {
            result.app = Some(app.clone());
        } else {
            let mut id = selected.id.as_str();
            while result.app.is_none() {
                let Some((parent, _)) = id.rsplit_once('/') else {
                    break;
                };
                id = parent;
                if let Some(ancestor) = self.entries.iter().find(|entry| entry.id == id) {
                    result.app.clone_from(&ancestor.status.app);
                    last_app = last_app.or(ancestor.last_app.as_ref());
                }
            }
        }
        let identity = result
            .app
            .clone()
            .or_else(|| last_app.cloned())
            .or_else(|| root.and_then(|e| e.last_app.clone()));
        Some((result, identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(records: &mut ProgramRecords, wire: &str) {
        records.apply(ProgramReport::parse(wire).unwrap());
    }

    #[test]
    fn bounded_and_untrusted_fields_are_validated_before_mutation() {
        for bad in [
            "?",
            "state=ready",
            "state=clear:id=",
            "state=done:id=a//b",
            "state=done:id=a/b/c/d/e/f/g/h/i",
            "state=working:title=YQo=",
            "state=done:msg=//8=",
            "state=done:title=Y@==",
            "state=done:msg=a",
            "state=done:abcdefghijklmnopq=x",
        ] {
            assert!(ProgramReport::parse(bad).is_none(), "{bad}");
        }
        for bad in [
            format!("state=idle:app={}", "a".repeat(33)),
            format!("state=done:id={}", "x".repeat(33)),
            format!("state=done:title={}", STANDARD.encode("a".repeat(193))),
            format!("state=done:msg={}", STANDARD.encode("a".repeat(2049))),
        ] {
            assert!(ProgramReport::parse(&bad).is_none());
        }
        let mut records = ProgramRecords::default();
        report(
            &mut records,
            " state = idle :unknown=x:bad:state=blocked:app=arbitrary-CLI.1+:kind=question:msg=SGk",
        );
        let (status, _) = records.current().unwrap();
        assert_eq!(status.state, ProgramState::Blocked);
        assert_eq!(status.app.as_deref(), Some("arbitrary-CLI.1+"));
        assert_eq!(status.kind, Some(ProgramBlockKind::Question));
        report(&mut records, "state=working:kind=question");
        let (status, _) = records.current().unwrap();
        assert_eq!((status.app, status.kind), (None, None));
    }

    #[test]
    fn projection_keeps_root_identity_and_clears_only_addressed_subtrees() {
        let mut records = ProgramRecords::default();
        report(&mut records, "state=idle:app=pi");
        report(&mut records, "state=working:id=build2:app=compiler");
        report(
            &mut records,
            "state=blocked:id=build/check:app=foreign:kind=permission",
        );
        let (status, _) = records.current().unwrap();
        assert_eq!(status.state, ProgramState::Blocked);
        assert_eq!(status.app.as_deref(), Some("pi"));
        assert_eq!(status.kind, Some(ProgramBlockKind::Permission));
        report(&mut records, "state=clear:id=build");
        assert_eq!(records.current().unwrap().0.state, ProgramState::Working);
        report(&mut records, "state=clear:id=build2");
        assert_eq!(records.current().unwrap().0.state, ProgramState::Idle);
        report(&mut records, "state=clear");
        assert!(records.current().is_none());
        report(&mut records, "state=idle");
        report(&mut records, "id=task:state=idle:app=parent");
        report(&mut records, "id=task/child:state=working:app=child");
        assert_eq!(records.current().unwrap().0.app.as_deref(), Some("child"));
        report(&mut records, "id=task/child:state=idle");
        report(&mut records, "id=task/child/deeper:state=blocked:kind=auth");
        assert_eq!(records.current().unwrap().0.app.as_deref(), Some("parent"));
    }

    #[test]
    fn anonymous_siblings_and_reused_record_ids_do_not_borrow_another_reporter() {
        let mut records = ProgramRecords::default();
        report(&mut records, "state=working:id=one:app=pi");
        report(&mut records, "state=idle:id=one");
        assert_eq!(records.current().unwrap().1.as_deref(), Some("pi"));
        report(&mut records, "state=working:id=two");
        assert_eq!(records.current().unwrap().1, None);
        report(&mut records, "state=clear:id=one");
        report(&mut records, "state=blocked:id=one:kind=permission");
        assert_eq!(records.current().unwrap().1, None);
    }

    #[test]
    fn record_cap_evicts_the_least_recently_updated_id() {
        let mut records = ProgramRecords::default();
        for i in 0..256 {
            report(&mut records, &format!("state=idle:id={i}"));
        }
        report(&mut records, "state=working:id=0");
        report(&mut records, "state=done:id=256");
        assert_eq!(records.entries.len(), 256);
        assert_eq!(records.entries.first().unwrap().id, "2");
        assert_eq!(records.current().unwrap().0.state, ProgramState::Working);
        records.prompt();
        assert_eq!(records.current().unwrap().0.state, ProgramState::Done);
    }
}
