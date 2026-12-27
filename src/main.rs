// Vorübergehend: Photo und find_jpegs werden erst in den nächsten Schritten
// benutzt. Ohne diese Zeile meldet der Compiler sie als "unused".
#![allow(dead_code)]

mod apply_dialog;
mod gps_writer;
mod group_dialog;
mod grouping;
mod locate;
mod map_view;
mod photo; // bindet src/photo.rs als Modul ein (Java: Package/Klasse)
mod photo_object;
mod photo_panel;
mod preferences;
mod settings;
mod thumbnails;

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gio, glib};

const APP_ID: &str = "net.cylancer.Geotagging";

/// Java: public static void main(String[] args)
///
/// `glib::ExitCode` ist der Rückgabewert der GTK-Hauptschleife (Exit-Code
/// des Prozesses). `main` darf in Rust etwas zurückgeben.
fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();

    // Java: app.addActivateListener(a -> buildUi(a));
    //
    // `connect_activate` bekommt einen Closure (Lambda). `build_ui` ist eine
    // normale Funktion, und Rust erlaubt es, sie direkt als Callback zu
    // übergeben, weil ihre Signatur `Fn(&Application)` passt.
    app.connect_activate(build_ui);

    app.run()
}

fn build_ui(app: &adw::Application) {
    // Einstellungen laden (und die Panel-Farben als CSS bereitstellen), bevor
    // Panels und Karte gebaut werden.
    let settings = settings::Settings::load();

    // --- CENTER: die Karte ---
    let map = map_view::PhotoMap::new();

    // --- WEST und EAST: zwei unabhängige Foto-Panels ---
    let west = photo_panel::photo_panel(0);
    let east = photo_panel::photo_panel(1);

    // Klick auf ein Foto im Panel: Karte darauf zentrieren.
    for panel in [&west, &east] {
        panel.connect_photo_clicked(clone!(
            #[weak]
            map,
            move |photo| map.focus_photo(photo)
        ));
    }

    // Die Karte soll die Fotos BEIDER Panels zeigen. Statt an zwei Modellen
    // zu lauschen, legen wir sie zu einem zusammen:
    //   ListStore (enthält die beiden Stores)  ->  FlattenListModel (eine Liste)
    // Das FlattenListModel meldet jede Änderung in einem der beiden Stores
    // weiter. So gibt es nur EINEN Listener, und keine zwei Stores, die sich
    // gegenseitig festhalten (Referenzzyklus).
    let sources = gio::ListStore::new::<gio::ListStore>();
    sources.append(&west.store);
    sources.append(&east.store);
    let all_photos = gtk::FlattenListModel::new(Some(sources));

    // `#[weak]` an einem Widget (die Karte) im Closure, den ein anderes Objekt
    // (das Modell) hält: das Modell soll die Karte nicht am Leben halten.
    //
    // Beim Laden eines Ordners kommen die Fotos häppchenweise. Die Karte soll
    // erst reagieren, wenn eine Weile nichts mehr dazugekommen ist (Entprellen,
    // "debounce"): Jede Änderung zählt hoch und startet einen Timer, und nur der
    // Timer der LETZTEN Änderung führt etwas aus. So wird der Kartenausschnitt
    // einmal am Ende gesetzt und nicht ständig verschoben. Das ständige
    // Verschieben bricht laufende Kachel-Anfragen ab (leere oder unscharfe Karte).
    let change_counter = Rc::new(Cell::new(0u32));
    all_photos.connect_items_changed(clone!(
        #[weak]
        map,
        move |model, _position, _removed, _added| {
            let this_change = change_counter.get() + 1;
            change_counter.set(this_change);

            let model = model.clone();
            let change_counter = Rc::clone(&change_counter);
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(500),
                clone!(
                    #[weak]
                    map,
                    move || {
                        // Danach kam noch eine Änderung: deren Timer ist zuständig.
                        if change_counter.get() == this_change {
                            map.show_photos(model.upcast_ref());
                        }
                    }
                ),
            );
        }
    ));

    // Wem gehört `all_photos`? Bisher nur dieser Variable, und die endet mit
    // der Funktion. In Java hielte der GC das Objekt, solange der Listener
    // darauf zeigt. Rust gibt es am Ende des Blocks frei, und die Karte würde
    // nie mehr aktualisiert. Deshalb hängen wir das Modell an die Karte: der
    // Closure besitzt es, und der Closure lebt so lange wie das Widget.
    // (Die Zeile im Closure ist nötig, damit er `all_photos` überhaupt benutzt
    // und damit mitnimmt.)
    let keep_alive = all_photos.clone();
    map.widget().connect_destroy(move |_| {
        let _keep_alive = &keep_alive;
    });

    // Ziele für "Koordinaten übernehmen": die ausgewählten Fotos ohne GPS aus
    // beiden Panels. Die Karte kennt die Panels nicht, sie fragt nur nach der
    // Zahl. Jeder Closure besitzt Kopien der Auswahl-Objekte (`clone()` kopiert
    // nur die Referenz).
    let count_targets = {
        let (west, east) = (west.selection.clone(), east.selection.clone());
        move || {
            photo_panel::selected_without_gps(&west).len()
                + photo_panel::selected_without_gps(&east).len()
        }
    };
    map.set_target_counter(count_targets.clone());

    // Anzeige in der Kopfleiste, wie viele Fotos gerade Ziel wären.
    let target_label = gtk::Label::builder().css_classes(["dim-label"]).build();
    let update_label = {
        let (label, count) = (target_label.clone(), count_targets);
        move || {
            let n = count();
            label.set_text(&match n {
                0 => "Keine Fotos ohne GPS ausgewählt".to_string(),
                1 => "1 Foto ohne GPS ausgewählt".to_string(),
                n => format!("{n} Fotos ohne GPS ausgewählt"),
            });
        }
    };
    update_label();
    for selection in [&west.selection, &east.selection] {
        let update_label = update_label.clone();
        selection.connect_selection_changed(move |_, _, _| update_label());
    }

    // "Koordinaten übernehmen…": erst den Bestätigungsdialog zeigen, bei
    // "Übernehmen" in die Dateien schreiben.
    map.connect_apply_coordinates(clone!(
        #[weak]
        map,
        #[strong]
        all_photos,
        #[strong]
        update_label,
        #[strong(rename_to = west_selection)]
        west.selection,
        #[strong(rename_to = east_selection)]
        east.selection,
        move |lat, lon| {
            let mut targets = photo_panel::selected_without_gps(&west_selection);
            targets.extend(photo_panel::selected_without_gps(&east_selection));
            if targets.is_empty() {
                return;
            }
            let parent = map.widget().clone();
            let on_confirm = clone!(
                #[weak]
                map,
                #[strong]
                all_photos,
                #[strong]
                update_label,
                #[strong]
                parent,
                move |photos: &[photo_object::PhotoObject], lat: f64, lon: f64| {
                    write_coordinates(&parent, photos, lat, lon);
                    // Marker neu aufbauen (ohne die Karte zu verschieben) und
                    // die Zahl der Ziele in der Kopfleiste neu berechnen. Das
                    // GPS-Symbol im Panel aktualisiert sich selbst.
                    map.refresh_photos(all_photos.upcast_ref());
                    update_label();
                }
            );
            apply_dialog::confirm(&parent, targets, lat, lon, on_confirm);
        }
    ));

    // BorderLayout gibt es nicht. Stattdessen verschachteln wir zwei
    // SplitViews: innen (Karte + rechtes Panel), außen (+ linkes Panel).
    let east_split = adw::OverlaySplitView::builder()
        .sidebar_position(gtk::PackType::End) // Sidebar rechts statt links
        .sidebar(&east.widget)
        .content(map.widget())
        .min_sidebar_width(320.0)
        .max_sidebar_width(480.0)
        .build();

    let west_split = adw::OverlaySplitView::builder()
        .sidebar(&west.widget)
        .content(&east_split)
        .min_sidebar_width(320.0)
        .max_sidebar_width(480.0)
        .build();

    // Kopfleiste mit je einem Schalter pro Seitenleiste
    let header = adw::HeaderBar::new();
    // Hauptmenü rechts in der Kopfleiste.
    let menu = gio::Menu::new();
    menu.append(Some("Einstellungen"), Some("app.preferences"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .build();
    header.set_title_widget(Some(&target_label));
    header.pack_start(&sidebar_toggle(&west_split, "sidebar-show-symbolic"));
    header.pack_end(&sidebar_toggle(&east_split, "sidebar-show-right-symbolic"));
    header.pack_end(&menu_button);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&west_split));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Geotagging")
        .default_width(1300)
        .default_height(750)
        .content(&toolbar)
        .build();

    // Einstellungen: Aktion `app.preferences` (Menü und Strg+Komma).
    let preferences = gio::SimpleAction::new("preferences", None);
    preferences.connect_activate(clone!(
        #[weak]
        window,
        #[strong]
        settings,
        move |_, _| preferences::show(&window, &settings)
    ));
    app.add_action(&preferences);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);

    window.present();

    // Startansicht, solange kein Ordner gewählt ist: erst grob nach der Zeitzone
    // (400 km breit), dann genauer, sobald das System den Standort verrät (100 km).
    let (lat, lon) = locate::timezone_position();
    map.show_start_view(lat, lon, 400.0);
    glib::spawn_future_local(clone!(
        #[weak]
        map,
        async move {
            if let Some((lat, lon)) = locate::current_location().await
                && !map.has_photos()
            {
                map.show_start_view(lat, lon, 100.0);
            }
        }
    ));
}

