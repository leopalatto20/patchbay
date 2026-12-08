#![forbid(unsafe_code)]

use patchbay_adapters::{AgentDiscovery, builtin_adapters};
use patchbay_core::PathContext;
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, col, el, row, text};

struct State {
    discoveries: Vec<AgentDiscovery>,
    selected: usize,
}

impl State {
    fn load() -> Self {
        let discoveries = PathContext::system_default()
            .map(|ctx| {
                builtin_adapters()
                    .into_iter()
                    .map(|adapter| adapter.discover(&ctx))
                    .collect()
            })
            .unwrap_or_default();

        Self {
            discoveries,
            selected: 0,
        }
    }
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);

    let header = col()
        .gap(4.0)
        .child(text("PatchBay").font(type_::TITLE).color(t.text))
        .child(
            text("Skills & Global System Prompts — Antigravity, OpenCode, Kiro")
                .font(type_::BODY)
                .color(t.text_secondary),
        );

    let mut agent_list = col().gap(8.0);
    for (idx, d) in s.discoveries.iter().enumerate() {
        let is_selected = idx == s.selected;
        let status = if d.installed {
            format!("{} skills", d.discovered_skills.len())
        } else {
            "not found".to_string()
        };

        let item = row()
            .key(format!("agent-{idx}"))
            .role("button")
            .label(d.agent.display_name())
            .focusable(true)
            .w_full()
            .px(12.0)
            .py(10.0)
            .radius(8.0)
            .gap(12.0)
            .justify_between()
            .fill(if is_selected {
                tok::accent(0, true)
            } else {
                t.card
            })
            .on_press(move |s: &mut State| s.selected = idx)
            .child(
                text(d.agent.display_name())
                    .font(type_::BODY)
                    .color(t.text),
            )
            .child(text(status).font(type_::BODY).color(t.text_secondary));

        agent_list = agent_list.child(item);
    }

    let detail = if let Some(d) = s.discoveries.get(s.selected) {
        col()
            .gap(6.0)
            .padding(14.0)
            .radius(8.0)
            .fill(t.card)
            .child(
                text(format!("{} — {}", d.agent.display_name(), d.config_root.display()))
                    .font(type_::BODY)
                    .color(t.text),
            )
            .child(
                text(format!("Skills dir: {}", d.skills_dir.display()))
                    .font(type_::BODY)
                    .color(t.text_secondary),
            )
    } else {
        el()
    };

    col()
        .w_full()
        .h_full()
        .padding(24.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header)
        .child(agent_list)
        .child(detail)
}

fn main() {
    rune::run(AppSpec::new("PatchBay", (720.0, 480.0), State::load, view));
}

#[cfg(test)]
mod tests {
    use super::*;
    use patchbay_core::AgentId;
    use rune::{Env, Runtime};

    fn fixture_state() -> State {
        let ctx = PathContext::from_home("/tmp/patchbay-headless-fixture");
        let discoveries = builtin_adapters()
            .into_iter()
            .map(|a| a.discover(&ctx))
            .collect();
        State {
            discoveries,
            selected: 0,
        }
    }

    #[test]
    fn headless_selection_switches_agent() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(fixture_state(), view, (720.0, 480.0), env);
        rt.frame(0.0);
        assert_eq!(rt.state.discoveries[rt.state.selected].agent, AgentId::Antigravity);

        let (x, y) = rt.find("agent-1").expect("second agent row should exist");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.selected, 1);
        assert_eq!(rt.state.discoveries[rt.state.selected].agent, AgentId::OpenCode);
    }
}
