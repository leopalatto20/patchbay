#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs as unix_fs;
use std::path::{Path, PathBuf};

use patchbay_adapters::{
    ANTIGRAVITY_MAX_PROMPT_BYTES, DiscoveryDiagnosticKind, DiscoverySource, EntryLinkKind,
    GroupRelation, ImportConflictPolicy, ImportEnablement, ImportError, ImportOptions,
    ImportOutcome, ImportSkipReason, ManagedTargetSet, Ownership, SkillPresence, builtin_adapters,
    discover_all, discover_all_with_managed, import_discovered, import_prompt, import_skill,
};
use patchbay_core::{AgentId, PathContext, PatchbayStore, ResourceKind, Scope, Slug};
use tempfile::TempDir;

#[derive(Debug, Clone, PartialEq, Eq)]
enum FsNode {
    Dir,
    File(Vec<u8>),
    Symlink(PathBuf),
}

/// Recursively captures every entry under `root` without following symlinks so tests can
/// mechanically prove that discovery and import never mutate source directories.
fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, FsNode> {
    fn walk(base: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, FsNode>) {
        let Ok(rd) = fs::read_dir(cur) else {
            return;
        };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path.strip_prefix(base).unwrap().to_path_buf();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap();
                out.insert(rel, FsNode::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel, FsNode::Dir);
                walk(base, &path, out);
            } else if meta.is_file() {
                out.insert(rel, FsNode::File(fs::read(&path).unwrap()));
            }
        }
    }

    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_valid_skill(dir: &Path, name: &str, desc: &str, body: &str) {
    let md = format!(
        "---\nname: {name}\ndescription: \"{desc}\"\ndisable-model-invocation: true\n---\n\n{body}\n"
    );
    write_file(&dir.join("SKILL.md"), &md);
}

#[test]
fn missing_agent_directories_produce_clean_empty_report() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    let report = discover_all(&ctx);
    assert!(report.shared_skills.is_empty());
    assert!(report.skill_groups.is_empty());
    assert!(report.prompt_groups.is_empty());
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.agents.len(), 3);
    assert!(report.agents.iter().all(|a| !a.installed));
}

