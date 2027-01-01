// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Favorite places: an emoji, an optional name and a position. The map treats
//! them like photos which lead their group (see `map_view`).

use adw::prelude::*;

use crate::grouping;
use crate::i18n::{tr, tr_f};
use crate::map_view::GROUP_RADIUS_M;

/// Preselected in the dialog, so that a favorite can be saved right away.
const DEFAULT_EMOJI: &str = "⭐";

#[derive(Clone, Debug, PartialEq)]
pub struct Favorite {
    pub emoji: String,
    /// May be empty.
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

impl Favorite {
    /// Emoji and name, as far as there is one.
    pub fn title(&self) -> String {
        format!("{} {}", self.emoji, self.name).trim_end().to_string()
    }
}

/// The favorite within the grouping radius of `position`. Favorites keep more
/// than this distance from each other, so each one leads a group of its own.
pub fn near(favorites: &[Favorite], position: (f64, f64)) -> Option<usize> {
    favorites
        .iter()
        .enumerate()
        .map(|(i, f)| (i, grouping::distance_m((f.lat, f.lon), position)))
        .filter(|&(_, distance)| distance <= GROUP_RADIUS_M)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Dialog for emoji and name. `save` gets both; `current` is the favorite being
/// edited, `None` for a new one.
pub fn edit(
    parent: &impl IsA<gtk::Widget>,
    current: Option<&Favorite>,
    save: impl Fn(String, String) + 'static,
) {
    let emoji = current.map_or(DEFAULT_EMOJI, |f| f.emoji.as_str());
    let button = gtk::MenuButton::builder()
        .label(emoji)
        .tooltip_text(tr("Choose a symbol"))
        .build();
    // GTK brings the emoji picker with it.
    let chooser = gtk::EmojiChooser::new();
    chooser.connect_emoji_picked({
        let button = button.downgrade();
        move |_, emoji| {
            if let Some(button) = button.upgrade() {
                button.set_label(emoji);
            }
        }
    });
    button.set_popover(Some(&chooser));

    let name = gtk::Entry::builder()
        .placeholder_text(tr("Name (optional)"))
        .text(current.map_or("", |f| f.name.as_str()))
        .hexpand(true)
        .activates_default(true)
        .build();
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&button);
    row.append(&name);

    let title = if current.is_some() {
        tr("Edit favorite")
    } else {
        tr("New favorite")
    };
    let dialog = adw::AlertDialog::new(Some(&title), None);
    dialog.set_extra_child(Some(&row));
    dialog.add_responses(&[("cancel", &tr("Cancel")), ("save", &tr("Save"))]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("save"));
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("save"), move |_, _| {
        let emoji = button.label().unwrap_or_default();
        save(emoji.to_string(), name.text().trim().to_string());
    });
    dialog.present(Some(parent));
}

/// Asks before a favorite is deleted.
pub fn confirm_delete(
    parent: &impl IsA<gtk::Widget>,
    favorite: &Favorite,
    delete: impl Fn() + 'static,
) {
    let body = tr_f(
        "The favorite “{name}” is removed. Photos are not changed.",
        &[("name", &favorite.title())],
    );
    let dialog = adw::AlertDialog::new(Some(&tr("Delete favorite?")), Some(&body));
    dialog.add_responses(&[("cancel", &tr("Cancel")), ("delete", &tr("Delete"))]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("delete"), move |_, _| delete());
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_favorite_is_found_within_the_radius_only() {
        let home = Favorite {
            emoji: "🏠".into(),
            name: String::new(),
            lat: 52.3745,
            lon: 9.7386,
        };
        let list = [home];
        // 0.00005 degrees of latitude are about 5.6 m, 0.0002 about 22 m.
        assert_eq!(near(&list, (52.37455, 9.7386)), Some(0));
        assert_eq!(near(&list, (52.3747, 9.7386)), None);
        assert_eq!(list[0].title(), "🏠");
    }
}
