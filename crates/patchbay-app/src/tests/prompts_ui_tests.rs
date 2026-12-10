//! Headless `rune::Runtime` tests for the System Prompts workbench.

use patchbay_core::Slug;

use super::fixtures::fixture_runtime;
use super::{exists, fixture_home, label_of, settle, worker_runtime};
use crate::state::View;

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
