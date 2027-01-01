// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! The preferences dialog.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gio, glib};

use crate::i18n::tr;
use crate::settings::Settings;

/// Changes the root and folder of a panel.
type Opener = Rc<dyn Fn(PathBuf, PathBuf)>;

pub fn show(parent: &impl IsA<gtk::Widget>, settings: &Rc<Settings>, openers: &[Opener; 2]) {
    let dialog = adw::PreferencesDialog::builder().title(tr("Preferences")).build();

    let page = adw::PreferencesPage::builder()
        .title(tr("Appearance"))
        .icon_name("applications-graphics-symbolic")
        .build();

    let colors = adw::PreferencesGroup::builder()
        .title(tr("Panel colors"))
        .description(tr(
            "The left half of a marker frame shows the color of the left panel, the right half that of the right panel, if photos from it are there.",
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

    let folders_page = adw::PreferencesPage::builder()
        .title(tr("Folders"))
        .icon_name("folder-symbolic")
        .build();
    for (panel, title) in [tr("Left panel"), tr("Right panel")].into_iter().enumerate() {
        folders_page.add(&folder_group(&title, panel, settings, &openers[panel]));
    }
    dialog.add(&folders_page);

    dialog.present(Some(parent));
}

/// The two folders of one panel. A change is applied to the panel at once.
fn folder_group(
    title: &str,
    panel: usize,
    settings: &Rc<Settings>,
    open: &Opener,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(title)
        .description(tr("The panel shows these folders again at the next start."))
        .build();
    let root_row = adw::ActionRow::builder().title(tr("Root folder")).build();
    let current_row = adw::ActionRow::builder().title(tr("Shown folder")).build();
    let rows = [root_row.clone(), current_row.clone()];

    // Writes the stored paths into the rows.
    let refresh: Rc<dyn Fn()> = {
        let settings = Rc::clone(settings);
        Rc::new(move || {
            let folders = settings.folders(panel);
            for (row, path) in rows.iter().zip([folders.root, folders.current]) {
                let text = path.map_or_else(|| tr("None yet"), |p| p.display().to_string());
                row.set_subtitle(&glib::markup_escape_text(&text));
            }
        })
    };
    refresh();

    for (row, is_root) in [(&root_row, true), (&current_row, false)] {
        let button = gtk::Button::builder()
            .icon_name("folder-open-symbolic")
            .tooltip_text(tr("Choose folder"))
            .valign(gtk::Align::Center)
            .build();
        button.connect_clicked(clone!(
            #[strong]
            settings,
            #[strong]
            open,
            #[strong]
            refresh,
            move |button| choose(button, panel, is_root, &settings, &open, &refresh)
        ));
        row.add_suffix(&button);
        row.set_activatable_widget(Some(&button));
        group.add(row);
    }
    group
}

fn choose(
    button: &gtk::Button,
    panel: usize,
    is_root: bool,
    settings: &Rc<Settings>,
    open: &Opener,
    refresh: &Rc<dyn Fn()>,
) {
    let folders = settings.folders(panel);
    let start = if is_root {
        folders.root.clone()
    } else {
        folders.current.or(folders.root.clone())
    };
    let dialog = gtk::FileDialog::builder()
        .title(tr("Choose folder"))
        .build();
    if let Some(start) = start {
        dialog.set_initial_folder(Some(&gio::File::for_path(start)));
    }

    let (open, refresh) = (Rc::clone(open), Rc::clone(refresh));
    let parent = button.root().and_downcast::<gtk::Window>();
    dialog.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        let Some(path) = result.ok().and_then(|folder| folder.path()) else {
            return; // cancelled
        };
        // A folder outside the root becomes the root as well.
        let root = folders
            .root
            .filter(|root| !is_root && path.starts_with(root))
            .unwrap_or_else(|| path.clone());
        open(root, path);
        refresh();
    });
}
