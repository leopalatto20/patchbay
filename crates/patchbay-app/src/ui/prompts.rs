//! System Prompts workbench: ordered module stack on the left, Editor / Live Preview on the right.

use patchbay_core::AgentId;
use rune::{El, ScrollSpec, col, el, row, text, text_input};

use super::widgets::{
    ButtonKind, MONO, MONO_SMALL, NAME, Palette, SECTION, SMALL, TINY, Tone, agent_toggle, button,
    empty_state, pill, slug_chip,
};
use super::{header, header_area, sync_cta};
use crate::snapshot::{KiroPreviewFile, PromptCard, agent_index};
use crate::state::{PromptPane, ResourceToggle, State};

pub fn view(s: &State, p: &Palette) -> El {
    let (ag_rendered, _) = s.live_single_file_preview(AgentId::Antigravity);
    let ag_bytes = ag_rendered.len();
    let cap = s.snapshot.gemini_cap.max(1);

    let actions = row()
        .child(header_budget_pill(p, ag_bytes, cap))
        .child(button(
            p,
            "prompt-new",
            "+ New",
            ButtonKind::Soft,
            false,
            !s.busy(),
            |s: &mut State| s.start_new_prompt(),
        ))
        .child(sync_cta(s, p));

    let head = header_area(p).child(header(p, "System Prompts", actions));

    let workspace = row()
        .key("prompts-workbench")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(module_list_pane(s, p))
        .child(detail_pane(s, p, ag_rendered, cap));

    col()
        .key("prompts-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(workspace)
}

fn header_budget_pill(p: &Palette, bytes: usize, cap: usize) -> El {
    let tone = budget_tone(bytes, cap);
    let label = format!("GEMINI.md {:.1} / {} KB", bytes as f32 / 1000.0, cap / 1000);
    pill(p, label, tone).key("gemini-budget-pill")
}

fn budget_tone(bytes: usize, cap: usize) -> Tone {
    if bytes > cap {
        Tone::Err
    } else if bytes * 100 >= cap * 85 {
        Tone::Warn
    } else {
        Tone::Neutral
    }
}

fn module_list_pane(s: &State, p: &Palette) -> El {
    let total = s.snapshot.prompts.len();
    let mut list = col().key("prompt-list").w_full().gap(6.0);

    if s.creating_prompt {
        let label = s
            .draft_slug_candidate()
            .map(|slug| format!("{slug}.md"))
            .unwrap_or_else(|| "new-module.md".to_owned());
        list = list.child(
            row()
                .key("prompt-draft-row")
                .w_full()
                .center_y()
                .justify_between()
                .px(10.0)
                .py(8.0)
                .radius(8.0)
                .fill(p.accent_surface)
                .border(1.0, p.primary.alpha(0.5))
                .child(text(label).font(MONO_SMALL).color(p.fg))
                .child(pill(p, "Draft", Tone::Info)),
        );
    }

    if s.snapshot.prompts.is_empty() && !s.creating_prompt {
        list = list.child(empty_state(p, "prompts-empty", "No prompt modules"));
    }

    for (idx, prompt) in s.snapshot.prompts.iter().enumerate() {
        list = list.child(module_row(s, p, prompt, idx, total));
    }

    col()
        .key("prompt-list-pane")
        .w(276.0)
        .h_full()
        .min_h(0.0)
        .px(12.0)
        .py(12.0)
        .border(1.0, p.border)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn module_row(s: &State, p: &Palette, prompt: &PromptCard, idx: usize, total: usize) -> El {
    let selected = !s.creating_prompt && s.selected_prompt.as_ref() == Some(&prompt.slug);
    let dirty_edit = selected && s.prompt_editor_dirty();
    let slug_select = prompt.slug.clone();
    let slug_up = prompt.slug.clone();
    let slug_down = prompt.slug.clone();

    let can_up = idx > 0 && !s.busy();
    let can_down = idx + 1 < total && !s.busy();

    let reorder = row()
        .gap(2.0)
        .child(reorder_btn(
            p,
            format!("prompt-up-{}", prompt.slug),
            "↑",
            format!("Move {} up", prompt.title),
            can_up,
            move |s: &mut State| s.move_prompt(&slug_up, -1),
        ))
        .child(reorder_btn(
            p,
            format!("prompt-down-{}", prompt.slug),
            "↓",
            format!("Move {} down", prompt.title),
            can_down,
            move |s: &mut State| s.move_prompt(&slug_down, 1),
        ));

    let mut toggles = row().gap(4.0);
    for agent in AgentId::ALL {
        let i = agent_index(agent);
        let (on, dirty) = s.toggle_state(
            ResourceToggle::Prompt,
            &prompt.slug,
            agent,
            prompt.enabled[i],
            prompt.dirty[i],
        );
        let slug = prompt.slug.clone();
        toggles = toggles.child(agent_toggle(
            p,
            format!("prompt-toggle-{}-{}", prompt.slug, agent.as_str()),
            agent,
            on,
            dirty,
            format!("{} for {}", prompt.title, agent.display_name()),
            move |s: &mut State| s.toggle_prompt(&slug, agent),
        ));
    }

    let mut meta = row()
        .center_y()
        .gap(5.0)
        .child(slug_chip(p, format!("{}.md", prompt.slug)))
        .child(
            text(format!("{:.1} KB", prompt.bytes as f32 / 1000.0))
                .font(MONO_SMALL)
                .color(p.muted_fg),
        );
    if dirty_edit {
        meta = meta.child(el().size(6.0, 6.0).radius(3.0).fill(p.warning));
    }

    let top = row()
        .key(format!("prompt-select-{}", prompt.slug))
        .role("button")
        .label(prompt.title.clone())
        .checked(selected)
        .focusable(true)
        .w_full()
        .center_y()
        .justify_between()
        .gap(6.0)
        .on_press(move |s: &mut State| s.select_prompt(slug_select.clone()))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .gap(6.0)
                .child(
                    row()
                        .px(5.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(p.secondary)
                        .border(1.0, p.border)
                        .child(
                            text(format!("{:02}", prompt.position))
                                .font(MONO_SMALL)
                                .color(p.muted_fg),
                        ),
                )
                .child(text(prompt.title.clone()).font(NAME).color(p.fg).truncate()),
        )
        .child(reorder);

    col()
        .key(format!("prompt-{}", prompt.slug))
        .w_full()
        .gap(6.0)
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(if selected { p.accent_surface } else { p.card })
        .border(
            1.0,
            if selected {
                p.primary.alpha(0.45)
            } else {
                p.border
            },
        )
        .child(top)
        .child(meta)
        .child(toggles)
}

fn reorder_btn(
    p: &Palette,
    key: String,
    glyph: &'static str,
    a11y_label: String,
    enabled: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let mut b = row()
        .key(key)
        .role("button")
        .label(a11y_label)
        .size(20.0, 20.0)
        .center()
        .radius(4.0)
        .fill(p.secondary)
        .border(1.0, p.border)
        .child(text(glyph).font(SMALL).color(p.fg));
    if enabled {
        b = b.focusable(true).hover(p.muted).on_press(on_press);
    } else {
        b = b.disabled(true).opacity(0.35);
    }
    b
}

fn detail_pane(s: &State, p: &Palette, ag_rendered: String, cap: usize) -> El {
    let pane_tabs = row()
        .key("prompt-pane-tabs")
        .role("tablist")
        .label("Prompt workbench mode")
        .gap(2.0)
        .padding(2.0)
        .radius(6.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(pane_tab(
            p,
            "prompt-tab-editor",
            "Editor",
            s.prompt_pane == PromptPane::Editor,
            PromptPane::Editor,
        ))
        .child(pane_tab(
            p,
            "prompt-tab-preview",
            "Preview",
            s.prompt_pane == PromptPane::Preview,
            PromptPane::Preview,
        ));

    let top_actions = match s.prompt_pane {
        PromptPane::Editor => editor_actions(s, p),
        PromptPane::Preview => preview_agent_tabs(s, p, ag_rendered.len()),
    };

    let bar = row()
        .key("prompt-detail-bar")
        .w_full()
        .center_y()
        .justify_between()
        .gap(8.0)
        .px(14.0)
        .py(9.0)
        .border(1.0, p.border)
        .child(pane_tabs)
        .child(top_actions);

    let body = match s.prompt_pane {
        PromptPane::Editor => editor_body(s, p),
        PromptPane::Preview => preview_body(s, p, ag_rendered, cap),
    };

    col()
        .key("prompt-detail-pane")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(bar)
        .child(body)
}

fn pane_tab(
    p: &Palette,
    key: &'static str,
    label: &'static str,
    active: bool,
    target: PromptPane,
) -> El {
    row()
        .key(key)
        .role("tab")
        .label(label)
        .checked(active)
        .focusable(true)
        .px(10.0)
        .h(22.0)
        .center()
        .radius(4.0)
        .fill(if active {
            p.secondary
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press(move |s: &mut State| s.prompt_pane = target)
        .child(
            text(label)
                .font(SMALL)
                .color(if active { p.fg } else { p.muted_fg }),
        )
}

fn editor_actions(s: &State, p: &Palette) -> El {
    let mut actions = row().center_y().gap(6.0);
    if !s.creating_prompt && s.selected_prompt.is_none() {
        return actions;
    }

    if s.creating_prompt || s.prompt_editor_dirty() {
        let cancel_label = if s.creating_prompt {
            "Cancel"
        } else {
            "Revert"
        };
        actions = actions.child(button(
            p,
            "prompt-revert",
            cancel_label,
            ButtonKind::Default,
            true,
            !s.busy(),
            |s: &mut State| s.cancel_or_revert_prompt(),
        ));
    }

    if let Some(slug) = &s.selected_prompt {
        let confirming = s.confirm_delete_prompt.as_ref() == Some(slug);
        actions = actions.child(button(
            p,
            "prompt-delete",
            if confirming {
                "Confirm delete"
            } else {
                "Delete"
            },
            if confirming {
                ButtonKind::Danger
            } else {
                ButtonKind::Default
            },
            true,
            !s.busy(),
            |s: &mut State| s.request_or_confirm_delete_prompt(),
        ));
    }

    actions = actions.child(button(
        p,
        "prompt-save",
        if s.creating_prompt { "Create" } else { "Save" },
        ButtonKind::Primary,
        true,
        s.can_save_prompt(),
        |s: &mut State| s.save_current_prompt(),
    ));
    actions
}

fn editor_body(s: &State, p: &Palette) -> El {
    if !s.creating_prompt && s.selected_prompt_card().is_none() {
        return col()
            .key("prompt-editor-empty")
            .w_full()
            .grow(1.0)
            .px(16.0)
            .py(16.0)
            .child(empty_state(
                p,
                "prompt-none-selected",
                "Select or create a module",
            ));
    }

    let live_bytes = s.prompt_body_input.text.len();
    let meta_row = if s.creating_prompt {
        let mut r = row()
            .key("prompt-new-meta")
            .w_full()
            .center_y()
            .gap(8.0)
            .child(
                row()
                    .grow(1.0)
                    .shrink()
                    .min_w(140.0)
                    .h(26.0)
                    .px(8.0)
                    .center_y()
                    .radius(6.0)
                    .fill(p.card)
                    .border(1.0, p.border)
                    .child(
                        text_input(&s.prompt_slug_input, MONO)
                            .key("prompt-slug-input")
                            .label("Prompt module slug")
                            .placeholder("module-slug", p.muted_fg)
                            .single_line()
                            .color(p.fg)
                            .w_full()
                            .on_edit(|s: &mut State| &mut s.prompt_slug_input),
                    ),
            );
        if s.draft_slug_exists() {
            r = r.child(pill(p, "Exists", Tone::Err));
        } else if let Some(slug) = s.draft_slug_candidate() {
            r = r.child(slug_chip(p, format!("prompts/{slug}.md")));
        }
        r.child(pill(
            p,
            format!("{:.1} KB", live_bytes as f32 / 1000.0),
            Tone::Neutral,
        ))
    } else {
        let card = s.selected_prompt_card().expect("checked above");
        let mut r = row()
            .key("prompt-edit-meta")
            .w_full()
            .center_y()
            .justify_between()
            .gap(8.0)
            .child(
                row()
                    .center_y()
                    .gap(6.0)
                    .child(text(card.title.clone()).font(NAME).color(p.fg))
                    .child(slug_chip(p, format!("prompts/{}.md", card.slug))),
            );
        let mut right = row().center_y().gap(6.0);
        if s.prompt_editor_dirty() {
            right = right.child(pill(p, "Unsaved", Tone::Warn));
        }
        right = right.child(pill(
            p,
            format!("{:.1} KB", live_bytes as f32 / 1000.0),
            Tone::Neutral,
        ));
        r = r.child(right);
        r
    };

    let editor = col()
        .key("prompt-body-box")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .radius(8.0)
        .fill(p.code_bg)
        .border(1.0, p.border)
        .scroll(ScrollSpec::default())
        .child(
            text_input(&s.prompt_body_input, MONO)
                .key("prompt-body-input")
                .label("Prompt markdown")
                .placeholder("# Module Title\n", p.muted_fg)
                .return_inserts_newline(true)
                .color(p.fg)
                .w_full()
                .min_h(260.0)
                .on_edit(|s: &mut State| &mut s.prompt_body_input),
        );

    col()
        .key("prompt-editor")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .px(14.0)
        .py(12.0)
        .child(meta_row)
        .child(editor)
}

fn preview_agent_tabs(s: &State, p: &Palette, ag_bytes: usize) -> El {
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
            .child(el().size(6.0, 6.0).radius(3.0).fill(if warn_dot {
                p.destructive
            } else {
                p.agent(agent)
            }))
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

fn preview_body(s: &State, p: &Palette, ag_rendered: String, cap: usize) -> El {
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
            text(format!("{:.1} KB", bytes as f32 / 1000.0))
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
        col()
            .key(format!("{key}-output"))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(12.0)
            .radius(8.0)
            .fill(p.code_bg)
            .border(1.0, p.border)
            .scroll(ScrollSpec::default())
            .child(
                text(rendered.to_owned())
                    .key(format!("{key}-text"))
                    .font(MONO)
                    .color(p.fg)
                    .wrap()
                    .w_full(),
            )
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

    let selected: Option<&KiroPreviewFile> = s
        .preview_kiro_slug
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
            left = left.child(el().size(6.0, 6.0).radius(3.0).fill(p.warning));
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
                .on_press(move |s: &mut State| s.preview_kiro_slug = Some(slug.clone()))
                .child(left)
                .child(
                    text(format!("{:.1} KB", file.bytes as f32 / 1000.0))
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
        Some(file) => col()
            .key("preview-kiro-output")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(12.0)
            .radius(8.0)
            .fill(p.code_bg)
            .border(1.0, p.border)
            .scroll(ScrollSpec::default())
            .child(
                text(file.rendered.clone())
                    .key("preview-kiro-text")
                    .font(MONO)
                    .color(p.fg)
                    .wrap()
                    .w_full(),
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
