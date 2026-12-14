//! Background worker integration tests against a temp `PathContext`.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use patchbay_core::{AgentId, PatchbayStore, Scope, Slug};

use super::fixture_home;
use crate::snapshot::{AppSnapshot, TargetState};
use crate::state::{WorkerConnection, WorkerStatus};
use crate::worker::{Activity, Command, Notice, Worker, WorkerEvent};

/// Sends `command` and waits for its `Finished` event.
fn run(worker: &mut Worker, command: Command) -> (Arc<AppSnapshot>, Option<Notice>) {
    let expected = command.activity();
    let seq = worker.send(command).expect("worker alive");
    let mut started = false;
    loop {
        match worker
            .recv_timeout(Duration::from_secs(20))
            .expect("worker event")
        {
            WorkerEvent::Started { activity } => {
                assert_eq!(activity, expected);
                started = true;
            }
            WorkerEvent::Finished {
                seq: done,
                snapshot,
                notice,
            } if done == seq => {
                assert!(started, "Started precedes Finished");
                return (snapshot, notice);
            }
            WorkerEvent::Finished { .. } => {}
        }
    }
}

#[test]
fn scan_toggle_import_apply_and_rollback() {
    let (_tmp, ctx) = fixture_home();
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut worker = Worker::spawn(ctx.clone()).unwrap();
    let counter = wakes.clone();
    worker.set_waker(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));

    // Async scan delivers a snapshot and wakes the UI.
    let (snap, notice) = run(&mut worker, Command::Rescan);
    assert!(notice.is_none(), "{notice:?}");
    assert!(snap.is_loaded());
    assert!(wakes.load(Ordering::SeqCst) >= 2);
    assert_eq!(snap.skills.len(), 2);
    assert_eq!(snap.prompts.len(), 2);
    assert!(snap.agents.iter().all(|a| a.installed));
    let names: Vec<_> = snap.unmanaged.iter().map(|u| u.slug.as_str()).collect();
    assert_eq!(names, ["broken-helper", "git-workflow", "playwright-cli"]);
    let broken = &snap.unmanaged[0];
    assert!(!broken.is_importable() && broken.has_issue());
    assert!(
        broken.diagnostics.iter().any(|d| d == "Missing SKILL.md"),
        "{:?}",
        broken.diagnostics
    );
    assert_eq!(snap.one_click_imports(), 1);
    // code-review is enabled for Antigravity but not yet synced.
    let review = snap
        .skills
        .iter()
        .find(|s| s.slug.as_str() == "code-review")
        .unwrap();
    assert_eq!(review.targets[0], TargetState::PendingCreate);
    assert_eq!(snap.review.creates, 1);

    // Toggle -> store mutation + replan.
    let (snap, _) = run(
        &mut worker,
        Command::SetSkillEnabled {
            slug: Slug::new("rust-testing").unwrap(),
            agent: AgentId::Kiro,
            enabled: true,
        },
    );
    let store = PatchbayStore::new(&ctx);
    let stored = store.snapshot(&Scope::Global).unwrap();
    assert!(
        stored
            .skills
            .iter()
            .any(|s| s.slug().as_str() == "rust-testing" && s.enabled.contains(&AgentId::Kiro))
    );
    assert_eq!(snap.review.creates, 2);

    // Prompt toggle feeds the single-file render and the budget meter.
    let (snap, _) = run(
        &mut worker,
        Command::SetPromptEnabled {
            slug: Slug::new("base-rules").unwrap(),
            agent: AgentId::Antigravity,
            enabled: true,
        },
    );
    assert!(snap.gemini_bytes > 0);
    let base = snap
        .prompts
        .iter()
        .find(|p| p.slug.as_str() == "base-rules")
        .unwrap();
    assert!(base.enabled[0] && base.dirty[0]);
    assert!(
        snap.review
            .ops
            .iter()
            .any(|o| o.tag == "CREATE FILE" && o.path.ends_with("GEMINI.md"))
    );

    // Import all safe unmanaged skills.
    let (snap, notice) = run(&mut worker, Command::ImportAllSafe);
    assert_eq!(
        notice,
        Some(Notice::Info("Imported playwright-cli".to_owned()))
    );
    assert!(
        snap.skills
            .iter()
            .any(|s| s.slug.as_str() == "playwright-cli")
    );
    assert_eq!(snap.one_click_imports(), 0);

    // Apply sync.
    let pending = snap.review.ops.len();
    assert!(
        pending >= 3 && snap.review.conflicts.is_empty(),
        "{:?}",
        snap.review.conflicts
    );
    let (snap, notice) = run(
        &mut worker,
        Command::ApplySync {
            expected_plan_id: snap.review.plan_id,
        },
    );
    match notice {
        Some(Notice::Info(msg)) => assert!(
            msg.starts_with(&format!("Applied {pending} change(s)")),
            "{msg}"
        ),
        other => panic!("unexpected notice {other:?}"),
    }
    assert!(snap.review.ops.is_empty());
    assert!(snap.latest_backup().is_some());
    assert!(ctx.home_dir.join(".kiro/skills/rust-testing").is_symlink());
    assert!(ctx.home_dir.join(".gemini/config/GEMINI.md").is_file());
    let base = snap
        .prompts
        .iter()
        .find(|p| p.slug.as_str() == "base-rules")
        .unwrap();
    assert!(!base.dirty[0]);
    let rust = snap
        .skills
        .iter()
        .find(|s| s.slug.as_str() == "rust-testing")
        .unwrap();
    assert_eq!(rust.targets[2], TargetState::Synced);
    assert!(!rust.dirty[2]);

    // Rollback restores the pre-sync state.
    let (snap, notice) = run(&mut worker, Command::RollbackLast);
    assert!(
        matches!(notice, Some(Notice::Info(ref m)) if m.starts_with("Rolled back")),
        "{notice:?}"
    );
    assert!(!ctx.home_dir.join(".kiro/skills/rust-testing").exists());
    assert_eq!(snap.review.ops.len(), pending);
}

