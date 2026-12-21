//! Tokyo Night for egui, using the same palette file as the TUI.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use ratatui::style::Color;

// Same file as the TUI palette, so both front ends share one set of colors.
#[allow(clippy::duplicate_mod)]
#[path = "../tui/theme.rs"]
mod palette;

fn c(color: Color) -> Color32 {
    match color {
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        _ => Color32::PLACEHOLDER,
    }
}

pub fn bg() -> Color32 {
    c(palette::BG)
}
pub fn fg() -> Color32 {
    c(palette::FG)
}
pub fn blue() -> Color32 {
    c(palette::BLUE)
}
pub fn purple() -> Color32 {
    c(palette::PURPLE)
}
pub fn green() -> Color32 {
    c(palette::GREEN)
}
pub fn red() -> Color32 {
    c(palette::RED)
}
pub fn muted() -> Color32 {
    c(palette::MUTED)
}
pub fn yellow() -> Color32 {
    c(palette::YELLOW)
}
pub fn highlight() -> Color32 {
    c(palette::HIGHLIGHT)
}

pub fn apply(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    v.override_text_color = Some(fg());
    v.panel_fill = bg();
    v.window_fill = bg();
    v.extreme_bg_color = Color32::from_rgb(0x16, 0x16, 0x1e);
    v.faint_bg_color = highlight();
    v.hyperlink_color = blue();
    v.selection.bg_fill = c(Color::Rgb(0x33, 0x46, 0x7c));
    v.selection.stroke = Stroke::new(1.0_f32, blue());
    let radius = CornerRadius::same(6);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, highlight());
    v.widgets.inactive.bg_fill = highlight();
    v.widgets.inactive.weak_bg_fill = highlight();
    v.widgets.hovered.bg_fill = c(Color::Rgb(0x3b, 0x42, 0x61));
    v.widgets.hovered.weak_bg_fill = c(Color::Rgb(0x3b, 0x42, 0x61));
    v.widgets.active.bg_fill = c(Color::Rgb(0x41, 0x48, 0x68));
    v.widgets.active.weak_bg_fill = c(Color::Rgb(0x41, 0x48, 0x68));
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
    });
}
