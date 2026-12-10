//! Headless `rune::Runtime` tests for navigation, filters, toggles, and import flows.

use std::path::PathBuf;

use patchbay_core::{AgentId, ResourceKind, Slug, SyncStrategy};
use rune::Runtime;

use super::{VIEWPORT, env, fixture_home, settle, worker_runtime};
use crate::snapshot::{
    AgentStatus, AppSnapshot, BackupCard, ConflictRow, DiffKind, DiffPayload, DiffRow, OpClass,
    OpRow, PromptCard, PromptTargets, ReviewModel, SkillCard, TargetState, UnmanagedCard,
    UnmanagedSteeringFile,
};
use crate::state::{PromptPane, ReviewPane, State, StatusFilter, View};
use crate::ui;
use crate::worker::Command;

fn slug(s: &str) -> Slug {
    Slug::new(s).unwrap()
}

fn skill(slug_str: &str, name: &str, enabled: [bool; 3]) -> SkillCard {
    SkillCard {
        slug: slug(slug_str),
        name: name.to_owned(),
        description: format!("{name} description"),
        canonical_dir: format!("~/.config/patchbay/skills/{slug_str}/"),
        supporting_files: vec!["references/a.md".to_owned()],
        enabled,
        dirty: [false; 3],
        targets: enabled.map(|on| {
            if on {
                TargetState::Synced
            } else {
                TargetState::Off
            }
        }),
        preview: "---\nname: x\n---".to_owned(),
    }
}

fn unmanaged(
    slug_str: &str,
    observed: Vec<AgentId>,
    importable: bool,
    diverged: bool,
) -> UnmanagedCard {
    UnmanagedCard {
        slug: slug(slug_str),
        name: slug_str.to_owned(),
        description: importable.then(|| format!("{slug_str} description")),
        source_label: "~/.agents/skills".to_owned(),
        observed,
        path: format!("~/.agents/skills/{slug_str}"),
        link_kind: "Direct".to_owned(),
        diverged,
        importable,
        one_click: importable && !diverged,
        diagnostics: if importable {
            vec![]
        } else {
            vec!["Missing SKILL.md".to_owned()]
        },
        candidates: vec![],
        preview: None,
    }
}

/// Hand-built snapshot for pure view tests (no worker, no filesystem).
fn fixture_snapshot() -> AppSnapshot {
    AppSnapshot {
        loaded: true,
        store_path: "~/.config/patchbay".to_owned(),
        agents: AgentId::ALL
            .iter()
            .map(|&agent| AgentStatus {
                agent,
                installed: agent != AgentId::Kiro,
                enabled_skills: 1,
                strategy: SyncStrategy::Symlink,
            })
            .collect(),
        skills: vec![
            skill("rust-testing", "Rust Testing Patterns", [true, true, false]),
            skill(
                "release-notes",
                "Release Notes Writer",
                [false, true, false],
            ),
        ],
        unmanaged: vec![
            unmanaged("playwright-cli", vec![AgentId::OpenCode], true, false),
            unmanaged("broken-helper", vec![AgentId::Kiro], false, false),
        ],
        prompts: vec![PromptCard {
            slug: slug("base-rules"),
            title: "Base Coding Rules".to_owned(),
            position: 1,
            bytes: 3420,
            body: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            raw_markdown: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            kiro_filename: "patchbay-base-rules.md".to_owned(),
            kiro_rendered: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            enabled: [true, true, true],
            dirty: [false; 3],
        }],
        prompt_targets: PromptTargets {
            kiro_unmanaged: vec![UnmanagedSteeringFile {
                filename: "team-external.md".to_owned(),
                path: "~/.kiro/steering/team-external.md".to_owned(),
                bytes: 120,
            }],
            ..PromptTargets::default()
        },
        gemini_bytes: 3420,
        gemini_cap: 24_000,
        review: ReviewModel {
            ops: vec![OpRow {
                key: "kiro:x".to_owned(),
                tag: "CREATE SYMLINK",
                class: OpClass::Create,
                agent: AgentId::Kiro,
                resource_kind: ResourceKind::Skill,
                title: "rust-testing".to_owned(),
                path: "~/.kiro/skills/rust-testing".to_owned(),
                note: None,
                additions: 1,
                deletions: 0,
                payload: DiffPayload::Symlink {
                    target: "~/.kiro/skills/rust-testing".to_owned(),
                    old_source: None,
                    new_source: Some("~/.config/patchbay/skills/rust-testing".to_owned()),
                },
            }],
            creates: 1,
            ..ReviewModel::default()
        },
        backups: vec![],
        latest_backup: None,
    }
}