#[test]
fn real_world_symlink_topology_opencode_implicit_pool_and_non_destructive_import() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let external_dir = tmp.path().join("external-repo");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&external_dir).unwrap();

    let ctx = PathContext::from_home(&home);

    // 1. Shared skill with supporting file & extra frontmatter.
    let shared_reframe = ctx.shared_skills_dir().join("reframe");
    write_valid_skill(&shared_reframe, "reframe", "Reframe a problem", "Reframe body");
    write_file(
        &shared_reframe.join("references").join("guide.md"),
        "# Reference Guide\n",
    );

    // 2. Antigravity relative symlink to ~/.agents/skills/reframe.
    let agy_skills = home.join(".gemini/config/skills");
    fs::create_dir_all(&agy_skills).unwrap();
    unix_fs::symlink("../../../.agents/skills/reframe", agy_skills.join("reframe")).unwrap();

    // 3. Kiro relative symlink to ~/.agents/skills/reframe + external steering symlink + normal steering file with passthrough frontmatter.
    let kiro_skills = home.join(".kiro/skills");
    fs::create_dir_all(&kiro_skills).unwrap();
    unix_fs::symlink("../../.agents/skills/reframe", kiro_skills.join("reframe")).unwrap();

    let external_prompt = external_dir.join("worktree-branch.md");
    write_file(&external_prompt, "# Worktree Branch\nDo not touch.\n");
    let kiro_steering = home.join(".kiro/steering");
    fs::create_dir_all(&kiro_steering).unwrap();
    unix_fs::symlink(
        &external_prompt,
        kiro_steering.join("agent-launcher-branch.md"),
    )
    .unwrap();
    write_file(
        &kiro_steering.join("rust-conventions.md"),
        "---\ninclusion: always\n---\n# Rust Conventions\nUse Result.\n",
    );

    // 4. OpenCode with AGENTS.md and NO skills/ dir (implicitly sees ~/.agents/skills/).
    write_file(
        &home.join(".config/opencode/AGENTS.md"),
        "Always write clean Rust.\n",
    );

    // Snapshot all source directories BEFORE discovery & import.
    let before_agy = snapshot_tree(&home.join(".gemini"));
    let before_oc = snapshot_tree(&home.join(".config/opencode"));
    let before_kiro = snapshot_tree(&home.join(".kiro"));
    let before_shared = snapshot_tree(&home.join(".agents"));
    let before_external = snapshot_tree(&external_dir);

    // Discovery determinism check.
    let report1 = discover_all(&ctx);
    let report2 = discover_all(&ctx);
    assert_eq!(report1, report2);

    // Verify deduplicated skill group for `reframe`.
    assert_eq!(report1.skill_groups.len(), 1);
    let reframe_group = &report1.skill_groups[0];
    assert_eq!(reframe_group.slug.as_str(), "reframe");
    assert_eq!(reframe_group.relation, GroupRelation::SameTarget);
    assert!(!reframe_group.opencode_shared_shadow);
    assert_eq!(
        reframe_group.observed_agents(),
        BTreeSet::from([AgentId::Antigravity, AgentId::OpenCode, AgentId::Kiro])
    );

    // Verify OpenCode saw `reframe` via ImplicitSharedPool.
    let oc_disc = report1
        .agents
        .iter()
        .find(|a| a.agent == AgentId::OpenCode)
        .unwrap();
    assert_eq!(oc_disc.skills.len(), 1);
    assert_eq!(oc_disc.skills[0].presence, SkillPresence::ImplicitSharedPool);
    assert_eq!(oc_disc.prompts.len(), 1);
    assert_eq!(
        oc_disc.prompts[0].suggested_slug.as_ref().unwrap().as_str(),
        "opencode-agents"
    );

    // Verify Kiro external steering symlink is clearly flagged as unmanaged external symlink.
    let kiro_disc = report1
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Kiro)
        .unwrap();
    let ext_prompt_disc = kiro_disc
        .prompts
        .iter()
        .find(|p| p.raw_name == "agent-launcher-branch.md")
        .unwrap();
    assert!(ext_prompt_disc.is_unmanaged());
    assert!(ext_prompt_disc.is_external_symlink());
    assert!(ext_prompt_disc
        .diagnostics
        .iter()
        .any(|d| d.kind == DiscoveryDiagnosticKind::ExternalSymlink));

    // Import into PatchbayStore.
    let store = PatchbayStore::new(&ctx);
    let import_report = import_discovered(&store, &report1, &ImportOptions::default()).unwrap();

    // Expect: `reframe` skill, `opencode-agents` prompt, `rust-conventions` prompt imported;
    // `agent-launcher-branch` external symlink skipped!
    assert_eq!(import_report.imported.len(), 3);
    assert_eq!(import_report.skipped.len(), 1);
    assert_eq!(import_report.skipped[0].reason, ImportSkipReason::ExternalSymlink);
    assert_eq!(
        import_report.skipped[0].slug.as_ref().unwrap().as_str(),
        "agent-launcher-branch"
    );

    // Mechanical proof that ZERO source files/symlinks were mutated or deleted.
    assert_eq!(before_agy, snapshot_tree(&home.join(".gemini")));
    assert_eq!(before_oc, snapshot_tree(&home.join(".config/opencode")));
    assert_eq!(before_kiro, snapshot_tree(&home.join(".kiro")));
    assert_eq!(before_shared, snapshot_tree(&home.join(".agents")));
    assert_eq!(before_external, snapshot_tree(&external_dir));

    // Round-trip verification via PatchbayStore::snapshot with ZERO StoreDiagnostics.
    let snap = store.snapshot(&Scope::Global).unwrap();
    assert!(
        snap.diagnostics.is_empty(),
        "unexpected store diagnostics: {:?}",
        snap.diagnostics
    );
    assert_eq!(snap.skills.len(), 1);
    let skill = &snap.skills[0];
    assert_eq!(skill.slug().as_str(), "reframe");
    assert_eq!(
        skill.supporting_files,
        vec![PathBuf::from("references/guide.md")]
    );
    assert!(skill.frontmatter_extra.contains_key("disable-model-invocation"));
    // Auto-enabled for agents with explicit entries (Antigravity, Kiro); OpenCode's implicit
    // ~/.agents/skills/ visibility does not auto-enable it, preventing duplicate-load collisions.
    assert_eq!(
        skill.enabled,
        BTreeSet::from([AgentId::Antigravity, AgentId::Kiro])
    );

    assert_eq!(snap.prompts.len(), 2);
    let rust_prompt = snap
        .prompts
        .iter()
        .find(|p| p.slug.as_str() == "rust-conventions")
        .unwrap();
    assert!(rust_prompt.frontmatter_extra.contains_key("inclusion"));
    assert_eq!(rust_prompt.enabled, BTreeSet::from([AgentId::Kiro]));

    let oc_prompt = snap
        .prompts
        .iter()
        .find(|p| p.slug.as_str() == "opencode-agents")
        .unwrap();
    assert_eq!(oc_prompt.enabled, BTreeSet::from([AgentId::OpenCode]));

    // Idempotency: second import with default `Skip` skips all imported items cleanly.
    let second = import_discovered(&store, &report1, &ImportOptions::default()).unwrap();
    assert!(second.imported.is_empty());
    assert_eq!(second.skipped.len(), 4);
    assert_eq!(
        second
            .skipped
            .iter()
            .filter(|s| s.reason == ImportSkipReason::AlreadyInStore)
            .count(),
        3
    );

    // `Fail` policy errors on existing slug.
    let fail_opts = ImportOptions {
        on_conflict: ImportConflictPolicy::Fail,
        ..Default::default()
    };
    let err = import_discovered(&store, &report1, &fail_opts).unwrap_err();
    assert!(matches!(err, ImportError::AlreadyExists { .. }));

    // `Replace` policy replaces cleanly.
    let replace_opts = ImportOptions {
        on_conflict: ImportConflictPolicy::Replace,
        ..Default::default()
    };
    let replaced = import_discovered(&store, &report1, &replace_opts).unwrap();
    assert_eq!(replaced.imported.len(), 3);
    assert!(replaced.imported.iter().all(|i| i.replaced_existing));
}

