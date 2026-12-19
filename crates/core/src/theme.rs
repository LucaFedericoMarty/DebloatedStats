//! Colours, fonts and spacing.

use crate::files::write_atomic;
use crate::settings::Notice;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// A colour written as `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let digits = text
            .strip_prefix('#')
            .filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        let value = digits
            .and_then(|d| u32::from_str_radix(d, 16).ok())
            .ok_or_else(|| format!("{text:?} is not a colour like #4fb3a5"))?;
        let [_, red, green, blue] = value.to_be_bytes();
        Ok(Color([red, green, blue]))
    }
}

impl From<Color> for String {
    fn from(Color([red, green, blue]): Color) -> String {
        format!("#{red:02x}{green:02x}{blue:02x}")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub text: Color,
    pub background: Color,
    pub accent: Color,
    pub warning: Color,
    /// Name of an installed font. `None` uses the built-in one.
    pub font: Option<String>,
    pub text_size: f32,
    pub spacing: f32,
    pub graphs: bool,
}

impl Theme {
    pub fn dark() -> Theme {
        Theme {
            text: Color([0xe6, 0xe6, 0xe6]),
            background: Color([0x16, 0x18, 0x1d]),
            accent: Color([0x4f, 0xb3, 0xa5]),
            warning: Color([0xf0, 0x8c, 0x4a]),
            font: None,
            text_size: 14.0,
            spacing: 8.0,
            graphs: true,
        }
    }

    pub fn light() -> Theme {
        Theme {
            text: Color([0x1f, 0x23, 0x28]),
            background: Color([0xfa, 0xfa, 0xf8]),
            accent: Color([0x1b, 0x7f, 0x72]),
            warning: Color([0xb4, 0x4d, 0x12]),
            ..Theme::dark()
        }
    }

    fn built_in(name: &str) -> Option<Theme> {
        match name {
            "dark" => Some(Theme::dark()),
            "light" => Some(Theme::light()),
            _ => None,
        }
    }

    /// Loads a built-in theme, or one saved in `folder`. Never fails.
    pub fn load(folder: &Path, name: &str) -> (Theme, Option<Notice>) {
        if let Some(theme) = Theme::built_in(name) {
            return (theme, None);
        }
        let loaded = theme_file(folder, name)
            .and_then(fs::read_to_string)
            .and_then(|text| toml::from_str::<Theme>(&text).map_err(io::Error::other));
        match loaded {
            Ok(mut theme) => {
                let defaults = Theme::dark();
                theme.text_size = limit(theme.text_size, 8.0, 40.0, defaults.text_size);
                theme.spacing = limit(theme.spacing, 0.0, 40.0, defaults.spacing);
                (theme, None)
            }
            Err(e) => {
                let notice =
                    format!("Could not use the theme \"{name}\": {e}. Using the dark one.");
                (Theme::dark(), Some(Notice(notice)))
            }
        }
    }

    pub fn save(&self, folder: &Path, name: &str) -> io::Result<()> {
        if Theme::built_in(name).is_some() {
            let reason = "built-in themes cannot be replaced; choose another name";
            return Err(io::Error::new(ErrorKind::InvalidInput, reason));
        }
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write_atomic(&theme_file(folder, name)?, text.as_bytes())
    }

    /// A name for a new theme that is not taken yet.
    pub fn free_name(folder: &Path) -> String {
        let taken = Theme::names(folder);
        let numbered = (2..).map(|n| format!("My theme {n}"));
        std::iter::once("My theme".to_string())
            .chain(numbered)
            .find(|name| !taken.contains(name))
            .unwrap_or_default()
    }

    pub fn is_built_in(name: &str) -> bool {
        Theme::built_in(name).is_some()
    }

    /// Built-in themes first, then saved ones by name.
    pub fn names(folder: &Path) -> Vec<String> {
        let mut saved: Vec<String> = fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".toml")?.to_string()))
            .filter(|name| Theme::built_in(name).is_none() && theme_file(folder, name).is_ok())
            .collect();
        saved.sort();
        ["dark", "light"]
            .into_iter()
            .map(String::from)
            .chain(saved)
            .collect()
    }
}