fn fixture_runtime() -> Runtime<State> {
    let mut rt = Runtime::new(
        State::new(None, fixture_snapshot()),
        ui::view,
        VIEWPORT,
        env(),
    );
    rt.frame(0.0);
    rt
}

fn exists(rt: &Runtime<State>, key: &str) -> bool {
    rt.find(key).is_some()
}

fn label_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .and_then(|e| e.text.or(e.label))
}

#[test]
fn sidebar_navigates_between_views() {
    let mut rt = fixture_runtime();
    assert_eq!(rt.state.view, View::Skills);
    assert!(exists(&rt, "skills-view"));
    assert_eq!(label_of(&rt, "nav-skills-badge").as_deref(), Some("4"));
    assert_eq!(label_of(&rt, "nav-prompts-badge").as_deref(), Some("1"));
    assert_eq!(label_of(&rt, "nav-review-badge").as_deref(), Some("1"));

    rt.click("nav-prompts");
    assert_eq!(rt.state.view, View::Prompts);
    assert!(exists(&rt, "prompts-view"));
    assert!(exists(&rt, "prompts-workbench"));
    assert!(exists(&rt, "gemini-budget-pill"));
    assert!(exists(&rt, "prompt-toggle-base-rules-kiro"));

    rt.click("prompt-tab-preview");
    assert_eq!(rt.state.prompt_pane, PromptPane::Preview);
    assert!(exists(&rt, "gemini-budget"));
    assert!(exists(&rt, "gemini-budget-label"));

    rt.click("nav-review");
    assert_eq!(rt.state.view, View::Review);
    assert!(exists(&rt, "review-view"));
    assert!(exists(&rt, "op-kiro:x"));
    assert!(!exists(&rt, "rollback-last"));

    rt.click("nav-skills");
    assert_eq!(rt.state.view, View::Skills);
    rt.click("goto-review");
    assert_eq!(rt.state.view, View::Review);
}

#[test]
fn sidebar_shows_detected_agents_status() {
    let rt = fixture_runtime();
    assert_eq!(
        label_of(&rt, "agent-meta-antigravity").as_deref(),
        Some("1 · sym")
    );
    assert_eq!(
        label_of(&rt, "agent-meta-kiro").as_deref(),
        Some("not found")
    );
    assert_eq!(
        label_of(&rt, "store-path").as_deref(),
        Some("~/.config/patchbay")
    );
    assert_eq!(label_of(&rt, "worker-label").as_deref(), Some("Idle"));
}

#[test]
fn search_filters_canonical_and_unmanaged_cards() {
    let mut rt = fixture_runtime();
    assert!(exists(&rt, "skill-card-rust-testing"));
    assert!(exists(&rt, "unmanaged-card-playwright-cli"));

    rt.click("skills-search");
    rt.paste("release");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.search.text, "release");
    assert!(exists(&rt, "skill-card-release-notes"));
    assert!(!exists(&rt, "skill-card-rust-testing"));
    assert!(exists(&rt, "unmanaged-empty"));
    assert_eq!(label_of(&rt, "canonical-count").as_deref(), Some("1"));

    rt.update(|s, _| s.search = rune::TextEdit::new("playwright"));
    rt.frame(1.0 / 60.0);
    assert!(exists(&rt, "canonical-empty"));
    assert!(exists(&rt, "unmanaged-card-playwright-cli"));
}

