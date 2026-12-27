//! Der Einstellungsdialog.

use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::glib;

use crate::settings::Settings;

pub fn show(parent: &impl IsA<gtk::Widget>, settings: &Rc<Settings>) {
    let dialog = adw::PreferencesDialog::builder().title("Einstellungen").build();

    let page = adw::PreferencesPage::builder()
        .title("Darstellung")
        .icon_name("applications-graphics-symbolic")
        .build();

    let colors = adw::PreferencesGroup::builder()
        .title("Panel-Farben")
        .description("Fotos auf der Karte werden mit der Farbe des Panels umrahmt, aus dem sie stammen.")
        .build();
    for (panel, title) in ["Linkes Panel", "Rechtes Panel"].into_iter().enumerate() {
        let chooser = gtk::ColorDialog::builder().with_alpha(false).title(title).build();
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

        let row = adw::ActionRow::builder().title(title).activatable_widget(&button).build();
        row.add_suffix(&button);
        colors.add(&row);
    }
    page.add(&colors);
    dialog.add(&page);

    dialog.present(Some(parent));
}
