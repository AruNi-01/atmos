//! Decode terminal metadata from raw PTY bytes.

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

/// A validated OSC 7501 update for one record.
#[derive(Debug)]
pub struct ProgramReport {
    pub id: String,
    /// None represents an explicit clear (including descendants).
    pub value: Option<TerminalProgramStatus>,
}

impl ProgramReport {
    /// Decode the payload after OSC 7501 framing and byte limits have been checked.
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

const MAX_OSC_BODY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShimKind {
    /// Real shell preexec/precmd.
    Shell,
    /// Synthetic reattach command.
    Reattach,
}

#[derive(Debug)]
pub enum OscEvent {
    Program(ProgramReport),
    Reset,
    Prompt,
    Title(TitleSequence),
}

#[derive(Debug)]
pub enum TitleSequence {
    WindowTitle(String),
    Shim {
        kind: ShimKind,
        start: bool,
        payload: String,
    },
}

/// Stateful decoder for successive chunks from one terminal stream.
#[derive(Default)]
pub struct OscScanner {
    state: Scan,
    code: u32,
    digits: u8,
    body: Vec<u8>,
    overflow: bool,
}

#[derive(Default, Clone, Copy)]
enum Scan {
    #[default]
    Ground,
    Esc,
    Code,
    Body,
    BodyEsc,
    // Opaque APC, DCS, PM and SOS payloads end at ST or cancellation.
    ControlString,
    ControlStringEsc,
}

impl OscScanner {
    pub fn push(&mut self, data: &[u8]) -> Vec<OscEvent> {
        let mut hits = Vec::new();
        for &byte in data {
            match self.state {
                Scan::Ground => {
                    if byte == 0x1b {
                        self.state = Scan::Esc;
                    }
                }
                Scan::Esc => {
                    if byte == b']' {
                        self.state = Scan::Code;
                        self.code = 0;
                        self.digits = 0;
                        self.body.clear();
                        self.overflow = false;
                    } else if matches!(byte, b'P' | b'_' | b'^' | b'X') {
                        self.state = Scan::ControlString;
                    } else {
                        if byte == b'c' {
                            hits.push(OscEvent::Reset);
                        }
                        self.state = Scan::Ground;
                    }
                }
                Scan::Code => {
                    if byte.is_ascii_digit() {
                        self.code = self
                            .code
                            .saturating_mul(10)
                            .saturating_add((byte - b'0') as u32);
                        self.digits = self.digits.saturating_add(1);
                        if self.digits > 6 {
                            self.reset();
                        }
                    } else if byte == b';' && self.digits > 0 {
                        self.state = Scan::Body;
                    } else {
                        self.reset();
                    }
                }
                Scan::Body => {
                    if matches!(byte, 0x18 | 0x1a) {
                        self.reset();
                    } else if byte == 0x07 {
                        self.finish(&mut hits, 1);
                    } else if byte == 0x1b {
                        self.state = Scan::BodyEsc;
                    } else {
                        let limit = if self.code == 7501 {
                            4096 - 8
                        } else {
                            MAX_OSC_BODY
                        };
                        if self.body.len() < limit {
                            self.body.push(byte);
                        } else {
                            self.overflow = true;
                        }
                    }
                }
                Scan::ControlString => match byte {
                    0x1b => self.state = Scan::ControlStringEsc,
                    0x18 | 0x1a => self.reset(),
                    _ => {}
                },
                Scan::ControlStringEsc => match byte {
                    b'\\' | 0x18 | 0x1a => self.reset(),
                    0x1b => {}
                    _ => self.state = Scan::ControlString,
                },
                Scan::BodyEsc => {
                    if byte == b'\\' {
                        self.finish(&mut hits, 2);
                    } else {
                        self.reset();
                    }
                }
            }
        }
        hits
    }