#[test]
fn opencode_shared_pool_shadow_and_collision_detection() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    // Shared pool has `same-link` and `diverged-skill`.
    write_valid_skill(
        &ctx.shared_skills_dir().join("same-link"),
        "same-link",
        "Shared skill",
        "Shared v1",
    );
    write_valid_skill(
        &ctx.shared_skills_dir().join("diverged-skill"),
        "diverged-skill",
        "Shared skill",
        "Shared v1",
    );

    // OpenCode explicitly symlinks `same-link` AND has a diverged local copy of `diverged-skill`.
    let oc_skills = tmp.path().join(".config/opencode/skills");
    fs::create_dir_all(&oc_skills).unwrap();
    unix_fs::symlink(
        "../../../.agents/skills/same-link",
        oc_skills.join("same-link"),
    )
    .unwrap();
    write_valid_skill(
        &oc_skills.join("diverged-skill"),
        "diverged-skill",
        "Local override",
        "OpenCode local v2",
    );

    let report = discover_all(&ctx);

    let same_group = report
        .skill_groups
        .iter()
        .find(|g| g.slug.as_str() == "same-link")
        .unwrap();
    assert!(same_group.opencode_shared_shadow);
    assert_eq!(same_group.relation, GroupRelation::SameTarget);

    let div_group = report
        .skill_groups
        .iter()
        .find(|g| g.slug.as_str() == "diverged-skill")
        .unwrap();
    assert!(div_group.opencode_shared_shadow);
    assert_eq!(div_group.relation, GroupRelation::Diverged);

    let shadow_warnings: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.kind == DiscoveryDiagnosticKind::OpenCodeSharedShadow)
        .collect();
    assert_eq!(shadow_warnings.len(), 2);
}

