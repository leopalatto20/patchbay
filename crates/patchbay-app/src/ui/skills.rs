//! Skills view: canonical and unmanaged skill cards with search and filters.

use patchbay_core::AgentId;
use rune::{El, col, el, row, text, text_input};

use super::widgets::{
    BODY, ButtonKind, MONO, NAME, Palette, SECTION, SMALL, Tone, agent_toggle, badge, button,
    code_block, detail_line, empty_state, pill, slug_chip,
};
use super::{content_area, header, header_area, sync_cta};
use crate::snapshot::{SkillCard, UnmanagedCard, UnmanagedResolution, agent_index, agent_short};
use crate::state::{State, StatusFilter};
use crate::worker::Command;

pub fn view(s: &State, p: &Palette) -> El {
    let actions = row()
        .child(button(
            p,
            "rescan",
            "Rescan",
            ButtonKind::Default,
            false,
            !s.busy(),
            |s: &mut State| {
                s.send(Command::Rescan);
            },
        ))
        .child(sync_cta(s, p));

    let head = header_area(p)
        .child(header(p, "Skills", actions))
        .child(toolbar(s, p));

    let mut content = content_area();
    if s.status_filter.shows_canonical() {
        content = content.child(canonical_section(s, p));
    }
    if s.status_filter.shows_unmanaged() {
        content = content.child(unmanaged_section(s, p));
    }

    col()
        .key("skills-view")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(content)
}

fn toolbar(s: &State, p: &Palette) -> El {
    let search = row()
        .key("skills-search-box")
        .grow(1.0)
        .shrink()
        .min_w(150.0)
        .h(26.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            text_input(&s.search, BODY)
                .key("skills-search")
                .label("Search skills")
                .placeholder("Search…", p.muted_fg)
                .single_line()
                .color(p.fg)
                .w_full()
                .on_edit(|s: &mut State| &mut s.search),
        );

    let mut agent_filters = row()
        .key("agent-filters")
        .role("group")
        .label("Filter by agent")
        .gap(4.0);
    for agent in AgentId::ALL {
        let on = s.agent_filter == Some(agent);
        agent_filters = agent_filters.child(agent_toggle(
            p,
            format!("filter-agent-{}", agent.as_str()),
            agent,
            on,
            false,
            format!("Filter {}", agent.display_name()),
            move |s: &mut State| {
                s.agent_filter = if s.agent_filter == Some(agent) {
                    None
                } else {
                    Some(agent)
                };
            },
        ));
    }

    let mut segmented = row()
        .key("status-filters")
        .role("tablist")
        .label("Filter by status")
        .gap(2.0)
        .padding(2.0)
        .radius(6.0)
        .fill(p.card)
        .border(1.0, p.border);
    for filter in StatusFilter::ALL {
        let active = s.status_filter == filter;
        segmented = segmented.child(
            row()
                .key(format!("filter-status-{}", filter.key()))
                .role("tab")
                .label(filter.label())
                .checked(active)
                .focusable(true)
                .px(8.0)
                .h(20.0)
                .center()
                .radius(4.0)
                .fill(if active {
                    p.secondary
                } else {
                    rune::Color::TRANSPARENT
                })
                .on_press(move |s: &mut State| s.status_filter = filter)
                .child(text(filter.label()).font(SMALL).color(if active {
                    p.fg
                } else {
                    p.muted_fg
                })),
        );
    }

    row()
        .key("skills-toolbar")
        .w_full()
        .center_y()
        .gap(8.0)
        .child(search)
        .child(agent_filters)
        .child(segmented)
}

fn section_header(p: &Palette, key: &str, title: &str, count: usize, action: El) -> El {
    row()
        .w_full()
        .center_y()
        .justify_between()
        .pb(6.0)
        .child(
            row()
                .center_y()
                .gap(6.0)
                .child(text(title.to_uppercase()).font(SECTION).color(p.muted_fg))
                .child(badge(p, format!("{key}-count"), count, Tone::Neutral)),
        )
        .child(action)
}

fn canonical_section(s: &State, p: &Palette) -> El {
    let cards = s.visible_canonical();
    let mut list = col().key("canonical-list").w_full().gap(6.0);
    if cards.is_empty() {
        list = list.child(empty_state(p, "canonical-empty", "No matching skills"));
    }
    for card in &cards {
        list = list.child(canonical_card(s, p, card));
    }
    col()
        .key("canonical-section")
        .w_full()
        .child(section_header(
            p,
            "canonical",
            "Canonical",
            cards.len(),
            el(),
        ))
        .child(list)
}

