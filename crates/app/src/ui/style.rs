//! Turns a theme into colours and text sizes.

use super::fonts;
use ds_core::theme::{Color, Theme};
use egui::{
    Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals, vec2,
};
use std::sync::Arc;

/// The theme's colours, plus the shades derived from them.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub text: Color32,
    pub dim: Color32,
    pub line: Color32,
    pub background: Color32,
    pub accent: Color32,
    pub warning: Color32,
}

impl Palette {
    pub fn new(theme: &Theme) -> Palette {
        let color = |Color([r, g, b])| Color32::from_rgb(r, g, b);
        let (text, background) = (color(theme.text), color(theme.background));
        Palette {
            text,
            dim: background.lerp_to_gamma(text, 0.7),
            line: background.lerp_to_gamma(text, 0.14),
            background,
            accent: color(theme.accent),
            warning: color(theme.warning),
        }
    }

    fn is_dark(&self) -> bool {
        self.background.intensity() < 0.5
    }
}

pub fn apply(ctx: &egui::Context, theme: &Theme) {
    let palette = Palette::new(theme);
    let shade = |amount| palette.background.lerp_to_gamma(palette.text, amount);

    let mut visuals = if palette.is_dark() {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.dim);
    visuals.panel_fill = palette.background;
    visuals.window_fill = palette.background;
    visuals.window_stroke = Stroke::new(1.0, palette.line);
    visuals.extreme_bg_color = shade(0.07);
    visuals.faint_bg_color = shade(0.04);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.selection.bg_fill = palette.background.lerp_to_gamma(palette.accent, 0.45);
    visuals.selection.stroke = Stroke::new(1.0, palette.text);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.line);
    for (state, amount) in [
        (&mut widgets.inactive, 0.12),
        (&mut widgets.hovered, 0.2),
        (&mut widgets.active, 0.28),
        (&mut widgets.open, 0.16),
    ] {
        state.bg_fill = shade(amount);
        state.weak_bg_fill = shade(amount);
        state.fg_stroke.color = palette.text;
    }

    let size = theme.text_size;
    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        for (kind, scale) in [
            (TextStyle::Small, 0.9),
            (TextStyle::Body, 1.0),
            (TextStyle::Button, 1.0),
            (TextStyle::Heading, 1.35),
        ] {
            style
                .text_styles
                .insert(kind, FontId::proportional(size * scale));
        }
        style.spacing.item_spacing = vec2(8.0, theme.spacing);
        style.spacing.interact_size.y = size * 1.8;
        style.spacing.button_padding = vec2(size * 0.6, size * 0.25);
    });
}

/// Uses an installed font, keeping the built-in ones for characters it lacks.
/// Returns false if the font cannot be found.
pub fn apply_font(ctx: &egui::Context, family: Option<&str>) -> bool {
    let chosen: Option<FontData> = family.and_then(fonts::load);
    let found = family.is_none() || chosen.is_some();
    let mut definitions = FontDefinitions::default();
    if let Some(font) = chosen {
        definitions
            .font_data
            .insert("chosen".into(), Arc::new(font));
        definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "chosen".into());
    }
    ctx.set_fonts(definitions);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn built_in_themes_are_easy_to_read() {
        for theme in [Theme::dark(), Theme::light()] {
            let p = Palette::new(&theme);
            for color in [p.text, p.dim, p.warning] {
                let contrast = contrast(color, p.background);
                assert!(
                    contrast >= 4.5,
                    "{color:?} on {:?} is {contrast}",
                    p.background
                );
            }
        }
    }
}