#[test]
fn agent_filter_pills_toggle() {
    let mut rt = fixture_runtime();
    rt.click("filter-agent-antigravity");
    assert_eq!(rt.state.agent_filter, Some(AgentId::Antigravity));
    assert!(exists(&rt, "skill-card-rust-testing"));
    assert!(!exists(&rt, "skill-card-release-notes"));
    assert!(!exists(&rt, "unmanaged-card-playwright-cli"));

    rt.click("filter-agent-kiro");
    assert_eq!(rt.state.agent_filter, Some(AgentId::Kiro));
    assert!(exists(&rt, "canonical-empty"));
    assert!(exists(&rt, "unmanaged-card-broken-helper"));

    rt.click("filter-agent-kiro");
    assert_eq!(rt.state.agent_filter, None);
    assert!(exists(&rt, "skill-card-release-notes"));
}

#[test]
fn status_filter_segments() {
    let mut rt = fixture_runtime();
    rt.click("filter-status-canonical");
    assert_eq!(rt.state.status_filter, StatusFilter::Canonical);
    assert!(exists(&rt, "canonical-section"));
    assert!(!exists(&rt, "unmanaged-section"));

    rt.click("filter-status-unmanaged");
    assert!(!exists(&rt, "canonical-section"));
    assert!(exists(&rt, "unmanaged-card-playwright-cli"));
    assert!(exists(&rt, "import-all"));

    rt.click("filter-status-issues");
    assert!(!exists(&rt, "unmanaged-card-playwright-cli"));
    assert!(exists(&rt, "unmanaged-card-broken-helper"));

    rt.click("filter-status-all");
    assert!(exists(&rt, "canonical-section"));
    assert!(exists(&rt, "unmanaged-section"));
}

#[test]
fn cards_expand_and_buttons_queue_commands() {
    let mut rt = fixture_runtime();
    rt.click("skill-card-rust-testing");
    assert_eq!(rt.state.expanded.as_deref(), Some("can:rust-testing"));
    assert!(exists(&rt, "skill-detail-rust-testing"));

    // A toggle inside the card queues a command without collapsing the card.
    rt.click("skill-toggle-rust-testing-kiro");
    assert_eq!(rt.state.expanded.as_deref(), Some("can:rust-testing"));
    assert_eq!(
        rt.state.outbox,
        vec![Command::SetSkillEnabled {
            slug: slug("rust-testing"),
            agent: AgentId::Kiro,
            enabled: true
        }]
    );

    rt.click("unmanaged-card-broken-helper");
    assert!(exists(&rt, "unmanaged-detail-broken-helper"));
    // Not importable: the Import button is disabled.
    rt.click("import-broken-helper");
    assert_eq!(rt.state.outbox.len(), 1);

    rt.click("import-playwright-cli");
    assert_eq!(
        rt.state.outbox.last(),
        Some(&Command::ImportSkill {
            slug: slug("playwright-cli")
        })
    );
}

