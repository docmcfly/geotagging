// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

// Temporary: silences "unused" warnings while parts of the code are not used yet.
#![allow(dead_code)]

mod apply_dialog;
mod coordinates;
mod favorites;
mod folder_tree;
mod gps_writer;
mod group_dialog;
mod grouping;
mod help;
mod i18n;
mod locate;
mod map_view;
mod photo;
mod photo_object;
mod photo_panel;
mod photo_viewer;
mod preferences;
mod settings;
mod thumbnails;

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gio, glib};

const APP_ID: &str = "net.cylancer.Geotagging";

/// `glib::ExitCode` is the return value of the GTK main loop (the exit code of
/// the process).
fn main() -> glib::ExitCode {
    // Set up the language before the first translated text is needed.
    i18n::init();
    gps_writer::init_logging();

    let app = adw::Application::builder().application_id(APP_ID).build();

    // `connect_activate` takes a closure. `build_ui` is an ordinary function, and
    // Rust allows passing it directly as the callback because its signature matches.
    app.connect_activate(build_ui);

    app.run()
}

fn build_ui(app: &adw::Application) {
    // Load the settings (and provide the panel colors as CSS) before panels and map
    // are built.
    let settings = settings::Settings::load();

    // --- CENTER: the map ---
    let map = map_view::PhotoMap::new();

    // --- WEST and EAST: two independent photo panels ---
    let west = photo_panel::photo_panel(0, &settings);
    let east = photo_panel::photo_panel(1, &settings);

    // A double click (or Enter) on a photo in a panel centers the map on it.
    for panel in [&west, &east] {
        panel.connect_photo_activated(clone!(
            #[weak]
            map,
            move |photo| map.focus_photo(photo)
        ));
    }

    // The map should show the photos of BOTH panels. Instead of listening to two
    // models, we combine them into one:
    //   ListStore (holds the two stores)  ->  FlattenListModel (one list)
    // The FlattenListModel forwards every change in either store. So there is only
    // ONE listener, and no two stores that keep each other alive (reference cycle).
    let sources = gio::ListStore::new::<gio::ListStore>();
    sources.append(&west.store);
    sources.append(&east.store);
    let all_photos = gtk::FlattenListModel::new(Some(sources));

    // `#[weak]` on a widget (the map) in a closure held by another object (the
    // model): the model should not keep the map alive.
    //
    // When a folder is loaded the photos arrive in chunks. The map should only react
    // once nothing has been added for a while (debounce): every change increments a
    // counter and starts a timer, and only the timer of the LAST change does
    // anything. So the view is set once at the end instead of being moved constantly,
    // which would abort running tile requests (empty or blurry map).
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
                        // Another change came in after this one: its timer is responsible.
                        if change_counter.get() == this_change {
                            map.show_photos(model.upcast_ref());
                        }
                    }
                ),
            );
        }
    ));

    // Who owns `all_photos`? So far only this variable, which ends with the
    // function. Rust would drop the model at the end of the block and the map would
    // never be updated again. So we tie the model to the map: the closure owns it,
    // and the closure lives as long as the widget. (The line in the closure is needed
    // so that it uses `all_photos` at all and therefore captures it.)
    let keep_alive = all_photos.clone();
    map.widget().connect_destroy(move |_| {
        let _keep_alive = &keep_alive;
    });

    // Targets for "apply coordinates": the selected photos from both panels. The map does not know the panels, it only asks for the number. Every
    // closure owns clones of the selection objects (`clone()` only copies the
    // reference).
    let count_targets = {
        let (west, east) = (west.selection.clone(), east.selection.clone());
        move || {
            photo_panel::selected(&west).len() + photo_panel::selected(&east).len()
        }
    };
    map.set_target_counter(count_targets.clone());

    // Indicator in the header bar: how many photos would currently be targets.
    let target_label = gtk::Label::builder().css_classes(["dim-label"]).build();
    let update_label = {
        let (label, count) = (target_label.clone(), count_targets);
        move || {
            let n = count();
            label.set_text(&if n == 0 {
                i18n::tr("No photos selected")
            } else {
                i18n::ntr_f(
                    "{n} photo selected",
                    "{n} photos selected",
                    n as u32,
                    &[("n", &n.to_string())],
                )
            });
        }
    };
    update_label();
    for selection in [&west.selection, &east.selection] {
        let update_label = update_label.clone();
        selection.connect_selection_changed(move |_, _, _| update_label());
    }

    // After files have changed: rebuild the markers (without moving the map) and
    // recompute the counters. The GPS symbol in the panels updates itself.
    let after_change: Rc<dyn Fn()> = {
        let panel_counters = [&west, &east].map(|p| (p.count_label.clone(), p.store.clone()));
        let sorters = [west.sorter(), east.sorter()];
        let update_label = update_label.clone();
        let map = glib::clone::Downgrade::downgrade(&map);
        let all_photos = all_photos.clone();
        Rc::new(move || {
            if let Some(map) = glib::clone::Upgrade::upgrade(&map) {
                map.refresh_photos(all_photos.upcast_ref());
            }
            for sorter in &sorters {
                sorter.changed(gtk::SorterChange::Different);
            }
            for (label, store) in &panel_counters {
                photo_panel::update_counter(label, store);
            }
            update_label();
        })
    };

    // "Apply coordinates…": first show the confirmation dialog, on "Apply" write
    // into the files.
    // Asks for confirmation, then writes the position into the photos.
    let request_apply: Rc<dyn Fn(Vec<photo_object::PhotoObject>, f64, f64)> = {
        let parent = ObjectExt::downgrade(map.widget());
        let after_change = Rc::clone(&after_change);
        let west_selection = west.selection.clone();
        let east_selection = east.selection.clone();
        Rc::new(move |targets, lat, lon| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            if targets.is_empty() {
                return;
            }
            let on_confirm = clone!(
                #[strong]
                after_change,
                #[strong]
                parent,
                #[strong]
                west_selection,
                #[strong]
                east_selection,
                move |photos: &[photo_object::PhotoObject], lat: f64, lon: f64| {
                    write_coordinates(&parent, photos, lat, lon);
                    // The job is done: a selection that stays would easily receive the
                    // next coordinate by mistake. Cancelling keeps it.
                    west_selection.unselect_all();
                    east_selection.unselect_all();
                    after_change();
                }
            );
            apply_dialog::confirm(&parent, targets, lat, lon, on_confirm);
        })
    };
    // From the context menu: the selected photos. By drag and drop: the dragged ones.
    map.connect_apply_coordinates(clone!(
        #[strong]
        request_apply,
        #[strong(rename_to = west_selection)]
        west.selection,
        #[strong(rename_to = east_selection)]
        east.selection,
        move |lat, lon| {
            let mut targets = photo_panel::selected(&west_selection);
            targets.extend(photo_panel::selected(&east_selection));
            request_apply(targets, lat, lon);
        }
    ));
    map.connect_drop_photos(move |photos, lat, lon| request_apply(photos, lat, lon));

    // "Remove coordinates…", from a panel or from a marker: the same way.
    let request_removal: Rc<dyn Fn(Vec<photo_object::PhotoObject>)> = {
        let parent = ObjectExt::downgrade(map.widget());
        Rc::new(move |targets| {
            let Some(parent) = parent.upgrade() else {
                return;
            };
            let after_change = Rc::clone(&after_change);
            let dialog_parent = parent.clone();
            apply_dialog::confirm_removal(&parent, targets, move |photos| {
                remove_coordinates(&dialog_parent, photos);
                after_change();
            });
        })
    };
    for panel in [&west, &east] {
        let request = Rc::clone(&request_removal);
        panel.connect_remove_requested(move |targets| request(targets));
    }
    map.connect_remove_coordinates(move |targets| request_removal(targets));

    // Favorites: the dialogs change the settings, then the map is told.
    map.connect_favorite_requests(clone!(
        #[weak]
        map,
        #[strong]
        settings,
        move |request| handle_favorite(&map, &settings, request)
    ));
    map.set_favorites(settings.favorites());

    // There is no BorderLayout. Instead we nest two split views: inner (map + right
    // panel), outer (+ left panel).
    let east_split = adw::OverlaySplitView::builder()
        .sidebar_position(gtk::PackType::End) // sidebar on the right instead of the left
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

    // Header bar with one toggle per sidebar.
    let header = adw::HeaderBar::new();
    // Main menu on the right of the header bar.
    let menu = gio::Menu::new();
    menu.append(
        Some(&i18n::tr("Enter coordinates…")),
        Some("app.enter-coordinates"),
    );
    menu.append(Some(&i18n::tr("Preferences")), Some("app.preferences"));
    menu.append(Some(&i18n::tr("Help")), Some("app.help"));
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

    // Settings: action `app.preferences` (menu and Ctrl+comma).
    let preferences = gio::SimpleAction::new("preferences", None);
    preferences.connect_activate(clone!(
        #[weak]
        window,
        #[strong]
        settings,
        #[strong(rename_to = openers)]
        [west.opener(), east.opener()],
        move |_, _| preferences::show(&window, &settings, &openers)
    ));
    app.add_action(&preferences);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);

    let enter = gio::SimpleAction::new("enter-coordinates", None);
    enter.connect_activate(clone!(
        #[weak]
        map,
        move |_, _| map.enter_coordinates()
    ));
    app.add_action(&enter);
    app.set_accels_for_action("app.enter-coordinates", &["<Control>g"]);

    let help = gio::SimpleAction::new("help", None);
    help.connect_activate(clone!(
        #[weak]
        window,
        move |_, _| help::show(&window)
    ));
    app.add_action(&help);
    app.set_accels_for_action("app.help", &["F1", "<Control>question"]);

    // The photo viewer is a window of its own: it goes when the main window goes.
    window.connect_close_request(|_| {
        photo_viewer::close();
        glib::Propagation::Proceed
    });

    window.present();

    // Start view while no folder is chosen: first roughly by time zone (400 km
    // wide), then more precisely once the system reveals the location (100 km).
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