#[test]
fn symlink_torture_broken_chained_cyclic_and_nested_symlinks() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    let agy_skills = tmp.path().join(".gemini/config/skills");
    fs::create_dir_all(&agy_skills).unwrap();

    // 1. Broken skill symlink.
    unix_fs::symlink("/nonexistent/path/to/skill", agy_skills.join("broken-skill")).unwrap();

    // 2. Cyclic skill symlinks (loop-a -> loop-b -> loop-a).
    unix_fs::symlink("loop-b", agy_skills.join("loop-a")).unwrap();
    unix_fs::symlink("loop-a", agy_skills.join("loop-b")).unwrap();

    // 3. Chained relative symlinks (chained -> hop -> real).
    let real_skill = ctx.shared_skills_dir().join("real-skill");
    write_valid_skill(&real_skill, "real-skill", "Chained target", "Hello");
    let hop = tmp.path().join(".gemini/config/hop-skill");
    unix_fs::symlink("../../.agents/skills/real-skill", &hop).unwrap();
    unix_fs::symlink("../hop-skill", agy_skills.join("chained-skill")).unwrap();

    // 4. Skill with nested symlink inside it (must be flagged & not importable).
    let nested_dir = agy_skills.join("has-nested");
    write_valid_skill(&nested_dir, "has-nested", "Has nested link", "Body");
    let outside_file = tmp.path().join("outside.txt");
    write_file(&outside_file, "secret");
    unix_fs::symlink(&outside_file, nested_dir.join("escape.txt")).unwrap();

    // 5. Broken prompt symlink.
    unix_fs::symlink(
        "/nonexistent/GEMINI.md",
        tmp.path().join(".gemini/config/GEMINI.md"),
    )
    .unwrap();

    let report = discover_all(&ctx);
    let agy = report
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Antigravity)
        .unwrap();

    let broken = agy
        .skills
        .iter()
        .find(|s| s.raw_name == "broken-skill")
        .unwrap();
    assert!(matches!(broken.link_kind, EntryLinkKind::BrokenSymlink { .. }));
    assert!(broken.is_unmanaged());
    assert!(!broken.is_importable());

    let loop_a = agy.skills.iter().find(|s| s.raw_name == "loop-a").unwrap();
    assert!(matches!(loop_a.link_kind, EntryLinkKind::CyclicSymlink { .. }));
    assert!(!loop_a.is_importable());

    let chained = agy
        .skills
        .iter()
        .find(|s| s.raw_name == "chained-skill")
        .unwrap();
    assert!(matches!(
        chained.link_kind,
        EntryLinkKind::SymlinkToSharedPool { .. }
    ));
    assert!(chained.is_importable());

    let nested = agy
        .skills
        .iter()
        .find(|s| s.raw_name == "has-nested")
        .unwrap();
    assert!(nested.has_nested_symlinks);
    assert!(!nested.is_importable());
    assert!(nested
        .diagnostics
        .iter()
        .any(|d| d.kind == DiscoveryDiagnosticKind::NestedSymlink));

    let broken_prompt = agy
        .prompts
        .iter()
        .find(|p| p.raw_name == "GEMINI.md")
        .unwrap();
    assert!(matches!(
        broken_prompt.link_kind,
        EntryLinkKind::BrokenSymlink { .. }
    ));
    assert!(!broken_prompt.is_importable());
}

#[test]
fn antigravity_prompts_and_24kb_limit_warning() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    let agy_root = tmp.path().join(".gemini/config");
    let big_content = "x".repeat(ANTIGRAVITY_MAX_PROMPT_BYTES + 128);
    write_file(&agy_root.join("GEMINI.md"), &big_content);
    write_file(&agy_root.join("AGENTS.md"), "# Antigravity Agents\n");
    write_file(&agy_root.join("rules/My_Style Rule.md"), "# Style\n");

    let report = discover_all(&ctx);
    let agy = report
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Antigravity)
        .unwrap();

    assert_eq!(agy.prompts.len(), 3);

    let gemini = agy.prompts.iter().find(|p| p.raw_name == "GEMINI.md").unwrap();
    assert_eq!(
        gemini.suggested_slug.as_ref().unwrap().as_str(),
        "antigravity-gemini"
    );
    assert_eq!(gemini.exceeds_byte_limit, Some(ANTIGRAVITY_MAX_PROMPT_BYTES));
    assert!(gemini
        .diagnostics
        .iter()
        .any(|d| d.kind == DiscoveryDiagnosticKind::SizeLimitExceeded));

    let agents = agy.prompts.iter().find(|p| p.raw_name == "AGENTS.md").unwrap();
    assert_eq!(
        agents.suggested_slug.as_ref().unwrap().as_str(),
        "antigravity-agents"
    );
    assert_eq!(agents.exceeds_byte_limit, None);

    let rule = agy
        .prompts
        .iter()
        .find(|p| p.raw_name == "rules/My_Style Rule.md")
        .unwrap();
    assert_eq!(rule.suggested_slug.as_ref().unwrap().as_str(), "my-style-rule");
}