#[test]
fn toggling_skill_updates_pending_badge_and_review_ops() {
    let (_tmp, ctx) = fixture_home();
    let mut rt = worker_runtime(&ctx);
    let before = rt.state.snapshot.review.ops.len();
    assert_eq!(label_of(&rt, "nav-review-badge"), Some(before.to_string()));
    let card = |rt: &Runtime<State>| {
        rt.state
            .snapshot
            .skills
            .iter()
            .find(|s| s.slug.as_str() == "rust-testing")
            .cloned()
            .unwrap()
    };
    assert!(!card(&rt).enabled[2]);

    rt.click("skill-toggle-rust-testing-kiro");
    // Optimistic state shows immediately, before the worker answers.
    assert!(rt.state.skill_enabled(&card(&rt), AgentId::Kiro));
    settle(&mut rt);

    let after = card(&rt);
    assert!(after.enabled[2]);
    assert!(after.dirty[2]);
    assert_eq!(after.targets[2], TargetState::PendingCreate);
    let ops = rt.state.snapshot.review.ops.clone();
    assert_eq!(ops.len(), before + 1);
    assert!(ops.iter().any(|o| o.agent == AgentId::Kiro
        && o.tag == "CREATE SYMLINK"
        && o.path.ends_with("rust-testing")));
    assert_eq!(
        label_of(&rt, "nav-review-badge"),
        Some((before + 1).to_string())
    );
    assert_eq!(
        label_of(&rt, "goto-review"),
        Some(format!("Review & Sync ({})", before + 1))
    );

    rt.click("nav-review");
    let op = ops
        .iter()
        .find(|o| o.agent == AgentId::Kiro)
        .unwrap()
        .key
        .clone();
    rt.click(&format!("op-{op}"));
    assert!(exists(&rt, &format!("op-diff-{op}")));

    // Toggling back removes the pending op.
    rt.click("nav-skills");
    rt.click("skill-toggle-rust-testing-kiro");
    settle(&mut rt);
    assert_eq!(rt.state.snapshot.review.ops.len(), before);
}

#[test]
fn one_click_import_moves_skill_into_canonical() {
    let (_tmp, ctx) = fixture_home();
    let mut rt = worker_runtime(&ctx);
    assert!(exists(&rt, "unmanaged-card-playwright-cli"));
    assert!(
        !rt.state
            .snapshot
            .skills
            .iter()
            .any(|s| s.slug.as_str() == "playwright-cli")
    );

    rt.click("import-playwright-cli");
    settle(&mut rt);

    assert!(
        rt.state
            .snapshot
            .skills
            .iter()
            .any(|s| s.slug.as_str() == "playwright-cli")
    );
    assert!(
        !rt.state
            .snapshot
            .unmanaged
            .iter()
            .any(|u| u.slug.as_str() == "playwright-cli")
    );
    assert!(exists(&rt, "skill-card-playwright-cli"));
    assert!(exists(&rt, "skill-detail-playwright-cli"));
    assert!(!exists(&rt, "unmanaged-card-playwright-cli"));
    assert!(
        ctx.patchbay_dir
            .join("skills/playwright-cli/SKILL.md")
            .is_file()
    );
    // The source is never touched.
    assert!(
        ctx.home_dir
            .join(".agents/skills/playwright-cli/SKILL.md")
            .is_file()
    );
}

#[test]
fn diverged_skill_offers_candidate_imports() {
    let (_tmp, ctx) = fixture_home();
    let mut rt = worker_runtime(&ctx);
    let git = rt
        .state
        .snapshot
        .unmanaged
        .iter()
        .find(|u| u.slug.as_str() == "git-workflow")
        .cloned()
        .unwrap();
    assert!(git.diverged);
    assert_eq!(git.candidates.len(), 2);

    rt.click("choose-copy-git-workflow");
    assert!(exists(&rt, "candidates-git-workflow"));
    rt.click("import-candidate-git-workflow-1");
    settle(&mut rt);
    let imported = rt
        .state
        .snapshot
        .skills
        .iter()
        .find(|s| s.slug.as_str() == "git-workflow")
        .cloned()
        .unwrap();
    // Only the agent holding the chosen copy is enabled.
    assert_eq!(imported.enabled.iter().filter(|on| **on).count(), 1);
}

