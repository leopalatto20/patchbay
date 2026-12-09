//! Review & Sync view: planned ops with diff previews, conflicts, apply and rollback.

use rune::{Color, El, col, row, text};

use super::widgets::{
    ButtonKind, MONO, MONO_TAG, Palette, SMALL, TITLE, Tone, button, empty_state, pill,
};
use super::{content_area, header, header_area};
use crate::snapshot::{ConflictRow, DiffKind, OpClass, OpRow};
use crate::state::State;
use crate::worker::{Activity, Command};

pub fn view(s: &State, p: &Palette) -> El {
    let review = &s.snapshot.review;
    let busy = s.busy();

    let mut actions = row();
    if s.snapshot.latest_backup.is_some() {
        actions = actions.child(button(
            p,
            "rollback-last",
            "Rollback last",
            ButtonKind::Default,
            false,
            !busy,
            |s: &mut State| {
                if !s.busy() {
                    s.send(Command::RollbackLast);
                }
            },
        ));
    }
    let n = review.ops.len();
    let apply_label = if s.activity == Activity::Applying {
        "Applying…".to_owned()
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

    let head = header_area(p).child(header(p, "Review & Sync", actions));

    let summary = row()
        .key("review-summary")
        .w_full()
        .gap(6.0)
        .child(stat(
            p,
            "stat-create",
            format!("+{}", review.creates),
            "Create",
            p.success,
        ))
        .child(stat(
            p,
            "stat-update",
            format!("~{}", review.updates),
            "Update",
            p.warning,
        ))
        .child(stat(
            p,
            "stat-remove",
            format!("-{}", review.removes),
            "Remove",
            p.destructive,
        ))
        .child(stat(
            p,
            "stat-unchanged",
            review.unchanged.to_string(),
            "Unchanged",
            p.fg,
        ));

    let mut content = content_area().child(summary);

    if review.ops.is_empty() && review.conflicts.is_empty() {
        content = content.child(empty_state(p, "review-in-sync", "In sync"));
    } else {
        let mut list = col().key("op-list").w_full().gap(6.0);
        for conflict in &review.conflicts {
            list = list.child(conflict_card(p, conflict, busy));
        }
        for op in &review.ops {
            list = list.child(op_card(s, p, op));
        }
        content = content.child(list);
    }

    if !review.warnings.is_empty() {
        let mut warnings = col().key("review-warnings").w_full().gap(4.0);
        for w in &review.warnings {
            warnings = warnings.child(text(w.clone()).font(SMALL).color(p.warning).wrap().w_full());
        }
        content = content.child(warnings);
    }

    col()
        .key("review-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(content)
}

fn stat(p: &Palette, key: &str, value: String, label: &str, color: Color) -> El {
    col()
        .key(key.to_owned())
        .grow(1.0)
        .shrink()
        .px(10.0)
        .py(8.0)
        .radius(7.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(text(value).font(TITLE).color(color))
        .child(text(label.to_owned()).font(SMALL).color(p.muted_fg))
}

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

fn op_card(s: &State, p: &Palette, op: &OpRow) -> El {
    let open = s.expanded_op.as_deref() == Some(op.key.as_str());
    let key = op.key.clone();
    let mut left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .gap(8.0)
        .child(tag(p, op.tag, Some(op.class)))
        .child(text(op.path.clone()).font(MONO).color(p.fg).truncate());
    if let Some(note) = op.note {
        left = left.child(pill(p, note, Tone::Warn));
    }
    let header = row()
        .key(format!("op-{}", op.key))
        .role("button")
        .label(format!("{} {}", op.tag, op.path))
        .expanded(open)
        .focusable(true)
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .px(11.0)
        .py(8.0)
        .on_press(move |s: &mut State| s.toggle_expanded_op(key.clone()))
        .child(left)
        .child(pill(p, op.agent.display_name(), Tone::Neutral));

    let mut card = col()
        .key(format!("op-card-{}", op.key))
        .w_full()
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(header);
    if open {
        let mut diff = col()
            .key(format!("op-diff-{}", op.key))
            .w_full()
            .px(11.0)
            .py(8.0)
            .fill(p.code_bg)
            .border(1.0, p.border);
        for line in &op.diff {
            let color = match line.kind {
                DiffKind::Add => p.success,
                DiffKind::Del => p.destructive,
                DiffKind::Context => p.muted_fg,
            };
            diff = diff.child(
                text(line.text.clone())
                    .font(MONO)
                    .color(color)
                    .wrap()
                    .w_full(),
            );
        }
        card = card.child(diff);
    }
    card
}

fn conflict_card(p: &Palette, c: &ConflictRow, busy: bool) -> El {
    let mut right = row()
        .center_y()
        .gap(6.0)
        .child(pill(p, c.agent.display_name(), Tone::Neutral));
    if c.adoptable {
        let path = c.target_path.clone();
        right = right.child(button(
            p,
            format!("adopt-{}", c.key),
            "Replace",
            ButtonKind::Default,
            true,
            !busy,
            move |s: &mut State| {
                if !s.busy() {
                    s.send(Command::ApproveUnmanaged { path: path.clone() });
                }
            },
        ));
    }
    col()
        .key(format!("conflict-{}", c.key))
        .w_full()
        .gap(4.0)
        .px(11.0)
        .py(8.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.destructive.alpha(0.45))
        .child(
            row()
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(
                    row()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .center_y()
                        .gap(8.0)
                        .child(tag(p, "CONFLICT", None))
                        .child(text(c.path.clone()).font(MONO).color(p.fg).truncate()),
                )
                .child(right),
        )
        .child(
            text(c.message.clone())
                .font(SMALL)
                .color(p.muted_fg)
                .wrap()
                .w_full(),
        )
}
