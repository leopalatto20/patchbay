//! System Prompts workbench: ordered module stack on the left, Editor / Live Preview on the right.

mod editor;
mod preview;

use patchbay_core::AgentId;
use rune::{El, ScrollSpec, col, row, text};

use crate::snapshot::{PromptCard, agent_index};
use crate::state::{PromptPane, ResourceToggle, State};
use crate::ui::widgets::{
    ButtonKind, MONO_SMALL, NAME, Palette, SMALL, Tone, agent_toggle, button, dot, empty_state,
    pill, segment_tab, slug_chip,
};
use crate::ui::{header, header_area, sync_cta};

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

pub(super) fn format_kb(bytes: usize) -> String {
    format!("{:.1} KB", bytes as f32 / 1000.0)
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
        .child(text(format_kb(prompt.bytes)).font(MONO_SMALL).color(p.muted_fg));
    if dirty_edit {
        meta = meta.child(dot(6.0, p.warning));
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
        .child(segment_tab(
            p,
            "prompt-tab-editor",
            "Editor",
            s.prompt_pane == PromptPane::Editor,
            |s: &mut State| s.prompt_pane = PromptPane::Editor,
        ))
        .child(segment_tab(
            p,
            "prompt-tab-preview",
            "Preview",
            s.prompt_pane == PromptPane::Preview,
            |s: &mut State| s.prompt_pane = PromptPane::Preview,
        ));

    let top_actions = match s.prompt_pane {
        PromptPane::Editor => editor::editor_actions(s, p),
        PromptPane::Preview => preview::preview_agent_tabs(s, p, ag_rendered.len()),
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
        PromptPane::Editor => editor::editor_body(s, p),
        PromptPane::Preview => preview::preview_body(s, p, ag_rendered, cap),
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