/// Create, change or delete a favorite, as chosen in the context menu of the map.
fn handle_favorite(
    map: &map_view::PhotoMap,
    settings: &Rc<settings::Settings>,
    request: map_view::FavoriteRequest,
) {
    use map_view::FavoriteRequest;

    let parent = map.widget();
    // Each dialog gets its own copies of these two for its "done" closure.
    let update = {
        let map = glib::clone::Downgrade::downgrade(map);
        let settings = Rc::clone(settings);
        move || {
            if let Some(map) = glib::clone::Upgrade::upgrade(&map) {
                map.set_favorites(settings.favorites());
            }
        }
    };
    let settings = Rc::clone(settings);
    match request {
        FavoriteRequest::Create(lat, lon) => {
            favorites::edit(parent, None, move |emoji, name| {
                settings.add_favorite(favorites::Favorite {
                    emoji,
                    name,
                    lat,
                    lon,
                });
                update();
            });
        }
        FavoriteRequest::Edit(index) => {
            let Some(current) = settings.favorites().get(index).cloned() else {
                return;
            };
            favorites::edit(parent, Some(&current), move |emoji, name| {
                settings.rename_favorite(index, emoji, name);
                update();
            });
        }
        FavoriteRequest::Delete(index) => {
            let Some(current) = settings.favorites().get(index).cloned() else {
                return;
            };
            favorites::confirm_delete(parent, &current, move || {
                settings.remove_favorite(index);
                update();
            });
        }
    }
}