#[test]
fn errors_are_reported_without_losing_the_snapshot() {
    let (_tmp, ctx) = fixture_home();
    let mut worker = Worker::spawn(ctx).unwrap();
    run(&mut worker, Command::Rescan);
    let (snap, notice) = run(&mut worker, Command::RollbackLast);
    assert_eq!(
        notice,
        Some(Notice::Error("No sync backup to roll back".to_owned()))
    );
    assert!(snap.is_loaded());
    let (_, notice) = run(
        &mut worker,
        Command::ImportSkill {
            slug: Slug::new("broken-helper").unwrap(),
        },
    );
    assert!(matches!(notice, Some(Notice::Error(_))), "{notice:?}");
}

#[test]
fn unmanaged_target_conflict_can_be_approved() {
    let (_tmp, ctx) = fixture_home();
    let mut worker = Worker::spawn(ctx.clone()).unwrap();
    run(&mut worker, Command::Rescan);
    // Import the diverged Kiro copy; the Kiro original then blocks the managed symlink.
    let entry_path = ctx.home_dir.join(".kiro/skills/git-workflow");
    let (snap, notice) = run(
        &mut worker,
        Command::ImportCandidate {
            slug: Slug::new("git-workflow").unwrap(),
            entry_path,
        },
    );
    assert_eq!(
        notice,
        Some(Notice::Info("Imported git-workflow".to_owned()))
    );
    let conflict = snap
        .review
        .conflicts
        .iter()
        .find(|c| c.agent == AgentId::Kiro)
        .expect("conflict")
        .clone();
    assert!(conflict.adoptable);

    let (_, notice) = run(
        &mut worker,
        Command::ApplySync {
            expected_plan_id: snap.review.plan_id,
        },
    );
    assert!(matches!(notice, Some(Notice::Error(_))));
    assert!(!ctx.home_dir.join(".kiro/skills/git-workflow").is_symlink());

    let (snap, _) = run(
        &mut worker,
        Command::ApproveUnmanaged {
            path: conflict.target_path.clone(),
        },
    );
    assert!(
        snap.review
            .conflicts
            .iter()
            .all(|c| c.agent != AgentId::Kiro)
    );
    let (_, notice) = run(
        &mut worker,
        Command::ApplySync {
            expected_plan_id: snap.review.plan_id,
        },
    );
    assert!(matches!(notice, Some(Notice::Info(_))), "{notice:?}");
    assert!(ctx.home_dir.join(".kiro/skills/git-workflow").is_symlink());
}

