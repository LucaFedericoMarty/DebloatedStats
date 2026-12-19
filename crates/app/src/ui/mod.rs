//! Everything that is drawn.

mod fonts;
mod readings;
mod settings;
mod stress;
mod style;
pub mod view;

use crate::paths::Paths;
use crate::results::recover_interrupted;
use crate::sampler::Sampler;
use crate::supervisor::worker_command;
use ds_core::reading::Provider;
use ds_core::settings::{Notice, Settings};
use ds_core::theme::Theme;
use egui::{
    Button, CentralPanel, Frame, Margin, Panel, RichText, Stroke, Ui, Vec2, ViewportCommand, vec2,
};
use std::io;
use std::process::Command;
use std::time::Duration;

pub const FULL_SIZE: Vec2 = vec2(960.0, 640.0);
pub const COMPACT_SIZE: Vec2 = vec2(380.0, 640.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Readings,
    Stress,
    Settings,
}

/// What a stress test needs from this PC. Tests put harmless stand-ins here.
#[derive(Clone, Copy)]
pub struct TestBench {
    pub provider: fn() -> Box<dyn Provider>,
    /// Workload, device and duration.
    pub worker: fn(&str, &str, Duration) -> io::Result<Command>,
    pub on_battery: fn() -> bool,
    /// How long a minute lasts. Tests cannot wait for real ones.
    pub minute: Duration,
}

impl TestBench {
    pub fn real() -> TestBench {
        TestBench {
            provider: ds_platform::provider,
            worker: worker_command,
            on_battery: ds_platform::on_battery,
            minute: Duration::from_secs(60),
        }
    }
}

pub struct Window {
    bench: TestBench,
    stress: stress::Stress,
    sampler: Sampler,
    paths: Paths,
    settings: Settings,
    theme: Theme,
    theme_names: Vec<String>,
    /// Text in the "save a copy" field.
    new_theme_name: String,
    /// Installed fonts, once someone opens that list.
    font_families: Option<Vec<String>>,
    notices: Vec<Notice>,
    tab: Tab,
    /// What the readings screen shows, and when its newest sample was taken.
    groups: Option<(Duration, Vec<view::Group>)>,
    restyle: bool,
    /// The font in use, once one has been set.
    font: Option<Option<String>>,
    unsaved_settings: bool,
    unsaved_theme: bool,
}

impl Window {
    /// `repaint` is called when there is something new to draw.
    pub fn new(
        provider: Box<dyn Provider>,
        bench: TestBench,
        paths: Paths,
        repaint: impl Fn() + Send + 'static,
    ) -> Window {
        let (mut settings, settings_notice) = Settings::load(&paths.settings());
        let (theme, theme_notice) = Theme::load(&paths.themes(), &settings.theme);
        if theme_notice.is_some() {
            // Later edits must not overwrite the file that could not be read.
            settings.theme = "dark".into();
        }
        let cut_off = recover_interrupted(&paths.data).map(|result| {
            Notice(format!(
                "The last stress test was cut off. If the PC froze or restarted by itself, it \
                 may be unstable under load. The report is in {}.",
                result.folder.display()
            ))
        });
        let refresh = Duration::from_secs_f64(settings.refresh);
        Window {
            bench,
            stress: stress::Stress::default(),
            sampler: Sampler::spawn(provider, refresh, repaint),
            theme_names: Theme::names(&paths.themes()),
            paths,
            settings,
            theme,
            new_theme_name: String::new(),
            font_families: None,
            notices: settings_notice
                .into_iter()
                .chain(theme_notice)
                .chain(cut_off)
                .collect(),
            tab: Tab::Readings,
            groups: None,
            restyle: true,
            font: None,
            unsaved_settings: false,
            unsaved_theme: false,
        }
    }

    /// Whether a first set of readings has arrived.
    pub fn ready(&self) -> bool {
        self.sampler.latest().is_some()
    }

    /// Process id of the running stress test, if there is one.
    pub fn worker_pid(&self) -> Option<u32> {
        self.stress.worker_pid()
    }

