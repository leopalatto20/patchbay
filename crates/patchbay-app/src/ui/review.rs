//! Review & Sync workbench: agent-grouped change list, rich diff inspector, conflict resolution,
//! and backup/rollback timeline.

use patchbay_core::{AgentId, ResourceKind};
use rune::{Color, El, ScrollSpec, col, el, row, text};

use super::widgets::{
    BODY, ButtonKind, LABEL, MONO, MONO_SMALL, MONO_TAG, NAME, Palette, SECTION, SMALL, TINY, Tone,
    badge, button, empty_state, pill,
};
use super::{header, header_area};
use crate::snapshot::{
    BackupCard, ConflictRow, DiffKind, DiffPayload, DiffRow, OpClass, OpRow, agent_short,
};
use crate::state::{ReviewPane, ReviewSelection, State};
use crate::worker::{Activity, Command};

pub fn view(s: &State, p: &Palette) -> El {
    let head = header_section(s, p);
    let body = match s.review_pane {
        ReviewPane::Changes => changes_pane(s, p),
        ReviewPane::Backups => backups_pane(s, p),
    };

    col()
        .key("review-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(body)
}

// -----------------------------------------------------------------------------
// Header, mode switcher, diffstat strip & agent filter bar
// -----------------------------------------------------------------------------

fn header_section(s: &State, p: &Palette) -> El {
    let review = &s.snapshot.review;
    let busy = s.busy();

    let mut actions = row().center_y().gap(6.0);

    // Segmented pane toggle: Changes | Backups
    actions = actions.child(pane_switcher(s, p));

    // Rescan button
    actions = actions.child(button(
        p,
        "review-rescan",
        if s.activity == Activity::Scanning {
            "Scanning…"
        } else {
            "Rescan"
        },
        ButtonKind::Default,
        false,
        !busy,
        |s: &mut State| {
            if !s.busy() {
                s.send(Command::Rescan);
            }
        },
    ));

    // Quick rollback for the latest backup (with inline two-step confirmation).
    if let Some(latest_id) = s.snapshot.latest_backup.clone() {
        let confirming = s.confirm_rollback_id.as_deref() == Some(latest_id.as_str());
        if confirming {
            let confirm_id = latest_id.clone();
            actions = actions
                .child(button(
                    p,
                    "rollback-last-cancel",
                    "Cancel",
                    ButtonKind::Default,
                    false,
                    !busy,
                    |s: &mut State| s.cancel_rollback_confirm(),
                ))
                .child(button(
                    p,
                    "rollback-last-confirm",
                    if s.activity == Activity::RollingBack {
                        "Rolling back…"
                    } else {
                        "Confirm rollback"
                    },
                    ButtonKind::Danger,
                    false,
                    !busy,
                    move |s: &mut State| s.request_or_confirm_rollback(confirm_id.clone()),
                ));
        } else {
            let arm_id = latest_id.clone();
            actions = actions.child(button(
                p,
                "rollback-last",
                if s.activity == Activity::RollingBack {
                    "Rolling back…"
                } else {
                    "Rollback last"
                },
                ButtonKind::Default,
                false,
                !busy,
                move |s: &mut State| s.request_or_confirm_rollback(arm_id.clone()),
            ));
        }
    }

    // Primary Apply CTA
    let n = review.ops.len();
    let apply_label = if s.activity == Activity::Applying {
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
    actions = actions.child(button(
        p,
        "apply-sync",
        apply_label,
        ButtonKind::Primary,
        false,
        can_apply,
        move |s: &mut State| {
            if !s.busy() {
                s.send(Command::ApplySync { expected_plan_id });
            }
        },
    ));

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
            |s: &mut State| {
                s.review_pane = ReviewPane::Changes;
                s.cancel_rollback_confirm();
            },
        ))
        .child(pane_tab(
            p,
            "review-tab-backups",
            format!("Backups ({backups})"),
            s.review_pane == ReviewPane::Backups,
            |s: &mut State| {
                s.review_pane = ReviewPane::Backups;
            },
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
        .on_press(move |s: &mut State| s.review_agent_filter = agent);

    if let Some(a) = agent {
        r = r.child(el().size(6.0, 6.0).radius(3.0).fill(p.agent(a)));
    }
    r.child(
        text(label)
            .font(TINY)
            .color(if active { p.fg } else { p.muted_fg })
            .single_line(),
    )
}

// -----------------------------------------------------------------------------
// Changes Pane: Master-Detail Split Workbench
// -----------------------------------------------------------------------------

fn changes_pane(s: &State, p: &Palette) -> El {
    let review = &s.snapshot.review;
    if review.ops.is_empty() && review.conflicts.is_empty() {
        let mut inner = col()
            .key("review-in-sync")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(16.0)
            .py(16.0)
            .gap(12.0)
            .child(in_sync_card(s, p));
        if !review.warnings.is_empty() {
            inner = inner.child(warnings_card(p, &review.warnings));
        }
        return inner;
    }

    let selection = s.active_review_selection();
    let list_pane = change_list_pane(s, p, selection.as_ref());
    let inspector_pane = diff_inspector_pane(s, p, selection.as_ref());

    row()
        .key("review-workbench")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(list_pane)
        .child(inspector_pane)
}

fn in_sync_card(s: &State, p: &Palette) -> El {
    let unchanged = s.snapshot.review.unchanged;
    let backups = s.snapshot.backups.len();
    let mut card = col()
        .w_full()
        .py(36.0)
        .px(20.0)
        .gap(10.0)
        .center()
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            row()
                .center_y()
                .gap(8.0)
                .child(el().size(8.0, 8.0).radius(4.0).fill(p.success))
                .child(text("In sync").font(NAME).color(p.fg)),
        )
        .child(pill(
            p,
            format!(
                "{unchanged} managed target{}",
                if unchanged == 1 { "" } else { "s" }
            ),
            Tone::Ok,
        ));
    if backups > 0 {
        card = card.child(button(
            p,
            "in-sync-view-backups",
            format!(
                "View {backups} backup{}",
                if backups == 1 { "" } else { "s" }
            ),
            ButtonKind::Default,
            true,
            true,
            |s: &mut State| s.review_pane = ReviewPane::Backups,
        ));
    }
    card
}

fn change_list_pane(s: &State, p: &Palette, selection: Option<&ReviewSelection>) -> El {
    let conflicts = s.filtered_review_conflicts();
    let ops = s.filtered_review_ops();

    let mut list = col().key("op-list").w_full().gap(10.0);

    if conflicts.is_empty() && ops.is_empty() {
        list = list.child(empty_state(
            p,
            "review-filter-empty",
            "No changes for agent",
        ));
    } else {
        for agent in AgentId::ALL {
            let agent_conflicts: Vec<&ConflictRow> = conflicts
                .iter()
                .copied()
                .filter(|c| c.agent == agent)
                .collect();
            let agent_ops: Vec<&OpRow> = ops.iter().copied().filter(|o| o.agent == agent).collect();
            if agent_conflicts.is_empty() && agent_ops.is_empty() {
                continue;
            }
            let total = agent_conflicts.len() + agent_ops.len();
            let mut group = col()
                .key(format!("agent-group-{}", agent.as_str()))
                .w_full()
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .px(4.0)
                        .pb(2.0)
                        .child(
                            row()
                                .center_y()
                                .gap(6.0)
                                .child(el().size(7.0, 7.0).radius(3.5).fill(p.agent(agent)))
                                .child(
                                    text(agent.display_name().to_uppercase())
                                        .font(SECTION)
                                        .color(p.muted_fg),
                                ),
                        )
                        .child(badge(
                            p,
                            format!("agent-group-count-{}", agent.as_str()),
                            total,
                            if !agent_conflicts.is_empty() {
                                Tone::Err
                            } else {
                                Tone::Neutral
                            },
                        )),
                );

            for conflict in agent_conflicts {
                let selected = matches!(
                    selection,
                    Some(ReviewSelection::Conflict(k)) if k == &conflict.key
                );
                group = group.child(conflict_list_row(p, conflict, selected));
            }
            for op in agent_ops {
                let selected = matches!(
                    selection,
                    Some(ReviewSelection::Op(k)) if k == &op.key
                );
                group = group.child(op_list_row(p, op, selected));
            }
            list = list.child(group);
        }
    }

    if !s.snapshot.review.warnings.is_empty() {
        list = list.child(warnings_card(p, &s.snapshot.review.warnings));
    }

    col()
        .key("review-list-pane")
        .w(300.0)
        .h_full()
        .min_h(0.0)
        .px(12.0)
        .py(12.0)
        .border(1.0, p.border)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn op_list_row(p: &Palette, op: &OpRow, selected: bool) -> El {
    let key = op.key.clone();
    let (glyph, accent) = match op.class {
        OpClass::Create => ("+", p.success),
        OpClass::Update => ("~", p.warning),
        OpClass::Remove => ("-", p.destructive),
    };
    let kind_label = match op.resource_kind {
        ResourceKind::Skill => "skill",
        ResourceKind::Prompt => "prompt",
    };

    let mut top = row().w_full().center_y().justify_between().gap(6.0).child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .center_y()
            .gap(6.0)
            .child(status_glyph(glyph, accent))
            .child(text(op.title.clone()).font(LABEL).color(p.fg).truncate()),
    );

    // Compact right-hand diffstat or symlink tag.
    if op.additions > 0 || op.deletions > 0 {
        let mut ds = row().center_y().gap(4.0);
        if op.additions > 0 {
            ds = ds.child(
                text(format!("+{}", op.additions))
                    .font(MONO_TAG)
                    .color(p.success)
                    .single_line(),
            );
        }
        if op.deletions > 0 {
            ds = ds.child(
                text(format!("-{}", op.deletions))
                    .font(MONO_TAG)
                    .color(p.destructive)
                    .single_line(),
            );
        }
        top = top.child(ds);
    } else if matches!(op.payload, DiffPayload::Symlink { .. }) {
        top = top.child(text("sym").font(MONO_TAG).color(p.muted_fg).single_line());
    }

    let mut bottom = row()
        .w_full()
        .center_y()
        .justify_between()
        .gap(6.0)
        .child(
            text(op.path.clone())
                .font(MONO_SMALL)
                .color(p.muted_fg)
                .truncate(),
        )
        .child(text(kind_label).font(TINY).color(p.muted_fg).single_line());
    if let Some(note) = op.note {
        bottom = bottom.child(pill(p, note, Tone::Warn));
    }

    col()
        .key(format!("op-{}", op.key))
        .role("button")
        .label(format!("{} {}", op.tag, op.path))
        .checked(selected)
        .focusable(true)
        .w_full()
        .gap(4.0)
        .px(9.0)
        .py(7.0)
        .radius(7.0)
        .fill(if selected { p.accent_surface } else { p.card })
        .border(
            1.0,
            if selected {
                p.primary.alpha(0.5)
            } else {
                p.border
            },
        )
        .hover(if selected {
            p.accent_surface
        } else {
            p.secondary
        })
        .on_press(move |s: &mut State| s.select_review_op(key.clone()))
        .child(top)
        .child(bottom)
}

