//! System Prompts view: GEMINI.md budget meter and ordered prompt module cards.

use patchbay_core::AgentId;
use rune::{El, col, el, row, text};

use super::widgets::{
    MONO, MONO_SMALL, NAME, Palette, Tone, agent_toggle, empty_state, pill, slug_chip,
};
use super::{content_area, header, header_area, sync_cta};
use crate::snapshot::{PromptCard, agent_index};
use crate::state::{ResourceToggle, State};

pub fn view(s: &State, p: &Palette) -> El {
    let head = header_area(p).child(header(p, "System Prompts", row().child(sync_cta(s, p))));

    let mut content = content_area().child(budget_meter(s, p));
    let mut list = col().key("prompt-list").w_full().gap(6.0);
    if s.snapshot.prompts.is_empty() {
        list = list.child(empty_state(p, "prompts-empty", "No prompt modules"));
    }
    for prompt in &s.snapshot.prompts {
        list = list.child(prompt_card(s, p, prompt));
    }
    content = content.child(list);

    col()
        .key("prompts-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(content)
}

fn budget_meter(s: &State, p: &Palette) -> El {
    let snap = &s.snapshot;
    let cap = snap.gemini_cap.max(1);
    let frac = (snap.gemini_bytes as f32 / cap as f32).clamp(0.0, 1.0);
    let over = snap.gemini_bytes > cap;
    let label = format!(
        "{:.1} / {} KB",
        snap.gemini_bytes as f32 / 1000.0,
        cap / 1000
    );
    col()
        .key("gemini-budget")
        .role("meter")
        .label(format!("GEMINI.md {label}"))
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
                .justify_between()
                .child(text("GEMINI.md").font(MONO).color(p.fg))
                .child(
                    text(label)
                        .key("gemini-budget-label")
                        .font(MONO)
                        .color(if over { p.destructive } else { p.fg }),
                ),
        )
        .child(
            row().w_full().h(6.0).radius(3.0).fill(p.secondary).child(
                el().w_frac(frac).h(6.0).radius(3.0).fill(if over {
                    p.destructive
                } else {
                    p.primary
                }),
            ),
        )
}

fn prompt_card(s: &State, p: &Palette, prompt: &PromptCard) -> El {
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

    row()
        .key(format!("prompt-{}", prompt.slug))
        .w_full()
        .center_y()
        .justify_between()
        .gap(12.0)
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .gap(6.0)
                .flex_wrap()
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
                .child(text(prompt.title.clone()).font(NAME).color(p.fg))
                .child(slug_chip(p, format!("{}.md", prompt.slug)))
                .child(pill(
                    p,
                    format!("{:.1} KB", prompt.bytes as f32 / 1000.0),
                    Tone::Neutral,
                )),
        )
        .child(toggles)
}
