// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! User settings, stored in a simple INI file
//! (`~/.config/geotagging/settings.ini`), read and written with `glib::KeyFile`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::{gdk, glib};

use crate::favorites::{self, Favorite};
use crate::photo::SortOrder;

/// Two panels: left (0) and right (1).
pub const PANEL_COUNT: usize = 2;
const KEYS: [&str; PANEL_COUNT] = ["west", "east"];
const DEFAULT_COLORS: [&str; PANEL_COUNT] = ["#3584e4", "#ff7800"];

/// The folders of a panel: the root of its tree and the folder whose photos it
/// shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folders {
    pub root: Option<PathBuf>,
    pub current: Option<PathBuf>,
}

pub struct Settings {
    folders: RefCell<[Folders; PANEL_COUNT]>,
    sort: RefCell<[SortOrder; PANEL_COUNT]>,
    colors: RefCell<[gdk::RGBA; PANEL_COUNT]>,
    favorites: RefCell<Vec<Favorite>>,
    path: PathBuf,
    /// Only present with a display (there is none in tests).
    provider: Option<gtk::CssProvider>,
}

fn default_color(panel: usize) -> gdk::RGBA {
    gdk::RGBA::parse(DEFAULT_COLORS[panel]).expect("valid default color")
}

/// CSS that applies the panel colors to the widgets:
///   - `panel-N` on the marker frame and tip (a photo comes from panel N). The left
///     half of the frame belongs to the left panel, the right half to the right one.
///     The tip sits on the left and therefore follows the left panel.
///   - `panel-accent-N` as a colored line below the panel's header bar
fn colors_css(colors: &[gdk::RGBA]) -> String {
    let [left, right] = colors else {
        unreachable!("one color per panel");
    };
    let (left, right) = (left.to_str(), right.to_str());
    // A gradient with two hard stops gives two halves. The last rule is the most
    // specific one and wins for markers with photos from both panels.
    let halves = |a: &str, b: &str| format!("linear-gradient(to right, {a} 50%, {b} 50%)");
    format!(
        ".photo-marker-frame.panel-0 {{ background: {}; }}
         .photo-marker-frame.panel-1 {{ background: {}; }}
         .photo-marker-frame.panel-0.panel-1 {{ background: {}; }}
         .photo-marker-tip.panel-0 {{ color: {left}; }}
         .panel-accent-0 {{ border-bottom: 3px solid {left}; }}
         .panel-accent-1 {{ border-bottom: 3px solid {right}; }}\n",
        halves(&left, "white"),
        halves("white", &right),
        halves(&left, &right),
    )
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

        let folder = |key: String| {
            file.string("folders", &key)
                .ok()
                .map(|text| PathBuf::from(text.as_str()))
        };
        let folders = std::array::from_fn(|i| Folders {
            root: folder(format!("{}_root", KEYS[i])),
            current: folder(format!("{}_current", KEYS[i])),
        });
        let sort = std::array::from_fn(|i| {
            file.string("sort", KEYS[i])
                .map(|text| SortOrder::from_key(&text))
                .unwrap_or_default()
        });

        // One group per favorite, numbered from 0. An incomplete one ends the list.
        let favorites = (0..)
            .map_while(|i| {
                let group = format!("favorite-{i}");
                Some(Favorite {
                    emoji: file.string(&group, "emoji").ok()?.to_string(),
                    name: file.string(&group, "name").ok()?.to_string(),
                    lat: file.double(&group, "lat").ok()?,
                    lon: file.double(&group, "lon").ok()?,
                })
            })
            .collect();

        // Without a display (tests) there is nothing to style.
        let provider = gdk::Display::default().map(|display| {
            let provider = gtk::CssProvider::new();
            // One step above the marker CSS: between providers of equal priority
            // the one added later wins, however specific the selectors are. The
            // white default of the markers would hide the panel colors.
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
            provider
        });

        let settings = Rc::new(Self {
            folders: RefCell::new(folders),
            sort: RefCell::new(sort),
            colors: RefCell::new(colors),
            favorites: RefCell::new(favorites),
            path,
            provider,
        });
        settings.apply_css();
        settings
    }

    pub fn folders(&self, panel: usize) -> Folders {
        self.folders.borrow()[panel].clone()
    }

    pub fn set_folders(&self, panel: usize, folders: Folders) {
        self.folders.borrow_mut()[panel] = folders;
        self.save();
    }

    pub fn sort_order(&self, panel: usize) -> SortOrder {
        self.sort.borrow()[panel]
    }

    pub fn set_sort_order(&self, panel: usize, order: SortOrder) {
        self.sort.borrow_mut()[panel] = order;
        self.save();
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

    pub fn favorites(&self) -> Vec<Favorite> {
        self.favorites.borrow().clone()
    }

    /// Refused (`false`) if there already is a favorite at this place.
    pub fn add_favorite(&self, favorite: Favorite) -> bool {
        if favorites::near(&self.favorites.borrow(), (favorite.lat, favorite.lon)).is_some() {
            return false;
        }
        self.favorites.borrow_mut().push(favorite);
        self.save();
        true
    }

    pub fn rename_favorite(&self, index: usize, emoji: String, name: String) {
        if let Some(favorite) = self.favorites.borrow_mut().get_mut(index) {
            favorite.emoji = emoji;
            favorite.name = name;
        }
        self.save();
    }

    pub fn remove_favorite(&self, index: usize) {
        if index < self.favorites.borrow().len() {
            self.favorites.borrow_mut().remove(index);
        }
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
        for (i, folders) in self.folders.borrow().iter().enumerate() {
            for (name, path) in [("root", &folders.root), ("current", &folders.current)] {
                // A key file holds text only: a path that is not UTF-8 is not remembered.
                if let Some(path) = path.as_ref().and_then(|p| p.to_str()) {
                    file.set_string("folders", &format!("{}_{name}", KEYS[i]), path);
                }
            }
        }
        for (i, order) in self.sort.borrow().iter().enumerate() {
            file.set_string("sort", KEYS[i], order.key());
        }
        for (i, favorite) in self.favorites.borrow().iter().enumerate() {
            let group = format!("favorite-{i}");
            file.set_string(&group, "emoji", &favorite.emoji);
            file.set_string(&group, "name", &favorite.name);
            file.set_double(&group, "lat", favorite.lat);
            file.set_double(&group, "lon", favorite.lon);
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = file.save_to_file(&self.path) {
            glib::g_warning!("geotagging", "Could not save the settings: {error}");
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
    fn folders_and_sorting_are_saved_and_loaded() {
        let dir = std::env::temp_dir().join(format!("geotagging-folders-{}", std::process::id()));
        let path = dir.join("settings.ini");

        let settings = Settings::load_from(path.clone());
        assert_eq!(settings.folders(0), Folders::default());
        let folders = Folders {
            root: Some(PathBuf::from("/photos")),
            current: Some(PathBuf::from("/photos/2026/Ärger; #1")),
        };
        settings.set_folders(1, folders.clone());
        settings.set_sort_order(0, SortOrder::Date);

        let again = Settings::load_from(path);
        assert_eq!(again.folders(1), folders);
        assert_eq!(again.folders(0), Folders::default());
        assert_eq!(again.sort_order(0), SortOrder::Date);
        assert_eq!(again.sort_order(1), SortOrder::Name);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn favorites_are_saved_and_loaded() {
        let dir = std::env::temp_dir().join(format!("geotagging-favorites-{}", std::process::id()));
        let path = dir.join("settings.ini");
        let place = |lat, name: &str| Favorite {
            emoji: "🏠".into(),
            name: name.into(),
            lat,
            lon: 9.7386,
        };

        let settings = Settings::load_from(path.clone());
        assert!(settings.add_favorite(place(52.3745, "Kröpcke; #1")));
        assert!(!settings.add_favorite(place(52.37455, "too close")));
        assert!(settings.add_favorite(place(52.38, "")));
        settings.rename_favorite(1, "🚉".into(), "Station".into());

        let again = Settings::load_from(path.clone());
        assert_eq!(again.favorites(), settings.favorites());
        assert_eq!(again.favorites()[1].title(), "🚉 Station");

        again.remove_favorite(0);
        assert_eq!(Settings::load_from(path).favorites().len(), 1);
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