fn conflict_list_row(p: &Palette, c: &ConflictRow, selected: bool) -> El {
    let key = c.key.clone();
    col()
        .key(format!("conflict-{}", c.key))
        .role("button")
        .label(format!("CONFLICT {}", c.path))
        .checked(selected)
        .focusable(true)
        .w_full()
        .gap(4.0)
        .px(9.0)
        .py(7.0)
        .radius(7.0)
        .fill(if selected {
            p.destructive.alpha(0.16)
        } else {
            p.card
        })
        .border(
            1.0,
            if selected {
                p.destructive.alpha(0.7)
            } else {
                p.destructive.alpha(0.4)
            },
        )
        .hover(p.destructive.alpha(0.14))
        .on_press(move |s: &mut State| s.select_review_conflict(key.clone()))
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(6.0)
                .child(
                    row()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .center_y()
                        .gap(6.0)
                        .child(status_glyph("!", p.destructive))
                        .child(text(c.title.clone()).font(LABEL).color(p.fg).truncate()),
                )
                .child(pill(p, c.kind_label, Tone::Err)),
        )
        .child(
            text(c.path.clone())
                .font(MONO_SMALL)
                .color(p.muted_fg)
                .truncate(),
        )
}

fn status_glyph(glyph: &'static str, color: Color) -> El {
    row()
        .size(16.0, 16.0)
        .radius(4.0)
        .center()
        .fill(color.alpha(0.18))
        .child(text(glyph).font(MONO_TAG).color(color).single_line())
}

