#![forbid(unsafe_code)]

mod snapshot;
mod state;
mod ui;
mod worker;

#[cfg(test)]
mod tests;

use patchbay_core::PathContext;
use rune::{App, AppSpec, Titlebar};

use crate::snapshot::AppSnapshot;
use crate::state::State;
use crate::worker::{Notice, Worker};

/// Builds the initial UI state and starts the worker. The first scan is queued from `setup`,
/// once the Rune waker exists, so no disk I/O runs on the UI thread.
fn init() -> State {
    match PathContext::system_default() {
        Some(ctx) => match Worker::spawn(ctx) {
            Ok(worker) => State::new(Some(worker), AppSnapshot::default()),
            Err(err) => failed(format!("Failed to start worker: {err}")),
        },
        None => failed("HOME is not set".to_owned()),
    }
}

fn failed(message: String) -> State {
    let mut state = State::new(None, AppSnapshot::default());
    state.notice = Some(Notice::Error(message));
    state
}

fn main() {
    App::new(AppSpec {
        min_size: Some((820.0, 560.0)),
        scenes: &[
            ("skills", |s: &mut State| s.view = state::View::Skills),
            ("prompts", |s: &mut State| s.view = state::View::Prompts),
            ("prompts-preview", |s: &mut State| {
                s.view = state::View::Prompts;
                s.prompt_pane = state::PromptPane::Preview;
                s.preview_agent = patchbay_core::AgentId::Antigravity;
            }),
            ("prompts-kiro", |s: &mut State| {
                s.view = state::View::Prompts;
                s.prompt_pane = state::PromptPane::Preview;
                s.preview_agent = patchbay_core::AgentId::Kiro;
            }),
            ("review", |s: &mut State| s.view = state::View::Review),
            ("review-backups", |s: &mut State| {
                s.view = state::View::Review;
                s.review_pane = state::ReviewPane::Backups;
            }),
        ],
        setup: Some(state::setup),
        poll: Some(state::poll),
        ..AppSpec::new("PatchBay", (960.0, 680.0), init, ui::view)
    })
    .titlebar(Titlebar::new(ui::TOP_BAR_HEIGHT))
    .run();
}
