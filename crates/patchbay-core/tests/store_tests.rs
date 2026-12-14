use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use patchbay_core::{
    AgentId, DEFAULT_MAX_BACKUPS_PER_RESOURCE, DiagnosticKind, FrontmatterError, OnConflict,
    PatchbayStore, PathContext, ResourceKind, Scope, Slug, StoreError, SyncStrategy,
    format_prompt_markdown, normalize_project_path, parse_prompt_md, parse_skill_md,
    split_frontmatter,
};
use tempfile::TempDir;

fn temp_store() -> (TempDir, PathContext, PatchbayStore) {
    let dir = TempDir::new().expect("create temp dir");
    let ctx = PathContext::from_home(dir.path());
    let store = PatchbayStore::new(&ctx);
    (dir, ctx, store)
}

fn slug(s: &str) -> Slug {
    Slug::new(s).expect("valid test slug")
}

fn sample_skill_md(name: &str, desc: &str) -> String {
    format!("---\nname: {name}\ndescription: {desc}\n---\n# {name}\n\nUse this skill.\n")
}

#[test]
fn path_context_and_project_normalization() {
    let ctx = PathContext::from_home("/tmp/fake-home");
    assert_eq!(ctx.patchbay_dir, PathBuf::from("/tmp/fake-home/.config/patchbay"));
    assert_eq!(ctx.shared_skills_dir(), PathBuf::from("/tmp/fake-home/.agents/skills"));

    assert_eq!(
        normalize_project_path(Path::new("/Users/dev/./repo/../app/")).unwrap(),
        "/Users/dev/app"
    );
    assert_eq!(
        normalize_project_path(Path::new("/../../root-clamped")).unwrap(),
        "/root-clamped"
    );
    assert!(matches!(
        normalize_project_path(Path::new("relative/project")),
        Err(StoreError::InvalidScope { .. })
    ));
}

#[test]
fn agent_id_serializes_opencode_without_hyphen() {
    let json = serde_yaml_ng::to_string(&AgentId::OpenCode).unwrap();
    assert_eq!(json.trim(), "opencode");
    let roundtrip: AgentId = serde_yaml_ng::from_str("opencode").unwrap();
    assert_eq!(roundtrip, AgentId::OpenCode);
}

#[test]
fn slug_validation_accepts_and_rejects_expected_values() {
    for valid in ["a", "0", "rust-review", "skill-123-abc", &"a".repeat(64)] {
        assert!(Slug::new(valid).is_ok(), "expected valid slug: {valid:?}");
    }

    for invalid in [
        "",
        &"a".repeat(65),
        "Upper",
        "-leading",
        "trailing-",
        "double--hyphen",
        "under_score",
        "with space",
        "../escape",
        "a/b",
        "a\\b",
        "bad\0nul",
        ".hidden",
    ] {
        assert!(
            matches!(Slug::new(invalid), Err(StoreError::InvalidSlug { .. })),
            "expected invalid slug: {invalid:?}"
        );
    }
}

#[test]
fn frontmatter_edge_cases_and_skill_parsing() {
    // BOM + CRLF + `...` closer + unknown keys + comments
    let raw = "\u{feff}---\r\n# comment\r\nname: rust-review\r\ndescription: Review Rust code\r\nlicense: MIT\r\n...\r\nBody line 1\r\nBody line 2\r\n";
    let (fm, body) = parse_skill_md(raw).unwrap();
    assert_eq!(fm.name, "rust-review");
    assert_eq!(fm.description, "Review Rust code");
    assert!(fm.extra.contains_key("license"));
    assert_eq!(body, "Body line 1\r\nBody line 2\r\n");

    // Unclosed frontmatter is an error
    assert_eq!(
        split_frontmatter("---\nname: oops\n"),
        Err(FrontmatterError::UnclosedFrontmatter)
    );

    // Missing frontmatter fails for SKILL.md
    assert_eq!(
        parse_skill_md("# Just markdown\n"),
        Err(FrontmatterError::MissingFrontmatter)
    );

    // Empty description fails
    assert_eq!(
        parse_skill_md("---\nname: foo\ndescription: \"   \"\n---\nBody\n"),
        Err(FrontmatterError::EmptyField("description"))
    );
}

