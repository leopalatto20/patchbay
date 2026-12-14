use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;

use patchbay_adapters::{
    ImportError, ImportOptions, ImportOutcome, Ownership, discover_all_for_store,
    import_skill_candidate, import_skill_groups, inspect_workspace, plan_sync_for_store,
};
use patchbay_core::{
    AgentId, PathContext, PatchbayStore, PlanOptions, RollbackOptions, Scope, Slug, SyncStrategy,
    SyncWarningKind,
};
use tempfile::TempDir;

fn setup_store() -> (TempDir, PathContext, PatchbayStore) {
    let dir = TempDir::new().expect("tempdir");
    let ctx = PathContext::from_home(dir.path());
    let store = PatchbayStore::new(&ctx);
    store.init().expect("init store");
    (dir, ctx, store)
}

#[test]
fn uninstalled_agents_are_skipped_with_warning_and_never_created() {
    let (_tmp, ctx, store) = setup_store();
    // Only OpenCode is installed; Kiro and Antigravity config roots do not exist.
    fs::create_dir_all(ctx.home_dir.join(".config/opencode")).unwrap();

    let slug = Slug::new("core-rules").unwrap();
    store
        .save_prompt(&Scope::Global, &slug, "# Core Rules\nAlways test.\n")
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &slug, AgentId::OpenCode, true)
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &slug, AgentId::Kiro, true)
        .unwrap();

    let plan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();

    // Only OpenCode gets an op; Kiro emits AgentNotInstalled warning and is never created.
    assert_eq!(plan.ops.len(), 1);
    assert_eq!(plan.ops[0].agent, AgentId::OpenCode);
    assert!(plan.warnings.iter().any(|w| {
        w.agent == AgentId::Kiro && w.kind == SyncWarningKind::AgentNotInstalled
    }));

    store.apply_sync_plan(&plan).unwrap();
    assert!(ctx.home_dir.join(".config/opencode/AGENTS.md").is_file());
    assert!(!ctx.home_dir.join(".kiro").exists());
    assert!(!ctx.home_dir.join(".gemini").exists());
}