    fn finish(&mut self, hits: &mut Vec<OscEvent>, terminator_len: usize) {
        let code = self.code;
        if code == 7501
            && (self.overflow
                || 3 + self.digits as usize + self.body.len() + terminator_len > 4096
                || !self.body.is_ascii())
        {
            self.reset();
            return;
        }
        let body = String::from_utf8_lossy(&self.body).to_string();
        self.reset();
        if let Some(hit) = decode_osc(code, &body) {
            hits.push(hit);
        }
    }

    fn reset(&mut self) {
        self.state = Scan::Ground;
        self.code = 0;
        self.digits = 0;
        self.body.clear();
    }
}

fn decode_osc(code: u32, body: &str) -> Option<OscEvent> {
    match code {
        0 | 2 => Some(OscEvent::Title(TitleSequence::WindowTitle(body.to_owned()))),
        7501 => ProgramReport::parse(body).map(OscEvent::Program),
        133 if body.split(';').next() == Some("A") => Some(OscEvent::Prompt),
        9998 | 9999 => {
            let (kind_name, payload) = body.split_once(':')?;
            let start = match kind_name {
                "CMD_START" => true,
                "CMD_END" => false,
                _ => return None,
            };
            Some(OscEvent::Title(TitleSequence::Shim {
                kind: if code == 9999 {
                    ShimKind::Shell
                } else {
                    ShimKind::Reattach
                },
                start,
                payload: payload.to_string(),
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_only_valid_bounded_program_fields() {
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
        let status = ProgramReport::parse(
            " state = idle :unknown=x:bad:state=blocked:app=arbitrary-CLI.1+:kind=question:msg=SGk",
        )
        .unwrap()
        .value
        .unwrap();
        assert_eq!(status.state, ProgramState::Blocked);
        assert_eq!(status.app.as_deref(), Some("arbitrary-CLI.1+"));
        assert_eq!(status.kind, Some(ProgramBlockKind::Question));
        let status = ProgramReport::parse("state=working:kind=question")
            .unwrap()
            .value
            .unwrap();
        assert_eq!((status.app, status.kind), (None, None));
    }

    #[test]
    fn oversized_report_is_discarded_without_truncating_or_losing_next_title() {
        let mut scanner = OscScanner::default();
        for (terminator, limit) in [("\x07", 4088), ("\x1b\\", 4087)] {
            let mut body = String::from("state=working:future=");
            body.push_str(&"A".repeat(limit - body.len()));
            assert!(matches!(
                scanner
                    .push(format!("\x1b]7501;{body}{terminator}").as_bytes())
                    .as_slice(),
                [OscEvent::Program(_)]
            ));
            assert!(
                matches!(scanner.push(format!("\x1b]7501;{body}x{terminator}\x1b]0;Next\x07").as_bytes()).as_slice(), [OscEvent::Title(TitleSequence::WindowTitle(title))] if title == "Next")
            );
        }
    }

    #[test]
    fn opaque_and_cancelled_controls_cannot_change_the_pane_report() {
        let mut scanner = OscScanner::default();
        for kind in ['P', '_', 'X', '^'] {
            let wrapped = format!("\x1b{kind}payload\x1b]7501;state=done\x07\x1bc\x1b\\");
            assert!(scanner.push(wrapped.as_bytes()).is_empty());
        }
        assert!(scanner
            .push(b"\x1b]7501;state=working\x18:app=pi\x07")
            .is_empty());
        assert!(matches!(
            scanner.push(b"\x1b]7501;state=done\x07").as_slice(),
            [OscEvent::Program(_)]
        ));
    }

    #[test]
    fn scanner_joins_split_shim_osc() {
        let mut scanner = OscScanner::default();
        assert!(scanner.push(b"\x1b]9999;CMD_STA").is_empty());
        let hits = scanner.push(b"RT:git status\x07");
        match hits.as_slice() {
            [OscEvent::Title(TitleSequence::Shim {
                start: true,
                payload,
                ..
            })] => assert_eq!(payload, "git status"),
            other => panic!("unexpected {other:?}"),
        }
    }
}
