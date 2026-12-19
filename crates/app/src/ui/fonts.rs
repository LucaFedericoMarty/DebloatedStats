//! Fonts installed on this PC.

use fontdb::{Database, Family, Query};

fn installed() -> Database {
    let mut fonts = Database::new();
    fonts.load_system_fonts();
    fonts
}

/// Names of the installed font families, sorted.
pub fn families() -> Vec<String> {
    let fonts = installed();
    let mut names: Vec<String> = fonts
        .faces()
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        // Names starting with a dot are meant for the system only.
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

pub fn load(family: &str) -> Option<egui::FontData> {
    let fonts = installed();
    let query = Query {
        families: &[Family::Name(family)],
        ..Query::default()
    };
    let id = fonts.query(&query)?;
    fonts.with_face_data(id, |data, index| {
        let mut font = egui::FontData::from_owned(data.to_vec());
        font.index = index;
        font
    })
}
