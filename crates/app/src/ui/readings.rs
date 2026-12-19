//! The live readings, as full rows or as a compact list.

use super::style::Palette;
use super::view::{Group, Row};
use ds_core::theme::Theme;
use egui::{
    Align, Color32, Label, Layout, Rect, RichText, ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2,
    vec2,
};

/// Widths are in multiples of the text size, so they follow the chosen font size.
const DEVICE: f32 = 13.5;
const LABEL: f32 = 12.5;
const VALUE: f32 = 10.0;
const RANGE: f32 = 11.5;
const GAP: f32 = 1.4;
const SMALLEST_GRAPH: f32 = 5.0;
const ROW: f32 = 2.4;

pub fn full(ui: &mut Ui, theme: &Theme, groups: &[Group]) {
    let palette = Palette::new(theme);
    let em = theme.text_size;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let beside =
            ui.available_width() > em * (DEVICE + LABEL + VALUE + SMALLEST_GRAPH + GAP * 3.0);
        for (i, group) in groups.iter().enumerate() {
            if i > 0 {
                let (line, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(line, 0.0, palette.line);
            }
            ui.add_space(theme.spacing);
            let (top, width) = (ui.cursor().min, ui.available_width());
            if beside {
                let names = Rect::from_min_size(top, vec2(em * DEVICE, em * 4.0));
                let heading = ui
                    .scope_builder(UiBuilder::new().max_rect(names), |ui| {
                        ui.add_space(em * 0.45);
                        heading(ui, &palette, group);
                    })
                    .response
                    .rect;
                let left = top.x + em * (DEVICE + GAP);
                let height = em * ROW * group.rows.len() as f32;
                let area =
                    Rect::from_min_size(pos2(left, top.y), vec2(top.x + width - left, height));
                draw_rows(ui, theme, &palette, group, area);
                let bottom = area.bottom().max(heading.bottom());
                ui.allocate_rect(
                    Rect::from_min_max(top, pos2(top.x + width, bottom)),
                    Sense::hover(),
                );
            } else {
                heading(ui, &palette, group);
                let height = em * ROW * group.rows.len() as f32;
                let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                draw_rows(ui, theme, &palette, group, area);
            }
            ui.add_space(theme.spacing);
        }
    });
}

fn heading(ui: &mut Ui, palette: &Palette, group: &Group) {
    ui.add(Label::new(RichText::new(group.title).size(body(ui) * 1.15)).truncate());
    if group.device_name != group.title {
        let name = RichText::new(&group.device_name).small().color(palette.dim);
        ui.add(Label::new(name).truncate());
    }
}

fn draw_rows(ui: &mut Ui, theme: &Theme, palette: &Palette, group: &Group, area: Rect) {
    let em = theme.text_size;
    let columns = Columns::fit(area.width() / em, theme.graphs);
    for (i, row) in group.rows.iter().enumerate() {
        let y = area.top() + em * ROW * i as f32;
        let cell = |from: f32, width: f32| {
            Rect::from_min_size(pos2(area.left() + from * em, y), vec2(width * em, em * ROW))
        };
        let label = RichText::new(&row.label).color(palette.dim);
        text(ui, cell(0.0, columns.label), Align::Min, label);
        if let Some((from, width)) = columns.graph {
            let place = cell(from, width).shrink2(vec2(0.0, em * 0.4));
            graph(ui, place, row, palette.accent);
        }
        let value = RichText::new(&row.value).color(value_color(row, palette));
        let value = if row.measured {
            value.size(em * 1.15)
        } else {
            value
        };
        text(ui, cell(columns.value, VALUE), Align::Max, value);
        if let Some(from) = columns.range {
            let range = RichText::new(&row.range).small().color(palette.dim);
            text(ui, cell(from, RANGE), Align::Max, range);
        }
    }
}

/// Where each column starts. The range goes first when space is short, then the
/// graph, so the value always stays visible.
struct Columns {
    label: f32,
    graph: Option<(f32, f32)>,
    value: f32,
    range: Option<f32>,
}

impl Columns {
    fn fit(width: f32, graphs: bool) -> Columns {
        let wanted = LABEL + GAP + SMALLEST_GRAPH + GAP + VALUE;
        let range = (width >= wanted + GAP + RANGE).then_some(width - RANGE);
        let value = range.map_or(width, |from| from - GAP) - VALUE;
        let graph = LABEL + GAP;
        let graph_width = value - GAP - graph;
        let graph = (graphs && graph_width >= SMALLEST_GRAPH).then_some((graph, graph_width));
        Columns {
            label: LABEL.min(value - 0.5).max(1.0),
            graph,
            value: value.max(0.0),
            range,
        }
    }
}

fn graph(ui: &Ui, place: Rect, row: &Row, color: Color32) {
    let at = |[x, y]: [f32; 2]| {
        pos2(
            place.left() + x * place.width(),
            place.bottom() - y * place.height(),
        )
    };
    let stroke = Stroke::new(1.5, color);
    for line in &row.lines {
        match line[..] {
            [point] => {
                ui.painter().circle_filled(at(point), 1.5, color);
            }
            _ => {
                ui.painter()
                    .line(line.iter().copied().map(at).collect(), stroke);
            }
        }
    }
}

pub fn compact(ui: &mut Ui, theme: &Theme, groups: &[Group]) {
    let palette = Palette::new(theme);
    let em = theme.text_size;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for group in groups {
            ui.add_space(theme.spacing);
            ui.add(Label::new(RichText::new(&group.short_title).size(em * 1.1)).truncate());
            for row in &group.rows {
                ui.add_space(theme.spacing * 0.5);
                let width = ui.available_width();
                let (line, _) = ui.allocate_exact_size(vec2(width, em * 1.6), Sense::hover());
                let split = line.right() - (em * VALUE).min(width * 0.6);
                let label = RichText::new(&row.label).color(palette.dim);
                text(ui, line.with_max_x(split), Align::Min, label);
                let value = RichText::new(&row.value).color(value_color(row, &palette));
                text(ui, line.with_min_x(split), Align::Max, value);
                if let Some(fill) = row.fill.filter(|_| theme.graphs) {
                    let (bar, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
                    let full = bar.with_max_x(bar.left() + bar.width() * fill);
                    let color = if row.hot {
                        palette.warning
                    } else {
                        palette.accent
                    };
                    ui.painter().rect_filled(bar, 0.0, palette.line);
                    ui.painter().rect_filled(full, 0.0, color);
                }
            }
            ui.add_space(theme.spacing);
        }
    });
}

fn value_color(row: &Row, palette: &Palette) -> Color32 {
    if row.hot {
        palette.warning
    } else if row.measured {
        palette.text
    } else {
        palette.dim
    }
}

/// One line of text in a fixed place, shortened if it does not fit.
fn text(ui: &mut Ui, place: Rect, align: Align, text: RichText) {
    let layout = match align {
        Align::Max => Layout::right_to_left(Align::Center),
        _ => Layout::left_to_right(Align::Center),
    };
    ui.scope_builder(UiBuilder::new().max_rect(place).layout(layout), |ui| {
        ui.add(Label::new(text).truncate())
    });
}

fn body(ui: &Ui) -> f32 {
    egui::TextStyle::Body.resolve(ui.style()).size
}
