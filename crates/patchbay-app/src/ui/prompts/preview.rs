use patchbay_core::AgentId;
use rune::{El, col, el, row, text};

use crate::snapshot::KiroPreviewFile;
use crate::state::State;
use crate::ui::prompts::format_kb;
use crate::ui::widgets::{
    MONO, MONO_SMALL, Palette, SECTION, TINY, Tone, dot, empty_state, pill, scrollable_code_block,
};

pub(super) fn preview_agent_tabs(s: &State, p: &Palette, ag_bytes: usize) -> El {
    let mut tabs = row()
        .key("preview-agent-tabs")
        .role("tablist")
        .label("Preview target agent")
        .gap(4.0);

    for agent in AgentId::ALL {
        let active = s.preview_agent == agent;
        let label = match agent {
            AgentId::Antigravity => "GEMINI.md",
            AgentId::OpenCode => "AGENTS.md",
            AgentId::Kiro => "steering/",
        };
        let warn_dot = agent == AgentId::Antigravity && ag_bytes > s.snapshot.gemini_cap.max(1);
        let mut tab = row()
            .key(format!("preview-agent-{}", agent.as_str()))
            .role("tab")
            .label(format!("{} {label}", agent.display_name()))
            .checked(active)
            .focusable(true)
            .center_y()
            .gap(5.0)
            .px(8.0)
            .h(24.0)
            .radius(6.0)
            .fill(if active { p.accent_surface } else { p.card })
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
                p.secondary
            })
            .on_press(move |s: &mut State| s.preview_agent = agent)
            .child(dot(6.0, if warn_dot { p.destructive } else { p.agent(agent) }))
            .child(
                text(label)
                    .font(MONO_SMALL)
                    .color(if active { p.fg } else { p.muted_fg }),
            );
        if warn_dot {
            tab = tab.child(text("!").font(TINY).color(p.destructive));
        }
        tabs = tabs.child(tab);
    }
    tabs
}

pub(super) fn preview_body(s: &State, p: &Palette, ag_rendered: String, cap: usize) -> El {
    match s.preview_agent {
        AgentId::Antigravity => {
            let count = s
                .snapshot
                .prompts
                .iter()
                .filter(|pr| s.prompt_enabled(pr, AgentId::Antigravity))
                .count();
            single_file_preview(
                p,
                "preview-antigravity",
                &s.snapshot.prompt_targets.antigravity_path,
                &ag_rendered,
                count,
                Some(cap),
            )
        }
        AgentId::OpenCode => {
            let (rendered, count) = s.live_single_file_preview(AgentId::OpenCode);
            single_file_preview(
                p,
                "preview-opencode",
                &s.snapshot.prompt_targets.opencode_path,
                &rendered,
                count,
                None,
            )
        }
        AgentId::Kiro => kiro_preview(s, p),
    }
}

fn single_file_preview(
    p: &Palette,
    key: &'static str,
    target_path: &str,
    rendered: &str,
    module_count: usize,
    cap: Option<usize>,
) -> El {
    let bytes = rendered.len();
    let mut header_bar = col()
        .key(format!("{key}-header"))
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border);

    let mut top = row().w_full().center_y().justify_between().gap(8.0).child(
        text(target_path.to_owned())
            .key(format!("{key}-path"))
            .font(MONO)
            .color(p.fg)
            .truncate(),
    );

    let mut badges = row().center_y().gap(6.0);
    badges = badges.child(pill(
        p,
        format!(
            "{module_count} module{}",
            if module_count == 1 { "" } else { "s" }
        ),
        Tone::Neutral,
    ));

    if let Some(cap) = cap {
        let over = bytes > cap;
        let label = format!("{:.1} / {} KB", bytes as f32 / 1000.0, cap / 1000);
        badges = badges.child(
            text(label.clone())
                .key("gemini-budget-label")
                .font(MONO)
                .color(if over { p.destructive } else { p.fg }),
        );
        if over {
            badges = badges.child(pill(p, "Over 24 KB cap", Tone::Err).key("gemini-over-cap"));
        }
        top = top.child(badges);
        header_bar = header_bar.child(top);

        let frac = (bytes as f32 / cap.max(1) as f32).clamp(0.0, 1.0);
        let fill = if over {
            p.destructive
        } else if bytes * 100 >= cap * 85 {
            p.warning
        } else {
            p.primary
        };
        header_bar = header_bar.child(
            row()
                .key("gemini-budget")
                .role("meter")
                .label(format!("GEMINI.md {label}"))
                .w_full()
                .h(6.0)
                .radius(3.0)
                .fill(p.secondary)
                .child(el().w_frac(frac).h(6.0).radius(3.0).fill(fill)),
        );
    } else {
        badges = badges.child(
            text(format_kb(bytes))
                .key(format!("{key}-bytes"))
                .font(MONO)
                .color(p.fg),
        );
        top = top.child(badges);
        header_bar = header_bar.child(top);
    }

    let output = if rendered.is_empty() {
        empty_state(p, "preview-empty", "No enabled modules")
    } else {
        scrollable_code_block(p, format!("{key}-output"), format!("{key}-text"), rendered)
    };

    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .px(14.0)
        .py(12.0)
        .child(header_bar)
        .child(output)
}

