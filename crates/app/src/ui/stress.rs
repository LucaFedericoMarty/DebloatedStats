//! The stress test screen: choose, confirm, watch, and read the verdict.

use super::style::Palette;
use super::{TestBench, Window};
use crate::results::{TestResult, baselines};
use crate::supervisor::{Status, Supervisor, TestRequest};
use ds_core::display::{component_name, format_duration, format_reading, format_value};
use ds_core::reading::{Component, Kind, SensorInfo};
use ds_core::safety::{effective_limit, hardware_limit};
use ds_core::settings::Notice;
use ds_core::stats::summarize;
use ds_core::verdict::Level;
use egui::{
    Button, DragValue, Grid, Label, ProgressBar, RichText, ScrollArea, Sense, Slider, Stroke, Ui,
    pos2, vec2,
};
use std::time::Duration;

/// The lowest limit worth offering. Most parts idle not far below this.
const LOWEST_LIMIT: f64 = 60.0;

pub struct Stress {
    /// The chosen device, as in [`SensorInfo::device`].
    device: Option<String>,
    minutes: u64,
    /// Room temperature, if the user wants it noted.
    note_room: bool,
    room: f64,
    confirming: bool,
    refusals: Vec<String>,
    test: Option<Test>,
}

struct Test {
    supervisor: Supervisor,
    part: Component,
    /// The device under test, as in [`SensorInfo::device`].
    device: String,
    /// The main temperature's limit.
    limit: f64,
    duration: Duration,
    stopping: bool,
    saved_as_baseline: bool,
}

impl Default for Stress {
    fn default() -> Self {
        Stress {
            device: None,
            minutes: 10,
            note_room: false,
            room: 21.0,
            confirming: false,
            refusals: Vec::new(),
            test: None,
        }
    }
}

impl Stress {
    pub fn running(&self) -> bool {
        self.test
            .as_ref()
            .is_some_and(|t| t.supervisor.status().ended.is_none())
    }

    pub fn worker_pid(&self) -> Option<u32> {
        let test = self.test.as_ref().filter(|_| self.running())?;
        Some(test.supervisor.worker_pid())
    }

    fn duration(&self, bench: &TestBench) -> Duration {
        bench.minute * self.minutes as u32
    }
}

/// Shown on every tab while a test runs.
pub fn stop_strip(ui: &mut Ui, window: &mut Window) {
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    let size = window.bar_text_size(ui);
    let palette = Palette::new(&window.theme);
    let Some(test) = &mut window.stress.test else {
        return;
    };
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let text = RichText::new("Stop now")
            .size(size * 1.15)
            .color(palette.background);
        let button = Button::new(text)
            .fill(palette.warning)
            .min_size(vec2(0.0, size * 2.4));
        if ui.add(button).clicked() {
            test.supervisor.stop();
            test.stopping = true;
        }
        let state = if test.stopping {
            "Stopping".to_string()
        } else {
            let elapsed = format_duration(test.supervisor.status().elapsed);
            format!("Testing: {elapsed} of {}", format_duration(test.duration))
        };
        ui.add(Label::new(RichText::new(state).size(size)).truncate());
    });
    ui.add_space(6.0);
}

pub fn show(ui: &mut Ui, window: &mut Window) {
    let sensors = window.sampler.sensors();
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.add_space(window.theme.spacing);
        let ended = window.stress.test.as_ref().map(|t| t.supervisor.status());
        match ended {
            Some(Status {
                result: Some(result),
                ..
            }) => verdict(ui, window, &result),
            Some(status) => progress(ui, window, &status),
            None => prepare(ui, window, &sensors),
        }
        ui.add_space(window.theme.spacing);
    });
}

/// The main sensor of every CPU and graphics card.
fn testable(sensors: &[SensorInfo]) -> Vec<&SensorInfo> {
    sensors
        .iter()
        .filter(|s| matches!(s.component, Component::Cpu | Component::Gpu))
        .filter(|s| s.primary && s.kind == Kind::Temperature)
        .collect()
}

fn prepare(ui: &mut Ui, window: &mut Window, sensors: &[SensorInfo]) {
    let parts = testable(sensors);
    let chosen = window.stress.device.clone();
    let chosen = parts
        .iter()
        .find(|s| Some(&s.device) == chosen.as_ref())
        .or(parts.first());
    let Some(&main) = chosen else {
        ui.label("No part with a readable temperature was found, so nothing can be tested safely.");
        return;
    };
    window.stress.device = Some(main.device.clone());
    if window.stress.confirming {
        confirm(ui, window, main);
    } else {
        choose(ui, window, &parts, main);
    }
}