#[test]
fn prompts_create_edit_reorder_toggle_and_delete() {
    let (_tmp, ctx) = fixture_home();
    let mut rt = worker_runtime(&ctx);
    rt.click("nav-prompts");
    assert_eq!(rt.state.view, View::Prompts);
    assert_eq!(
        rt.state.selected_prompt.as_ref().map(Slug::as_str),
        Some("base-rules")
    );

    // 1. Create a new prompt module.
    rt.click("prompt-new");
    assert!(rt.state.creating_prompt);
    rt.click("prompt-slug-input");
    rt.paste("team-style");
    rt.click("prompt-body-input");
    rt.paste("# Team Style\nUse rustfmt.\n");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.can_save_prompt());
    rt.click("prompt-save");
    settle(&mut rt);

    assert!(ctx.patchbay_dir.join("prompts/team-style.md").is_file());
    assert!(
        rt.state
            .snapshot
            .prompts
            .iter()
            .any(|p| p.slug.as_str() == "team-style")
    );
    assert_eq!(
        rt.state.selected_prompt.as_ref().map(Slug::as_str),
        Some("team-style")
    );

    // 2. Edit an existing prompt module and save.
    rt.click("prompt-select-base-rules");
    assert_eq!(
        rt.state.selected_prompt.as_ref().map(Slug::as_str),
        Some("base-rules")
    );
    rt.update(|s, _| {
        s.prompt_body_input = rune::TextEdit::new("# Base Coding Rules\nKeep it super clean.\n");
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.prompt_editor_dirty());
    rt.click("prompt-save");
    settle(&mut rt);
    let saved_body =
        std::fs::read_to_string(ctx.patchbay_dir.join("prompts/base-rules.md")).unwrap();
    assert!(saved_body.contains("Keep it super clean."));
    assert!(!rt.state.prompt_editor_dirty());

    // 3. Reorder: move base-rules down past security.
    let order_before: Vec<String> = rt
        .state
        .snapshot
        .prompts
        .iter()
        .map(|p| p.slug.as_str().to_owned())
        .collect();
    assert_eq!(order_before[0], "base-rules");
    rt.click("prompt-down-base-rules");
    settle(&mut rt);
    let order_after: Vec<String> = rt
        .state
        .snapshot
        .prompts
        .iter()
        .map(|p| p.slug.as_str().to_owned())
        .collect();
    assert_eq!(order_after[0], "security");
    assert_eq!(order_after[1], "base-rules");

    // 4. Toggle per-agent enablement for Antigravity, OpenCode, and Kiro.
    rt.click("prompt-toggle-base-rules-antigravity");
    rt.click("prompt-toggle-base-rules-opencode");
    rt.click("prompt-toggle-base-rules-kiro");
    settle(&mut rt);
    let base = rt
        .state
        .snapshot
        .prompts
        .iter()
        .find(|p| p.slug.as_str() == "base-rules")
        .unwrap();
    assert_eq!(base.enabled, [true, true, true]);

    // 5. Two-step delete of team-style.
    rt.click("prompt-select-team-style");
    rt.click("prompt-delete");
    assert_eq!(
        rt.state.confirm_delete_prompt.as_ref().map(Slug::as_str),
        Some("team-style")
    );
    assert!(ctx.patchbay_dir.join("prompts/team-style.md").is_file());
    rt.click("prompt-delete");
    settle(&mut rt);
    assert!(!ctx.patchbay_dir.join("prompts/team-style.md").exists());
    assert!(
        !rt.state
            .snapshot
            .prompts
            .iter()
            .any(|p| p.slug.as_str() == "team-style")
    );
}

