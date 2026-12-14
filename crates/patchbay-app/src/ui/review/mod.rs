//! Review & Sync workbench: agent-grouped change list, rich diff inspector, conflict resolution,
//! and backup/rollback timeline.

mod backups;
mod changes;
mod diff;

use patchbay_core::{AgentId, SyncOpCategory};
use rune::{Color, El, col, row, text};

use crate::snapshot::agent_short;
use crate::state::{ReviewPane, State};
use crate::ui::widgets::{Button, MONO_TAG, Palette, SMALL, TINY, Tone, dot, pill};
use crate::ui::{header, header_area};
use crate::worker::{Activity, Command};

pub fn view(s: &State, p: &Palette) -> El {
    let head = header_section(s, p);
    let body = match s.review_pane {
        ReviewPane::Changes => changes::changes_pane(s, p),
        ReviewPane::Backups => backups::backups_pane(s, p),
    };

    col()
        .key("review-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(body)
}

fn header_section(s: &State, p: &Palette) -> El {
    let review = &s.snapshot.review;
    let status = s.worker_status();
    let busy = status.is_busy();
    let active = status.active_activity();

    let mut actions = row().center_y().gap(6.0);

    // Segmented pane toggle: Changes | Backups
    actions = actions.child(pane_switcher(s, p));

    // Rescan button
    actions = actions.child(
        Button::new(
            "review-rescan",
            if active == Some(Activity::Scanning) {
                "Scanning…"
            } else {
                "Rescan"
            },
        )
        .enabled(!busy)
        .build(p, |s: &mut State| {
            if !s.busy() {
                s.send(Command::Rescan);
            }
        }),
    );

    // Quick rollback for the latest backup (with inline two-step confirmation).
    if let Some(latest_id) = s.snapshot.latest_backup().map(str::to_owned) {
        let confirming = s.rollback_confirm.is_header_armed_for(&latest_id);
        if confirming {
            let confirm_id = latest_id.clone();
            actions = actions
                .child(
                    Button::new("rollback-last-cancel", "Cancel")
                        .enabled(!busy)
                        .build(p, |s: &mut State| s.cancel_rollback_confirm()),
                )
                .child(
                    Button::danger(
                        "rollback-last-confirm",
                        if active == Some(Activity::RollingBack) {
                            "Rolling back…"
                        } else {
                            "Confirm rollback"
                        },
                    )
                    .enabled(!busy)
                    .build(p, move |s: &mut State| {
                        s.request_or_confirm_header_rollback(confirm_id.clone())
                    }),
                );
        } else {
            let arm_id = latest_id.clone();
            actions = actions.child(
                Button::new(
                    "rollback-last",
                    if active == Some(Activity::RollingBack) {
                        "Rolling back…"
                    } else {
                        "Rollback last"
                    },
                )
                .enabled(!busy)
                .build(p, move |s: &mut State| {
                    s.request_or_confirm_header_rollback(arm_id.clone())
                }),
            );
        }
    }

    // Primary Apply CTA
    let n = review.ops.len();
    let apply_label = if active == Some(Activity::Applying) {
        "Applying…".to_owned()
    } else if !review.conflicts.is_empty() {
        format!(
            "Blocked ({} conflict{})",
            review.conflicts.len(),
            if review.conflicts.len() == 1 { "" } else { "s" }
        )
    } else {
        format!("Apply {n} change{}", if n == 1 { "" } else { "s" })
    };
    let can_apply = n > 0 && review.conflicts.is_empty() && !busy;
    let expected_plan_id = review.plan_id;
    actions = actions.child(
        Button::primary("apply-sync", apply_label)
            .enabled(can_apply)
            .build(p, move |s: &mut State| {
                if !s.busy() {
                    s.send(Command::ApplySync { expected_plan_id });
                }
            }),
    );

    let mut head = header_area(p).child(header(p, "Review & Sync", actions));

    if s.review_pane == ReviewPane::Changes {
        head = head.child(toolbar_strip(s, p));
    }

    head
}

fn pane_switcher(s: &State, p: &Palette) -> El {
    let pending = s.snapshot.review.pending();
    let backups = s.snapshot.backups.len();
    row()
        .key("review-pane-tabs")
        .role("tablist")
        .label("Review mode")
        .gap(2.0)
        .padding(2.0)
        .radius(7.0)
        .fill(p.secondary)
        .border(1.0, p.border)
        .child(pane_tab(
            p,
            "review-tab-changes",
            format!("Changes ({pending})"),
            s.review_pane == ReviewPane::Changes,
            |s: &mut State| s.set_review_pane(ReviewPane::Changes),
        ))
        .child(pane_tab(
            p,
            "review-tab-backups",
            format!("Backups ({backups})"),
            s.review_pane == ReviewPane::Backups,
            |s: &mut State| s.set_review_pane(ReviewPane::Backups),
        ))
}

fn pane_tab(
    p: &Palette,
    key: &'static str,
    label: String,
    active: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .role("tab")
        .label(label.clone())
        .checked(active)
        .focusable(true)
        .center_y()
        .px(9.0)
        .h(22.0)
        .radius(5.0)
        .fill(if active { p.card } else { Color::TRANSPARENT })
        .border(1.0, if active { p.border } else { Color::TRANSPARENT })
        .hover(if active { p.card } else { p.muted })
        .on_press(on_press)
        .child(
            text(label)
                .font(SMALL)
                .color(if active { p.fg } else { p.muted_fg })
                .single_line(),
        )
}

fn toolbar_strip(s: &State, p: &Palette) -> El {
    let review = &s.snapshot.review;
    let mut stats = row()
        .key("review-summary")
        .center_y()
        .gap(6.0)
        .child(stat_chip(
            p,
            "stat-create",
            format!("+{}", review.creates),
            "create",
            if review.creates > 0 {
                Tone::Ok
            } else {
                Tone::Neutral
            },
        ))
        .child(stat_chip(
            p,
            "stat-update",
            format!("~{}", review.updates),
            "update",
            if review.updates > 0 {
                Tone::Warn
            } else {
                Tone::Neutral
            },
        ))
        .child(stat_chip(
            p,
            "stat-remove",
            format!("-{}", review.removes),
            "remove",
            if review.removes > 0 {
                Tone::Err
            } else {
                Tone::Neutral
            },
        ))
        .child(stat_chip(
            p,
            "stat-unchanged",
            review.unchanged.to_string(),
            "unchanged",
            Tone::Neutral,
        ));
    if !review.conflicts.is_empty() {
        stats = stats.child(stat_chip(
            p,
            "stat-conflicts",
            format!("!{}", review.conflicts.len()),
            "conflict",
            Tone::Err,
        ));
    }

    let mut filters =
        row()
            .key("review-agent-filters")
            .center_y()
            .gap(4.0)
            .child(agent_filter_pill(
                p,
                "review-filter-all",
                None,
                "All".to_owned(),
                s.review_agent_filter.is_none(),
            ));
    for agent in AgentId::ALL {
        let count = review.ops.iter().filter(|o| o.agent == agent).count()
            + review.conflicts.iter().filter(|c| c.agent == agent).count();
        let label = if count > 0 {
            format!("{} {count}", agent_short(agent))
        } else {
            agent_short(agent).to_owned()
        };
        filters = filters.child(agent_filter_pill(
            p,
            format!("review-filter-{}", agent.as_str()),
            Some(agent),
            label,
            s.review_agent_filter == Some(agent),
        ));
    }

    row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(10.0)
        .child(stats)
        .child(filters)
}

fn stat_chip(p: &Palette, key: &'static str, value: String, label: &str, tone: Tone) -> El {
    pill(p, format!("{value} {label}"), tone).key(key)
}

fn agent_filter_pill(
    p: &Palette,
    key: impl Into<String>,
    agent: Option<AgentId>,
    label: String,
    active: bool,
) -> El {
    let mut r = row()
        .key(key.into())
        .role("button")
        .label(label.clone())
        .checked(active)
        .focusable(true)
        .center_y()
        .gap(5.0)
        .px(8.0)
        .h(22.0)
        .radius(999.0)
        .fill(if active {
            p.accent_surface
        } else {
            p.secondary
        })
        .border(
            1.0,
            if active {
                p.primary.alpha(0.5)
            } else {
                p.border
            },
        )
        .hover(if active {
            p.primary.alpha(0.22)
        } else {
            p.muted
        })
        .on_press(move |s: &mut State| s.set_review_agent_filter(agent));

    if let Some(a) = agent {
        r = r.child(dot(6.0, p.agent(a)));
    }
    r.child(
        text(label)
            .font(TINY)
            .color(if active { p.fg } else { p.muted_fg })
            .single_line(),
    )
}

pub(super) fn tag(p: &Palette, label: &str, class: Option<SyncOpCategory>) -> El {
    let color = match class {
        Some(SyncOpCategory::Create) => p.success,
        Some(SyncOpCategory::Update) => p.warning,
        Some(SyncOpCategory::Remove) | None => p.destructive,
    };
    row()
        .px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(color.alpha(0.16))
        .child(
            text(label.to_owned())
                .font(MONO_TAG)
                .color(color)
                .single_line(),
        )
}