fn choose(ui: &mut Ui, window: &mut Window, parts: &[&SensorInfo], main: &SensorInfo) {
    ui.heading("What to test");
    for part in parts {
        let name = format!("{}: {}", component_name(part.component), part.device_name);
        if ui.radio(part.device == main.device, name).clicked() {
            window.stress.device = Some(part.device.clone());
        }
    }

    ui.add_space(8.0);
    ui.heading("How long");
    ui.horizontal_wrapped(|ui| {
        for minutes in [2, 10, 30] {
            let name = format!("{minutes} minutes");
            ui.radio_value(&mut window.stress.minutes, minutes, name);
        }
        let minutes = DragValue::new(&mut window.stress.minutes)
            .range(1..=60)
            .suffix(" min");
        ui.add(minutes)
            .on_hover_text("Drag or click to choose 1 to 60 minutes");
    });

    ui.add_space(8.0);
    ui.heading("Stop at");
    let highest = hardware_limit(main.critical);
    let mut limit = limit(window, main);
    let slider = Slider::new(&mut limit, LOWEST_LIMIT.min(highest)..=highest)
        .step_by(1.0)
        .suffix(" °C");
    if ui.add(slider).changed() {
        // The highest choice means "no limit of my own".
        if limit >= highest {
            window.settings.user_limits.remove(&main.component);
        } else {
            window.settings.user_limits.insert(main.component, limit);
        }
        window.settings_changed();
    }
    ui.weak(format!(
        "{highest:.0} °C is the highest safe limit for this part."
    ));

    ui.add_space(8.0);
    ui.checkbox(&mut window.stress.note_room, "Note the room temperature");
    if window.stress.note_room {
        let room = DragValue::new(&mut window.stress.room)
            .range(-10.0..=50.0)
            .suffix(" °C");
        ui.add(room.speed(0.5).max_decimals(1));
        ui.weak("This makes comparisons between summer and winter fair.");
    }

    ui.add_space(12.0);
    if ui.button("Continue").clicked() {
        window.stress.confirming = true;
    }
}

fn limit(window: &Window, main: &SensorInfo) -> f64 {
    let user = window.settings.user_limits.get(&main.component).copied();
    effective_limit(main.critical, user)
}

fn confirm(ui: &mut Ui, window: &mut Window, main: &SensorInfo) {
    let limit = limit(window, main);
    let duration = format_duration(window.stress.duration(&window.bench));
    ui.heading(format!(
        "Test the {} for {duration}?",
        part_name(main.component)
    ));
    ui.label(format!("{} will run at full load.", main.device_name));
    ui.label(format!(
        "The test stops by itself after {duration}, or at {limit:.0} °C."
    ));
    ui.label("The PC will get warm, loud and slow. Save your work first.");
    if main.component == Component::Gpu {
        ui.label("The screen may stutter or go black for a moment.");
    }
    let palette = Palette::new(&window.theme);
    for refusal in &window.stress.refusals {
        ui.colored_label(palette.warning, refusal);
    }
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Start test").clicked() {
            start(window, main, limit);
        }
        if ui.button("Back").clicked() {
            window.stress.confirming = false;
            window.stress.refusals.clear();
        }
    });
}

fn part_name(component: Component) -> &'static str {
    match component {
        Component::Gpu => "graphics card",
        other => component_name(other),
    }
}

fn start(window: &mut Window, main: &SensorInfo, limit: f64) {
    let duration = window.stress.duration(&window.bench);
    let workload = if main.component == Component::Gpu {
        "gpu"
    } else {
        "cpu"
    };
    let request = TestRequest {
        part: main.component,
        device: main.device.clone(),
        duration,
        user_limit: window.settings.user_limits.get(&main.component).copied(),
        on_battery: (window.bench.on_battery)(),
        workload: workload.into(),
        test_version: ds_stress::TEST_VERSION,
        room_temperature: window.stress.note_room.then_some(window.stress.room),
        data: window.paths.data.clone(),
    };
    let started = match (window.bench.worker)(workload, &main.device, duration) {
        Ok(worker) => Supervisor::start(request, (window.bench.provider)(), worker)
            .map_err(|refusals| refusals.iter().map(ToString::to_string).collect()),
        Err(e) => Err(vec![format!("The test could not be started: {e}.")]),
    };
    match started {
        Ok(supervisor) => {
            window.stress.refusals.clear();
            window.stress.confirming = false;
            window.stress.test = Some(Test {
                supervisor,
                part: main.component,
                device: main.device.clone(),
                limit,
                duration,
                stopping: false,
                saved_as_baseline: false,
            });
        }
        Err(refusals) => window.stress.refusals = refusals,
    }
}