#[test]
fn prompt_parsing_title_precedence_and_extras() {
    let s = slug("coding-style");

    // 1. Frontmatter title + passthrough Kiro `inclusion`
    let raw = "---\ntitle: Coding Style\ninclusion: always\n---\n# Ignored H1\nUse Rust.\n";
    let (fm, title, body) = parse_prompt_md(&s, raw).unwrap();
    assert_eq!(title, "Coding Style");
    assert_eq!(body, "# Ignored H1\nUse Rust.\n");
    assert!(fm.extra.contains_key("inclusion"));

    // 2. No frontmatter -> first H1 outside fenced code block
    let raw_h1 = "```md\n# Not a heading\n```\n\n# Real Heading\nDetails.\n";
    let (_, title_h1, body_h1) = parse_prompt_md(&s, raw_h1).unwrap();
    assert_eq!(title_h1, "Real Heading");
    assert_eq!(body_h1, raw_h1);

    // 3. No frontmatter and no H1 -> falls back to slug
    let raw_plain = "Always run tests.\n";
    let (_, title_fallback, _) = parse_prompt_md(&s, raw_plain).unwrap();
    assert_eq!(title_fallback, "coding-style");

    // Helper formats valid prompt markdown
    let formatted = format_prompt_markdown(Some("My Prompt"), "Body text.\n");
    let (_, parsed_title, parsed_body) = parse_prompt_md(&s, &formatted).unwrap();
    assert_eq!(parsed_title, "My Prompt");
    assert_eq!(parsed_body, "Body text.\n");
}

#[test]
fn pre_init_reads_create_nothing_and_init_is_idempotent() {
    let (_dir, ctx, store) = temp_store();
    assert!(!ctx.patchbay_dir.exists());

    let snap = store.snapshot(&Scope::Global).unwrap();
    assert!(snap.skills.is_empty());
    assert!(snap.prompts.is_empty());
    assert!(snap.diagnostics.is_empty());
    assert_eq!(snap.strategy_for(AgentId::Kiro), SyncStrategy::Symlink);
    assert!(!ctx.patchbay_dir.exists(), "snapshot must not create files");

    let settings = store.load_settings().unwrap();
    assert_eq!(settings.strategy_for(AgentId::OpenCode), SyncStrategy::Symlink);
    assert!(!ctx.patchbay_dir.exists(), "load_settings must not create files");

    store.init().unwrap();
    assert!(store.layout().config_file().is_file());
    assert!(store.layout().lock_file().is_file());

    // Modify settings, re-run init, verify settings are preserved
    store
        .set_agent_strategy(AgentId::OpenCode, SyncStrategy::Copy)
        .unwrap();
    store.init().unwrap();
    assert_eq!(
        store.load_settings().unwrap().strategy_for(AgentId::OpenCode),
        SyncStrategy::Copy
    );
}

#[test]
fn settings_and_catalog_toml_are_deterministic_and_corrupt_files_are_never_overwritten() {
    let (_dir, _ctx, store) = temp_store();
    store.init().unwrap();

    store
        .set_agent_strategy(AgentId::Kiro, SyncStrategy::Copy)
        .unwrap();
    let bytes1 = fs::read(store.layout().config_file()).unwrap();
    store
        .set_agent_strategy(AgentId::Kiro, SyncStrategy::Copy)
        .unwrap();
    let bytes2 = fs::read(store.layout().config_file()).unwrap();
    assert_eq!(bytes1, bytes2);
    let text = String::from_utf8(bytes1).unwrap();
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"));

    // Corrupt config.toml -> hard error, never overwritten
    let corrupt = "this is not valid toml = = =";
    fs::write(store.layout().config_file(), corrupt).unwrap();
    assert!(matches!(
        store.load_settings(),
        Err(StoreError::Config { .. })
    ));
    assert!(matches!(
        store.set_agent_strategy(AgentId::Antigravity, SyncStrategy::Copy),
        Err(StoreError::Config { .. })
    ));
    assert_eq!(
        fs::read_to_string(store.layout().config_file()).unwrap(),
        corrupt
    );

    // Newer schema_version -> UnsupportedSchema (even with unknown fields)
    let future = "schema_version = 99\nfuture_field = true\n";
    fs::write(store.layout().config_file(), future).unwrap();
    assert!(matches!(
        store.load_settings(),
        Err(StoreError::UnsupportedSchema {
            found: 99,
            supported: 1,
            ..
        })
    ));
}

