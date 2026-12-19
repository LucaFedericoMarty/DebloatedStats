//! The settings screen.

use super::{Window, fonts};
use ds_core::display::component_name;
use ds_core::reading::SensorInfo;
use ds_core::theme::{Color, Theme};
use egui::{ComboBox, Grid, Label, RichText, ScrollArea, Slider, TextEdit, Ui};

pub fn show(ui: &mut Ui, window: &mut Window) {
    let sensors = window.sampler.sensors();
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        section(ui, "Appearance");
        appearance(ui, window);
        section(ui, "Refresh");
        let slider = Slider::new(&mut window.settings.refresh, 0.5..=10.0)
            .step_by(0.5)
            .suffix(" s")
            .text("between readings");
        if ui.add(slider).changed() {
            window.refresh_changed();
        }
        section(ui, "Readings to show");
        choose(ui, window, &sensors);
        section(ui, "Order");
        order(ui, window, &sensors);
        ui.add_space(window.theme.spacing * 2.0);
    });
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(ui.spacing().item_spacing.y + 8.0);
    ui.heading(name);
}

fn appearance(ui: &mut Ui, window: &mut Window) {
    let mut chosen = window.settings.theme.clone();
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_label("Theme")
            .selected_text(&chosen)
            .show_ui(ui, |ui| {
                for name in &window.theme_names {
                    ui.selectable_value(&mut chosen, name.clone(), name);
                }
            });
    });
    if chosen != window.settings.theme {
        window.use_theme(chosen);
        return;
    }

    let mut theme = window.theme.clone();
    let pairs = if ui.available_width() > theme.text_size * 34.0 {
        4
    } else {
        2
    };
    Grid::new("colours").num_columns(pairs * 2).show(ui, |ui| {
        let colors = [
            (&mut theme.text, "Text"),
            (&mut theme.background, "Background"),
            (&mut theme.accent, "Accent"),
            (&mut theme.warning, "Warning"),
        ];
        for (i, (Color(color), name)) in colors.into_iter().enumerate() {
            let label = ui.label(name).id;
            ui.color_edit_button_srgb(color).labelled_by(label);
            if (i + 1) % pairs == 0 {
                ui.end_row();
            }
        }
    });
    font(ui, window, &mut theme);
    ui.add(
        Slider::new(&mut theme.text_size, 8.0..=40.0)
            .step_by(1.0)
            .text("Text size"),
    );
    ui.add(
        Slider::new(&mut theme.spacing, 0.0..=40.0)
            .step_by(1.0)
            .text("Spacing"),
    );
    ui.checkbox(&mut theme.graphs, "Show graphs");
    if theme != window.theme {
        window.edit_theme(theme);
    }

    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Save a copy as").id;
        ui.add(TextEdit::singleline(&mut window.new_theme_name).desired_width(160.0))
            .labelled_by(label);
        if ui.button("Save copy").clicked() {
            window.copy_theme();
        }
    });
}

fn font(ui: &mut Ui, window: &mut Window, theme: &mut Theme) {
    const BUILT_IN: &str = "Built-in";
    let selected = theme.font.clone().unwrap_or_else(|| BUILT_IN.into());
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_label("Font")
            .selected_text(selected)
            .width(200.0)
            .show_ui(ui, |ui| {
                // Finding fonts takes a moment, so it waits until someone asks.
                let families = window.font_families.get_or_insert_with(fonts::families);
                ui.selectable_value(&mut theme.font, None, BUILT_IN);
                for family in families {
                    ui.selectable_value(&mut theme.font, Some(family.clone()), family.as_str());
                }
            });
    });
}

fn choose(ui: &mut Ui, window: &mut Window, sensors: &[SensorInfo]) {
    let visible: Vec<_> = window
        .settings
        .visible(sensors)
        .iter()
        .map(|s| s.id.clone())
        .collect();
    let width = window.theme.text_size * 17.0;
    let columns = ((ui.available_width() / width) as usize).clamp(1, 4);
    for device in sensors.chunk_by(|a, b| a.device == b.device) {
        let name = format!(
            "{}: {}",
            component_name(device[0].component),
            device[0].device_name
        );
        ui.add_space(4.0);
        let mut any = device.iter().any(|s| visible.contains(&s.id));
        if ui
            .checkbox(&mut any, RichText::new(name).strong())
            .changed()
        {
            window
                .settings
                .set_device_shown(&device[0].device, any, sensors);
            window.settings_changed();
        }
        Grid::new(&device[0].device)
            .num_columns(columns)
            .min_col_width(width)
            .show(ui, |ui| {
                for (i, sensor) in device.iter().enumerate() {
                    let mut shown = visible.contains(&sensor.id);
                    if ui.checkbox(&mut shown, &sensor.label).changed() {
                        window.settings.set_shown(&sensor.id, shown, sensors);
                        window.settings_changed();
                    }
                    if (i + 1) % columns == 0 {
                        ui.end_row();
                    }
                }
            });
    }
}

fn order(ui: &mut Ui, window: &mut Window, sensors: &[SensorInfo]) {
    let visible = window.settings.visible(sensors);
    let last = visible.len().saturating_sub(1);
    let mut moved = None;
    for (i, sensor) in visible.into_iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.add_enabled(i > 0, egui::Button::new("Up")).clicked() {
                moved = Some((&sensor.id, true));
            }
            if ui
                .add_enabled(i < last, egui::Button::new("Down"))
                .clicked()
            {
                moved = Some((&sensor.id, false));
            }
            let name = format!("{} · {}", component_name(sensor.component), sensor.label);
            ui.add(Label::new(name).truncate());
        });
    }
    if let Some((id, up)) = moved {
        window.settings.move_shown(id, up, sensors);
        window.settings_changed();
    }
}
