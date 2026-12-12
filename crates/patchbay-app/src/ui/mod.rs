//! Pure Rune views over [`State`]. No filesystem access or domain logic lives here.

mod prompts;
mod review;
mod skills;
pub mod widgets;

use patchbay_core::{AgentId, SyncStrategy};
use rune::{ChromeInsets, Cx, El, col, el, row, text};

use crate::state::{State, View};
use crate::worker::Notice;
use widgets::{
    BODY, ButtonKind, LABEL, MONO_SMALL, Palette, SECTION, SMALL, TITLE, Tone, badge, button, pill,
};

pub const TOP_BAR_HEIGHT: f32 = 36.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let p = Palette::new(cx.system_dark());
    let insets = cx.chrome_insets();

    let main = match s.view {
        View::Skills => skills::view(s, &p),
        View::Prompts => prompts::view(s, &p),
        View::Review => review::view(s, &p),
    };

    col()
        .key("app")
        .w_full()
        .h_full()
        .pt(insets.top)
        .fill(p.bg)
        .child(top_bar(s, &p, insets))
        .child(
            row()
                .key("body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(s, &p))
                .child(
                    col()
                        .key("main")
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .h_full()
                        .min_h(0.0)
                        .child(main),
                ),
        )
        .child(status_bar(s, &p))
}

fn top_bar(s: &State, p: &Palette, insets: ChromeInsets) -> El {
    let status = s.worker_status();
    let busy = status.is_busy();
    let leading = insets.leading + 12.0;
    let trailing = insets.trailing + 12.0;
    row()
        .key("topbar")
        .w_full()
        .h(TOP_BAR_HEIGHT)
        .pl(leading)
        .pr(trailing)
        .center_y()
        .justify_between()
        .window_drag()
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            row()
                .key("topbar-brand")
                .center_y()
                .gap(10.0)
                .child(text("PatchBay").font(LABEL).color(p.fg))
                .child(pill(p, "Global", Tone::Neutral).key("scope-pill")),
        )
        .child(
            row()
                .key("worker-status")
                .role("status")
                .label(format!("Worker {}", status.label()))
                .center_y()
                .gap(6.0)
                .px(9.0)
                .py(2.0)
                .radius(999.0)
                .fill(p.secondary)
                .border(1.0, p.border)
                .child(el().size(6.0, 6.0).radius(3.0).fill(if busy {
                    p.warning
                } else {
                    p.success
                }))
                .child(
                    text(status.label())
                        .key("worker-label")
                        .font(SMALL)
                        .color(p.muted_fg),
                ),
        )
}

