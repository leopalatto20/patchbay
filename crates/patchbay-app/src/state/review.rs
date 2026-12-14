use patchbay_core::AgentId;

use crate::snapshot::{ConflictRow, OpRow};
use crate::state::{ReviewPane, ReviewSelection, State};
use crate::worker::Command;

/// Which UI surface initiated a two-step rollback confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackSurface {
    HeaderLatest,
    BackupCard,
}

/// Surface-scoped two-step confirmation state for rollback actions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RollbackConfirmState {
    #[default]
    Idle,
    Armed {
        surface: RollbackSurface,
        snapshot_id: String,
    },
}

impl RollbackConfirmState {
    pub fn cancel(&mut self) {
        *self = RollbackConfirmState::Idle;
    }

    pub fn is_armed_for(&self, surface: RollbackSurface, snapshot_id: &str) -> bool {
        matches!(
            self,
            RollbackConfirmState::Armed {
                surface: s,
                snapshot_id: armed,
            } if *s == surface && armed == snapshot_id
        )
    }

    pub fn is_header_armed_for(&self, snapshot_id: &str) -> bool {
        self.is_armed_for(RollbackSurface::HeaderLatest, snapshot_id)
    }

    pub fn is_card_armed_for(&self, snapshot_id: &str) -> bool {
        self.is_armed_for(RollbackSurface::BackupCard, snapshot_id)
    }

    /// Arms confirmation on the first call, or disarms and returns `Some(snapshot_id)` on the second.
    pub fn arm_or_confirm(&mut self, surface: RollbackSurface, snapshot_id: String) -> Option<String> {
        if self.is_armed_for(surface, &snapshot_id) {
            self.cancel();
            Some(snapshot_id)
        } else {
            *self = RollbackConfirmState::Armed {
                surface,
                snapshot_id,
            };
            None
        }
    }
}

impl State {
    pub fn set_review_pane(&mut self, pane: ReviewPane) {
        if self.review_pane != pane {
            self.rollback_confirm.cancel();
            self.review_pane = pane;
        }
    }

    pub fn set_review_agent_filter(&mut self, agent: Option<AgentId>) {
        self.review_agent_filter = agent;
        self.reconcile_review_selection();
    }

    pub fn select_review_op(&mut self, key: String) {
        self.review_selection.pin(ReviewSelection::Op(key));
    }

    pub fn select_review_conflict(&mut self, key: String) {
        self.review_selection.pin(ReviewSelection::Conflict(key));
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

    pub fn reconcile_review_selection(&mut self) {
        let conflicts = self.filtered_review_conflicts();
        let ops = self.filtered_review_ops();
        let conflict_keys: Vec<String> = conflicts.into_iter().map(|c| c.key.clone()).collect();
        let op_keys: Vec<String> = ops.into_iter().map(|o| o.key.clone()).collect();
        self.review_selection.reconcile(|sel| match sel {
            ReviewSelection::Conflict(k) => conflict_keys.iter().any(|ck| ck == k),
            ReviewSelection::Op(k) => op_keys.iter().any(|ok| ok == k),
        });
    }

    /// Returns the active review selection, resolving `Auto` to the first visible conflict or op.
    pub fn active_review_selection(&self) -> Option<ReviewSelection> {
        self.review_selection.resolve(|| {
            if let Some(first) = self.filtered_review_conflicts().first() {
                Some(ReviewSelection::Conflict(first.key.clone()))
            } else {
                self.filtered_review_ops()
                    .first()
                    .map(|o| ReviewSelection::Op(o.key.clone()))
            }
        })
    }

    pub fn request_or_confirm_header_rollback(&mut self, snapshot_id: String) {
        if let Some(id) = self
            .rollback_confirm
            .arm_or_confirm(RollbackSurface::HeaderLatest, snapshot_id)
        {
            self.dispatch_rollback(id);
        }
    }

    pub fn request_or_confirm_card_rollback(&mut self, snapshot_id: String) {
        if let Some(id) = self
            .rollback_confirm
            .arm_or_confirm(RollbackSurface::BackupCard, snapshot_id)
        {
            self.dispatch_rollback(id);
        }
    }

    fn dispatch_rollback(&mut self, snapshot_id: String) {
        if self.busy() {
            return;
        }
        if self.snapshot.latest_backup() == Some(snapshot_id.as_str()) {
            self.send(Command::RollbackLast);
        } else {
            self.send(Command::RollbackSnapshot { snapshot_id });
        }
    }

    pub fn cancel_rollback_confirm(&mut self) {
        self.rollback_confirm.cancel();
    }
}