#[test]
fn diverged_conflicts_skip_on_batch_and_resolve_via_explicit_slug_override() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    // Diverged skill in Antigravity vs Kiro.
    write_valid_skill(
        &tmp.path().join(".gemini/config/skills/deploy"),
        "deploy",
        "Agy deploy",
        "Antigravity deploy steps",
    );
    write_valid_skill(
        &tmp.path().join(".kiro/skills/deploy"),
        "deploy",
        "Kiro deploy",
        "Kiro deploy steps",
    );

    // Diverged prompt with same normalized slug `style` in Antigravity rules/ vs Kiro steering/.
    write_file(
        &tmp.path().join(".gemini/config/rules/style.md"),
        "# Antigravity Style\n",
    );
    write_file(
        &tmp.path().join(".kiro/steering/style.md"),
        "# Kiro Style\n",
    );

    let report = discover_all(&ctx);
    let store = PatchbayStore::new(&ctx);

    // Batch import skips both diverged conflicts without guessing.
    let batch = import_discovered(&store, &report, &ImportOptions::default()).unwrap();
    assert!(batch.imported.is_empty());
    assert_eq!(batch.skipped.len(), 2);
    assert!(batch
        .skipped
        .iter()
        .all(|s| matches!(s.reason, ImportSkipReason::DivergedConflict { .. })));

    // Explicit resolution with slug overrides imports both cleanly.
    let skill_group = &report.skill_groups[0];
    let agy_skill = skill_group
        .entries
        .iter()
        .find(|e| e.source == DiscoverySource::Agent(AgentId::Antigravity))
        .unwrap();
    let kiro_skill = skill_group
        .entries
        .iter()
        .find(|e| e.source == DiscoverySource::Agent(AgentId::Kiro))
        .unwrap();

    let opts = ImportOptions::default();
    let r1 = import_skill(
        &store,
        agy_skill,
        Some(Slug::new("deploy-antigravity").unwrap()),
        &[AgentId::Antigravity],
        &opts,
    )
    .unwrap();
    let r2 = import_skill(
        &store,
        kiro_skill,
        Some(Slug::new("deploy-kiro").unwrap()),
        &[AgentId::Kiro],
        &opts,
    )
    .unwrap();
    assert!(matches!(r1, ImportOutcome::Imported(_)));
    assert!(matches!(r2, ImportOutcome::Imported(_)));

    let prompt_group = &report.prompt_groups[0];
    let agy_prompt = prompt_group
        .entries
        .iter()
        .find(|e| e.agent == AgentId::Antigravity)
        .unwrap();
    let r3 = import_prompt(
        &store,
        agy_prompt,
        Some(Slug::new("style-antigravity").unwrap()),
        &[AgentId::Antigravity],
        &opts,
    )
    .unwrap();
    assert!(matches!(r3, ImportOutcome::Imported(_)));

    let snap = store.snapshot(&Scope::Global).unwrap();
    // Skills imported under a slug_override keep their verbatim SKILL.md (`name: deploy`),
    // so PatchbayStore surfaces informational NameMismatch diagnostics while loading them cleanly.
    assert!(
        snap.diagnostics
            .iter()
            .all(|d| d.problem == patchbay_core::DiagnosticKind::NameMismatch),
        "unexpected store diagnostics: {:?}",
        snap.diagnostics
    );
    assert_eq!(snap.skills.len(), 2);
    assert_eq!(snap.prompts.len(), 1);
}

#[test]
fn shared_pool_only_skill_stays_disabled_and_managed_entries_are_classified() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    // Only ~/.agents/skills/solo exists; no agents are installed.
    write_valid_skill(
        &ctx.shared_skills_dir().join("solo"),
        "solo",
        "Shared only",
        "Solo body",
    );

    let report = discover_all(&ctx);
    let store = PatchbayStore::new(&ctx);

    let result = import_discovered(&store, &report, &ImportOptions::default()).unwrap();
    assert_eq!(result.imported.len(), 1);
    assert!(result.imported[0].enabled_agents.is_empty());

    // Now simulate a PatchBay-managed symlink in Antigravity and a manifest-tracked file in OpenCode.
    let agy_skills = tmp.path().join(".gemini/config/skills");
    fs::create_dir_all(&agy_skills).unwrap();
    unix_fs::symlink(
        ctx.patchbay_dir.join("skills/solo"),
        agy_skills.join("solo"),
    )
    .unwrap();

    let oc_prompt = tmp.path().join(".config/opencode/AGENTS.md");
    write_file(&oc_prompt, "# Managed by manifest\n");

    let managed = ManagedTargetSet::from_paths([oc_prompt.clone()]);
    let adapters = builtin_adapters();
    let report2 = discover_all_with_managed(&adapters, &ctx, &managed);

    let agy = report2
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Antigravity)
        .unwrap();
    assert_eq!(agy.skills[0].ownership, Ownership::Managed);
    assert!(matches!(
        agy.skills[0].link_kind,
        EntryLinkKind::SymlinkToPatchbay { .. }
    ));

    let oc = report2
        .agents
        .iter()
        .find(|a| a.agent == AgentId::OpenCode)
        .unwrap();
    assert_eq!(oc.prompts[0].ownership, Ownership::Managed);

    // Batch import skips the already-managed OpenCode prompt.
    let res2 = import_discovered(&store, &report2, &ImportOptions::default()).unwrap();
    assert!(res2.skipped.iter().any(|s| {
        s.kind == ResourceKind::Prompt && s.reason == ImportSkipReason::AlreadyManaged
    }));

    // Verify `ImportEnablement::Disabled` imports disabled even when discovered in an agent.
    let kiro_prompt = tmp.path().join(".kiro/steering/team-rules.md");
    write_file(&kiro_prompt, "# Team Rules\n");
    let report3 = discover_all(&ctx);
    let disabled_opts = ImportOptions {
        enablement: ImportEnablement::Disabled,
        ..Default::default()
    };
    let res3 = import_discovered(&store, &report3, &disabled_opts).unwrap();
    let team_item = res3
        .imported
        .iter()
        .find(|i| i.slug.as_str() == "team-rules")
        .unwrap();
    assert!(team_item.enabled_agents.is_empty());
}

