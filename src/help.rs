// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! The help dialog: a few words and all mouse gestures and keys.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr;

/// A heading with its rows: what happens, and how to get there.
type Section = (String, Vec<(String, String)>);

fn sections() -> Vec<Section> {
    // `tr` needs a literal, otherwise `xgettext` does not find the text. Therefore
    // every call is written out.
    let pair = |what: String, how: String| (what, how);
    vec![
        (
            tr("Photos in a panel"),
            vec![
                pair(tr("Select"), tr("Click, with Ctrl or Shift for several")),
                pair(tr("Show on map"), tr("Double click or Enter")),
                pair(tr("View large (without coordinates)"), tr("Double click or Enter")),
                pair(tr("Context menu"), tr("Right click, Menu key or Shift+F10")),
            ],
        ),
        (
            tr("Map"),
            vec![
                pair(tr("Apply coordinates"), tr("Right click on the place")),
                pair(
                    tr("Apply the position of a marker"),
                    tr("Drag photos onto it"),
                ),
                pair(
                    tr("Create, edit or delete a favorite"),
                    tr("Context menu of a place or marker"),
                ),
                pair(
                    tr("Favorite buttons below the map"),
                    tr("Click to show, drag photos onto them, right click for the menu"),
                ),
                pair(tr("Fan out a group"), tr("Double click or Enter")),
                pair(tr("Close the fan"), tr("Escape or click on the map")),
                pair(tr("Reach the markers"), tr("Tab and Shift+Tab")),
                pair(tr("Context menu"), tr("Right click, Menu key or Shift+F10")),
                pair(tr("Move and zoom (map focused)"), tr("Arrow keys, + and -")),
            ],
        ),
        (
            tr("Large view"),
            vec![
                pair(tr("Zoom"), tr("Mouse wheel, + and -")),
                pair(tr("Fit to window / original size"), tr("0 / 1, or double click")),
                pair(tr("Move"), tr("Drag, arrow keys")),
                pair(tr("Previous / next photo"), tr("Page Up / Page Down, arrow keys")),
                pair(tr("Close"), tr("Escape")),
            ],
        ),
        (
            tr("General"),
            vec![
                pair(tr("Enter coordinates"), tr("Ctrl+G")),
                pair(tr("Preferences"), tr("Ctrl+,")),
                pair(tr("Help"), tr("F1")),
            ],
        ),
    ]
}

pub fn show(parent: &impl IsA<gtk::Widget>) {
    let page = adw::PreferencesPage::new();

    let introduction = adw::PreferencesGroup::builder()
        .description(glib::markup_escape_text(&tr(
            "Photos with coordinates appear on the map. To give photos a position, select them in a panel, right click the place on the map and choose “Apply coordinates…”. The files are changed directly and there is no undo.",
        )))
        .build();
    page.add(&introduction);

    for (title, rows) in sections() {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for (what, how) in rows {
            // Focusable, so that keyboard and screen reader can walk through the list.
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&what))
                .focusable(true)
                .build();
            let keys = gtk::Label::builder()
                .label(how)
                .wrap(true)
                .xalign(1.0)
                .max_width_chars(28)
                .build();
            keys.add_css_class("dim-label");
            row.add_suffix(&keys);
            group.add(&row);
        }
        page.add(&group);
    }

    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&page));
    adw::Dialog::builder()
        .title(tr("Help"))
        .content_width(620)
        .content_height(640)
        .child(&view)
        .build()
        .present(Some(parent));
}