#[test]
fn apply_rejects_stale_plan_when_disk_changes_and_rescan_clears_approvals() {
    let (_tmp, ctx) = fixture_home();
    let mut worker = Worker::spawn(ctx.clone()).unwrap();
    let (snap, _) = run(&mut worker, Command::Rescan);
    let previewed_plan_id = snap.review.plan_id;
    assert_eq!(snap.review.creates, 1);

    // Mutate disk behind the UI's back so the freshly computed plan differs from the previewed one.
    let store = PatchbayStore::new(&ctx);
    store
        .set_skill_enabled(
            &Scope::Global,
            &Slug::new("rust-testing").unwrap(),
            AgentId::Kiro,
            true,
        )
        .unwrap();

    let (snap, notice) = run(
        &mut worker,
        Command::ApplySync {
            expected_plan_id: previewed_plan_id,
        },
    );
    assert_eq!(
        notice,
        Some(Notice::Error("Plan changed; review again".to_owned()))
    );
    assert!(!ctx.home_dir.join(".kiro/skills/rust-testing").exists());
    assert_eq!(snap.review.creates, 2);

    // Rescan clears any previously approved unmanaged target paths.
    let entry_path = ctx.home_dir.join(".kiro/skills/git-workflow");
    let (snap, _) = run(
        &mut worker,
        Command::ImportCandidate {
            slug: Slug::new("git-workflow").unwrap(),
            entry_path,
        },
    );
    let conflict = snap
        .review
        .conflicts
        .iter()
        .find(|c| c.agent == AgentId::Kiro)
        .unwrap()
        .clone();
    let (snap, _) = run(
        &mut worker,
        Command::ApproveUnmanaged {
            path: conflict.target_path,
        },
    );
    assert!(snap.review.conflicts.is_empty());
    let (snap, _) = run(&mut worker, Command::Rescan);
    assert!(
        snap.review
            .conflicts
            .iter()
            .any(|c| c.agent == AgentId::Kiro)
    );
}

#[test]
fn disconnected_worker_clears_busy_and_reports_error() {
    let mut state = crate::state::State::new(
        Some(Worker::disconnected_for_test()),
        AppSnapshot::default(),
    );
    if let WorkerConnection::Connected { status, .. } = &mut state.worker {
        *status = WorkerStatus::Busy {
            inflight: NonZeroUsize::MIN,
            activity: Activity::Scanning,
        };
    }

    assert!(state.drain_worker());
    assert!(!state.busy());
    assert_eq!(state.worker_status(), WorkerStatus::Idle);
    assert_eq!(
        state.notice,
        Some(Notice::Error("Worker stopped".to_owned()))
    );

    // Subsequent commands do not silently succeed or re-enter busy state.
    assert_eq!(state.send(Command::Rescan), None);
    assert!(!state.busy());
    assert!(state.outbox().is_empty());
    assert_eq!(
        state.notice,
        Some(Notice::Error("Worker stopped".to_owned()))
    );
}

#[test]
fn clean_finished_event_clears_stale_error_notice() {
    let mut state = crate::state::State::new(None, AppSnapshot::default());
    state.notice = Some(Notice::Error("3 conflict(s) block sync".to_owned()));
    state.apply_event(WorkerEvent::Finished {
        seq: 1,
        snapshot: Arc::new(AppSnapshot::default()),
        notice: None,
    });
    assert_eq!(state.notice, None);
    assert!(!state.busy());
}