fn kiro_preview(s: &State, p: &Palette) -> El {
    let files = s.live_kiro_preview();
    let unmanaged = &s.snapshot.prompt_targets.kiro_unmanaged;

    let selected_slug = s
        .preview_kiro_selection
        .resolve(|| files.first().map(|f| f.slug.clone()));
    let selected: Option<&KiroPreviewFile> = selected_slug
        .as_ref()
        .and_then(|slug| files.iter().find(|f| &f.slug == slug))
        .or_else(|| files.first());

    let header_bar = row()
        .key("preview-kiro-header")
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            text(s.snapshot.prompt_targets.kiro_dir.clone())
                .key("preview-kiro-path")
                .font(MONO)
                .color(p.fg)
                .truncate(),
        )
        .child(
            row()
                .center_y()
                .gap(6.0)
                .child(pill(p, format!("{} managed", files.len()), Tone::Info))
                .child(if !unmanaged.is_empty() {
                    pill(p, format!("{} preserved", unmanaged.len()), Tone::Neutral)
                } else {
                    el()
                }),
        );

    let mut file_list = col().key("preview-kiro-files").w_full().gap(4.0);
    for file in &files {
        let active = selected.is_some_and(|sel| sel.slug == file.slug);
        let slug = file.slug.clone();
        let mut left = row()
            .center_y()
            .gap(6.0)
            .child(text(file.filename.clone()).font(MONO_SMALL).color(p.fg));
        if file.dirty {
            left = left.child(dot(6.0, p.warning));
        }
        file_list = file_list.child(
            row()
                .key(format!("preview-kiro-file-{}", file.slug))
                .role("tab")
                .label(file.filename.clone())
                .checked(active)
                .focusable(true)
                .w_full()
                .center_y()
                .justify_between()
                .px(10.0)
                .py(6.0)
                .radius(6.0)
                .fill(if active { p.accent_surface } else { p.card })
                .border(
                    1.0,
                    if active {
                        p.primary.alpha(0.45)
                    } else {
                        p.border
                    },
                )
                .hover(p.secondary)
                .on_press(move |s: &mut State| s.select_kiro_preview(slug.clone()))
                .child(left)
                .child(
                    text(format_kb(file.bytes))
                        .font(MONO_SMALL)
                        .color(p.muted_fg),
                ),
        );
    }

    if !unmanaged.is_empty() {
        file_list = file_list.child(
            text("PRESERVED")
                .font(SECTION)
                .color(p.muted_fg)
                .pt(6.0)
                .px(2.0),
        );
        for u in unmanaged {
            file_list = file_list.child(
                row()
                    .key(format!("preview-kiro-unmanaged-{}", u.filename))
                    .w_full()
                    .center_y()
                    .justify_between()
                    .px(10.0)
                    .py(5.0)
                    .radius(6.0)
                    .fill(p.secondary)
                    .border(1.0, p.border)
                    .child(text(u.filename.clone()).font(MONO_SMALL).color(p.muted_fg))
                    .child(pill(p, "unmanaged", Tone::Neutral)),
            );
        }
    }

    let preview = match selected {
        Some(file) => scrollable_code_block(
            p,
            "preview-kiro-output",
            "preview-kiro-text",
            file.rendered.clone(),
        ),
        None => empty_state(p, "preview-kiro-empty", "No enabled modules"),
    };

    let mut content = col()
        .key("preview-kiro")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .px(14.0)
        .py(12.0)
        .child(header_bar);

    if !files.is_empty() || !unmanaged.is_empty() {
        content = content.child(file_list);
    }
    content.child(preview)
}
