//! Light and dark colours, and keeping the component theme in step with them.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Palette {
    pub window: u32,
    pub card: u32,
    pub bar: u32,
    pub panel: u32,
    pub sunken: u32,
    pub border: u32,
    pub control: u32,
    pub strong: u32,
    pub text: u32,
    pub dim: u32,
    /// Filled controls (white text on top).
    pub accent: u32,
    pub accent_text: u32,
    pub accent_soft: u32,
    pub trial: u32,
    pub trial_text: u32,
    pub trial_soft: u32,
    pub trial_border: u32,
    pub layer: u32,
    pub layer_soft: u32,
    pub layer_border: u32,
    pub danger: u32,
    pub ok: u32,
}

const LIGHT: Palette = Palette {
    window: 0xffffff,
    card: 0xffffff,
    bar: 0xf1f1f4,
    panel: 0xfbfbfd,
    sunken: 0xf6f6f8,
    border: 0xe4e4e8,
    control: 0xc8c8cc,
    strong: 0x8e8e93,
    text: 0x1d1d1f,
    dim: 0x6b6b70,
    accent: 0x0066db,
    accent_text: 0x0066db,
    accent_soft: 0xe6f0ff,
    trial: 0xc35f00,
    trial_text: 0x9a4b00,
    trial_soft: 0xfff4e5,
    trial_border: 0xe8b980,
    layer: 0x5b3fc4,
    layer_soft: 0xf0ecfd,
    layer_border: 0xd6cdf5,
    danger: 0xc62828,
    ok: 0x1e7a34,
};

const DARK: Palette = Palette {
    window: 0x1c1c1e,
    card: 0x242428,
    bar: 0x26262a,
    panel: 0x212124,
    sunken: 0x18181a,
    border: 0x3a3a3f,
    control: 0x55555c,
    strong: 0x7c7c84,
    text: 0xf2f2f5,
    dim: 0xa6a6ae,
    accent: 0x1f6fdb,
    accent_text: 0x7db4ff,
    accent_soft: 0x1b3354,
    trial: 0xff9f2e,
    trial_text: 0xffb45c,
    trial_soft: 0x3d2a12,
    trial_border: 0x6b4a1e,
    layer: 0xc3b2ff,
    layer_soft: 0x2e2650,
    layer_border: 0x51458a,
    danger: 0xff8a80,
    ok: 0x7bd88f,
};

static DARK_NOW: AtomicBool = AtomicBool::new(false);

pub fn pal() -> &'static Palette {
    if DARK_NOW.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn col(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Follows the system appearance: called at startup and whenever the window's appearance changes.
pub fn apply_theme(window: &mut Window, cx: &mut App) {
    let mode = ThemeMode::from(window.appearance());
    DARK_NOW.store(mode.is_dark(), Ordering::Relaxed);
    // Switching the mode reloads the theme file, so the colours are edited afterwards.
    Theme::change(mode, Some(window), cx);
    let p = pal();
    let white = col(0xffffff);
    let hover = |hex: u32| col(hex).blend(white.opacity(0.10));
    let active = |hex: u32| col(hex).blend(col(0x000000).opacity(0.14));
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.primary = col(p.accent);
        c.primary_hover = hover(p.accent);
        c.primary_active = active(p.accent);
        c.primary_foreground = white;
        c.button_primary = col(p.accent);
        c.button_primary_hover = hover(p.accent);
        c.button_primary_active = active(p.accent);
        c.button_primary_foreground = white;
        c.slider_bar = col(p.accent);
        c.ring = col(p.accent);
        c.switch = col(p.strong);
        c.slider_thumb = white;
        c.switch_thumb = white;
        c.background = col(p.window);
        c.foreground = col(p.text);
        c.border = col(p.border);
        c.input = col(p.control);
        c.popover = col(p.card);
        c.popover_foreground = col(p.text);
        c.muted_foreground = col(p.dim);
    });
}
