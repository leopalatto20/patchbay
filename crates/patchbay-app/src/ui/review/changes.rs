use patchbay_core::{AgentId, ResourceKind, SyncOpCategory};
use rune::{Color, El, ScrollSpec, col, row, text};

use crate::snapshot::{ConflictRow, DiffPayload, OpRow};
use crate::state::{ReviewPane, ReviewSelection, State};
use crate::ui::review::diff::diff_inspector_pane;
use crate::ui::widgets::{
    Button, LABEL, MONO_SMALL, MONO_TAG, NAME, Palette, SECTION, SMALL, TINY, Tone, badge, dot,
    empty_state, pill,
};

pub(super) fn changes_pane(s: &State, p: &Palette) -> El {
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
                .child(dot(8.0, p.success))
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
        card = card.child(
            Button::new(
                "in-sync-view-backups",
                format!(
                    "View {backups} backup{}",
                    if backups == 1 { "" } else { "s" }
                ),
            )
            .small()
            .build(p, |s: &mut State| s.set_review_pane(ReviewPane::Backups)),
        );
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
                                .child(dot(7.0, p.agent(agent)))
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
        SyncOpCategory::Create => ("+", p.success),
        SyncOpCategory::Update => ("~", p.warning),
        SyncOpCategory::Remove => ("-", p.destructive),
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
