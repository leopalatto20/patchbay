//! Palette and reusable UI controls.

use patchbay_core::AgentId;
use rune::{Color, El, ScrollSpec, TextStyle, col, el, row, text};

use crate::state::{State, ToggleDisplayState};

fn hex(s: &str) -> Color {
    rune::color::hex(s).unwrap_or(Color::BLACK)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub card: Color,
    pub secondary: Color,
    pub muted: Color,
    pub fg: Color,
    pub muted_fg: Color,
    pub border: Color,
    pub primary: Color,
    pub primary_fg: Color,
    pub accent_surface: Color,
    pub success: Color,
    pub warning: Color,
    pub destructive: Color,
    pub code_bg: Color,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let primary = hex("#5b8cff");
        let success = hex("#38b778");
        let warning = hex("#e0a038");
        let destructive = hex("#e25b5b");
        if dark {
            Self {
                bg: hex("#0f1115"),
                card: hex("#161920"),
                secondary: hex("#1d212b"),
                muted: hex("#232834"),
                fg: hex("#eceef2"),
                muted_fg: hex("#8e97a8"),
                border: hex("#282e3b"),
                primary,
                primary_fg: Color::WHITE,
                accent_surface: primary.alpha(0.14),
                success,
                warning,
                destructive,
                code_bg: hex("#11141a"),
            }
        } else {
            Self {
                bg: hex("#f6f7f9"),
                card: hex("#ffffff"),
                secondary: hex("#f0f2f5"),
                muted: hex("#e6e9ee"),
                fg: hex("#1b1f27"),
                muted_fg: hex("#6b7385"),
                border: hex("#dde1e8"),
                primary,
                primary_fg: Color::WHITE,
                accent_surface: primary.alpha(0.12),
                success,
                warning,
                destructive,
                code_bg: hex("#f3f4f7"),
            }
        }
    }

    pub fn agent(&self, agent: AgentId) -> Color {
        match agent {
            AgentId::Antigravity => hex("#7c8cff"),
            AgentId::OpenCode => hex("#38b778"),
            AgentId::Kiro => hex("#d982f0"),
        }
    }
}

pub const BODY: TextStyle = TextStyle::new(12.5, 400.0);
pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
pub const TINY: TextStyle = TextStyle::new(10.5, 500.0);
pub const NAME: TextStyle = TextStyle::new(13.0, 600.0);
pub const TITLE: TextStyle = TextStyle::new(16.0, 650.0);
pub const SECTION: TextStyle = TextStyle::new(11.0, 600.0);
pub const MONO: TextStyle = TextStyle::new(11.0, 400.0).mono();
pub const MONO_SMALL: TextStyle = TextStyle::new(10.5, 500.0).mono();
pub const MONO_TAG: TextStyle = TextStyle::new(9.5, 700.0).mono();

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Warn,
    Err,
    Info,
    Ok,
}

fn tone_colors(p: &Palette, tone: Tone) -> (Color, Color, Color) {
    // (fill, text, border)
    match tone {
        Tone::Neutral => (p.secondary, p.muted_fg, p.border),
        Tone::Warn => (p.warning.alpha(0.14), p.warning, p.warning.alpha(0.35)),
        Tone::Err => (
            p.destructive.alpha(0.14),
            p.destructive,
            p.destructive.alpha(0.35),
        ),
        Tone::Info => (p.accent_surface, p.primary, p.primary.alpha(0.35)),
        Tone::Ok => (p.success.alpha(0.14), p.success, p.success.alpha(0.35)),
    }
}

/// Rounded status pill.
pub fn pill(p: &Palette, label: impl Into<String>, tone: Tone) -> El {
    let (fill, fg, border) = tone_colors(p, tone);
    row()
        .px(6.0)
        .py(1.0)
        .radius(999.0)
        .fill(fill)
        .border(1.0, border)
        .child(text(label.into()).font(TINY).color(fg).single_line())
}

/// Count badge used in the sidebar and section headers.
pub fn badge(p: &Palette, key: impl Into<String>, count: usize, tone: Tone) -> El {
    let (fill, fg, border) = tone_colors(p, tone);
    row()
        .key(key.into())
        .label(count.to_string())
        .px(6.0)
        .py(1.0)
        .radius(999.0)
        .fill(fill)
        .border(1.0, border)
        .child(text(count.to_string()).font(TINY).color(fg))
}