fn warnings_card(p: &Palette, warnings: &[String]) -> El {
    let mut box_el = col()
        .key("review-warnings")
        .w_full()
        .gap(4.0)
        .px(10.0)
        .py(8.0)
        .radius(7.0)
        .fill(p.warning.alpha(0.09))
        .border(1.0, p.warning.alpha(0.35))
        .child(text("WARNINGS").font(SECTION).color(p.warning));
    for w in warnings {
        box_el = box_el.child(text(w.clone()).font(SMALL).color(p.fg).wrap().w_full());
    }
    box_el
}

// -----------------------------------------------------------------------------
// Right Pane: Diff Inspector
// -----------------------------------------------------------------------------

fn diff_inspector_pane(s: &State, p: &Palette, selection: Option<&ReviewSelection>) -> El {
    let inner = match selection {
        Some(ReviewSelection::Op(key)) => {
            if let Some(op) = s.snapshot.review.ops.iter().find(|o| &o.key == key) {
                op_inspector(p, op)
            } else {
                empty_state(p, "diff-empty", "Select a change")
            }
        }
        Some(ReviewSelection::Conflict(key)) => {
            if let Some(conflict) = s.snapshot.review.conflicts.iter().find(|c| &c.key == key) {
                conflict_inspector(p, conflict, s.busy())
            } else {
                empty_state(p, "diff-empty", "Select a change")
            }
        }
        None => empty_state(p, "diff-empty", "Select a change"),
    };

    col()
        .key("review-diff-pane")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .px(16.0)
        .py(12.0)
        .scroll(ScrollSpec::default())
        .child(inner)
}

