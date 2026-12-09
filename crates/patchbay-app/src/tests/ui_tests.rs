//! Headless `rune::Runtime` tests for navigation, filters, toggles, and import flows.

use patchbay_core::{AgentId, Slug, SyncStrategy};
use rune::Runtime;

use super::{VIEWPORT, env, fixture_home, settle, worker_runtime};
use crate::snapshot::{
    AgentStatus, AppSnapshot, OpClass, OpRow, PromptCard, PromptTargets, ReviewModel, SkillCard,
    TargetState, UnmanagedCard, UnmanagedSteeringFile,
};
use crate::state::{PromptPane, State, StatusFilter, View};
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
                path: "~/.kiro/skills/rust-testing".to_owned(),
                note: None,
                diff: vec![],
            }],
            creates: 1,
            ..ReviewModel::default()
        },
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
