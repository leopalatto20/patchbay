//! Headless `rune::Runtime` tests for app shell/chrome and the Skills view.

use patchbay_core::AgentId;
use rune::Runtime;

use super::fixtures::{fixture_runtime, slug};
use super::{VIEWPORT, exists, fixture_home, label_of, settle, target_of, worker_runtime};
use crate::snapshot::TargetState;
use crate::state::{PromptPane, SkillExpansion, State, StatusFilter, View};
use crate::ui;
use crate::worker::Command;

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
    assert_eq!(
        rt.state.skill_expansion,
        SkillExpansion::Canonical(slug("rust-testing"))
    );
    assert!(exists(&rt, "skill-detail-rust-testing"));

    // A toggle inside the card queues a command without collapsing the card.
    rt.click("skill-toggle-rust-testing-kiro");
    assert_eq!(
        rt.state.skill_expansion,
        SkillExpansion::Canonical(slug("rust-testing"))
    );
    assert_eq!(
        rt.state.outbox(),
        &[Command::SetSkillEnabled {
            slug: slug("rust-testing"),
            agent: AgentId::Kiro,
            enabled: true
        }]
    );

    rt.click("unmanaged-card-broken-helper");
    assert!(exists(&rt, "unmanaged-detail-broken-helper"));
    // Not importable: the Import button is disabled.
    rt.click("import-broken-helper");
    assert_eq!(rt.state.outbox().len(), 1);

    rt.click("import-playwright-cli");
    assert_eq!(
        rt.state.outbox().last(),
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
    assert!(git.is_diverged());
    assert_eq!(git.candidates().len(), 2);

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
fn failed_skill_import_reverts_expansion_and_toggle_respects_target_state() {
    use std::sync::Arc;

    use crate::snapshot::SkillCard;
    use crate::state::{ResourceToggle, ToggleDisplayState, ToggleTracker};
    use crate::tests::fixtures::fixture_snapshot;
    use crate::worker::{Notice, Worker, WorkerEvent};

    let (_tmp, ctx) = fixture_home();
    let worker = Worker::spawn(ctx).unwrap();
    let mut state = State::new(Some(worker), fixture_snapshot());
    state.import_skill(slug("playwright-cli"));
    assert!(matches!(
        state.skill_expansion,
        SkillExpansion::ImportingToCanonical { .. }
    ));

    // Import fails -> snapshot still has playwright-cli as unmanaged, so expansion falls back.
    state.apply_event(WorkerEvent::Finished {
        seq: 1,
        snapshot: Arc::new(fixture_snapshot()),
        notice: Some(Notice::Error("Import failed".to_owned())),
    });
    assert_eq!(
        state.skill_expansion,
        SkillExpansion::Unmanaged(slug("playwright-cli"))
    );

    // ToggleTracker respects TargetState::Conflict and TargetState::NotInstalled instead of XORing.
    let card = SkillCard {
        slug: slug("demo"),
        name: "Demo".to_owned(),
        description: "Desc".to_owned(),
        canonical_dir: "~/.config/patchbay/skills/demo/".to_owned(),
        supporting_files: vec![],
        enabled: [true, true, true],
        dirty: [true, false, true],
        targets: [
            TargetState::Conflict,
            TargetState::NotInstalled,
            TargetState::PendingCreate,
        ],
        preview: String::new(),
    };
    let mut tracker = ToggleTracker::default();
    tracker.stage(1, ResourceToggle::Skill, slug("demo"), AgentId::Antigravity, false);
    tracker.stage(2, ResourceToggle::Skill, slug("demo"), AgentId::OpenCode, false);
    tracker.stage(3, ResourceToggle::Skill, slug("demo"), AgentId::Kiro, false);

    // Conflict stays dirty even when toggled off.
    assert_eq!(
        tracker.skill_display(&card, AgentId::Antigravity),
        ToggleDisplayState::OffDirty
    );
    // NotInstalled stays clean when toggled.
    assert_eq!(
        tracker.skill_display(&card, AgentId::OpenCode),
        ToggleDisplayState::OffClean
    );
    // PendingCreate toggled off cancels creation -> clean.
    assert_eq!(
        tracker.skill_display(&card, AgentId::Kiro),
        ToggleDisplayState::OffClean
    );
}