fn progress(ui: &mut Ui, window: &Window, status: &Status) {
    let Some(test) = &window.stress.test else {
        return;
    };
    let palette = Palette::new(&window.theme);
    let em = window.theme.text_size;
    ui.heading(format!("Testing the {}", part_name(test.part)));
    ui.weak(format!("It stops by itself at {:.0} °C.", test.limit));
    let done = status.elapsed.as_secs_f32() / test.duration.as_secs_f32();
    ui.add(
        ProgressBar::new(done)
            .desired_height(6.0)
            .fill(palette.accent),
    );
    ui.add_space(8.0);

    let sensors = test.supervisor.sensors();
    let main = |kind| {
        sensors
            .iter()
            .find(|s| s.device == test.device && s.kind == kind && s.primary)
    };
    let columns = ((ui.available_width() / (em * 11.5)) as usize).clamp(1, 4);
    let mut figures = Vec::new();
    for (kind, name) in [
        (Kind::Temperature, "Temperature"),
        (Kind::Clock, "Clock"),
        (Kind::Usage, "Usage"),
    ] {
        let Some(sensor) = main(kind) else { continue };
        let now = status.samples.last().and_then(|s| s.get(&sensor.id));
        let now = now.map_or("waiting".into(), |r| format_reading(kind, r));
        let note = summarize(&status.samples, &sensor.id).map(|s| match kind {
            Kind::Temperature => format!("highest {}", format_value(kind, s.max)),
            _ => format!("lowest {}", format_value(kind, s.min)),
        });
        figures.push((name, now, note.unwrap_or_default()));
    }
    let errors = status.calculation_errors.to_string();
    figures.push((
        "Calculation errors",
        errors,
        format!("{} blocks checked", status.blocks),
    ));
    Grid::new("figures")
        .num_columns(columns)
        .min_col_width(em * 10.5)
        .show(ui, |ui| {
            for (i, (name, value, note)) in figures.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.weak(*name);
                    ui.label(RichText::new(value).size(em * 2.0));
                    ui.weak(note);
                });
                if (i + 1) % columns == 0 {
                    ui.end_row();
                }
            }
        });

    if let Some(sensor) = main(Kind::Temperature) {
        ui.add_space(12.0);
        temperature_graph(ui, &palette, test, status, sensor);
    }
}

/// The whole planned time from left to right, with the limit as a line.
fn temperature_graph(
    ui: &mut Ui,
    palette: &Palette,
    test: &Test,
    status: &Status,
    sensor: &SensorInfo,
) {
    const BOTTOM: f64 = 20.0;
    let top = sensor.critical.unwrap_or(100.0).max(test.limit + 5.0);
    let height = ui.available_height().clamp(100.0, 260.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let y = |degrees: f64| {
        let share = ((degrees - BOTTOM) / (top - BOTTOM)).clamp(0.0, 1.0) as f32;
        area.bottom() - share * area.height()
    };
    let painter = ui.painter_at(area.expand(2.0));
    painter.hline(
        area.x_range(),
        area.bottom(),
        Stroke::new(1.0, palette.line),
    );
    let limit = y(test.limit);
    painter.hline(area.x_range(), limit, Stroke::new(1.5, palette.warning));
    painter.text(
        pos2(area.left(), limit + 3.0),
        egui::Align2::LEFT_TOP,
        format!("Limit {:.0} °C", test.limit),
        egui::TextStyle::Small.resolve(ui.style()),
        palette.warning,
    );
    // More points than pixels would only cost time.
    let step = (status.samples.len() / (area.width() as usize).max(1)).max(1);
    let line = status.samples.iter().step_by(step).filter_map(|sample| {
        let x = (sample.at.as_secs_f32() / test.duration.as_secs_f32()).min(1.0);
        let degrees = sample.get(&sensor.id)?.value()?;
        Some(pos2(area.left() + x * area.width(), y(degrees)))
    });
    painter.line(line.collect(), Stroke::new(2.0, palette.accent));
}

fn verdict(ui: &mut Ui, window: &mut Window, result: &TestResult) {
    let palette = Palette::new(&window.theme);
    let (word, color) = match result.verdict.level {
        Level::Fail => ("Fail", palette.warning),
        Level::Inconclusive => ("Inconclusive", palette.warning),
        Level::Warning => ("Warning", palette.warning),
        Level::Pass => ("Pass", palette.accent),
    };
    ui.label(
        RichText::new(word)
            .size(window.theme.text_size * 2.6)
            .color(color),
    );
    for reason in &result.verdict.reasons {
        ui.label(reason);
    }
    if let Some(comparison) = &result.comparison {
        // A warning already says the same.
        if !result.verdict.reasons.contains(comparison) {
            ui.label(comparison);
        }
    }
    if let Some(error) = &result.save_error {
        ui.colored_label(
            palette.warning,
            format!("Not everything could be saved: {error}."),
        );
    }
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Open report").clicked() {
            let report = result.folder.join(ds_core::report::REPORT);
            if let Err(e) = ds_platform::open(&report) {
                window
                    .notices
                    .push(Notice(format!("Could not open the report: {e}.")));
            }
        }
        if let (Some(candidate), Some(test)) = (&result.candidate, &mut window.stress.test) {
            if test.saved_as_baseline {
                ui.label("Saved as your baseline");
            } else if ui
                .button("Save as baseline")
                .on_hover_text("Later tests of the same length are compared with this one.")
                .clicked()
            {
                match candidate.save(&baselines(&window.paths.data)) {
                    Ok(()) => test.saved_as_baseline = true,
                    Err(e) => {
                        let text = format!("Could not save the baseline: {e}.");
                        window.notices.push(Notice(text));
                    }
                }
            }
        }
        if ui.button("New test").clicked() {
            window.stress.test = None;
        }
    });
    ui.weak(format!("Saved in {}", result.folder.display()));
}
