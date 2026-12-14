use std::collections::BTreeSet;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use patchbay_core::{
    AgentId, ConflictKind, DesiredPayload, DesiredTarget, ManagedEntryKind, PathContext,
    PatchbayStore, PlanOptions, ResourceKind, RollbackOptions, Scope, Slug, StoreError, SyncOpKind,
    TargetDiff, hash_dir_tree, plan_sync,
};
use tempfile::TempDir;

fn make_ctx() -> (TempDir, PathContext, PatchbayStore) {
    let dir = TempDir::new().expect("tempdir");
    let ctx = PathContext::from_home(dir.path());
    let store = PatchbayStore::new(&ctx);
    store.init().expect("init store");
    (dir, ctx, store)
}

fn create_sample_skill(store: &PatchbayStore, slug: &str, body_line: &str) -> PathBuf {
    let slug = Slug::new(slug).expect("valid slug");
    let md = format!("---\nname: {slug}\ndescription: Sample skill\n---\n{body_line}\n");
    let skill = store
        .create_skill(&Scope::Global, &slug, &md)
        .expect("create skill");
    skill.dir().clone()
}

#[test]
fn plan_and_apply_is_idempotent_with_zero_spurious_diffs() {
    let (_tmp, ctx, store) = make_ctx();
    let skill_a_dir = create_sample_skill(&store, "skill-a", "Hello A");
    let skill_b_dir = create_sample_skill(&store, "skill-b", "Hello B");
    let (skill_b_hash, _) = hash_dir_tree(&skill_b_dir).expect("hash skill-b");

    let file_target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    let symlink_target = ctx.home_dir.join(".config/opencode/skills/skill-a");
    let copy_target = ctx.home_dir.join(".gemini/config/skills/skill-b");

    let desired = vec![
        DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            slug: None,
            target_path: file_target.clone(),
            payload: DesiredPayload::file(b"# Rules\nBe concise.\n".to_vec()),
        },
        DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Skill,
            slug: Some(Slug::new("skill-a").unwrap()),
            target_path: symlink_target.clone(),
            payload: DesiredPayload::SkillSymlink {
                source_dir: skill_a_dir.clone(),
            },
        },
        DesiredTarget {
            agent: AgentId::Antigravity,
            resource_kind: ResourceKind::Skill,
            slug: Some(Slug::new("skill-b").unwrap()),
            target_path: copy_target.clone(),
            payload: DesiredPayload::SkillDirCopy {
                source_dir: skill_b_dir.clone(),
                content_hash: skill_b_hash,
            },
        },
    ];

    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan = plan_sync(
        Scope::Global,
        &desired,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert_eq!(plan.ops.len(), 3);
    assert!(plan.conflicts.is_empty());

    let report = store.apply_sync_plan(&plan).unwrap();
    assert_eq!(report.created, 3);
    assert_eq!(report.updated, 0);
    assert_eq!(report.removed, 0);
    assert!(report.backup_snapshot_id.is_some());

    // Verify targets on disk.
    assert_eq!(fs::read_to_string(&file_target).unwrap(), "# Rules\nBe concise.\n");
    assert_eq!(fs::read_link(&symlink_target).unwrap(), skill_a_dir);
    assert!(copy_target.join("SKILL.md").is_file());

    // Re-plan must yield zero ops and 3 unchanged targets.
    let manifest_after = store.load_manifest(&Scope::Global).unwrap();
    assert_eq!(manifest_after.len(), 3);
    let replan = plan_sync(
        Scope::Global,
        &desired,
        &manifest_after,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(replan.is_empty());
    assert_eq!(replan.unchanged_count, 3);
}

#[test]
fn unified_diff_preview_covers_create_update_and_remove() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");

    // 1. Create
    let desired_v1 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"line 1\nline 2\n".to_vec()),
    }];
    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan_create = plan_sync(
        Scope::Global,
        &desired_v1,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    match &plan_create.ops[0].diff {
        TargetDiff::File(fd) => {
            assert_eq!(fd.additions, 2);
            assert_eq!(fd.deletions, 0);
            assert!(fd.unified_text.contains("+line 1"));
        }
        other => panic!("expected File diff, got {other:?}"),
    }
    store.apply_sync_plan(&plan_create).unwrap();

    // 2. Update
    let desired_v2 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"line 1\nline 2 updated\nline 3\n".to_vec()),
    }];
    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan_update = plan_sync(
        Scope::Global,
        &desired_v2,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    match &plan_update.ops[0].diff {
        TargetDiff::File(fd) => {
            assert_eq!(fd.additions, 2);
            assert_eq!(fd.deletions, 1);
            assert!(fd.unified_text.contains("-line 2"));
            assert!(fd.unified_text.contains("+line 2 updated"));
        }
        other => panic!("expected File diff, got {other:?}"),
    }
    store.apply_sync_plan(&plan_update).unwrap();

    // 3. Remove (desired empty)
    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan_remove = plan_sync(
        Scope::Global,
        &[],
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(plan_remove.ops[0].is_removal());
    match &plan_remove.ops[0].diff {
        TargetDiff::File(fd) => {
            assert_eq!(fd.additions, 0);
            assert_eq!(fd.deletions, 3);
        }
        other => panic!("expected File diff, got {other:?}"),
    }
}

#[test]
fn unmanaged_file_collision_blocks_until_approved_and_rollback_restores_it() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "My hand-crafted prompt\n").unwrap();

    let desired = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"PatchBay managed prompt\n".to_vec()),
    }];

    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let blocked_plan = plan_sync(
        Scope::Global,
        &desired,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(blocked_plan.ops.is_empty());
    assert_eq!(blocked_plan.conflicts.len(), 1);
    assert_eq!(blocked_plan.conflicts[0].kind, ConflictKind::UnmanagedExists);
    assert!(blocked_plan.conflicts[0].diff.is_some());

    // Apply must fail with SyncConflicts and never touch the file.
    let err = store.apply_sync_plan(&blocked_plan).unwrap_err();
    assert!(matches!(err, StoreError::SyncConflicts { count: 1 }));
    assert_eq!(fs::read_to_string(&target).unwrap(), "My hand-crafted prompt\n");

    // Explicitly approve adoption for this path.
    let mut opts = PlanOptions::default();
    opts.approved_unmanaged.insert(target.clone());
    let approved_plan = plan_sync(Scope::Global, &desired, &manifest, Vec::new(), &opts).unwrap();
    assert!(approved_plan.conflicts.is_empty());
    assert_eq!(approved_plan.ops.len(), 1);
    assert!(approved_plan.ops[0].adopts_unmanaged());

    let report = store.apply_sync_plan(&approved_plan).unwrap();
    let snap_id = report.backup_snapshot_id.expect("backup snapshot created");
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "PatchBay managed prompt\n"
    );
    assert_eq!(store.load_manifest(&Scope::Global).unwrap().len(), 1);

    // Roll back: original unmanaged file is restored verbatim and manifest returns to empty.
    let rb = store
        .rollback_sync(&Scope::Global, Some(&snap_id), &RollbackOptions::default())
        .unwrap();
    assert_eq!(rb.restored_targets, 1);
    assert_eq!(rb.manifest_entries_restored, 0);
    assert_eq!(fs::read_to_string(&target).unwrap(), "My hand-crafted prompt\n");
    assert!(store.load_manifest(&Scope::Global).unwrap().is_empty());
}

