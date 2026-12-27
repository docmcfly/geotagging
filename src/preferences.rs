// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! The preferences dialog.

use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::glib;

use crate::i18n::tr;
use crate::settings::Settings;

pub fn show(parent: &impl IsA<gtk::Widget>, settings: &Rc<Settings>) {
    let dialog = adw::PreferencesDialog::builder().title(tr("Preferences")).build();

    let page = adw::PreferencesPage::builder()
        .title(tr("Appearance"))
        .icon_name("applications-graphics-symbolic")
        .build();

    let colors = adw::PreferencesGroup::builder()
        .title(tr("Panel colors"))
        .description(tr(
            "Photos on the map get a frame in the color of the panel they come from.",
        ))
        .build();
    for (panel, title) in [tr("Left panel"), tr("Right panel")].into_iter().enumerate() {
        let chooser = gtk::ColorDialog::builder().with_alpha(false).title(&title).build();
        let button = gtk::ColorDialogButton::builder()
            .dialog(&chooser)
            .rgba(&settings.panel_color(panel))
            .valign(gtk::Align::Center)
            .build();
        button.connect_rgba_notify(clone!(
            #[strong]
            settings,
            move |button| settings.set_panel_color(panel, &button.rgba())
        ));

        let row = adw::ActionRow::builder().title(&title).activatable_widget(&button).build();
        row.add_suffix(&button);
        colors.add(&row);
    }
    page.add(&colors);
    dialog.add(&page);

    dialog.present(Some(parent));
}
