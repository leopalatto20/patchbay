use rune::{El, ScrollSpec, col, row, text};

use crate::snapshot::BackupCard;
use crate::state::State;
use crate::ui::widgets::{
    Button, MONO, MONO_SMALL, Palette, SMALL, Tone, agent_pill, empty_state, pill,
};

pub(super) fn backups_pane(s: &State, p: &Palette) -> El {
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
    let confirming = s.rollback_confirm.is_card_armed_for(&b.snapshot_id);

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
            .child(
                Button::new(format!("backup-cancel-{}", b.snapshot_id), "Cancel")
                    .small()
                    .enabled(!busy)
                    .build(p, |s: &mut State| s.cancel_rollback_confirm()),
            )
            .child(
                Button::danger(
                    format!("backup-confirm-{}", b.snapshot_id),
                    "Confirm restore",
                )
                .small()
                .enabled(!busy)
                .build(p, move |s: &mut State| {
                    s.request_or_confirm_card_rollback(id.clone())
                }),
            );
    } else {
        let id = b.snapshot_id.clone();
        right = right.child(
            Button::new(format!("backup-restore-{}", b.snapshot_id), "Restore")
                .small()
                .enabled(!busy)
                .build(p, move |s: &mut State| {
                    s.request_or_confirm_card_rollback(id.clone())
                }),
        );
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