#[test]
fn managed_drift_blocks_unless_allow_drift_is_enabled() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    let desired_v1 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"v1\n".to_vec()),
    }];

    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan = plan_sync(
        Scope::Global,
        &desired_v1,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    store.apply_sync_plan(&plan).unwrap();

    // User edits the managed file externally.
    fs::write(&target, "v1 + manual edit\n").unwrap();

    let desired_v2 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"v2\n".to_vec()),
    }];
    let manifest = store.load_manifest(&Scope::Global).unwrap();

    // Without allow_drift -> conflict.
    let drifted_plan = plan_sync(
        Scope::Global,
        &desired_v2,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert_eq!(drifted_plan.conflicts.len(), 1);
    assert_eq!(drifted_plan.conflicts[0].kind, ConflictKind::ManagedDrift);

    // With allow_drift -> allowed and marked drifted.
    let opts = PlanOptions {
        allow_drift: true,
        ..Default::default()
    };
    let forced_plan = plan_sync(Scope::Global, &desired_v2, &manifest, Vec::new(), &opts).unwrap();
    assert!(forced_plan.conflicts.is_empty());
    assert!(forced_plan.ops[0].is_drifted());
    store.apply_sync_plan(&forced_plan).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "v2\n");
}

#[test]
fn strategy_switch_between_symlink_and_copy_works_cleanly() {
    let (_tmp, ctx, store) = make_ctx();
    let skill_dir = create_sample_skill(&store, "refactor", "Refactor body");
    let (tree_hash, _) = hash_dir_tree(&skill_dir).unwrap();
    let target = ctx.home_dir.join(".kiro/skills/refactor");

    // 1. Start as Symlink.
    let desired_symlink = vec![DesiredTarget {
        agent: AgentId::Kiro,
        resource_kind: ResourceKind::Skill,
        slug: Some(Slug::new("refactor").unwrap()),
        target_path: target.clone(),
        payload: DesiredPayload::SkillSymlink {
            source_dir: skill_dir.clone(),
        },
    }];
    let m0 = store.load_manifest(&Scope::Global).unwrap();
    let p1 = plan_sync(
        Scope::Global,
        &desired_symlink,
        &m0,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    store.apply_sync_plan(&p1).unwrap();
    assert!(fs::symlink_metadata(&target).unwrap().file_type().is_symlink());

    // 2. Switch to Copy.
    let desired_copy = vec![DesiredTarget {
        agent: AgentId::Kiro,
        resource_kind: ResourceKind::Skill,
        slug: Some(Slug::new("refactor").unwrap()),
        target_path: target.clone(),
        payload: DesiredPayload::SkillDirCopy {
            source_dir: skill_dir.clone(),
            content_hash: tree_hash,
        },
    }];
    let m1 = store.load_manifest(&Scope::Global).unwrap();
    let p2 = plan_sync(
        Scope::Global,
        &desired_copy,
        &m1,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(matches!(p2.ops[0].kind, SyncOpKind::ReplaceEntry { .. }));
    store.apply_sync_plan(&p2).unwrap();
    let meta = fs::symlink_metadata(&target).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink());
    assert_eq!(
        store.load_manifest(&Scope::Global).unwrap().get(&target).unwrap().entry_kind(),
        ManagedEntryKind::DirCopy
    );

    // 3. Switch back to Symlink.
    let m2 = store.load_manifest(&Scope::Global).unwrap();
    let p3 = plan_sync(
        Scope::Global,
        &desired_symlink,
        &m2,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    assert!(matches!(p3.ops[0].kind, SyncOpKind::ReplaceEntry { .. }));
    store.apply_sync_plan(&p3).unwrap();
    assert!(fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
    assert_eq!(
        store.load_manifest(&Scope::Global).unwrap().get(&target).unwrap().entry_kind(),
        ManagedEntryKind::Symlink
    );
}

#[test]
fn toctou_precondition_blocks_when_disk_changes_after_planning() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");

    let desired = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"planned\n".to_vec()),
    }];
    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan = plan_sync(
        Scope::Global,
        &desired,
        &manifest,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();

    // Someone writes a file at target between planning and apply.
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "race condition!\n").unwrap();

    let err = store.apply_sync_plan(&plan).unwrap_err();
    assert!(matches!(err, StoreError::SyncPreconditionFailed { .. }));
    assert_eq!(fs::read_to_string(&target).unwrap(), "race condition!\n");
}