fn limit(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_nan() {
        default
    } else {
        value.clamp(min, max)
    }
}

/// Only plain names are allowed, so a theme cannot point outside its folder.
fn theme_file(folder: &Path, name: &str) -> io::Result<PathBuf> {
    let plain = !name.trim().is_empty()
        && !name.starts_with('.')
        && !name.contains(|c: char| c.is_control() || "/\\:*?\"<>|".contains(c));
    if !plain {
        let reason = format!("{name:?} cannot be used as a theme name");
        return Err(io::Error::new(ErrorKind::InvalidInput, reason));
    }
    Ok(folder.join(format!("{name}.toml")))
}

impl Default for Theme {
    fn default() -> Self {
        Theme::dark()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_saved_theme_comes_back_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("themes");
        let theme = Theme {
            accent: Color([0xff, 0x00, 0x7f]),
            font: Some("JetBrains Mono".into()),
            text_size: 18.0,
            graphs: false,
            ..Theme::light()
        };
        theme.save(&folder, "Neón 2").unwrap();
        assert_eq!(Theme::load(&folder, "Neón 2"), (theme, None));
        assert!(
            fs::read_to_string(folder.join("Neón 2.toml"))
                .unwrap()
                .contains("\"#ff007f\"")
        );
        assert_eq!(Theme::names(&folder), ["dark", "light", "Neón 2"]);
    }

    #[test]
    fn a_new_theme_never_takes_an_existing_name() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Theme::free_name(dir.path()), "My theme");
        Theme::dark().save(dir.path(), "My theme").unwrap();
        Theme::dark().save(dir.path(), "My theme 2").unwrap();
        assert_eq!(Theme::free_name(dir.path()), "My theme 3");
    }

    #[test]
    fn built_in_themes_need_no_files() {
        let nowhere = Path::new("/nonexistent");
        assert_eq!(Theme::load(nowhere, "light"), (Theme::light(), None));
        assert_eq!(Theme::names(nowhere), ["dark", "light"]);
    }

    #[test]
    fn a_partial_theme_fills_in_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("mine.toml"), "accent = \"#102030\"\n").unwrap();
        let expected = Theme {
            accent: Color([0x10, 0x20, 0x30]),
            ..Theme::dark()
        };
        assert_eq!(Theme::load(dir.path(), "mine"), (expected, None));
    }

    #[test]
    fn a_bad_or_missing_theme_falls_back_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["#12345", "#gggggg", "red", "#ééé"] {
            fs::write(dir.path().join("bad.toml"), format!("text = \"{bad}\"\n")).unwrap();
            let (theme, notice) = Theme::load(dir.path(), "bad");
            assert_eq!(theme, Theme::dark(), "{bad}");
            assert!(notice.unwrap().0.contains("bad"));
        }
        assert!(Theme::load(dir.path(), "gone").1.is_some());
    }

    #[test]
    fn sizes_stay_usable() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("huge.toml"),
            "text_size = 900.0\nspacing = -4.0\n",
        )
        .unwrap();
        let theme = Theme::load(dir.path(), "huge").0;
        assert_eq!((theme.text_size, theme.spacing), (40.0, 0.0));
        fs::write(
            dir.path().join("tiny.toml"),
            "text_size = 1.0\nspacing = nan\n",
        )
        .unwrap();
        let theme = Theme::load(dir.path(), "tiny").0;
        assert_eq!((theme.text_size, theme.spacing), (8.0, 8.0));
    }

    #[test]
    fn a_theme_cannot_be_saved_outside_its_folder_or_over_a_built_in() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("themes");
        for name in ["../evil", "a/b", "", "  ", ".hidden", "dark", "light"] {
            assert!(Theme::dark().save(&folder, name).is_err(), "{name:?}");
        }
        assert!(!dir.path().join("evil.toml").exists());
    }
}