#[test]
fn symlinked_agent_root_resolves_relative_symlinks_like_os() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let dotfiles = tmp.path().join("dotfiles");
    fs::create_dir_all(&home).unwrap();

    let ctx = PathContext::from_home(&home);

    // Dotfile layout: `~/.kiro -> ../dotfiles/kiro`, and inside `dotfiles/kiro/skills/`,
    // `foo` points via `../../../home/.agents/skills/foo` (resolved from `dotfiles/kiro/skills`).
    let shared_foo = ctx.shared_skills_dir().join("foo");
    write_valid_skill(&shared_foo, "foo", "Dotfile skill", "Hello from dotfiles");

    let real_kiro_skills = dotfiles.join("kiro/skills");
    fs::create_dir_all(&real_kiro_skills).unwrap();
    unix_fs::symlink(
        "../../../home/.agents/skills/foo",
        real_kiro_skills.join("foo"),
    )
    .unwrap();
    unix_fs::symlink("../dotfiles/kiro", home.join(".kiro")).unwrap();

    let report = discover_all(&ctx);
    let kiro = report
        .agents
        .iter()
        .find(|a| a.agent == AgentId::Kiro)
        .unwrap();
    assert!(kiro.installed);
    assert_eq!(kiro.skills.len(), 1);
    assert!(matches!(
        kiro.skills[0].link_kind,
        EntryLinkKind::SymlinkToSharedPool { .. }
    ));
    assert!(kiro.skills[0].is_importable());
}

#[test]
fn broken_link_in_one_agent_does_not_enable_it_and_fail_policy_is_all_or_nothing() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    // `alpha` is valid in Antigravity, broken symlink in Kiro.
    write_valid_skill(
        &tmp.path().join(".gemini/config/skills/alpha"),
        "alpha",
        "Alpha skill",
        "Alpha body",
    );
    let kiro_skills = tmp.path().join(".kiro/skills");
    fs::create_dir_all(&kiro_skills).unwrap();
    unix_fs::symlink("/nonexistent/alpha", kiro_skills.join("alpha")).unwrap();

    // `beta` is valid in Antigravity, already exists in store.
    write_valid_skill(
        &tmp.path().join(".gemini/config/skills/beta"),
        "beta",
        "Beta skill",
        "Beta body",
    );

    let store = PatchbayStore::new(&ctx);
    store
        .create_skill(
            &Scope::Global,
            &Slug::new("beta").unwrap(),
            "---\nname: beta\ndescription: \"Existing\"\n---\nOld\n",
        )
        .unwrap();

    let report = discover_all(&ctx);

    // `Fail` policy must abort BEFORE writing `alpha` because `beta` already exists!
    let fail_opts = ImportOptions {
        on_conflict: ImportConflictPolicy::Fail,
        ..Default::default()
    };
    let err = import_discovered(&store, &report, &fail_opts).unwrap_err();
    assert!(matches!(
        err,
        ImportError::AlreadyExists {
            kind: ResourceKind::Skill,
            ref slug
        } if slug.as_str() == "beta"
    ));
    let snap_after_fail = store.snapshot(&Scope::Global).unwrap();
    assert_eq!(snap_after_fail.skills.len(), 1);
    assert_eq!(snap_after_fail.skills[0].slug().as_str(), "beta");

    // Default `Skip` policy imports `alpha` enabled ONLY for Antigravity (NOT Kiro's broken link).
    let res = import_discovered(&store, &report, &ImportOptions::default()).unwrap();
    assert_eq!(res.imported.len(), 1);
    assert_eq!(res.imported[0].slug.as_str(), "alpha");
    assert_eq!(
        res.imported[0].enabled_agents,
        BTreeSet::from([AgentId::Antigravity])
    );
}