/// Writes the coordinate into all photos. On success the `PhotoObject` remembers
/// the position. If some fail, a dialog lists which ones and why. The others are
/// written anyway.
fn write_coordinates(
    parent: &impl IsA<gtk::Widget>,
    photos: &[photo_object::PhotoObject],
    lat: f64,
    lon: f64,
) {
    let mut failures: Vec<String> = Vec::new();
    for photo in photos {
        // The borrowed `Ref` must be gone before `set_gps`: copy the path.
        let path = photo.photo().path.clone();
        match gps_writer::write_gps(&path, lat, lon) {
            Ok(()) => photo.set_gps(lat, lon),
            Err(error) => failures.push(format!("{}: {error}", photo.photo().file_name())),
        }
    }
    report_failures(parent, failures);
}

/// Like `write_coordinates`, but removes the position.
fn remove_coordinates(parent: &impl IsA<gtk::Widget>, photos: &[photo_object::PhotoObject]) {
    let mut failures: Vec<String> = Vec::new();
    for photo in photos {
        let path = photo.photo().path.clone();
        match gps_writer::remove_gps(&path) {
            Ok(()) => photo.clear_gps(),
            Err(error) => failures.push(format!("{}: {error}", photo.photo().file_name())),
        }
    }
    report_failures(parent, failures);
}

/// Lists the files that could not be changed, if there are any.
fn report_failures(parent: &impl IsA<gtk::Widget>, failures: Vec<String>) {
    if !failures.is_empty() {
        let dialog = adw::AlertDialog::builder()
            .heading(i18n::tr("Not all photos could be written"))
            .body(failures.join("\n"))
            .build();
        dialog.add_response("ok", &i18n::tr("OK"));
        dialog.present(Some(parent));
    }
}

/// A placeholder until the real widgets exist.
fn placeholder(title: &str, icon: &str) -> adw::StatusPage {
    adw::StatusPage::builder()
        .title(title)
        .icon_name(icon)
        .build()
}

/// A toggle button that shows and hides the sidebar.
fn sidebar_toggle(split: &adw::OverlaySplitView, icon: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder().icon_name(icon).build();

    // Property binding: "show-sidebar" of the split view and "active" of the button
    // stay equal in both directions. No listener needed.
    split
        .bind_property("show-sidebar", &button, "active")
        .bidirectional()
        .sync_create()
        .build();

    button
}
