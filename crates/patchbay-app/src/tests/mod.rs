//! Shared fixtures for headless UI and worker tests. Every test uses a temp `PathContext`;
//! nothing reads or writes the real `$HOME`.

mod fixtures;
mod prompts_ui_tests;
mod review_ui_tests;
mod skills_ui_tests;
mod worker_tests;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use patchbay_core::{AgentId, PatchbayStore, PathContext, Scope, Slug};
use rune::{Env, Runtime};
use tempfile::TempDir;

use crate::snapshot::AppSnapshot;
use crate::state::{self, State};
use crate::ui;
use crate::worker::Worker;

pub const VIEWPORT: (f32, f32) = (960.0, 680.0);

pub fn skill_md(name: &str, description: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n")
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

/// Temp home with all three agents installed, a canonical store with two skills and two
/// prompt modules, and unmanaged skills covering importable, diverged, and broken entries.
pub fn fixture_home() -> (TempDir, PathContext) {
    let dir = TempDir::new().expect("tempdir");
    let ctx = PathContext::from_home(dir.path());
    let home = &ctx.home_dir;
    for root in [".gemini/config", ".config/opencode", ".kiro"] {
        fs::create_dir_all(home.join(root)).unwrap();
    }

    let store = PatchbayStore::new(&ctx);
    store.init().unwrap();
    let g = Scope::Global;
    let rust = Slug::new("rust-testing").unwrap();
    store
        .create_skill(
            &g,
            &rust,
            &skill_md(
                "Rust Testing Patterns",
                "Temp-dir isolation and headless runtime tests.",
                "# Rust Testing",
            ),
        )
        .unwrap();
    let review = Slug::new("code-review").unwrap();
    store
        .create_skill(
            &g,
            &review,
            &skill_md(
                "Code Review Checklist",
                "Crate boundaries and non-destructive I/O.",
                "# Review",
            ),
        )
        .unwrap();
    store
        .set_skill_enabled(&g, &review, AgentId::Antigravity, true)
        .unwrap();

    let base = Slug::new("base-rules").unwrap();
    store
        .save_prompt(&g, &base, "# Base Coding Rules\nKeep it simple.\n")
        .unwrap();
    let sec = Slug::new("security").unwrap();
    store
        .save_prompt(&g, &sec, "# Security\nNever log secrets.\n")
        .unwrap();

    // Unmanaged: importable shared-pool skill.
    write(
        &home.join(".agents/skills/playwright-cli/SKILL.md"),
        &skill_md(
            "Playwright CLI",
            "Headless browser verification.",
            "# Playwright",
        ),
    );
    // Unmanaged: diverged copies in Antigravity and Kiro.
    write(
        &home.join(".gemini/config/skills/git-workflow/SKILL.md"),
        &skill_md("Git Workflow", "Branch naming and rebases.", "# Git v1"),
    );
    write(
        &home.join(".kiro/skills/git-workflow/SKILL.md"),
        &skill_md(
            "Git Workflow",
            "Branch naming and rebases.",
            "# Git v2 differs",
        ),
    );
    // Unmanaged: not importable (no SKILL.md).
    fs::create_dir_all(home.join(".kiro/skills/broken-helper")).unwrap();
    write(
        &home.join(".kiro/skills/broken-helper/notes.txt"),
        "no skill here",
    );

    (dir, ctx)
}

pub fn env() -> Env {
    Env::new(true, 1.0)
}

/// Headless runtime backed by a real worker on `ctx`, with `setup` + `poll` wired as in `main`.
pub fn worker_runtime(ctx: &PathContext) -> Runtime<State> {
    let worker = Worker::spawn(ctx.clone()).expect("spawn worker");
    let mut s = State::new(Some(worker), AppSnapshot::default());
    state::setup(&mut s, Arc::new(|| {}));
    let mut rt = Runtime::new(s, ui::view, VIEWPORT, env());
    rt.poll = Some(state::poll);
    rt.frame(0.0);
    settle(&mut rt);
    rt
}

/// Frames until the worker has answered every queued command.
pub fn settle(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rt.frame(1.0 / 60.0);
        if rt.state.inflight == 0 && rt.state.snapshot.loaded {
            break;
        }
        assert!(Instant::now() < deadline, "worker did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

pub fn exists(rt: &Runtime<State>, key: &str) -> bool {
    rt.find(key).is_some()
}

pub fn label_of(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .and_then(|e| e.text.or(e.label))
}

pub fn target_of(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .unwrap_or_else(|| panic!("missing element {key}"))
        .target
}