fn canonical_card(s: &State, p: &Palette, skill: &SkillCard) -> El {
    let expanded = s.skill_expansion.is_canonical_expanded(&skill.slug);
    let slug = skill.slug.clone();

    let mut title = row()
        .center_y()
        .gap(6.0)
        .flex_wrap()
        .child(text(skill.name.clone()).font(NAME).color(p.fg))
        .child(slug_chip(p, skill.slug.as_str()));
    if !skill.supporting_files.is_empty() {
        let n = skill.supporting_files.len();
        title = title.child(pill(
            p,
            format!("+{n} file{}", if n == 1 { "" } else { "s" }),
            Tone::Neutral,
        ));
    }

    let mut toggles = row().gap(4.0).pt(1.0);
    for agent in AgentId::ALL {
        let display = s.skill_toggle_display(skill, agent);
        let slug = slug.clone();
        toggles = toggles.child(agent_toggle(
            p,
            format!("skill-toggle-{}-{}", skill.slug, agent.as_str()),
            agent,
            display.is_on(),
            display.is_dirty(),
            format!("{} for {}", skill.name, agent.display_name()),
            move |s: &mut State| s.toggle_skill(&slug, agent),
        ));
    }

    let toggle_slug = skill.slug.clone();
    let main = row()
        .key(format!("skill-card-{}", skill.slug))
        .role("button")
        .label(skill.name.clone())
        .expanded(expanded)
        .focusable(true)
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .justify_between()
        .on_press(move |s: &mut State| s.skill_expansion.toggle_canonical(toggle_slug.clone()))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(title)
                .child(
                    text(skill.description.clone())
                        .font(BODY)
                        .color(p.muted_fg)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(toggles);

    let mut card = col()
        .key(format!("skill-{}", skill.slug))
        .w_full()
        .radius(8.0)
        .fill(p.card)
        .border(
            1.0,
            if expanded {
                p.primary.alpha(0.45)
            } else {
                p.border
            },
        )
        .child(main);

    if expanded {
        let supporting = if skill.supporting_files.is_empty() {
            "None (SKILL.md only)".to_owned()
        } else {
            skill.supporting_files.join(", ")
        };
        let targets = AgentId::ALL
            .iter()
            .map(|&a| {
                format!(
                    "{}: {}",
                    agent_short(a),
                    skill.targets[agent_index(a)].label()
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
        card = card.child(
            col()
                .key(format!("skill-detail-{}", skill.slug))
                .w_full()
                .gap(8.0)
                .px(12.0)
                .py(10.0)
                .fill(p.bg.mix(p.card, 0.45))
                .border(1.0, p.border)
                .child(detail_line(p, "Canonical dir", skill.canonical_dir.clone()))
                .child(detail_line(p, "Supporting", supporting))
                .child(
                    detail_line(p, "Target state", targets)
                        .key(format!("skill-targets-{}", skill.slug)),
                )
                .child(code_block(p, skill.preview.clone())),
        );
    }
    card
}

fn unmanaged_section(s: &State, p: &Palette) -> El {
    let cards = s.visible_unmanaged();
    let importable = s.snapshot.one_click_imports();
    let action = if importable > 0 {
        button(
            p,
            "import-all",
            format!("Import ({importable})"),
            ButtonKind::Soft,
            true,
            !s.busy(),
            |s: &mut State| {
                if !s.busy() {
                    s.send(Command::ImportAllSafe);
                }
            },
        )
    } else {
        el()
    };
    let mut list = col().key("unmanaged-list").w_full().gap(6.0);
    if cards.is_empty() {
        list = list.child(empty_state(p, "unmanaged-empty", "No unmanaged skills"));
    }
    for card in &cards {
        list = list.child(unmanaged_card(s, p, card));
    }
    col()
        .key("unmanaged-section")
        .w_full()
        .child(section_header(
            p,
            "unmanaged",
            "Unmanaged",
            cards.len(),
            action,
        ))
        .child(list)
}

fn unmanaged_card(s: &State, p: &Palette, u: &UnmanagedCard) -> El {
    let expanded = s.skill_expansion.is_unmanaged_expanded(&u.slug);

    let mut title = row()
        .center_y()
        .gap(6.0)
        .flex_wrap()
        .child(text(u.name.clone()).font(NAME).color(p.fg))
        .child(slug_chip(p, u.slug.as_str()))
        .child(pill(p, u.source_label.clone(), Tone::Info));
    if u.is_diverged() {
        title = title.child(pill(p, "Diverged", Tone::Warn));
    }
    if !u.is_importable() {
        title = title.child(pill(p, "Not importable", Tone::Err));
    }

    let desc = match (&u.description, u.diagnostics.first()) {
        (Some(d), _) => text(d.clone()).font(BODY).color(p.muted_fg).wrap().w_full(),
        (None, Some(diag)) => text(diag.clone())
            .font(BODY)
            .color(p.destructive)
            .wrap()
            .w_full(),
        (None, None) => el(),
    };

    let action = match &u.resolution {
        UnmanagedResolution::DivergedChoice { .. } => {
            let slug = u.slug.clone();
            button(
                p,
                format!("choose-copy-{}", u.slug),
                "Choose copy",
                ButtonKind::Default,
                true,
                true,
                move |s: &mut State| s.skill_expansion.expand_unmanaged(slug.clone()),
            )
        }
        UnmanagedResolution::OneClick => {
            let slug = u.slug.clone();
            button(
                p,
                format!("import-{}", u.slug),
                "Import",
                ButtonKind::Soft,
                true,
                !s.busy(),
                move |s: &mut State| s.import_skill(slug.clone()),
            )
        }
        UnmanagedResolution::NotImportable | UnmanagedResolution::DivergedNotImportable => {
            let slug = u.slug.clone();
            button(
                p,
                format!("import-{}", u.slug),
                "Import",
                ButtonKind::Soft,
                true,
                false,
                move |s: &mut State| s.import_skill(slug.clone()),
            )
        }
    };

    let toggle_slug = u.slug.clone();
    let main = row()
        .key(format!("unmanaged-card-{}", u.slug))
        .role("button")
        .label(u.name.clone())
        .expanded(expanded)
        .focusable(true)
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .justify_between()
        .on_press(move |s: &mut State| s.skill_expansion.toggle_unmanaged(toggle_slug.clone()))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(title)
                .child(desc),
        )
        .child(action);

    let mut card = col()
        .key(format!("unmanaged-{}", u.slug))
        .w_full()
        .radius(8.0)
        .fill(p.card)
        .border(
            1.0,
            if expanded {
                p.primary.alpha(0.45)
            } else {
                p.border.mix(p.muted_fg, 0.25)
            },
        )
        .child(main);

    if expanded {
        let observed = if u.observed.is_empty() {
            "—".to_owned()
        } else {
            u.observed
                .iter()
                .map(|a| a.display_name())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut detail = col()
            .key(format!("unmanaged-detail-{}", u.slug))
            .w_full()
            .gap(8.0)
            .px(12.0)
            .py(10.0)
            .fill(p.bg.mix(p.card, 0.45))
            .border(1.0, p.border)
            .child(detail_line(p, "Discovered at", u.path.clone()))
            .child(detail_line(p, "Observed by", observed))
            .child(detail_line(p, "Link kind", u.link_kind.clone()));
        if !u.diagnostics.is_empty() {
            detail = detail.child(detail_line(p, "Issues", u.diagnostics.join(", ")));
        }
        if let UnmanagedResolution::DivergedChoice { candidates } = &u.resolution {
            let mut choices = col().key(format!("candidates-{}", u.slug)).gap(5.0);
            for (i, c) in candidates.iter().enumerate() {
                let slug = u.slug.clone();
                let entry_path = c.entry_path.clone();
                choices = choices.child(
                    row()
                        .w_full()
                        .center_y()
                        .justify_between()
                        .gap(8.0)
                        .px(8.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(p.card)
                        .border(1.0, p.border)
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    row()
                                        .center_y()
                                        .gap(6.0)
                                        .child(text(c.source_label.clone()).font(NAME).color(p.fg))
                                        .child(slug_chip(p, c.hash.clone())),
                                )
                                .child(
                                    text(c.path.clone()).font(MONO).color(p.muted_fg).truncate(),
                                ),
                        )
                        .child(button(
                            p,
                            format!("import-candidate-{}-{i}", u.slug),
                            "Import this",
                            ButtonKind::Soft,
                            true,
                            !s.busy(),
                            move |s: &mut State| {
                                s.import_candidate(slug.clone(), entry_path.clone());
                            },
                        )),
                );
            }
            detail = detail.child(choices);
        } else if let Some(preview) = &u.preview {
            detail = detail.child(code_block(p, preview.clone()));
        }
        card = card.child(detail);
    }
    card
}