fn op_inspector(p: &Palette, op: &OpRow) -> El {
    let mut badges = row()
        .center_y()
        .gap(6.0)
        .child(tag(p, op.tag, Some(op.class)))
        .child(agent_pill(p, op.agent));
    if let Some(note) = op.note {
        badges = badges.child(pill(p, note, Tone::Warn));
    }

    let mut right_stats = row().center_y().gap(6.0);
    if op.additions > 0 {
        right_stats = right_stats.child(pill(p, format!("+{}", op.additions), Tone::Ok));
    }
    if op.deletions > 0 {
        right_stats = right_stats.child(pill(p, format!("-{}", op.deletions), Tone::Err));
    }

    let header_card = col()
        .key(format!("op-inspector-{}", op.key))
        .w_full()
        .gap(6.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(badges)
                .child(right_stats),
        )
        .child(
            text(op.path.clone())
                .key(format!("op-path-{}", op.key))
                .font(MONO)
                .color(p.fg)
                .wrap()
                .w_full(),
        );

    col()
        .w_full()
        .gap(10.0)
        .child(header_card)
        .child(diff_payload_view(
            p,
            format!("op-diff-{}", op.key),
            &op.payload,
        ))
}

fn conflict_inspector(p: &Palette, c: &ConflictRow, busy: bool) -> El {
    let mut right = row().center_y().gap(6.0);
    if c.adoptable {
        let path = c.target_path.clone();
        right = right.child(button(
            p,
            format!("adopt-{}", c.key),
            "Replace unmanaged",
            ButtonKind::Danger,
            false,
            !busy,
            move |s: &mut State| {
                if !s.busy() {
                    s.send(Command::ApproveUnmanaged { path: path.clone() });
                }
            },
        ));
    }

    let header_card = col()
        .key(format!("conflict-inspector-{}", c.key))
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.destructive.alpha(0.5))
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(
                    row()
                        .center_y()
                        .gap(6.0)
                        .child(tag(p, "CONFLICT", None))
                        .child(pill(p, c.kind_label, Tone::Err))
                        .child(agent_pill(p, c.agent)),
                )
                .child(right),
        )
        .child(text(c.path.clone()).font(MONO).color(p.fg).wrap().w_full())
        .child(
            text(c.message.clone())
                .font(BODY)
                .color(p.muted_fg)
                .wrap()
                .w_full(),
        );

    let mut body = col().w_full().gap(10.0).child(header_card);
    if let Some(payload) = &c.payload {
        body = body.child(diff_payload_view(
            p,
            format!("conflict-diff-{}", c.key),
            payload,
        ));
    }
    body
}

