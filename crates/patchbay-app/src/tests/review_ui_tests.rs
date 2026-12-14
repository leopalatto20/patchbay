//! Headless `rune::Runtime` tests for the Review & Sync and Backups/Rollback workbench.

use std::path::PathBuf;

use rune::Runtime;

use super::fixtures::rich_review_snapshot;
use super::{VIEWPORT, env, exists, fixture_home, settle, worker_runtime};
use crate::state::{ReviewPane, State};
use crate::ui;
use crate::worker::Command;

#[test]
fn review_groups_by_agent_previews_diffs_and_resolves_conflicts() {
    let mut rt = Runtime::new(
        State::new(None, rich_review_snapshot()),
        ui::view,
        VIEWPORT,
        env(),
    );
    rt.frame(0.0);
    rt.click("nav-review");

    // Grouped by agent.
    assert!(exists(&rt, "review-workbench"));
    assert!(exists(&rt, "agent-group-antigravity"));
    assert!(exists(&rt, "agent-group-opencode"));
    assert!(exists(&rt, "agent-group-kiro"));
    assert!(exists(&rt, "review-warnings"));

    // First conflict is auto-selected with its diff preview and Replace button.
    assert!(exists(&rt, "conflict-inspector-opencode:agents-md"));
    assert!(exists(&rt, "conflict-diff-opencode:agents-md"));
    assert!(exists(&rt, "adopt-opencode:agents-md"));

    // Apply is blocked while conflicts exist.
    rt.click("apply-sync");
    assert!(rt.state.outbox().is_empty());

    // Clicking Replace queues ApproveUnmanaged.
    rt.click("adopt-opencode:agents-md");
    assert_eq!(
        rt.state.outbox().last(),
        Some(&Command::ApproveUnmanaged {
            path: PathBuf::from("/tmp/opencode/AGENTS.md"),
        })
    );

    // Selecting a file op and a symlink op switches the right-hand diff inspector.
    rt.click("op-antigravity:gemini");
    assert!(exists(&rt, "op-inspector-antigravity:gemini"));
    assert!(exists(&rt, "op-diff-antigravity:gemini"));

    rt.click("op-kiro:rust-testing");
    assert!(exists(&rt, "op-inspector-kiro:rust-testing"));
    assert!(exists(&rt, "op-diff-kiro:rust-testing"));

    // Agent filter narrows the list to one agent.
    rt.click("review-filter-antigravity");
    assert!(exists(&rt, "agent-group-antigravity"));
    assert!(!exists(&rt, "agent-group-kiro"));
    assert!(!exists(&rt, "agent-group-opencode"));

    rt.click("review-filter-all");
    assert!(exists(&rt, "agent-group-kiro"));
}

#[test]
fn review_backups_tab_and_two_step_rollback_confirmation() {
    let mut rt = Runtime::new(
        State::new(None, rich_review_snapshot()),
        ui::view,
        VIEWPORT,
        env(),
    );
    rt.frame(0.0);
    rt.click("nav-review");

    // Header Rollback last requires two-step confirmation.
    rt.click("rollback-last");
    assert!(rt.state.outbox().is_empty());
    assert!(exists(&rt, "rollback-last-confirm"));
    assert!(exists(&rt, "rollback-last-cancel"));

    rt.click("rollback-last-cancel");
    assert!(exists(&rt, "rollback-last"));
    assert!(rt.state.outbox().is_empty());

    rt.click("rollback-last");
    rt.click("rollback-last-confirm");
    assert_eq!(rt.state.outbox().last(), Some(&Command::RollbackLast));

    // Switch to Backups tab and restore an older snapshot with two-step confirmation.
    rt.click("review-tab-backups");
    assert_eq!(rt.state.review_pane, ReviewPane::Backups);
    assert!(exists(&rt, "backup-card-20261209T180000Z-a1"));
    assert!(exists(&rt, "backup-card-20261208T120000Z-b2"));

    rt.click("backup-restore-20261208T120000Z-b2");
    assert!(exists(&rt, "backup-confirm-20261208T120000Z-b2"));
    rt.click("backup-confirm-20261208T120000Z-b2");
    assert_eq!(
        rt.state.outbox().last(),
        Some(&Command::RollbackSnapshot {
            snapshot_id: "20261208T120000Z-b2".to_owned(),
        })
    );
}

#[test]
fn review_apply_and_rollback_end_to_end_with_worker() {
    let (_tmp, ctx) = fixture_home();
    let mut rt = worker_runtime(&ctx);
    rt.click("nav-review");

    // Pending create op from fixture_home (code-review for Antigravity).
    assert!(exists(&rt, "agent-group-antigravity"));
    assert!(!exists(&rt, "rollback-last"));
    let expected_ops = rt.state.snapshot.review.ops.len();
    assert!(expected_ops >= 1);

    // Apply sync via UI button -> enters In Sync state and creates a backup.
    rt.click("apply-sync");
    settle(&mut rt);
    assert!(exists(&rt, "review-in-sync"));
    assert!(exists(&rt, "rollback-last"));
    assert_eq!(rt.state.snapshot.backups.len(), 1);

    // Roll back via two-step header confirmation -> restores pending ops.
    rt.click("rollback-last");
    rt.click("rollback-last-confirm");
    settle(&mut rt);
    assert_eq!(rt.state.snapshot.review.ops.len(), expected_ops);
}

#[test]
fn rollback_confirm_is_surface_scoped_and_selection_reconciles_on_filter() {
    use crate::state::{RollbackConfirmState, SelectionState};

    let mut rt = Runtime::new(
        State::new(None, rich_review_snapshot()),
        ui::view,
        VIEWPORT,
        env(),
    );
    rt.frame(0.0);
    rt.click("nav-review");

    // Pin Kiro op, then filter to Antigravity -> stale pin eagerly reconciles to Auto.
    rt.click("op-kiro:rust-testing");
    assert!(matches!(
        rt.state.review_selection,
        SelectionState::Pinned(_)
    ));
    rt.click("review-filter-antigravity");
    assert_eq!(rt.state.review_selection, SelectionState::Auto);

    // Arming the header rollback button disarms when switching to Backups tab.
    rt.click("rollback-last");
    assert!(
        rt.state
            .rollback_confirm
            .is_header_armed_for("20261209T180000Z-a1")
    );
    rt.click("review-tab-backups");
    assert_eq!(rt.state.rollback_confirm, RollbackConfirmState::Idle);

    // Arming the latest backup card in Backups does NOT arm the header button.
    rt.click("backup-restore-20261209T180000Z-a1");
    assert!(
        rt.state
            .rollback_confirm
            .is_card_armed_for("20261209T180000Z-a1")
    );
    assert!(exists(&rt, "backup-confirm-20261209T180000Z-a1"));
    assert!(exists(&rt, "rollback-last"));
    assert!(!exists(&rt, "rollback-last-confirm"));

    // Navigating away from Review cancels rollback confirmation.
    rt.click("nav-skills");
    assert_eq!(rt.state.rollback_confirm, RollbackConfirmState::Idle);
}