/// Schreibt die Koordinate in alle Fotos. Gelingt es, merkt sich das
/// `PhotoObject` die Position. Misslingt es bei einzelnen, zeigt ein Dialog
/// welche und warum. Die anderen sind trotzdem geschrieben.
fn write_coordinates(
    parent: &impl IsA<gtk::Widget>,
    photos: &[photo_object::PhotoObject],
    lat: f64,
    lon: f64,
) {
    let mut failures: Vec<String> = Vec::new();
    for photo in photos {
        // Das geliehene `Ref` muss vor `set_gps` wieder weg sein: Pfad kopieren.
        let path = photo.photo().path.clone();
        match gps_writer::write_gps(&path, lat, lon) {
            Ok(()) => photo.set_gps(lat, lon),
            Err(error) => failures.push(format!("{}: {error}", photo.photo().file_name())),
        }
    }

    if !failures.is_empty() {
        let dialog = adw::AlertDialog::builder()
            .heading("Nicht alle Fotos konnten geschrieben werden")
            .body(failures.join("\n"))
            .build();
        dialog.add_response("ok", "OK");
        dialog.present(Some(parent));
    }
}

/// Ein Platzhalter, bis die echten Widgets existieren.
fn placeholder(title: &str, icon: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .title(title)
        .icon_name(icon)
        .build()
}

/// Ein Schalter, der die Seitenleiste ein- und ausblendet.
fn sidebar_toggle(split: &adw::OverlaySplitView, icon: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder().icon_name(icon).build();

    // Property-Binding: "show-sidebar" des SplitViews und "active" des Buttons
    // bleiben in beide Richtungen gleich. Kein Listener nötig.
    split
        .bind_property("show-sidebar", &button, "active")
        .bidirectional()
        .sync_create()
        .build();

    button
}