#[test]
fn rollback_blocks_on_post_sync_drift_unless_forced_and_creates_safety_snapshot() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");

    let desired = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"synced content\n".to_vec()),
    }];
    let m0 = store.load_manifest(&Scope::Global).unwrap();
    let plan = plan_sync(
        Scope::Global,
        &desired,
        &m0,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    let apply_report = store.apply_sync_plan(&plan).unwrap();
    let snap_id = apply_report.backup_snapshot_id.unwrap();

    // Post-sync external edit.
    fs::write(&target, "edited after sync\n").unwrap();

    // Default rollback refuses to clobber post-sync edit.
    let err = store
        .rollback_sync(&Scope::Global, Some(&snap_id), &RollbackOptions::default())
        .unwrap_err();
    assert!(matches!(err, StoreError::RollbackDrift { count: 1, .. }));
    assert_eq!(fs::read_to_string(&target).unwrap(), "edited after sync\n");

    // Forced rollback succeeds, removes the newly-created file, AND creates a safety snapshot.
    let rb = store
        .rollback_sync(
            &Scope::Global,
            Some(&snap_id),
            &RollbackOptions {
                force: true,
                create_safety_snapshot: true,
            },
        )
        .unwrap();
    assert_eq!(rb.removed_targets, 1);
    assert!(!target.exists());
    let safety_id = rb.safety_snapshot_id.expect("safety snapshot created");

    // Rolling back the latest snapshot (None -> resolves safety snapshot) restores "edited after sync\n"!
    let undo_rb = store
        .rollback_sync(
            &Scope::Global,
            None,
            &RollbackOptions {
                force: true,
                create_safety_snapshot: false,
            },
        )
        .unwrap();
    assert_eq!(undo_rb.restored_snapshot_id, safety_id);
    assert_eq!(undo_rb.restored_targets, 1);
    assert_eq!(fs::read_to_string(&target).unwrap(), "edited after sync\n");
}