#[test]
fn end_to_end_sync_and_rollback_across_all_three_agents_preserves_unmanaged_symlinks() {
    let (_tmp, ctx, store) = setup_store();

    // Mark all 3 agents as installed.
    let agy_root = ctx.home_dir.join(".gemini/config");
    let oc_root = ctx.home_dir.join(".config/opencode");
    let kiro_steering = ctx.home_dir.join(".kiro/steering");
    fs::create_dir_all(&agy_root).unwrap();
    fs::create_dir_all(&oc_root).unwrap();
    fs::create_dir_all(&kiro_steering).unwrap();

    // Create an unmanaged external symlink inside ~/.kiro/steering/ that MUST be preserved.
    let external_rule = ctx.home_dir.join("external/team-rule.md");
    fs::create_dir_all(external_rule.parent().unwrap()).unwrap();
    fs::write(&external_rule, "# External Team Rule\n").unwrap();
    let kiro_external_link = kiro_steering.join("team-rule.md");
    symlink(&external_rule, &kiro_external_link).unwrap();

    // Configure Antigravity to use Copy strategy, OpenCode & Kiro use default Symlink.
    store
        .set_agent_strategy(AgentId::Antigravity, SyncStrategy::Copy)
        .unwrap();

    // Create canonical skill enabled for all 3 agents.
    let skill_slug = Slug::new("rust-review").unwrap();
    store
        .create_skill(
            &Scope::Global,
            &skill_slug,
            "---\nname: rust-review\ndescription: Rust code review checklist\n---\n# Rust Review\n",
        )
        .unwrap();
    for agent in AgentId::ALL {
        store
            .set_skill_enabled(&Scope::Global, &skill_slug, agent, true)
            .unwrap();
    }

    // Create two ordered prompt modules (second has Kiro passthrough frontmatter).
    let p1 = Slug::new("base").unwrap();
    let p2 = Slug::new("rust-style").unwrap();
    store
        .save_prompt(&Scope::Global, &p1, "---\ntitle: Base\n---\n# Base\nBe accurate.\n")
        .unwrap();
    store
        .save_prompt(
            &Scope::Global,
            &p2,
            "---\ntitle: Rust Style\ninclusion: always\n---\n# Rust Style\nPrefer small crates.\n",
        )
        .unwrap();
    for agent in AgentId::ALL {
        store
            .set_prompt_enabled(&Scope::Global, &p1, agent, true)
            .unwrap();
        store
            .set_prompt_enabled(&Scope::Global, &p2, agent, true)
            .unwrap();
    }

    // Plan and apply.
    let plan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();
    assert!(plan.conflicts.is_empty());
    // 3 skills + 1 AGY GEMINI.md + 1 OC AGENTS.md + 2 Kiro steering files = 7 ops.
    assert_eq!(plan.ops.len(), 7);

    let report = store.apply_sync_plan(&plan).unwrap();
    assert_eq!(report.created, 7);
    let snap_id = report.backup_snapshot_id.expect("backup created");

    // Verify single-file rendering: clean blank-line concatenation, NO HTML comments!
    let expected_single_file = "# Base\nBe accurate.\n\n# Rust Style\nPrefer small crates.\n";
    let oc_agents = fs::read_to_string(oc_root.join("AGENTS.md")).unwrap();
    let agy_gemini = fs::read_to_string(agy_root.join("GEMINI.md")).unwrap();
    assert_eq!(oc_agents, expected_single_file);
    assert_eq!(agy_gemini, expected_single_file);
    assert!(!oc_agents.contains("<!--"));

    // Verify Kiro multi-file rendering preserves passthrough frontmatter and external symlink.
    let kiro_p1 = fs::read_to_string(kiro_steering.join("patchbay-base.md")).unwrap();
    let kiro_p2 = fs::read_to_string(kiro_steering.join("patchbay-rust-style.md")).unwrap();
    assert_eq!(kiro_p1, "# Base\nBe accurate.\n");
    assert!(kiro_p2.starts_with("---\ninclusion: always\n---\n"));
    assert!(kiro_p2.contains("# Rust Style\nPrefer small crates.\n"));
    assert_eq!(fs::read_link(&kiro_external_link).unwrap(), external_rule);

    // Verify Antigravity skill is a real directory copy, OpenCode/Kiro are symlinks.
    let agy_skill = agy_root.join("skills/rust-review");
    let oc_skill = oc_root.join("skills/rust-review");
    assert!(
        fs::symlink_metadata(&agy_skill).unwrap().is_dir()
            && !fs::symlink_metadata(&agy_skill)
                .unwrap()
                .file_type()
                .is_symlink()
    );
    assert!(fs::symlink_metadata(&oc_skill).unwrap().file_type().is_symlink());

    // Manifest-backed discovery classifies synced targets as Managed and external symlink as Unmanaged.
    let discovery = discover_all_for_store(&store, &ctx, &Scope::Global).unwrap();
    let kiro_disc = discovery
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Kiro)
        .unwrap();
    let ext_prompt = kiro_disc
        .prompts
        .iter()
        .find(|p| p.raw_name == "team-rule.md")
        .unwrap();
    assert_eq!(ext_prompt.ownership, Ownership::Unmanaged);
    let managed_prompt = kiro_disc
        .prompts
        .iter()
        .find(|p| p.raw_name == "patchbay-base.md")
        .unwrap();
    assert_eq!(managed_prompt.ownership, Ownership::Managed);

    // Re-plan is a complete no-op.
    let replan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();
    assert!(replan.is_empty());
    assert_eq!(replan.unchanged_count, 7);

    // Full rollback removes all 7 newly created targets while keeping the external symlink intact.
    let rb = store
        .rollback_sync(&Scope::Global, Some(&snap_id), &RollbackOptions::default())
        .unwrap();
    assert_eq!(rb.removed_targets, 7);
    assert!(!oc_root.join("AGENTS.md").exists());
    assert!(!agy_root.join("GEMINI.md").exists());
    assert!(!kiro_steering.join("patchbay-base.md").exists());
    assert!(!agy_skill.exists());
    assert_eq!(fs::read_link(&kiro_external_link).unwrap(), external_rule);
}