fn nav_item(
    s: &State,
    p: &Palette,
    target: View,
    key: &'static str,
    label: &'static str,
    count: usize,
    tone: Tone,
) -> El {
    let active = s.view == target;
    row()
        .key(key)
        .role("tab")
        .label(label)
        .checked(active)
        .focusable(true)
        .w_full()
        .center_y()
        .justify_between()
        .px(9.0)
        .py(7.0)
        .radius(7.0)
        .fill(if active {
            p.accent_surface
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            1.0,
            if active {
                p.primary.alpha(0.35)
            } else {
                rune::Color::TRANSPARENT
            },
        )
        .hover(p.secondary)
        .on_press(move |s: &mut State| s.set_view(target))
        .child(text(label).font(LABEL).color(p.fg))
        .child(badge(p, format!("{key}-badge"), count, tone))
}

fn sidebar(s: &State, p: &Palette) -> El {
    let snap = &s.snapshot;
    let pending = snap.review.pending();
    let nav = col()
        .key("nav")
        .role("tablist")
        .label("Sections")
        .gap(3.0)
        .child(nav_item(
            s,
            p,
            View::Skills,
            "nav-skills",
            "Skills",
            snap.skills.len() + snap.unmanaged.len(),
            Tone::Neutral,
        ))
        .child(nav_item(
            s,
            p,
            View::Prompts,
            "nav-prompts",
            "System Prompts",
            snap.prompts.len(),
            Tone::Neutral,
        ))
        .child(nav_item(
            s,
            p,
            View::Review,
            "nav-review",
            "Review & Sync",
            pending,
            if pending > 0 { Tone::Warn } else { Tone::Ok },
        ));

    let mut agents = col().key("detected-agents").gap(2.0).pt(10.0).child(
        text("DETECTED AGENTS")
            .font(SECTION)
            .color(p.muted_fg)
            .px(8.0)
            .pb(4.0),
    );
    for agent in AgentId::ALL {
        let meta = if !snap.is_loaded() {
            "…".to_owned()
        } else {
            match snap.agent(agent) {
                Some(a) if a.installed => format!(
                    "{} · {}",
                    a.enabled_skills,
                    match a.strategy {
                        SyncStrategy::Symlink => "sym",
                        SyncStrategy::Copy => "cp",
                    }
                ),
                Some(_) => "not found".to_owned(),
                None => "…".to_owned(),
            }
        };
        agents = agents.child(
            row()
                .key(format!("agent-row-{}", agent.as_str()))
                .label(format!("{} {meta}", agent.display_name()))
                .w_full()
                .center_y()
                .justify_between()
                .px(8.0)
                .py(5.0)
                .child(
                    row()
                        .center_y()
                        .gap(7.0)
                        .child(el().size(7.0, 7.0).radius(3.5).fill(p.agent(agent)))
                        .child(text(agent.display_name()).font(BODY).color(p.fg)),
                )
                .child(
                    text(meta)
                        .key(format!("agent-meta-{}", agent.as_str()))
                        .font(MONO_SMALL)
                        .color(p.muted_fg),
                ),
        );
    }

    col()
        .key("sidebar")
        .w(196.0)
        .h_full()
        .justify_between()
        .px(10.0)
        .py(12.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(nav)
        .child(agents)
}

fn status_bar(s: &State, p: &Palette) -> El {
    let notice = match &s.notice {
        Some(Notice::Info(msg)) => text(msg.clone())
            .key("notice")
            .font(SMALL)
            .color(p.muted_fg)
            .truncate(),
        Some(Notice::Error(msg)) => text(msg.clone())
            .key("notice")
            .font(SMALL)
            .color(p.destructive)
            .truncate(),
        None => el(),
    };
    row()
        .key("statusbar")
        .w_full()
        .h(30.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .justify_between()
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            text(s.snapshot.store_path.clone())
                .key("store-path")
                .font(SMALL)
                .color(p.muted_fg)
                .single_line(),
        )
        .child(notice)
}

/// Single-line view header with the title on the left and actions on the right.
pub(crate) fn header(p: &Palette, title: &str, actions: El) -> El {
    row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(10.0)
        .child(
            text(title.to_owned())
                .key("view-title")
                .font(TITLE)
                .color(p.fg),
        )
        .child(actions.center_y().gap(6.0))
}

/// `Review & Sync (N)` / `Synced ✓` call to action shared by Skills and System Prompts.
pub(crate) fn sync_cta(s: &State, p: &Palette) -> El {
    let pending = s.snapshot.review.pending();
    if pending > 0 {
        button(
            p,
            "goto-review",
            format!("Review & Sync ({pending})"),
            ButtonKind::Primary,
            false,
            true,
            |s: &mut State| s.set_view(View::Review),
        )
    } else {
        button(
            p,
            "goto-review",
            "Synced ✓",
            ButtonKind::Default,
            false,
            true,
            |s: &mut State| s.set_view(View::Review),
        )
    }
}

/// Header area container with bottom border.
pub(crate) fn header_area(p: &Palette) -> El {
    col()
        .key("view-header")
        .w_full()
        .gap(10.0)
        .px(16.0)
        .pt(14.0)
        .pb(12.0)
        .border(1.0, p.border)
}

/// Scrolling content column below a header.
pub(crate) fn content_area() -> El {
    col()
        .key("view-content")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(14.0)
        .px(16.0)
        .pt(12.0)
        .pb(16.0)
        .scroll(rune::ScrollSpec::default())
}