#[test]
fn backup_retention_prunes_oldest_snapshots() {
    let (_tmp, ctx, store) = make_ctx();
    let store = store.with_max_sync_backups(3);
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");

    for i in 1..=5 {
        let desired = vec![DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            slug: None,
            target_path: target.clone(),
            payload: DesiredPayload::file(format!("version {i}\n").into_bytes()),
        }];
        let manifest = store.load_manifest(&Scope::Global).unwrap();
        let plan = plan_sync(
            Scope::Global,
            &desired,
            &manifest,
            Vec::new(),
            &PlanOptions::default(),
        )
        .unwrap();
        store.apply_sync_plan(&plan).unwrap();
    }

    let backups = store.list_sync_backups(&Scope::Global).unwrap();
    assert_eq!(backups.len(), 3);
    assert!(backups[0].snapshot_id > backups[1].snapshot_id);
    assert!(backups[1].snapshot_id > backups[2].snapshot_id);
}

#[test]
fn mid_apply_failure_automatically_rolls_back_earlier_ops() {
    let (_tmp, ctx, store) = make_ctx();
    let good_target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    let bad_target = ctx.home_dir.join(".kiro/skills/broken-copy");
    let missing_source = ctx.home_dir.join("does-not-exist-skill-dir");

    let desired = vec![
        DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            slug: None,
            target_path: good_target.clone(),
            payload: DesiredPayload::file(b"should be rolled back\n".to_vec()),
        },
        DesiredTarget {
            agent: AgentId::Kiro,
            resource_kind: ResourceKind::Skill,
            slug: Some(Slug::new("broken-copy").unwrap()),
            target_path: bad_target.clone(),
            payload: DesiredPayload::SkillDirCopy {
                source_dir: missing_source,
                content_hash: "fakehash".to_owned(),
            },
        },
    ];

    let manifest = store.load_manifest(&Scope::Global).unwrap();
    let plan = plan_sync(
        Scope::Global,
        &desired,
        &manifest,
        Vec::new(),
        &PlanOptions {
            agents: BTreeSet::from([AgentId::OpenCode, AgentId::Kiro]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plan.ops.len(), 2);

    let err = store.apply_sync_plan(&plan).unwrap_err();
    assert!(matches!(err, StoreError::SyncApplyFailed { .. }));

    // Earlier op must have been automatically rolled back and manifest untouched.
    assert!(!good_target.exists());
    assert!(!bad_target.exists());
    assert!(store.load_manifest(&Scope::Global).unwrap().is_empty());
}

#[test]
fn rollback_to_oldest_snapshot_when_retention_is_full_succeeds() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "original\n").unwrap();

    // Sync v1 (adopting original), v2, v3 with retention = 3.
    let mut snapshot_ids = Vec::new();
    let store = store.with_max_sync_backups(3);
    for i in 1..=3 {
        let desired = vec![DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            slug: None,
            target_path: target.clone(),
            payload: DesiredPayload::file(format!("v{i}\n").into_bytes()),
        }];
        let manifest = store.load_manifest(&Scope::Global).unwrap();
        let opts = PlanOptions {
            adopt_all_unmanaged: i == 1,
            ..Default::default()
        };
        let plan = plan_sync(Scope::Global, &desired, &manifest, Vec::new(), &opts).unwrap();
        let report = store.apply_sync_plan(&plan).unwrap();
        snapshot_ids.push(report.backup_snapshot_id.unwrap());
    }

    let oldest_id = &snapshot_ids[0];
    // Roll back to the oldest snapshot while retention is already at max (3) and safety snapshot is enabled.
    let rb = store
        .rollback_sync(
            &Scope::Global,
            Some(oldest_id),
            &RollbackOptions {
                force: true,
                create_safety_snapshot: true,
            },
        )
        .unwrap();
    assert_eq!(rb.restored_targets, 1);
    assert_eq!(fs::read_to_string(&target).unwrap(), "original\n");
    assert!(store.load_manifest(&Scope::Global).unwrap().is_empty());
}

