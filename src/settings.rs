// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! User settings, stored in a simple INI file
//! (`~/.config/geotagging/settings.ini`), read and written with `glib::KeyFile`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gdk, glib};

/// Two panels: left (0) and right (1).
pub const PANEL_COUNT: usize = 2;
const KEYS: [&str; PANEL_COUNT] = ["west", "east"];
const DEFAULT_COLORS: [&str; PANEL_COUNT] = ["#3584e4", "#ff7800"];

pub struct Settings {
    colors: RefCell<[gdk::RGBA; PANEL_COUNT]>,
    path: PathBuf,
    /// Only present with a display (there is none in tests).
    provider: Option<gtk::CssProvider>,
}

fn default_color(panel: usize) -> gdk::RGBA {
    gdk::RGBA::parse(DEFAULT_COLORS[panel]).expect("valid default color")
}

/// CSS that applies the panel colors to the widgets:
///   - `panel-N` on the marker frame and tip (the photo comes from panel N)
///   - `panel-accent-N` as a colored line below the panel's header bar
fn colors_css(colors: &[gdk::RGBA]) -> String {
    colors
        .iter()
        .enumerate()
        .map(|(i, color)| {
            let c = color.to_str();
            format!(
                ".photo-marker-frame.panel-{i} {{ background: {c}; }}
                 .photo-marker-tip.panel-{i} {{ color: {c}; }}
                 .panel-accent-{i} {{ border-bottom: 3px solid {c}; }}\n"
            )
        })
        .collect()
}

impl Settings {
    pub fn load() -> Rc<Self> {
        Self::load_from(glib::user_config_dir().join("geotagging").join("settings.ini"))
    }

    pub fn load_from(path: PathBuf) -> Rc<Self> {
        // If the file is missing or broken, the defaults apply.
        let file = glib::KeyFile::new();
        let _ = file.load_from_file(&path, glib::KeyFileFlags::NONE);

        let colors = std::array::from_fn(|i| {
            file.string("colors", KEYS[i])
                .ok()
                .and_then(|text| gdk::RGBA::parse(text.as_str()).ok())
                .unwrap_or_else(|| default_color(i))
        });

        // Without a display (tests) there is nothing to style.
        let provider = gdk::Display::default().map(|display| {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            provider
        });

        let settings = Rc::new(Self {
            colors: RefCell::new(colors),
            path,
            provider,
        });
        settings.apply_css();
        settings
    }

    pub fn panel_color(&self, panel: usize) -> gdk::RGBA {
        self.colors.borrow()[panel]
    }

    /// Sets the color, saves it and recolors all affected widgets.
    pub fn set_panel_color(&self, panel: usize, color: &gdk::RGBA) {
        self.colors.borrow_mut()[panel] = *color;
        self.apply_css();
        self.save();
    }

    fn apply_css(&self) {
        // Reload: GTK redraws all widgets that carry the affected classes.
        if let Some(provider) = &self.provider {
            provider.load_from_string(&colors_css(&*self.colors.borrow()));
        }
    }

    fn save(&self) {
        let file = glib::KeyFile::new();
        for (i, color) in self.colors.borrow().iter().enumerate() {
            file.set_string("colors", KEYS[i], &color.to_str());
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = file.save_to_file(&self.path) {
            eprintln!("Could not save the settings: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_saved_and_loaded() {
        let dir = std::env::temp_dir().join(format!("geotagging-settings-{}", std::process::id()));
        let path = dir.join("settings.ini");

        let settings = Settings::load_from(path.clone());
        assert_eq!(settings.panel_color(0), default_color(0)); // no file: defaults
        let red = gdk::RGBA::new(1.0, 0.0, 0.0, 1.0);
        settings.set_panel_color(1, &red);

        let again = Settings::load_from(path);
        assert_eq!(again.panel_color(1), red);
        assert_eq!(again.panel_color(0), default_color(0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn css_mentions_every_panel() {
        let css = colors_css(&[default_color(0), default_color(1)]);
        for i in 0..2 {
            assert!(css.contains(&format!(".panel-{i}")));
            assert!(css.contains(&format!(".panel-accent-{i}")));
        }
    }
}
