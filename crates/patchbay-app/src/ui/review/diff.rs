use rune::{Color, El, ScrollSpec, col, row, text};

use crate::snapshot::{ConflictRow, DiffKind, DiffPayload, DiffRow, OpRow};
use crate::state::{ReviewSelection, State};
use crate::ui::review::tag;
use crate::ui::widgets::{
    BODY, ButtonKind, MONO, MONO_SMALL, MONO_TAG, Palette, Tone, agent_pill, button, empty_state,
    pill,
};
use crate::worker::Command;

pub(super) fn diff_inspector_pane(
    s: &State,
    p: &Palette,
    selection: Option<&ReviewSelection>,
) -> El {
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