    pub fn size(&self) -> Vec2 {
        if self.settings.compact {
            COMPACT_SIZE
        } else {
            FULL_SIZE
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if std::mem::take(&mut self.restyle) {
            self.apply_style(ui);
        }
        let margin = Margin::symmetric(if self.settings.compact { 14 } else { 20 }, 0);
        let frame = Frame::new()
            .fill(ui.visuals().panel_fill)
            .inner_margin(margin);
        // Above everything else, so that it can always be reached.
        if self.stress.running() {
            Panel::top("stop")
                .frame(frame)
                .show(ui, |ui| stress::stop_strip(ui, self));
        }
        Panel::top("bar").frame(frame).show(ui, |ui| self.bar(ui));
        CentralPanel::default().frame(frame).show(ui, |ui| {
            self.show_notices(ui);
            match self.tab {
                Tab::Readings => self.show_readings(ui),
                Tab::Stress => stress::show(ui, self),
                Tab::Settings => settings::show(ui, self),
            }
        });
        // Wait until a slider or colour is let go before writing to disk.
        if !ui.input(|i| i.pointer.any_down()) {
            self.save();
        }
    }

    /// Huge text must not push buttons out of a small window.
    fn bar_text_size(&self, ui: &Ui) -> f32 {
        self.theme
            .text_size
            .min(ui.available_width() / 18.0)
            .max(8.0)
    }

    fn bar(&mut self, ui: &mut Ui) {
        let size = self.bar_text_size(ui);
        ui.horizontal_wrapped(|ui| {
            for (tab, name) in [
                (Tab::Readings, "Readings"),
                (Tab::Stress, "Stress test"),
                (Tab::Settings, "Settings"),
            ] {
                let on = self.tab == tab;
                let text = RichText::new(name).size(size);
                let text = if on { text } else { text.weak() };
                let button = ui.add(Button::new(text).frame(false).selected(on));
                if on {
                    let edge = button.rect;
                    let stroke = Stroke::new(2.0, style::Palette::new(&self.theme).accent);
                    ui.painter().hline(edge.x_range(), edge.bottom(), stroke);
                }
                if button.clicked() {
                    self.tab = tab;
                }
                ui.add_space(8.0);
            }
            let mode = if self.settings.compact {
                "Full"
            } else {
                "Compact"
            };
            if ui.button(RichText::new(mode).size(size)).clicked() {
                self.settings.compact = !self.settings.compact;
                self.settings_changed();
                ui.send_viewport_cmd(ViewportCommand::InnerSize(self.size()));
            }
        });
    }

    fn show_notices(&mut self, ui: &mut Ui) {
        let mut read = None;
        for (i, Notice(text)) in self.notices.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, text);
                if ui.button("OK").clicked() {
                    read = Some(i);
                }
            });
        }
        if let Some(i) = read {
            self.notices.remove(i);
        }
    }

    fn show_readings(&mut self, ui: &mut Ui) {
        let Some(latest) = self.sampler.latest() else {
            ui.label("Looking for sensors");
            return;
        };
        // Moving the mouse redraws the window far more often than readings arrive.
        if self.groups.as_ref().is_none_or(|(at, _)| *at != latest.at) {
            let history = self.sampler.history();
            let groups = view::groups(&self.settings, &self.sampler.sensors(), &history);
            self.groups = Some((latest.at, groups));
        }
        let groups = self.groups.as_ref().map_or(&[][..], |(_, groups)| groups);
        if groups.is_empty() {
            ui.label("Nothing to show. Choose readings in Settings.");
        } else if self.settings.compact {
            readings::compact(ui, &self.theme, groups);
        } else {
            readings::full(ui, &self.theme, groups);
        }
    }

    fn apply_style(&mut self, ui: &mut Ui) {
        style::apply(ui.ctx(), &self.theme);
        if self.font.as_ref() != Some(&self.theme.font) {
            if !style::apply_font(ui.ctx(), self.theme.font.as_deref()) {
                let font = self.theme.font.as_deref().unwrap_or_default();
                let text = format!("The font \"{font}\" is not installed. Using the built-in one.");
                self.notices.push(Notice(text));
            }
            self.font = Some(self.theme.font.clone());
        }
        // The new style is used from the next frame on.
        ui.ctx().request_repaint();
    }

    fn settings_changed(&mut self) {
        self.groups = None;
        self.unsaved_settings = true;
    }

    fn refresh_changed(&mut self) {
        self.sampler
            .set_refresh(Duration::from_secs_f64(self.settings.refresh));
        self.unsaved_settings = true;
    }

    /// Switches to another saved or built-in theme.
    fn use_theme(&mut self, name: String) {
        self.save();
        let (theme, notice) = Theme::load(&self.paths.themes(), &name);
        self.settings.theme = if notice.is_some() {
            "dark".into()
        } else {
            name
        };
        self.notices.extend(notice);
        self.theme = theme;
        self.restyle = true;
        self.unsaved_settings = true;
    }

    /// Changes the current theme. Built-in themes are copied first.
    fn edit_theme(&mut self, theme: Theme) {
        if Theme::is_built_in(&self.settings.theme) {
            self.settings.theme = Theme::free_name(&self.paths.themes());
            self.theme_names.push(self.settings.theme.clone());
            self.unsaved_settings = true;
        }
        self.theme = theme;
        self.restyle = true;
        self.unsaved_theme = true;
    }

    fn copy_theme(&mut self) {
        let name = self.new_theme_name.trim().to_string();
        if self.theme_names.contains(&name) {
            self.notices.push(Notice(format!(
                "There is already a theme called \"{name}\"."
            )));
            return;
        }
        match self.theme.save(&self.paths.themes(), &name) {
            Ok(()) => {
                self.theme_names = Theme::names(&self.paths.themes());
                self.settings.theme = name;
                self.new_theme_name.clear();
                self.unsaved_settings = true;
            }
            Err(e) => self
                .notices
                .push(Notice(format!("Could not save the theme: {e}."))),
        }
    }

    fn save(&mut self) {
        if std::mem::take(&mut self.unsaved_theme)
            && let Err(e) = self.theme.save(&self.paths.themes(), &self.settings.theme)
        {
            self.notices
                .push(Notice(format!("Could not save the theme: {e}.")));
        }
        if std::mem::take(&mut self.unsaved_settings)
            && let Err(e) = self.settings.save(&self.paths.settings())
        {
            self.notices
                .push(Notice(format!("Could not save your settings: {e}.")));
        }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.save();
    }
}