#[test]
fn skill_crud_supporting_files_replace_and_verbatim_preservation() {
    let (dir, _ctx, store) = temp_store();
    let s = slug("pdf-tools");

    // Create single-file skill with comments & unknown keys
    let raw_v1 = "---\n# keep this comment\nname: pdf-tools\ndescription: Work with PDFs\nallowed-tools: Bash\n---\n\nLine 1\n";
    let created = store.create_skill(&Scope::Global, &s, raw_v1).unwrap();
    assert_eq!(created.raw_markdown, raw_v1);
    assert!(created.enabled.is_empty());

    // Duplicate create fails
    assert!(matches!(
        store.create_skill(&Scope::Global, &s, raw_v1),
        Err(StoreError::AlreadyExists {
            kind: ResourceKind::Skill,
            ..
        })
    ));

    // Toggle agents
    store
        .set_skill_enabled(&Scope::Global, &s, AgentId::Kiro, true)
        .unwrap();
    store
        .set_skill_enabled(&Scope::Global, &s, AgentId::OpenCode, true)
        .unwrap();

    // Update SKILL.md verbatim -> creates backup & preserves toggles
    let raw_v2 = "---\nname: pdf-tools\ndescription: Updated PDF tools\n---\nNew body.\n";
    let updated = store
        .write_skill_markdown(&Scope::Global, &s, raw_v2)
        .unwrap();
    assert_eq!(updated.raw_markdown, raw_v2);
    assert!(updated.enabled.contains(&AgentId::Kiro));
    assert!(updated.enabled.contains(&AgentId::OpenCode));

    // Invalid markdown update fails without touching existing file
    assert!(matches!(
        store.write_skill_markdown(&Scope::Global, &s, "no frontmatter"),
        Err(StoreError::InvalidSkill { .. })
    ));
    assert_eq!(
        store.load_skill(&Scope::Global, &s).unwrap().raw_markdown,
        raw_v2
    );

    // Replace from source dir with supporting files -> preserves toggles & backs up old tree
    let src_dir = dir.path().join("external-pdf-tools");
    fs::create_dir_all(src_dir.join("scripts")).unwrap();
    fs::create_dir_all(src_dir.join("references")).unwrap();
    fs::write(
        src_dir.join("SKILL.md"),
        sample_skill_md("pdf-tools", "Full tree"),
    )
    .unwrap();
    let script_path = src_dir.join("scripts").join("run.sh");
    fs::write(&script_path, "#!/bin/sh\necho ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(src_dir.join("references").join("spec.md"), "# Spec\n").unwrap();

    assert!(matches!(
        store.create_skill_from_dir(&Scope::Global, &s, &src_dir, OnConflict::Fail),
        Err(StoreError::AlreadyExists { .. })
    ));

    let replaced = store
        .create_skill_from_dir(&Scope::Global, &s, &src_dir, OnConflict::Replace)
        .unwrap();
    assert_eq!(
        replaced.supporting_files,
        vec![
            PathBuf::from("references/spec.md"),
            PathBuf::from("scripts/run.sh")
        ]
    );
    assert!(replaced.enabled.contains(&AgentId::Kiro));
    assert!(replaced.enabled.contains(&AgentId::OpenCode));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let copied_mode = fs::metadata(replaced.dir().join("scripts/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(copied_mode & 0o777, 0o755);
    }

    // Delete skill backs up full tree and removes from catalog
    store.delete_skill(&Scope::Global, &s).unwrap();
    assert!(matches!(
        store.load_skill(&Scope::Global, &s),
        Err(StoreError::NotFound {
            kind: ResourceKind::Skill,
            ..
        })
    ));
    assert!(matches!(
        store.set_skill_enabled(&Scope::Global, &s, AgentId::Kiro, true),
        Err(StoreError::NotFound {
            kind: ResourceKind::Skill,
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn create_skill_from_dir_resolves_top_level_symlink_but_rejects_nested_symlinks() {
    use std::os::unix::fs::symlink;

    let (dir, _ctx, store) = temp_store();
    let real_src = dir.path().join("real-skill");
    fs::create_dir_all(&real_src).unwrap();
    fs::write(
        real_src.join("SKILL.md"),
        sample_skill_md("linked-skill", "Imported via top-level symlink"),
    )
    .unwrap();

    let top_link = dir.path().join("symlink-to-skill");
    symlink(&real_src, &top_link).unwrap();

    let s1 = slug("linked-skill");
    let imported = store
        .create_skill_from_dir(&Scope::Global, &s1, &top_link, OnConflict::Fail)
        .unwrap();
    assert!(!fs::symlink_metadata(imported.dir())
        .unwrap()
        .file_type()
        .is_symlink());

    // Nested symlink inside source must fail
    let secret = dir.path().join("secret.txt");
    fs::write(&secret, "top secret").unwrap();
    symlink(&secret, real_src.join("escape.txt")).unwrap();

    let s2 = slug("nested-link");
    assert!(matches!(
        store.create_skill_from_dir(&Scope::Global, &s2, &real_src, OnConflict::Fail),
        Err(StoreError::SymlinkEncountered { .. })
    ));
}

#[test]
fn prompt_crud_ordering_ties_reorder_and_overflow() {
    let (_dir, _ctx, store) = temp_store();
    let p1 = slug("baseline");
    let p2 = slug("rust-rules");
    let p3 = slug("git-hygiene");

    let m1 = store
        .save_prompt(&Scope::Global, &p1, "# Baseline\nBe concise.\n")
        .unwrap();
    let m2 = store
        .save_prompt(&Scope::Global, &p2, "---\ntitle: Rust\n---\nNo unsafe.\n")
        .unwrap();
    let m3 = store
        .save_prompt(&Scope::Global, &p3, "Commit small changes.\n")
        .unwrap();

    assert_eq!((m1.order, m2.order, m3.order), (10, 20, 30));
    assert_eq!(m1.title, "Baseline");
    assert_eq!(m2.title, "Rust");
    assert_eq!(m3.title, "git-hygiene");

    // Toggle per agent
    store
        .set_prompt_enabled(&Scope::Global, &p1, AgentId::Antigravity, true)
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &p2, AgentId::Antigravity, true)
        .unwrap();
    store
        .set_prompt_enabled(&Scope::Global, &p3, AgentId::Kiro, true)
        .unwrap();

    // Tie-break duplicate orders deterministically by slug
    store.set_prompt_order(&Scope::Global, &p1, 50).unwrap();
    store.set_prompt_order(&Scope::Global, &p2, 50).unwrap();
    let snap = store.snapshot(&Scope::Global).unwrap();
    let agy_slugs: Vec<&str> = snap
        .prompts_for(AgentId::Antigravity)
        .map(|p| p.slug.as_str())
        .collect();
    assert_eq!(agy_slugs, vec!["baseline", "rust-rules"]);

    // Reorder puts specified slugs first, unlisted after in relative order
    store
        .reorder_prompts(&Scope::Global, &[p3.clone(), p1.clone()])
        .unwrap();
    let list = store.snapshot(&Scope::Global).unwrap().prompts;
    let orders: Vec<(&str, u32)> = list.iter().map(|p| (p.slug.as_str(), p.order)).collect();
    assert_eq!(
        orders,
        vec![("git-hygiene", 10), ("baseline", 20), ("rust-rules", 30)]
    );
    assert!(store.contains(&Scope::Global, ResourceKind::Prompt, &p1).unwrap());
    assert!(
        !store
            .contains(&Scope::Global, ResourceKind::Skill, &p1)
            .unwrap()
    );

    // Unknown slug in reorder fails with NotFound
    assert!(matches!(
        store.reorder_prompts(&Scope::Global, &[slug("does-not-exist")]),
        Err(StoreError::NotFound {
            kind: ResourceKind::Prompt,
            ..
        })
    ));

    // Checked arithmetic overflow on u32::MAX
    store
        .set_prompt_order(&Scope::Global, &p1, u32::MAX)
        .unwrap();
    assert!(matches!(
        store.save_prompt(&Scope::Global, &slug("overflow-test"), "hi\n"),
        Err(StoreError::OrderOverflow)
    ));

    // Delete prompt
    store.delete_prompt(&Scope::Global, &p2).unwrap();
    assert!(matches!(
        store.load_prompt(&Scope::Global, &p2),
        Err(StoreError::NotFound {
            kind: ResourceKind::Prompt,
            ..
        })
    ));
}

#[test]
fn global_and_project_scopes_are_isolated_and_detect_collisions() {
    let (_dir, _ctx, store) = temp_store();
    let proj_a = Scope::Project(PathBuf::from("/workspace/project-a"));
    let proj_b = Scope::Project(PathBuf::from("/workspace/project-b"));
    let s = slug("shared-slug");

    store
        .save_prompt(&Scope::Global, &s, "# Global prompt\n")
        .unwrap();
    store
        .save_prompt(&proj_a, &s, "# Project A prompt\n")
        .unwrap();
    store
        .save_prompt(&proj_b, &s, "# Project B prompt\n")
        .unwrap();

    store
        .set_prompt_enabled(&Scope::Global, &s, AgentId::Kiro, true)
        .unwrap();
    store
        .set_prompt_enabled(&proj_a, &s, AgentId::OpenCode, true)
        .unwrap();

    let snap_g = store.snapshot(&Scope::Global).unwrap();
    let snap_a = store.snapshot(&proj_a).unwrap();
    let snap_b = store.snapshot(&proj_b).unwrap();

    assert_eq!(snap_g.prompts[0].title, "Global prompt");
    assert_eq!(snap_a.prompts[0].title, "Project A prompt");
    assert_eq!(snap_b.prompts[0].title, "Project B prompt");

    assert!(snap_g.prompts[0].enabled.contains(&AgentId::Kiro));
    assert!(!snap_a.prompts[0].enabled.contains(&AgentId::Kiro));
    assert!(snap_a.prompts[0].enabled.contains(&AgentId::OpenCode));
    assert!(snap_b.prompts[0].enabled.is_empty());

    // Tamper with scope.toml to simulate collision -> ScopeCollision
    let scope_layout_a = store.layout().scope_layout(&proj_a).unwrap();
    let scope_file = scope_layout_a.scope_file().unwrap();
    fs::write(
        &scope_file,
        "schema_version = 1\nkind = \"project\"\nroot = \"/workspace/other\"\n",
    )
    .unwrap();
    assert!(matches!(
        store.snapshot(&proj_a),
        Err(StoreError::ScopeCollision { .. })
    ));
}

#[test]
fn backup_retention_keeps_only_last_ten_generations() {
    let (_dir, _ctx, store) = temp_store();
    let s = slug("frequent-edit");
    store.save_prompt(&Scope::Global, &s, "v0\n").unwrap();

    for i in 1..=15 {
        store
            .save_prompt(&Scope::Global, &s, &format!("v{i}\n"))
            .unwrap();
    }

    let scope_layout = store.layout().scope_layout(&Scope::Global).unwrap();
    let backup_dir = scope_layout.backup_resource_dir(ResourceKind::Prompt, &s);
    let mut gens: Vec<String> = fs::read_dir(&backup_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    gens.sort();

    assert_eq!(gens.len(), DEFAULT_MAX_BACKUPS_PER_RESOURCE);
    // Latest backup should hold v14 (before v15 overwrote it)
    let latest_content =
        fs::read_to_string(backup_dir.join(gens.last().unwrap()).join("frequent-edit.md")).unwrap();
    assert_eq!(latest_content, "v14\n");
}

#[test]
fn snapshot_surfaces_non_fatal_diagnostics_alongside_healthy_resources() {
    let (_dir, _ctx, store) = temp_store();
    store.init().unwrap();

    let scope_layout = store.layout().scope_layout(&Scope::Global).unwrap();

    // 1. Healthy skill with name != slug -> NameMismatch
    let good = slug("good-skill");
    store
        .create_skill(
            &Scope::Global,
            &good,
            &sample_skill_md("Different Display Name", "Valid skill"),
        )
        .unwrap();

    // 2. Dotfile ignored
    fs::write(scope_layout.skills_dir().join(".DS_Store"), b"junk").unwrap();
    fs::write(scope_layout.prompts_dir().join(".DS_Store"), b"junk").unwrap();

    // 3. Invalid slug directory
    fs::create_dir_all(scope_layout.skills_dir().join("Bad_Slug")).unwrap();

    // 4. Skill directory missing SKILL.md
    fs::create_dir_all(scope_layout.skills_dir().join("empty-skill")).unwrap();

    // 5. Malformed SKILL.md
    let broken_dir = scope_layout.skills_dir().join("broken-skill");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::write(broken_dir.join("SKILL.md"), "---\nunclosed").unwrap();

    // 6. Unconfigured skill on disk (not in catalog)
    let unconf_dir = scope_layout.skills_dir().join("manual-skill");
    fs::create_dir_all(&unconf_dir).unwrap();
    fs::write(
        unconf_dir.join("SKILL.md"),
        sample_skill_md("manual-skill", "Added manually"),
    )
    .unwrap();

    // 7. Orphan catalog entry (manually delete prompt file after saving)
    let orphan_prompt = slug("orphan-prompt");
    store
        .save_prompt(&Scope::Global, &orphan_prompt, "Soon deleted.\n")
        .unwrap();
    fs::remove_file(scope_layout.prompt_file(&orphan_prompt)).unwrap();

    let snap = store.snapshot(&Scope::Global).unwrap();
    let skill_slugs: Vec<&str> = snap.skills.iter().map(|s| s.slug().as_str()).collect();
    assert_eq!(skill_slugs, vec!["good-skill", "manual-skill"]);

    let problems: Vec<DiagnosticKind> = snap.diagnostics.iter().map(|d| d.problem).collect();
    assert!(problems.contains(&DiagnosticKind::NameMismatch));
    assert!(problems.contains(&DiagnosticKind::InvalidSlug));
    assert!(problems.contains(&DiagnosticKind::MissingSkillMd));
    assert!(problems.contains(&DiagnosticKind::ParseError));
    assert!(problems.contains(&DiagnosticKind::UnconfiguredResource));
    assert!(problems.contains(&DiagnosticKind::OrphanCatalogEntry));
}

#[test]
fn concurrent_mutations_and_snapshots_under_advisory_lock() {
    let (_dir, _ctx, store) = temp_store();
    store.init().unwrap();

    let s1 = slug("skill-one");
    let s2 = slug("skill-two");
    store
        .create_skill(&Scope::Global, &s1, &sample_skill_md("skill-one", "One"))
        .unwrap();
    store
        .create_skill(&Scope::Global, &s2, &sample_skill_md("skill-two", "Two"))
        .unwrap();

    let store = Arc::new(store);
    let mut handles = Vec::new();

    for i in 0..4 {
        let store = Arc::clone(&store);
        let target = if i % 2 == 0 { s1.clone() } else { s2.clone() };
        let agent = AgentId::ALL[i % AgentId::ALL.len()];
        handles.push(thread::spawn(move || {
            for round in 0..10 {
                store
                    .set_skill_enabled(&Scope::Global, &target, agent, round % 2 == 0)
                    .unwrap();
                let snap = store.snapshot(&Scope::Global).unwrap();
                assert_eq!(snap.skills.len(), 2);
            }
        }));
    }

    for h in handles {
        h.join().expect("worker thread panicked");
    }

    let final_snap = store.snapshot(&Scope::Global).unwrap();
    assert_eq!(final_snap.skills.len(), 2);
    assert!(final_snap.diagnostics.is_empty());
}