fn diff_payload_view(p: &Palette, key: String, payload: &DiffPayload) -> El {
    match payload {
        DiffPayload::File { rows, .. } => unified_diff_table(p, key, rows),
        DiffPayload::Symlink {
            target,
            old_source,
            new_source,
        } => symlink_diff_card(p, key, target, old_source.as_deref(), new_source.as_deref()),
        DiffPayload::DirCopy {
            target,
            added_files,
            removed_files,
            modified_files,
            skill_md_rows,
            ..
        } => dir_copy_diff_view(
            p,
            key,
            target,
            added_files,
            removed_files,
            modified_files,
            skill_md_rows,
        ),
        DiffPayload::Summary(desc) => col()
            .key(key)
            .w_full()
            .px(12.0)
            .py(10.0)
            .radius(8.0)
            .fill(p.code_bg)
            .border(1.0, p.border)
            .child(
                text(desc.clone())
                    .font(MONO)
                    .color(p.muted_fg)
                    .wrap()
                    .w_full(),
            ),
    }
}

fn unified_diff_table(p: &Palette, key: String, rows: &[DiffRow]) -> El {
    let mut table = col()
        .key(key)
        .w_full()
        .py(4.0)
        .radius(8.0)
        .fill(p.code_bg)
        .border(1.0, p.border);

    if rows.is_empty() {
        return table
            .px(12.0)
            .py(10.0)
            .child(text("No textual diff").font(MONO_SMALL).color(p.muted_fg));
    }

    for line in rows {
        table = table.child(diff_line_row(p, line));
    }
    table
}

fn diff_line_row(p: &Palette, line: &DiffRow) -> El {
    match line.kind {
        DiffKind::Hunk => row()
            .w_full()
            .px(10.0)
            .py(3.0)
            .fill(p.accent_surface)
            .child(
                text(line.text.clone())
                    .font(MONO_SMALL)
                    .color(p.primary)
                    .single_line(),
            ),
        DiffKind::Meta => row().w_full().px(10.0).py(4.0).child(
            text(line.text.clone())
                .font(MONO_SMALL)
                .color(p.muted_fg)
                .single_line(),
        ),
        DiffKind::Add | DiffKind::Del | DiffKind::Context => {
            let (bg, sign, sign_color, text_color) = match line.kind {
                DiffKind::Add => (p.success.alpha(0.12), "+", p.success, p.fg),
                DiffKind::Del => (p.destructive.alpha(0.12), "-", p.destructive, p.fg),
                _ => (Color::TRANSPARENT, " ", p.muted_fg, p.muted_fg),
            };
            let old_s = line.old_line.map(|n| n.to_string()).unwrap_or_default();
            let new_s = line.new_line.map(|n| n.to_string()).unwrap_or_default();

            row()
                .w_full()
                .px(8.0)
                .py(1.5)
                .gap(6.0)
                .fill(bg)
                .child(
                    text(old_s)
                        .font(MONO_SMALL)
                        .color(p.muted_fg.alpha(0.7))
                        .w(28.0)
                        .single_line(),
                )
                .child(
                    text(new_s)
                        .font(MONO_SMALL)
                        .color(p.muted_fg.alpha(0.7))
                        .w(28.0)
                        .single_line(),
                )
                .child(
                    text(sign)
                        .font(MONO)
                        .color(sign_color)
                        .w(10.0)
                        .single_line(),
                )
                .child(
                    text(line.text.clone())
                        .font(MONO)
                        .color(text_color)
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                )
        }
    }
}