#[test]
fn activity_labels() {
    assert_eq!(WorkerStatus::Idle.label(), "Idle");
    assert_eq!(Command::Rescan.activity().label(), "Scanning…");
    assert_eq!(Command::ImportAllSafe.activity().label(), "Importing…");
    assert_eq!(
        Command::ApplySync {
            expected_plan_id: 1
        }
        .activity()
        .label(),
        "Applying…"
    );
}

#[test]
fn save_reorder_and_delete_prompts() {
    let (_tmp, ctx) = fixture_home();
    let mut worker = Worker::spawn(ctx.clone()).unwrap();
    let (snap, _) = run(&mut worker, Command::Rescan);
    assert_eq!(snap.prompts.len(), 2);

    // Save a new module with passthrough Kiro frontmatter.
    let style = Slug::new("rust-style").unwrap();
    let (snap, notice) = run(
        &mut worker,
        Command::SavePrompt {
            slug: style.clone(),
            markdown: "---\ntitle: Rust Style\ninclusion: always\n---\n# Rust Style\nNo unwrap.\n"
                .to_owned(),
        },
    );
    assert_eq!(notice, Some(Notice::Info("Saved rust-style".to_owned())));
    let created = snap
        .prompts
        .iter()
        .find(|p| p.slug == style)
        .expect("saved prompt in snapshot");
    assert_eq!(created.title, "Rust Style");
    assert_eq!(created.kiro_filename, "patchbay-rust-style.md");
    assert!(created.kiro_rendered.contains("inclusion: always"));
    assert!(!created.kiro_rendered.contains("title:"));

    // Reorder: move rust-style to the front.
    let (snap, notice) = run(
        &mut worker,
        Command::ReorderPrompts {
            ordered: vec![
                style.clone(),
                Slug::new("base-rules").unwrap(),
                Slug::new("security").unwrap(),
            ],
        },
    );
    assert!(notice.is_none(), "{notice:?}");
    let order: Vec<&str> = snap.prompts.iter().map(|p| p.slug.as_str()).collect();
    assert_eq!(order, ["rust-style", "base-rules", "security"]);

    // Delete rust-style.
    let (snap, notice) = run(&mut worker, Command::DeletePrompt { slug: style });
    assert_eq!(notice, Some(Notice::Info("Deleted rust-style".to_owned())));
    assert_eq!(snap.prompts.len(), 2);
}

#[test]
fn rollback_specific_snapshot_by_id() {
    let (_tmp, ctx) = fixture_home();
    let mut worker = Worker::spawn(ctx.clone()).unwrap();
    let (snap, _) = run(&mut worker, Command::Rescan);
    let initial_ops = snap.review.ops.len();
    assert!(initial_ops >= 1);

    let (snap, _) = run(
        &mut worker,
        Command::ApplySync {
            expected_plan_id: snap.review.plan_id,
        },
    );
    assert_eq!(snap.backups.len(), 1);
    let backup_id = snap.backups[0].snapshot_id.clone();

    let (snap, notice) = run(
        &mut worker,
        Command::RollbackSnapshot {
            snapshot_id: backup_id.clone(),
        },
    );
    assert!(
        matches!(notice, Some(Notice::Info(ref m)) if m.contains(&backup_id)),
        "{notice:?}"
    );
    assert_eq!(snap.review.ops.len(), initial_ops);
    // Rollback creates a safety snapshot, so backup history grows.
    assert!(snap.backups.len() >= 2);
}

#[test]
fn startup_failed_connection_never_queues_outbox_commands() {
    let mut state = crate::state::State::failed("HOME is not set".to_owned());
    crate::state::setup(&mut state, Arc::new(|| {}));
    assert!(state.outbox().is_empty());
    assert!(!state.busy());
    assert_eq!(
        state.notice,
        Some(Notice::Error("HOME is not set".to_owned()))
    );
    assert_eq!(state.send(Command::Rescan), None);
    assert!(state.outbox().is_empty());
}
