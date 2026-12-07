use core_engine::terminal_osc::{ProgramReport, ProgramState, TerminalProgramStatus};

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
    use core_engine::terminal_osc::ProgramBlockKind;

    fn report(records: &mut ProgramRecords, wire: &str) {
        records.apply(ProgramReport::parse(wire).unwrap());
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
        report(&mut records, "state=blocked:id=one:app=pi:kind=question");
        report(&mut records, "state=idle:id=one");
        let (status, identity) = records.current().unwrap();
        assert_eq!((status.app, status.kind), (None, None));
        assert_eq!(identity.as_deref(), Some("pi"));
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