fn symlink_diff_card(
    p: &Palette,
    key: String,
    target: &str,
    old_source: Option<&str>,
    new_source: Option<&str>,
) -> El {
    let mut card = col()
        .key(key)
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(12.0)
        .radius(8.0)
        .fill(p.code_bg)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(text("LINK").font(MONO_TAG).color(p.muted_fg).w(44.0))
                .child(
                    text(target.to_owned())
                        .font(MONO)
                        .color(p.fg)
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                ),
        );

    if let Some(old) = old_source {
        card = card.child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .px(8.0)
                .py(6.0)
                .radius(6.0)
                .fill(p.destructive.alpha(0.12))
                .border(1.0, p.destructive.alpha(0.3))
                .child(text("- →").font(MONO_TAG).color(p.destructive).w(36.0))
                .child(
                    text(old.to_owned())
                        .font(MONO)
                        .color(p.fg)
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                ),
        );
    }

    if let Some(new) = new_source {
        card = card.child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .px(8.0)
                .py(6.0)
                .radius(6.0)
                .fill(p.success.alpha(0.12))
                .border(1.0, p.success.alpha(0.3))
                .child(text("+ →").font(MONO_TAG).color(p.success).w(36.0))
                .child(
                    text(new.to_owned())
                        .font(MONO)
                        .color(p.fg)
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                ),
        );
    }

    card
}

fn dir_copy_diff_view(
    p: &Palette,
    key: String,
    target: &str,
    added_files: &[String],
    removed_files: &[String],
    modified_files: &[String],
    skill_md_rows: &[DiffRow],
) -> El {
    let mut files = col()
        .w_full()
        .gap(4.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.code_bg)
        .border(1.0, p.border)
        .child(
            text(format!("DIRECTORY · {target}"))
                .font(MONO_TAG)
                .color(p.muted_fg),
        );
    for f in added_files {
        files = files.child(dir_file_row(p, "+", p.success, f));
    }
    for f in modified_files {
        files = files.child(dir_file_row(p, "~", p.warning, f));
    }
    for f in removed_files {
        files = files.child(dir_file_row(p, "-", p.destructive, f));
    }

    let mut container = col().key(key).w_full().gap(10.0).child(files);
    if !skill_md_rows.is_empty() {
        container = container.child(unified_diff_table(
            p,
            format!("dir-skillmd-{target}"),
            skill_md_rows,
        ));
    }
    container
}

fn dir_file_row(p: &Palette, glyph: &'static str, color: Color, path: &str) -> El {
    row()
        .w_full()
        .center_y()
        .gap(8.0)
        .px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(color.alpha(0.09))
        .child(text(glyph).font(MONO_TAG).color(color).w(12.0))
        .child(
            text(path.to_owned())
                .font(MONO_SMALL)
                .color(p.fg)
                .truncate(),
        )
}

// -----------------------------------------------------------------------------
// Backups & Rollback Timeline Pane
// -----------------------------------------------------------------------------