#[test]
fn prompts_live_preview_per_agent_and_24kb_warning() {
    let mut rt = fixture_runtime();
    rt.click("nav-prompts");
    rt.click("prompt-tab-preview");

    // Antigravity single-file preview (default).
    assert!(exists(&rt, "preview-antigravity"));
    assert_eq!(
        label_of(&rt, "preview-antigravity-path").as_deref(),
        Some("~/.gemini/config/GEMINI.md")
    );
    assert!(
        label_of(&rt, "preview-antigravity-text")
            .unwrap_or_default()
            .contains("# Base Coding Rules")
    );
    assert!(!exists(&rt, "gemini-over-cap"));

    // Live unsaved edit exceeding 24 KB triggers the cap warning immediately.
    let huge = format!("# Huge Rule\n{}\n", "a".repeat(25_000));
    rt.update(|s, _| s.prompt_body_input = rune::TextEdit::new(&huge));
    rt.frame(1.0 / 60.0);
    assert!(exists(&rt, "gemini-over-cap"));

    // OpenCode single-file preview.
    rt.click("preview-agent-opencode");
    assert!(exists(&rt, "preview-opencode"));
    assert_eq!(
        label_of(&rt, "preview-opencode-path").as_deref(),
        Some("~/.config/opencode/AGENTS.md")
    );
    assert!(
        label_of(&rt, "preview-opencode-text")
            .unwrap_or_default()
            .contains("# Huge Rule")
    );

    // Kiro per-file steering preview + preserved unmanaged file.
    rt.click("preview-agent-kiro");
    assert!(exists(&rt, "preview-kiro"));
    assert_eq!(
        label_of(&rt, "preview-kiro-path").as_deref(),
        Some("~/.kiro/steering/")
    );
    assert!(exists(&rt, "preview-kiro-file-base-rules"));
    assert!(exists(&rt, "preview-kiro-unmanaged-team-external.md"));
    assert!(
        label_of(&rt, "preview-kiro-text")
            .unwrap_or_default()
            .contains("# Huge Rule")
    );
}

fn rich_review_snapshot() -> AppSnapshot {
    let mut snap = fixture_snapshot();
    snap.review = ReviewModel {
        plan_id: 7,
        ops: vec![
            OpRow {
                key: "antigravity:gemini".to_owned(),
                tag: "UPDATE FILE",
                class: OpClass::Update,
                agent: AgentId::Antigravity,
                resource_kind: ResourceKind::Prompt,
                title: "GEMINI.md".to_owned(),
                path: "~/.gemini/config/GEMINI.md".to_owned(),
                note: None,
                additions: 2,
                deletions: 1,
                payload: DiffPayload::File {
                    additions: 2,
                    deletions: 1,
                    rows: vec![
                        DiffRow {
                            kind: DiffKind::Hunk,
                            old_line: None,
                            new_line: None,
                            text: "@@ -1,2 +1,3 @@".to_owned(),
                        },
                        DiffRow {
                            kind: DiffKind::Del,
                            old_line: Some(1),
                            new_line: None,
                            text: "old rule".to_owned(),
                        },
                        DiffRow {
                            kind: DiffKind::Add,
                            old_line: None,
                            new_line: Some(1),
                            text: "new rule".to_owned(),
                        },
                    ],
                },
            },
            OpRow {
                key: "kiro:rust-testing".to_owned(),
                tag: "CREATE SYMLINK",
                class: OpClass::Create,
                agent: AgentId::Kiro,
                resource_kind: ResourceKind::Skill,
                title: "rust-testing".to_owned(),
                path: "~/.kiro/skills/rust-testing".to_owned(),
                note: None,
                additions: 1,
                deletions: 0,
                payload: DiffPayload::Symlink {
                    target: "~/.kiro/skills/rust-testing".to_owned(),
                    old_source: None,
                    new_source: Some("~/.config/patchbay/skills/rust-testing".to_owned()),
                },
            },
        ],
        conflicts: vec![ConflictRow {
            key: "opencode:agents-md".to_owned(),
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            title: "AGENTS.md".to_owned(),
            path: "~/.config/opencode/AGENTS.md".to_owned(),
            target_path: PathBuf::from("/tmp/opencode/AGENTS.md"),
            kind_label: "Unmanaged target",
            message: "Unmanaged file exists at target".to_owned(),
            adoptable: true,
            payload: Some(DiffPayload::File {
                additions: 1,
                deletions: 1,
                rows: vec![DiffRow {
                    kind: DiffKind::Add,
                    old_line: None,
                    new_line: Some(1),
                    text: "# Managed".to_owned(),
                }],
            }),
        }],
        warnings: vec!["Antigravity prompt is near 24 KB limit".to_owned()],
        creates: 1,
        updates: 1,
        removes: 0,
        unchanged: 3,
    };
    snap.backups = vec![
        BackupCard {
            snapshot_id: "20261209T180000Z-a1".to_owned(),
            created_at_unix_secs: 1_796_839_200,
            reason: "sync".to_owned(),
            agents: vec![AgentId::Antigravity, AgentId::OpenCode],
            target_count: 3,
        },
        BackupCard {
            snapshot_id: "20261208T120000Z-b2".to_owned(),
            created_at_unix_secs: 1_796_731_200,
            reason: "pre-rollback".to_owned(),
            agents: vec![AgentId::Kiro],
            target_count: 1,
        },
    ];
    snap.latest_backup = Some("20261209T180000Z-a1".to_owned());
    snap
}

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
    assert!(rt.state.outbox.is_empty());

    // Clicking Replace queues ApproveUnmanaged.
    rt.click("adopt-opencode:agents-md");
    assert_eq!(
        rt.state.outbox.last(),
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
    assert!(rt.state.outbox.is_empty());
    assert!(exists(&rt, "rollback-last-confirm"));
    assert!(exists(&rt, "rollback-last-cancel"));

    rt.click("rollback-last-cancel");
    assert!(exists(&rt, "rollback-last"));
    assert!(rt.state.outbox.is_empty());

    rt.click("rollback-last");
    rt.click("rollback-last-confirm");
    assert_eq!(rt.state.outbox.last(), Some(&Command::RollbackLast));

    // Switch to Backups tab and restore an older snapshot with two-step confirmation.
    rt.click("review-tab-backups");
    assert_eq!(rt.state.review_pane, ReviewPane::Backups);
    assert!(exists(&rt, "backup-card-20261209T180000Z-a1"));
    assert!(exists(&rt, "backup-card-20261208T120000Z-b2"));

    rt.click("backup-restore-20261208T120000Z-b2");
    assert!(exists(&rt, "backup-confirm-20261208T120000Z-b2"));
    rt.click("backup-confirm-20261208T120000Z-b2");
    assert_eq!(
        rt.state.outbox.last(),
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

fn target_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("missing element {key}"))
        .target
}