#[test]
fn antigravity_24kb_cap_and_opencode_shared_shadow_emit_warnings_without_truncating() {
    let (_tmp, ctx, store) = setup_store();
    fs::create_dir_all(ctx.home_dir.join(".gemini/config")).unwrap();
    fs::create_dir_all(ctx.home_dir.join(".config/opencode")).unwrap();

    // Shared pool already has `shared-skill`.
    let shared_dir = ctx.shared_skills_dir().join("shared-skill");
    fs::create_dir_all(&shared_dir).unwrap();
    fs::write(
        shared_dir.join("SKILL.md"),
        "---\nname: shared-skill\ndescription: Shared\n---\n# Shared\n",
    )
    .unwrap();

    let skill_slug = Slug::new("shared-skill").unwrap();
    store
        .create_skill(
            &Scope::Global,
            &skill_slug,
            "---\nname: shared-skill\ndescription: Canonical\n---\n# Canonical\n",
        )
        .unwrap();
    store
        .set_skill_enabled(&Scope::Global, &skill_slug, AgentId::OpenCode, true)
        .unwrap();

    // Create a 25,000-byte prompt for Antigravity (> 24,000 byte cap).
    let huge_body = "x".repeat(25_000);
    let prompt_slug = Slug::new("huge-rule").unwrap();
    store
        .save_prompt(&Scope::Global, &prompt_slug, &huge_body)
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &prompt_slug, AgentId::Antigravity, true)
        .unwrap();

    let plan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();

    assert!(plan.warnings.iter().any(|w| {
        w.agent == AgentId::Antigravity && w.kind == SyncWarningKind::SizeLimitExceeded
    }));
    assert!(plan.warnings.iter().any(|w| {
        w.agent == AgentId::OpenCode && w.kind == SyncWarningKind::OpenCodeSharedShadow
    }));

    // Apply and confirm content was NOT silently truncated.
    store.apply_sync_plan(&plan).unwrap();
    let written = fs::read_to_string(ctx.home_dir.join(".gemini/config/GEMINI.md")).unwrap();
    assert_eq!(written.len(), 25_001); // 25_000 'x' + trailing '\n'
}

#[test]
fn disabling_copy_strategy_skill_removes_copied_dir_and_warns_on_symlinked_parent() {
    let (_tmp, ctx, store) = setup_store();
    let agy_root = ctx.home_dir.join(".gemini/config");
    let kiro_root = ctx.home_dir.join(".kiro");
    let external_steering = ctx.home_dir.join("external-steering");
    fs::create_dir_all(&agy_root).unwrap();
    fs::create_dir_all(&kiro_root).unwrap();
    fs::create_dir_all(&external_steering).unwrap();
    // Symlink ~/.kiro/steering -> ~/external-steering to test SymlinkedParentDir warning.
    symlink(&external_steering, kiro_root.join("steering")).unwrap();

    store
        .set_agent_strategy(AgentId::Antigravity, SyncStrategy::Copy)
        .unwrap();

    let skill_slug = Slug::new("copy-skill").unwrap();
    store
        .create_skill(
            &Scope::Global,
            &skill_slug,
            "---\nname: copy-skill\ndescription: Copy skill\n---\n# Body\n",
        )
        .unwrap();
    store
        .set_skill_enabled(&Scope::Global, &skill_slug, AgentId::Antigravity, true)
        .unwrap();

    let prompt_slug = Slug::new("kiro-rule").unwrap();
    store
        .save_prompt(&Scope::Global, &prompt_slug, "# Rule\n")
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &prompt_slug, AgentId::Kiro, true)
        .unwrap();

    let plan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();
    assert!(plan.warnings.iter().any(|w| {
        w.agent == AgentId::Kiro && w.kind == SyncWarningKind::SymlinkedParentDir
    }));
    store.apply_sync_plan(&plan).unwrap();

    let copied_dir = agy_root.join("skills/copy-skill");
    assert!(copied_dir.is_dir());

    // Disable skill -> planner emits RemoveDirCopy and removes it cleanly.
    store
        .set_skill_enabled(&Scope::Global, &skill_slug, AgentId::Antigravity, false)
        .unwrap();
    let remove_plan =
        plan_sync_for_store(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();
    assert_eq!(remove_plan.ops.len(), 1);
    assert!(remove_plan.ops[0].is_removal());
    let report = store.apply_sync_plan(&remove_plan).unwrap();
    assert_eq!(report.removed, 1);
    assert!(!copied_dir.exists());
}