fn backups_pane(s: &State, p: &Palette) -> El {
    let mut list = col().key("backup-list").w_full().gap(8.0);

    if s.snapshot.backups.is_empty() {
        list = list.child(empty_state(p, "backups-empty", "No sync backups yet"));
    } else {
        for (idx, backup) in s.snapshot.backups.iter().enumerate() {
            list = list.child(backup_card(s, p, backup, idx == 0));
        }
    }

    col()
        .key("review-backups-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(16.0)
        .py(12.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn backup_card(s: &State, p: &Palette, b: &BackupCard, is_latest: bool) -> El {
    let busy = s.busy();
    let confirming = s.confirm_rollback_id.as_deref() == Some(b.snapshot_id.as_str());

    let mut title_row = row().center_y().gap(6.0).child(
        text(b.snapshot_id.clone())
            .font(MONO)
            .color(p.fg)
            .single_line(),
    );
    if is_latest {
        title_row = title_row.child(pill(p, "Latest", Tone::Ok));
    }
    if !b.reason.is_empty() {
        title_row = title_row.child(pill(p, b.reason.clone(), Tone::Neutral));
    }

    let mut meta_row = row()
        .center_y()
        .gap(8.0)
        .child(
            text(format_utc_timestamp(b.created_at_unix_secs))
                .font(MONO_SMALL)
                .color(p.muted_fg)
                .single_line(),
        )
        .child(
            text(format!(
                "{} target{}",
                b.target_count,
                if b.target_count == 1 { "" } else { "s" }
            ))
            .font(SMALL)
            .color(p.muted_fg)
            .single_line(),
        );
    for &agent in &b.agents {
        meta_row = meta_row.child(agent_pill(p, agent));
    }

    let mut right = row().center_y().gap(6.0);
    if confirming {
        let id = b.snapshot_id.clone();
        right = right
            .child(button(
                p,
                format!("backup-cancel-{}", b.snapshot_id),
                "Cancel",
                ButtonKind::Default,
                true,
                !busy,
                |s: &mut State| s.cancel_rollback_confirm(),
            ))
            .child(button(
                p,
                format!("backup-confirm-{}", b.snapshot_id),
                "Confirm restore",
                ButtonKind::Danger,
                true,
                !busy,
                move |s: &mut State| s.request_or_confirm_rollback(id.clone()),
            ));
    } else {
        let id = b.snapshot_id.clone();
        right = right.child(button(
            p,
            format!("backup-restore-{}", b.snapshot_id),
            "Restore",
            ButtonKind::Default,
            true,
            !busy,
            move |s: &mut State| s.request_or_confirm_rollback(id.clone()),
        ));
    }

    row()
        .key(format!("backup-card-{}", b.snapshot_id))
        .w_full()
        .center_y()
        .justify_between()
        .gap(12.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(
            1.0,
            if confirming {
                p.destructive.alpha(0.5)
            } else if is_latest {
                p.success.alpha(0.35)
            } else {
                p.border
            },
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(5.0)
                .child(title_row)
                .child(meta_row),
        )
        .child(right)
}

// -----------------------------------------------------------------------------
// Small shared helpers
// -----------------------------------------------------------------------------

fn tag(p: &Palette, label: &str, class: Option<OpClass>) -> El {
    let color = match class {
        Some(OpClass::Create) => p.success,
        Some(OpClass::Update) => p.warning,
        Some(OpClass::Remove) | None => p.destructive,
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

fn agent_pill(p: &Palette, agent: AgentId) -> El {
    row()
        .center_y()
        .gap(5.0)
        .px(6.0)
        .py(1.0)
        .radius(999.0)
        .fill(p.secondary)
        .border(1.0, p.border)
        .child(el().size(6.0, 6.0).radius(3.0).fill(p.agent(agent)))
        .child(
            text(agent.display_name())
                .font(TINY)
                .color(p.muted_fg)
                .single_line(),
        )
}

/// Formats a Unix timestamp (seconds) as `YYYY-MM-DD HH:MM UTC` without external date crates.
fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let min = (secs_of_day % 3_600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02} UTC")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}