#[test]
fn managed_store_edit_does_not_cause_false_divergence_and_ds_store_is_ignored() {
    let tmp = TempDir::new().unwrap();
    let ctx = PathContext::from_home(tmp.path());

    // Identical copies in shared pool and OpenCode local skills, except macOS `.DS_Store` in one.
    let shared_dir = ctx.shared_skills_dir().join("notes");
    write_valid_skill(&shared_dir, "notes", "Notes skill", "Body v1");
    write_file(&shared_dir.join(".DS_Store"), "finder-junk");

    let oc_dir = tmp.path().join(".config/opencode/skills/notes");
    write_valid_skill(&oc_dir, "notes", "Notes skill", "Body v1");

    let report = discover_all(&ctx);
    let group = report
        .skill_groups
        .iter()
        .find(|g| g.slug.as_str() == "notes")
        .unwrap();
    assert_eq!(group.relation, GroupRelation::IdenticalCopies);
    assert!(group.opencode_shared_shadow);
    assert!(report.diagnostics.iter().any(|d| {
        d.kind == DiscoveryDiagnosticKind::OpenCodeSharedShadow
            && d.message.contains("identical content")
    }));

    // Import into store, link Antigravity to the PatchBay store copy, then edit the store copy.
    let store = PatchbayStore::new(&ctx);
    import_discovered(&store, &report, &ImportOptions::default()).unwrap();

    let agy_skills = tmp.path().join(".gemini/config/skills");
    fs::create_dir_all(&agy_skills).unwrap();
    unix_fs::symlink(
        ctx.patchbay_dir.join("skills/notes"),
        agy_skills.join("notes"),
    )
    .unwrap();

    store
        .write_skill_markdown(
            &Scope::Global,
            &Slug::new("notes").unwrap(),
            "---\nname: notes\ndescription: \"Edited in PatchBay\"\n---\nBody v2\n",
        )
        .unwrap();

    // Re-discovery must NOT treat the edited managed copy as a diverged unmanaged conflict.
    let report2 = discover_all(&ctx);
    let group2 = report2
        .skill_groups
        .iter()
        .find(|g| g.slug.as_str() == "notes")
        .unwrap();
    assert_ne!(group2.relation, GroupRelation::Diverged);
    assert!(!report2
        .diagnostics
        .iter()
        .any(|d| d.kind == DiscoveryDiagnosticKind::DivergedDuplicate));
}

#[test]
fn include_external_symlinks_imports_without_mutating_source_or_target() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let ext = tmp.path().join("ext");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&ext).unwrap();

    let ctx = PathContext::from_home(&home);
    let ext_file = ext.join("branch.md");
    write_file(&ext_file, "# Branch Rule\nStay safe.\n");

    let kiro_steering = home.join(".kiro/steering");
    fs::create_dir_all(&kiro_steering).unwrap();
    unix_fs::symlink(&ext_file, kiro_steering.join("branch.md")).unwrap();

    let before_kiro = snapshot_tree(&home.join(".kiro"));
    let before_ext = snapshot_tree(&ext);

    let report = discover_all(&ctx);
    let store = PatchbayStore::new(&ctx);
    let opts = ImportOptions {
        include_external_symlinks: true,
        ..Default::default()
    };
    let res = import_discovered(&store, &report, &opts).unwrap();
    assert_eq!(res.imported.len(), 1);
    assert_eq!(res.imported[0].slug.as_str(), "branch");
    assert_eq!(res.imported[0].enabled_agents, BTreeSet::from([AgentId::Kiro]));

    assert_eq!(before_kiro, snapshot_tree(&home.join(".kiro")));
    assert_eq!(before_ext, snapshot_tree(&ext));
}
