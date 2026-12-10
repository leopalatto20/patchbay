use rune::{El, ScrollSpec, col, row, text, text_input};

use crate::state::State;
use crate::ui::prompts::format_kb;
use crate::ui::widgets::{ButtonKind, MONO, NAME, Palette, Tone, button, empty_state, pill, slug_chip};

pub(super) fn editor_actions(s: &State, p: &Palette) -> El {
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

pub(super) fn editor_body(s: &State, p: &Palette) -> El {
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
        r.child(pill(p, format_kb(live_bytes), Tone::Neutral))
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
        right = right.child(pill(p, format_kb(live_bytes), Tone::Neutral));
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