#[test]
fn topbar_clears_window_chrome_insets() {
    let mut rt = fixture_runtime();

    // Windowed macOS: traffic lights occupy the leading edge of the top bar.
    let mut mac_insets = rune::ChromeInsets::default();
    mac_insets.leading = 76.0;
    mac_insets.height = ui::TOP_BAR_HEIGHT;
    rt.set_chrome_insets(mac_insets);
    rt.frame(1.0);

    let brand = target_of(&rt, "topbar-brand");
    assert!(
        brand[0] >= 76.0 + 12.0,
        "expected topbar-brand x ({}) to clear macOS traffic lights (76 + 12)",
        brand[0]
    );

    // Full screen: leading inset drops to 0 and top inset pushes below the revealed menu bar.
    let mut fs_insets = rune::ChromeInsets::default();
    fs_insets.top = 24.0;
    rt.set_chrome_insets(fs_insets);
    rt.frame(2.0);

    let topbar_fs = target_of(&rt, "topbar");
    let brand_fs = target_of(&rt, "topbar-brand");
    assert!(
        (topbar_fs[1] - 24.0).abs() < 1.0,
        "expected topbar y ({}) to respect full_screen_top_inset (24)",
        topbar_fs[1]
    );
    assert!(
        brand_fs[0] < 20.0,
        "expected topbar-brand x ({}) to return to standard padding when inset is 0",
        brand_fs[0]
    );

    // Trailing caption buttons (e.g. Windows): worker status pill clears the trailing inset.
    let mut win_insets = rune::ChromeInsets::default();
    win_insets.trailing = 138.0;
    win_insets.height = ui::TOP_BAR_HEIGHT;
    rt.set_chrome_insets(win_insets);
    rt.frame(3.0);

    let status = target_of(&rt, "worker-status");
    let status_right = status[0] + status[2];
    assert!(
        status_right <= VIEWPORT.0 - 138.0 - 12.0 + 1.0,
        "expected worker-status right edge ({status_right}) to clear trailing inset"
    );
}