#[test]
fn inspect_workspace_and_targeted_skill_imports_work_consistently() {
    let (_tmp, ctx, store) = setup_store();
    let agy_skill = ctx.home_dir.join(".gemini/config/skills/diverged-skill");
    let oc_skill = ctx.home_dir.join(".config/opencode/skills/diverged-skill");
    let solo_skill = ctx.home_dir.join(".kiro/skills/solo-skill");
    fs::create_dir_all(&agy_skill).unwrap();
    fs::create_dir_all(&oc_skill).unwrap();
    fs::create_dir_all(&solo_skill).unwrap();
    fs::write(
        agy_skill.join("SKILL.md"),
        "---\nname: diverged-skill\ndescription: AG copy\n---\nAG body\n",
    )
    .unwrap();
    fs::write(
        oc_skill.join("SKILL.md"),
        "---\nname: diverged-skill\ndescription: OC copy\n---\nOC body\n",
    )
    .unwrap();
    fs::write(
        solo_skill.join("SKILL.md"),
        "---\nname: solo-skill\ndescription: Solo\n---\nSolo body\n",
    )
    .unwrap();

    let ws = inspect_workspace(&store, &ctx, &Scope::Global, &PlanOptions::default()).unwrap();
    assert!(ws.store_initialized);
    assert!(ws.store.skills.is_empty());
    assert!(ws.discovery.agent(AgentId::Antigravity).unwrap().installed);
    assert!(ws.discovery.agent(AgentId::OpenCode).unwrap().installed);
    assert!(ws.discovery.agent(AgentId::Kiro).unwrap().installed);
    assert!(ws.plan.is_empty());
    assert!(ws.backups.is_empty());

    // Import only `solo-skill` via `import_skill_groups`.
    let solo_slug = Slug::new("solo-skill").unwrap();
    let batch = import_skill_groups(
        &store,
        &ws.discovery,
        &BTreeSet::from([solo_slug.clone()]),
        &ImportOptions::default(),
    )
    .unwrap();
    assert_eq!(batch.imported.len(), 1);
    assert_eq!(batch.imported[0].slug, solo_slug);
    assert_eq!(batch.imported[0].enabled_agents, BTreeSet::from([AgentId::Kiro]));

    // Missing slug returns ImportError::NotFound.
    let missing = Slug::new("does-not-exist").unwrap();
    assert!(matches!(
        import_skill_groups(
            &store,
            &ws.discovery,
            &BTreeSet::from([missing]),
            &ImportOptions::default()
        ),
        Err(ImportError::NotFound { .. })
    ));

    // Import OpenCode's copy of `diverged-skill` via `import_skill_candidate`:
    // only OpenCode should be auto-enabled (not Antigravity, whose hash differs).
    let div_slug = Slug::new("diverged-skill").unwrap();
    let outcome = import_skill_candidate(
        &store,
        &ws.discovery,
        &div_slug,
        &oc_skill,
        &ImportOptions::default(),
    )
    .unwrap();
    match outcome {
        ImportOutcome::Imported(item) => {
            assert_eq!(item.slug, div_slug);
            assert_eq!(item.enabled_agents, BTreeSet::from([AgentId::OpenCode]));
        }
        other => panic!("expected Imported, got {other:?}"),
    }
}
