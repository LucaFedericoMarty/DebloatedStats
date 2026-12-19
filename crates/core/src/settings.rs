//! What the user chose, saved as a small text file.

use crate::files::{with_suffix, write_atomic};
use crate::reading::{Component, SensorId, SensorInfo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Seconds between readings.
    pub refresh: f64,
    /// Name of the theme in use.
    pub theme: String,
    /// Use the narrow window with bars in place of graphs.
    pub compact: bool,
    /// Readings to show, in order. `None` until the user changes the selection.
    /// May name sensors that are not present right now.
    pub shown: Option<Vec<SensorId>>,
    /// Temperature limits the user lowered, in °C.
    pub user_limits: BTreeMap<Component, f64>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            refresh: 1.0,
            theme: "dark".into(),
            compact: false,
            shown: None,
            user_limits: BTreeMap::new(),
        }
    }
}

/// Something the user should know about, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice(pub String);

impl Settings {
    /// Loads the settings, falling back to the defaults. Never fails.
    pub fn load(path: &Path) -> (Settings, Option<Notice>) {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Default::default(),
            // The file may be fine, so leave it where it is.
            Err(e) if e.kind() != ErrorKind::InvalidData => {
                let notice = format!("Could not read your settings ({e}). Using the defaults.");
                return (Settings::default(), Some(Notice(notice)));
            }
            Err(_) => return Self::set_aside(path),
        };
        match toml::from_str::<Settings>(&text) {
            Ok(mut settings) => {
                settings.refresh = match settings.refresh {
                    r if r.is_nan() => Settings::default().refresh,
                    r => r.clamp(0.5, 10.0),
                };
                (settings, None)
            }
            Err(_) => Self::set_aside(path),
        }
    }

    fn set_aside(path: &Path) -> (Settings, Option<Notice>) {
        let backup = with_suffix(path, ".bak");
        let notice = match fs::rename(path, &backup) {
            Ok(()) => format!(
                "Your settings file was damaged, so the defaults are in use. The old file is {}.",
                backup.display()
            ),
            Err(e) => format!(
                "Your settings file is damaged and could not be backed up ({e}). \
                 The defaults are in use."
            ),
        };
        (Settings::default(), Some(Notice(notice)))
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomic(path, text.as_bytes())
    }

    /// The chosen sensors that exist on this PC, in the chosen order.
    pub fn visible<'a>(&self, sensors: &'a [SensorInfo]) -> Vec<&'a SensorInfo> {
        match &self.shown {
            None => sensors.iter().filter(|s| s.primary).collect(),
            Some(ids) => ids
                .iter()
                .filter_map(|id| sensors.iter().find(|s| s.id == *id))
                .collect(),
        }
    }

    /// The chosen list, starting from the default selection on first use.
    fn choose(&mut self, sensors: &[SensorInfo]) -> &mut Vec<SensorId> {
        self.shown.get_or_insert_with(|| {
            sensors
                .iter()
                .filter(|s| s.primary)
                .map(|s| s.id.clone())
                .collect()
        })
    }

    /// Shows or hides one sensor. A newly shown sensor goes last.
    pub fn set_shown(&mut self, id: &SensorId, show: bool, sensors: &[SensorInfo]) {
        let shown = self.choose(sensors);
        if !show {
            shown.retain(|s| s != id);
        } else if !shown.contains(id) {
            shown.push(id.clone());
        }
    }

    /// Shows the main readings of a whole device, or hides all of its readings.
    pub fn set_device_shown(&mut self, device: &str, show: bool, sensors: &[SensorInfo]) {
        for sensor in sensors
            .iter()
            .filter(|s| s.device == device && (s.primary || !show))
        {
            self.set_shown(&sensor.id, show, sensors);
        }
    }

    /// Moves a sensor one place up or down among the visible ones.
    pub fn move_shown(&mut self, id: &SensorId, up: bool, sensors: &[SensorInfo]) {
        let shown = self.choose(sensors);
        let visible: Vec<usize> = (0..shown.len())
            .filter(|&i| sensors.iter().any(|s| s.id == shown[i]))
            .collect();
        let Some(place) = visible.iter().position(|&i| shown[i] == *id) else {
            return;
        };
        let other = if up {
            place.checked_sub(1)
        } else {
            Some(place + 1)
        };
        if let Some(&other) = other.and_then(|o| visible.get(o)) {
            shown.swap(visible[place], other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reading::Kind;
    use std::fs;

    fn sensor(id: &str, primary: bool) -> SensorInfo {
        SensorInfo::new(Component::Cpu, "cpu", "CPU", id.into())
            .measures(Kind::Temperature, id)
            .primary(primary)
    }

    fn sensors() -> Vec<SensorInfo> {
        vec![sensor("a", true), sensor("b", false), sensor("c", true)]
    }

    fn ids(list: &[&str]) -> Option<Vec<SensorId>> {
        Some(list.iter().map(|s| SensorId(s.to_string())).collect())
    }

    fn visible(settings: &Settings) -> Vec<String> {
        settings
            .visible(&sensors())
            .iter()
            .map(|s| s.id.0.clone())
            .collect()
    }

    #[test]
    fn settings_survive_a_save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        // The folder does not exist yet on a first start.
        let path = dir.path().join("debloatedstats/settings.toml");
        let settings = Settings {
            refresh: 2.5,
            theme: "light".into(),
            compact: true,
            shown: ids(&["coretemp.0/Package id 0", "cpu/usage"]),
            user_limits: BTreeMap::from([(Component::Gpu, 90.0)]),
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), (settings, None));
        let files = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1, "no temporary file is left behind");
    }

    #[test]
    fn a_first_start_uses_the_defaults_quietly() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, notice) = Settings::load(&dir.path().join("settings.toml"));
        assert_eq!((settings.refresh, notice), (1.0, None));
    }

    #[test]
    fn refresh_is_held_between_half_a_second_and_ten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        for (written, used) in [("0.01", 0.5), ("-3.0", 0.5), ("60.0", 10.0), ("nan", 1.0)] {
            fs::write(&path, format!("refresh = {written}\n")).unwrap();
            assert_eq!(Settings::load(&path).0.refresh, used, "refresh = {written}");
        }
    }

    #[test]
    fn a_damaged_file_is_kept_as_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        fs::write(&path, "refresh = [[[").unwrap();
        let (settings, notice) = Settings::load(&path);
        assert_eq!(settings, Settings::default());
        assert!(notice.unwrap().0.contains("settings.toml.bak"));
        assert_eq!(
            fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            "refresh = [[["
        );
        assert!(!path.exists());
    }

    #[test]
    fn main_sensors_are_shown_until_the_user_chooses() {
        assert_eq!(visible(&Settings::default()), ["a", "c"]);
    }

    #[test]
    fn missing_sensors_are_hidden_but_not_forgotten() {
        let mut settings = Settings {
            shown: ids(&["c", "unplugged", "a"]),
            ..Settings::default()
        };
        assert_eq!(visible(&settings), ["c", "a"]);
        settings.set_shown(&SensorId("b".into()), true, &sensors());
        settings.set_shown(&SensorId("c".into()), false, &sensors());
        assert_eq!(settings.shown, ids(&["unplugged", "a", "b"]));
    }

    #[test]
    fn a_whole_device_can_be_hidden_and_shown() {
        let mut all = sensors();
        all.push(SensorInfo::new(Component::Gpu, "gpu", "GPU", "g".into()).primary(true));
        let mut settings = Settings {
            shown: ids(&["g", "b", "a"]),
            ..Settings::default()
        };
        settings.set_device_shown("cpu", false, &all);
        assert_eq!(settings.shown, ids(&["g"]));
        settings.set_device_shown("cpu", true, &all);
        assert_eq!(settings.shown, ids(&["g", "a", "c"]), "its main readings");
        settings.set_device_shown("cpu", true, &all);
        assert_eq!(settings.shown, ids(&["g", "a", "c"]), "nothing twice");
    }

    #[test]
    fn hiding_the_first_default_keeps_the_others() {
        let mut settings = Settings::default();
        settings.set_shown(&SensorId("a".into()), false, &sensors());
        assert_eq!(settings.shown, ids(&["c"]));
    }

    #[test]
    fn showing_a_sensor_twice_lists_it_once() {
        let mut settings = Settings::default();
        settings.set_shown(&SensorId("a".into()), true, &sensors());
        assert_eq!(settings.shown, ids(&["a", "c"]));
    }

    #[test]
    fn moving_skips_over_sensors_the_user_cannot_see() {
        let mut settings = Settings {
            shown: ids(&["a", "unplugged", "c"]),
            ..Settings::default()
        };
        settings.move_shown(&SensorId("c".into()), true, &sensors());
        assert_eq!(visible(&settings), ["c", "a"]);
        assert_eq!(settings.shown.as_ref().unwrap().len(), 3);
        settings.move_shown(&SensorId("c".into()), true, &sensors());
        assert_eq!(visible(&settings), ["c", "a"], "already first");
        settings.move_shown(&SensorId("c".into()), false, &sensors());
        assert_eq!(visible(&settings), ["a", "c"]);
    }
}