#[test]
fn stray_file_in_sync_backups_dir_does_not_break_pruning() {
    let (_tmp, ctx, store) = make_ctx();
    let store = store.with_max_sync_backups(2);
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");
    let backups_dir = store
        .layout()
        .scope_layout(&Scope::Global)
        .unwrap()
        .sync_backups_dir();
    fs::create_dir_all(&backups_dir).unwrap();
    // macOS Finder stray file that sorts before digit-prefixed snapshot IDs.
    fs::write(backups_dir.join(".DS_Store"), b"finder-junk").unwrap();

    for i in 1..=4 {
        let desired = vec![DesiredTarget {
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            slug: None,
            target_path: target.clone(),
            payload: DesiredPayload::file(format!("v{i}\n").into_bytes()),
        }];
        let manifest = store.load_manifest(&Scope::Global).unwrap();
        let plan = plan_sync(
            Scope::Global,
            &desired,
            &manifest,
            Vec::new(),
            &PlanOptions::default(),
        )
        .unwrap();
        store.apply_sync_plan(&plan).unwrap();
    }

    let backups = store.list_sync_backups(&Scope::Global).unwrap();
    assert_eq!(backups.len(), 2);
    assert!(backups_dir.join(".DS_Store").is_file());
}

#[cfg(unix)]
#[test]
fn sync_creates_0644_files_and_preserves_existing_mode_on_update() {
    let (_tmp, ctx, store) = make_ctx();
    let target = ctx.home_dir.join(".config/opencode/AGENTS.md");

    let desired_v1 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"v1\n".to_vec()),
    }];
    let m0 = store.load_manifest(&Scope::Global).unwrap();
    let p1 = plan_sync(
        Scope::Global,
        &desired_v1,
        &m0,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    store.apply_sync_plan(&p1).unwrap();
    let mode_after_create = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode_after_create, 0o644);

    // Change mode to 0640 and update content via sync -> 0640 must be preserved.
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    let desired_v2 = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target.clone(),
        payload: DesiredPayload::file(b"v2\n".to_vec()),
    }];
    let m1 = store.load_manifest(&Scope::Global).unwrap();
    let p2 = plan_sync(
        Scope::Global,
        &desired_v2,
        &m1,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    store.apply_sync_plan(&p2).unwrap();
    let mode_after_update = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode_after_update, 0o640);
}

