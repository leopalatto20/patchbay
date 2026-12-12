use rune::{El, ScrollSpec, col, row, text, text_input};

use crate::state::{DeleteConfirmation, PromptEditorState, State};
use crate::ui::prompts::format_kb;
use crate::ui::widgets::{
    ButtonKind, MONO, NAME, Palette, Tone, button, empty_state, pill, slug_chip,
};

pub(super) fn editor_actions(s: &State, p: &Palette) -> El {
    let mut actions = row().center_y().gap(6.0);
    match s.prompt_editor.state() {
        PromptEditorState::Empty => actions,
        PromptEditorState::Creating { .. } => {
            actions = actions.child(button(
                p,
                "prompt-revert",
                "Cancel",
                ButtonKind::Default,
                true,
                !s.busy(),
                |s: &mut State| s.cancel_or_revert_prompt(),
            ));
            actions.child(button(
                p,
                "prompt-save",
                "Create",
                ButtonKind::Primary,
                true,
                s.can_save_prompt(),
                |s: &mut State| s.save_current_prompt(),
            ))
        }
        PromptEditorState::Editing { delete, .. } => {
            if s.prompt_editor_dirty() {
                actions = actions.child(button(
                    p,
                    "prompt-revert",
                    "Revert",
                    ButtonKind::Default,
                    true,
                    !s.busy(),
                    |s: &mut State| s.cancel_or_revert_prompt(),
                ));
            }

            let confirming = *delete == DeleteConfirmation::Armed;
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

            actions.child(button(
                p,
                "prompt-save",
                "Save",
                ButtonKind::Primary,
                true,
                s.can_save_prompt(),
                |s: &mut State| s.save_current_prompt(),
            ))
        }
        PromptEditorState::Saving { .. } => actions.child(button(
            p,
            "prompt-save",
            "Saving…",
            ButtonKind::Primary,
            true,
            false,
            |_: &mut State| {},
        )),
    }
}

pub(super) fn editor_body(s: &State, p: &Palette) -> El {
    match s.prompt_editor.state() {
        PromptEditorState::Empty => col()
            .key("prompt-editor-empty")
            .w_full()
            .grow(1.0)
            .px(16.0)
            .py(16.0)
            .child(empty_state(
                p,
                "prompt-none-selected",
                "Select or create a module",
            )),
        PromptEditorState::Creating {
            slug_input,
            body_input,
        } => {
            let live_bytes = body_input.text.len();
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
                            text_input(slug_input, MONO)
                                .key("prompt-slug-input")
                                .label("Prompt module slug")
                                .placeholder("module-slug", p.muted_fg)
                                .single_line()
                                .color(p.fg)
                                .w_full()
                                .on_edit(|s: &mut State| s.prompt_editor.slug_input_mut()),
                        ),
                );
            if s.draft_slug_exists() {
                r = r.child(pill(p, "Exists", Tone::Err));
            } else if let Some(slug) = s.draft_slug_candidate() {
                r = r.child(slug_chip(p, format!("prompts/{slug}.md")));
            }
            let meta_row = r.child(pill(p, format_kb(live_bytes), Tone::Neutral));
            render_body_surface(p, meta_row, body_input)
        }
        PromptEditorState::Editing {
            slug, body_input, ..
        } => {
            let Some(card) = s.selected_prompt_card() else {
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
            };
            let live_bytes = body_input.text.len();
            let mut right = row().center_y().gap(6.0);
            if s.prompt_editor_dirty() {
                right = right.child(pill(p, "Unsaved", Tone::Warn));
            }
            right = right.child(pill(p, format_kb(live_bytes), Tone::Neutral));
            let meta_row = row()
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
                        .child(slug_chip(p, format!("prompts/{slug}.md"))),
                )
                .child(right);
            render_body_surface(p, meta_row, body_input)
        }
        PromptEditorState::Saving {
            slug, body_input, ..
        } => {
            let live_bytes = body_input.text.len();
            let title = s
                .selected_prompt_card()
                .map(|c| c.title.clone())
                .unwrap_or_else(|| slug.as_str().to_owned());
            let meta_row = row()
                .key("prompt-saving-meta")
                .w_full()
                .center_y()
                .justify_between()
                .gap(8.0)
                .child(
                    row()
                        .center_y()
                        .gap(6.0)
                        .child(text(title).font(NAME).color(p.fg))
                        .child(slug_chip(p, format!("prompts/{slug}.md"))),
                )
                .child(
                    row()
                        .center_y()
                        .gap(6.0)
                        .child(pill(p, "Saving…", Tone::Info))
                        .child(pill(p, format_kb(live_bytes), Tone::Neutral)),
                );
            render_body_surface(p, meta_row, body_input)
        }
    }
}

fn render_body_surface(p: &Palette, meta_row: El, body_input: &rune::TextEdit) -> El {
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
            text_input(body_input, MONO)
                .key("prompt-body-input")
                .label("Prompt markdown")
                .placeholder("# Module Title\n", p.muted_fg)
                .return_inserts_newline(true)
                .color(p.fg)
                .w_full()
                .min_h(260.0)
                .on_edit(|s: &mut State| s.prompt_editor.body_input_mut()),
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