/// Monospace slug chip.
pub fn slug_chip(p: &Palette, label: impl Into<String>) -> El {
    row().px(5.0).py(1.0).radius(4.0).fill(p.secondary).child(
        text(label.into())
            .font(MONO_SMALL)
            .color(p.muted_fg)
            .single_line(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Default,
    Primary,
    Soft,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonSize {
    Regular,
    Small,
}

/// Text button builder. Defaults to `ButtonKind::Default`, regular size, and enabled.
/// Disabled buttons render dimmed and carry no handler.
pub struct Button {
    key: String,
    label: String,
    kind: ButtonKind,
    size: ButtonSize,
    enabled: bool,
}

impl Button {
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind: ButtonKind::Default,
            size: ButtonSize::Regular,
            enabled: true,
        }
    }

    pub fn primary(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label).kind(ButtonKind::Primary)
    }

    pub fn soft(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label).kind(ButtonKind::Soft)
    }

    pub fn danger(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self::new(key, label).kind(ButtonKind::Danger)
    }

    pub fn kind(mut self, kind: ButtonKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn small(mut self) -> Self {
        self.size = ButtonSize::Small;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn build(self, p: &Palette, on_press: impl Fn(&mut State) + 'static) -> El {
        let small = self.size == ButtonSize::Small;
        let (fill, fg, border, hover) = match self.kind {
            ButtonKind::Default => (p.secondary, p.fg, p.border, p.muted),
            ButtonKind::Primary => (p.primary, p.primary_fg, p.primary, p.primary.alpha(0.9)),
            ButtonKind::Soft => (
                p.accent_surface,
                p.fg,
                p.primary.alpha(0.4),
                p.primary.alpha(0.24),
            ),
            ButtonKind::Danger => (
                p.destructive.alpha(0.14),
                p.destructive,
                p.destructive.alpha(0.4),
                p.destructive.alpha(0.24),
            ),
        };
        let mut b = row()
            .key(self.key)
            .role("button")
            .label(self.label.clone())
            .center()
            .px(if small { 8.0 } else { 10.0 })
            .h(if small { 22.0 } else { 26.0 })
            .radius(if small { 5.0 } else { 6.0 })
            .fill(fill)
            .border(1.0, border)
            .child(
                text(self.label)
                    .font(if small { SMALL } else { LABEL })
                    .color(fg)
                    .single_line(),
            );
        if self.enabled {
            b = b.focusable(true).hover(hover).on_press(on_press);
        } else {
            b = b.disabled(true).opacity(0.45);
        }
        b
    }
}

/// Per-agent toggle pill (`AG` / `OC` / `Kiro`) with an optional dirty pip.
pub fn agent_toggle(
    p: &Palette,
    key: impl Into<String>,
    agent: AgentId,
    state: ToggleDisplayState,
    a11y_label: impl Into<String>,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let on = state.is_on();
    let dirty = state.is_dirty();
    let dot = el()
        .size(6.0, 6.0)
        .radius(3.0)
        .fill(if on { p.agent(agent) } else { p.muted });
    let mut t = row()
        .key(key.into())
        .role("button")
        .label(a11y_label.into())
        .checked(on)
        .focusable(true)
        .center_y()
        .gap(5.0)
        .px(7.0)
        .h(24.0)
        .radius(6.0)
        .fill(if on { p.accent_surface } else { p.bg })
        .border(1.0, if on { p.primary.alpha(0.5) } else { p.border })
        .hover(if on {
            p.primary.alpha(0.22)
        } else {
            p.secondary
        })
        .on_press(on_press)
        .child(dot)
        .child(
            text(crate::snapshot::agent_short(agent))
                .font(SMALL)
                .color(if on { p.fg } else { p.muted_fg }),
        );
    if dirty {
        t = t.child(
            el().absolute(-2.0, -2.0)
                .size(5.0, 5.0)
                .radius(2.5)
                .fill(p.warning),
        );
    }
    t
}

/// Two-column label/value line used in detail drawers.
pub fn detail_line(p: &Palette, label: &str, value: impl Into<String>) -> El {
    row()
        .gap(10.0)
        .w_full()
        .child(text(label.to_owned()).font(SMALL).color(p.muted_fg).w(92.0))
        .child(
            text(value.into())
                .font(MONO)
                .color(p.fg)
                .wrap()
                .grow(1.0)
                .shrink(),
        )
}

/// Monospace code/preview block.
pub fn code_block(p: &Palette, body: impl Into<String>) -> El {
    el().w_full()
        .padding(8.0)
        .radius(6.0)
        .fill(p.code_bg)
        .border(1.0, p.border)
        .child(
            text(body.into())
                .font(MONO)
                .color(p.muted_fg)
                .wrap()
                .w_full(),
        )
}

/// Small circular status/agent indicator dot.
pub fn dot(size: f32, color: Color) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

/// Compact pill identifying an agent with its colored dot.
pub fn agent_pill(p: &Palette, agent: AgentId) -> El {
    row()
        .center_y()
        .gap(5.0)
        .px(6.0)
        .py(1.0)
        .radius(999.0)
        .fill(p.secondary)
        .border(1.0, p.border)
        .child(dot(6.0, p.agent(agent)))
        .child(
            text(agent.display_name())
                .font(TINY)
                .color(p.muted_fg)
                .single_line(),
        )
}

/// Segmented tab item used inside a `role("tablist")` container.
pub fn segment_tab(
    p: &Palette,
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let label = label.into();
    row()
        .key(key.into())
        .role("tab")
        .label(label.clone())
        .checked(active)
        .focusable(true)
        .px(10.0)
        .h(22.0)
        .center()
        .radius(4.0)
        .fill(if active {
            p.secondary
        } else {
            Color::TRANSPARENT
        })
        .on_press(on_press)
        .child(
            text(label)
                .font(SMALL)
                .color(if active { p.fg } else { p.muted_fg }),
        )
}

/// Scrollable monospace preview surface that grows to fill remaining vertical space.
pub fn scrollable_code_block(
    p: &Palette,
    box_key: impl Into<String>,
    text_key: impl Into<String>,
    body: impl Into<String>,
) -> El {
    col()
        .key(box_key.into())
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .radius(8.0)
        .fill(p.code_bg)
        .border(1.0, p.border)
        .scroll(ScrollSpec::default())
        .child(
            text(body.into())
                .key(text_key.into())
                .font(MONO)
                .color(p.fg)
                .wrap()
                .w_full(),
        )
}

/// Empty-state card with a single bold line.
pub fn empty_state(p: &Palette, key: &str, title: &str) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .py(24.0)
        .justify_center()
        .radius(8.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(text(title.to_owned()).font(NAME).color(p.fg))
}