#[cfg(unix)]
#[test]
fn nested_symlink_in_target_dir_blocks_at_plan_time_for_adopt_and_remove() {
    let (_tmp, ctx, store) = make_ctx();
    let skill_dir = create_sample_skill(&store, "safe-skill", "body");
    let (tree_hash, _) = hash_dir_tree(&skill_dir).unwrap();
    let target = ctx.home_dir.join(".gemini/config/skills/safe-skill");

    // 1. Unmanaged target dir with nested symlink -> blocked as UnexpectedEntryKind even with adopt_all.
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("SKILL.md"), "unmanaged").unwrap();
    symlink(ctx.home_dir.join("outside"), target.join("evil-link")).unwrap();

    let desired = vec![DesiredTarget {
        agent: AgentId::Antigravity,
        resource_kind: ResourceKind::Skill,
        slug: Some(Slug::new("safe-skill").unwrap()),
        target_path: target.clone(),
        payload: DesiredPayload::SkillDirCopy {
            source_dir: skill_dir.clone(),
            content_hash: tree_hash,
        },
    }];
    let m0 = store.load_manifest(&Scope::Global).unwrap();
    let p1 = plan_sync(
        Scope::Global,
        &desired,
        &m0,
        Vec::new(),
        &PlanOptions {
            adopt_all_unmanaged: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p1.conflicts.len(), 1);
    assert_eq!(p1.conflicts[0].kind, ConflictKind::UnexpectedEntryKind);

    // 2. Cleanly sync the copy, then inject a nested symlink and schedule removal -> blocked at plan time!
    fs::remove_dir_all(&target).unwrap();
    let p2 = plan_sync(
        Scope::Global,
        &desired,
        &m0,
        Vec::new(),
        &PlanOptions::default(),
    )
    .unwrap();
    store.apply_sync_plan(&p2).unwrap();

    symlink(ctx.home_dir.join("outside"), target.join("injected-link")).unwrap();
    let m1 = store.load_manifest(&Scope::Global).unwrap();
    let p_remove = plan_sync(
        Scope::Global,
        &[],
        &m1,
        Vec::new(),
        &PlanOptions {
            allow_drift: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p_remove.conflicts.len(), 1);
    assert_eq!(p_remove.conflicts[0].kind, ConflictKind::UnexpectedEntryKind);
}

#[test]
fn rollback_of_older_snapshot_preserves_manifest_entries_from_later_syncs() {
    let (_tmp, ctx, store) = make_ctx();
    let target_a = ctx.home_dir.join(".config/opencode/AGENTS.md");
    let target_b = ctx.home_dir.join(".gemini/config/GEMINI.md");

    // S1 creates target A (OpenCode only).
    let desired_a = vec![DesiredTarget {
        agent: AgentId::OpenCode,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target_a.clone(),
        payload: DesiredPayload::file(b"A\n".to_vec()),
    }];
    let m0 = store.load_manifest(&Scope::Global).unwrap();
    let p1 = plan_sync(
        Scope::Global,
        &desired_a,
        &m0,
        Vec::new(),
        &PlanOptions {
            agents: BTreeSet::from([AgentId::OpenCode]),
            ..Default::default()
        },
    )
    .unwrap();
    let s1 = store.apply_sync_plan(&p1).unwrap().backup_snapshot_id.unwrap();

    // S2 creates target B (Antigravity only).
    let desired_b = vec![DesiredTarget {
        agent: AgentId::Antigravity,
        resource_kind: ResourceKind::Prompt,
        slug: None,
        target_path: target_b.clone(),
        payload: DesiredPayload::file(b"B\n".to_vec()),
    }];
    let m1 = store.load_manifest(&Scope::Global).unwrap();
    let p2 = plan_sync(
        Scope::Global,
        &desired_b,
        &m1,
        Vec::new(),
        &PlanOptions {
            agents: BTreeSet::from([AgentId::Antigravity]),
            ..Default::default()
        },
    )
    .unwrap();
    store.apply_sync_plan(&p2).unwrap();

    // Roll back S1: A is removed, B remains on disk AND remains tracked in manifest.toml!
    store
        .rollback_sync(&Scope::Global, Some(&s1), &RollbackOptions::default())
        .unwrap();
    assert!(!target_a.exists());
    assert!(target_b.is_file());
    let m_after = store.load_manifest(&Scope::Global).unwrap();
    assert!(m_after.get(&target_a).is_none());
    assert!(m_after.get(&target_b).is_some());
}

#[test]
fn corrupt_manifest_with_mismatched_entry_kind_and_payload_is_rejected() {
    let (_tmp, ctx, store) = make_ctx();
    let manifest_path = ctx.patchbay_dir.join("manifest.toml");
    fs::create_dir_all(&ctx.patchbay_dir).unwrap();

    // Symlink entry with content_hash instead of symlink_target must fail deserialization.
    let invalid_symlink = r#"
schema_version = 1

[[entries]]
agent = "kiro"
resource_kind = "skill"
slug = "demo"
target_path = "/tmp/demo"
entry_kind = "symlink"
content_hash = "deadbeef"
last_synced_unix_secs = 1
"#;
    fs::write(&manifest_path, invalid_symlink).unwrap();
    assert!(store.load_manifest(&Scope::Global).is_err());

    // File entry missing content_hash must fail deserialization.
    let invalid_file = r#"
schema_version = 1

[[entries]]
agent = "opencode"
resource_kind = "prompt"
target_path = "/tmp/AGENTS.md"
entry_kind = "file"
last_synced_unix_secs = 1
"#;
    fs::write(&manifest_path, invalid_file).unwrap();
    assert!(store.load_manifest(&Scope::Global).is_err());
}

#[test]
fn rollback_latest_when_no_backups_returns_no_sync_backups() {
    let (_tmp, ctx, _) = make_ctx();
    let fresh_store = PatchbayStore::new(&ctx);
    let err = fresh_store
        .rollback_sync(&Scope::Global, None, &RollbackOptions::default())
        .unwrap_err();
    assert!(matches!(err, StoreError::NoSyncBackups));
}
