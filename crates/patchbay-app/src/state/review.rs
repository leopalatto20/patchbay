use crate::snapshot::{ConflictRow, OpRow};
use crate::state::{ReviewSelection, State};
use crate::worker::Command;

impl State {
    pub fn select_review_op(&mut self, key: String) {
        self.selected_review_item = Some(ReviewSelection::Op(key));
    }

    pub fn select_review_conflict(&mut self, key: String) {
        self.selected_review_item = Some(ReviewSelection::Conflict(key));
    }

    pub fn filtered_review_conflicts(&self) -> Vec<&ConflictRow> {
        self.snapshot
            .review
            .conflicts
            .iter()
            .filter(|c| self.review_agent_filter.is_none_or(|a| c.agent == a))
            .collect()
    }

    pub fn filtered_review_ops(&self) -> Vec<&OpRow> {
        self.snapshot
            .review
            .ops
            .iter()
            .filter(|o| self.review_agent_filter.is_none_or(|a| o.agent == a))
            .collect()
    }

    /// Returns the currently selected review item if it is still visible under the active filter;
    /// otherwise falls back to the first visible conflict or operation.
    pub fn active_review_selection(&self) -> Option<ReviewSelection> {
        let conflicts = self.filtered_review_conflicts();
        let ops = self.filtered_review_ops();
        if let Some(sel) = &self.selected_review_item {
            let still_present = match sel {
                ReviewSelection::Conflict(k) => conflicts.iter().any(|c| &c.key == k),
                ReviewSelection::Op(k) => ops.iter().any(|o| &o.key == k),
            };
            if still_present {
                return Some(sel.clone());
            }
        }
        if let Some(first) = conflicts.first() {
            Some(ReviewSelection::Conflict(first.key.clone()))
        } else {
            ops.first().map(|o| ReviewSelection::Op(o.key.clone()))
        }
    }

    pub fn request_or_confirm_rollback(&mut self, snapshot_id: String) {
        if self.confirm_rollback_id.as_deref() == Some(snapshot_id.as_str()) {
            self.confirm_rollback_id = None;
            if !self.busy() {
                if self.snapshot.latest_backup.as_deref() == Some(snapshot_id.as_str()) {
                    self.send(Command::RollbackLast);
                } else {
                    self.send(Command::RollbackSnapshot { snapshot_id });
                }
            }
        } else {
            self.confirm_rollback_id = Some(snapshot_id);
        }
    }

    pub fn cancel_rollback_confirm(&mut self) {
        self.confirm_rollback_id = None;
    }
}
