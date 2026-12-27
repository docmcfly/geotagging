use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use glib::clone;
use gtk::{gdk, gio, glib, pango};

use crate::photo::{self, Photo};
use crate::photo_object::PhotoObject;
use crate::thumbnails;

/// Baut ein komplettes Foto-Panel: Kopfzeile (Ordner wählen), Thumbnail-Raster,
/// Fußzeile (Zoom und Zähler).
///
/// Das Ergebnis besteht aus zwei Teilen: dem Widget zum Einhängen und dem
/// Datenmodell, das die Karte beobachten kann. Ein `struct` als Rückgabewert
/// ersetzt hier das, was in Java ein kleines Value-Objekt oder ein Record wäre.
pub struct PhotoPanel {
    pub widget: adw::ToolbarView,
    pub store: gio::ListStore,
    /// Die Auswahl im Raster (Mehrfachauswahl). Die Karte fragt sie ab, wenn man
    /// Koordinaten übernehmen will.
    pub selection: gtk::MultiSelection,
    /// Wer über Klicks auf ein Foto informiert werden will (die Karte).
    clicked: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
}

impl PhotoPanel {
    /// Wird aufgerufen, wenn man ein Foto im Raster anklickt. Die Auswahl
    /// funktioniert weiter wie gewohnt.
    pub fn connect_photo_clicked(&self, callback: impl Fn(&PhotoObject) + 'static) {
        *self.clicked.borrow_mut() = Some(Rc::new(callback));
    }
}

/// Die ausgewählten Fotos, die noch keine GPS-Daten haben. Nur sie sind Ziele
/// für "Koordinaten übernehmen".
pub fn selected_without_gps(selection: &gtk::MultiSelection) -> Vec<PhotoObject> {
    // Index-Schleife aus demselben Grund wie in `PhotoMap::show_photos`.
    (0..selection.n_items())
        .filter(|&i| selection.is_selected(i))
        .filter_map(|i| selection.item(i).and_downcast::<PhotoObject>())
        .filter(|photo| photo.photo().gps.is_none())
        .collect()
}

/// Es gibt keine eigene Panel-Klasse: eine Funktion, die Widgets
/// zusammensteckt, reicht für den Anfang.
///
/// `index` ist die Nummer des Panels (0 = links, 1 = rechts). Sie bestimmt die
/// Farbe aus den Einstellungen.
pub fn photo_panel(index: usize) -> PhotoPanel {
    // Das Datenmodell: eine Liste von PhotoObjects. Das GridView schaut darauf.
    let store = gio::ListStore::new::<PhotoObject>();

    // Der Zoom: Wert, Minimum, Maximum, Schritt, Seitenschritt, Seitengröße.
    // Ein Adjustment ist ein Wert mit Benachrichtigung. Regler und Thumbnails
    // hängen alle daran.
    let zoom = gtk::Adjustment::new(128.0, 64.0, 256.0, 8.0, 32.0, 0.0);

    // --- Root-Ordner ---
    // `Rc<RefCell<PathBuf>>` ist Rusts Antwort auf "ein Objekt, das mehrere
    // Stellen kennen UND ändern dürfen" (in Java wäre das einfach eine Referenz
    // auf ein Objekt mit Setter):
    //   Rc      = Referenzzähler, mehrere Besitzer (nur in einem Thread!)
    //   RefCell = Änderung auch über `&` erlaubt, geprüft zur Laufzeit
    let root_path = Rc::new(RefCell::new(default_root()));

    // --- Kopfzeile ---
    // Links: Icon-Knopf wählt den Root. Rechts: Name des aktuellen Ordners,
    // Klick öffnet den Unterordner-Baum.
    let root_button = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text("Root-Ordner wählen…")
        .build();

    let folder_label = gtk::Label::builder()
        .label("Ordner wählen")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let folder_content = gtk::Box::builder().spacing(6).build();
    folder_content.append(&folder_label);
    folder_content.append(&gtk::Image::from_icon_name("pan-down-symbolic"));

    // Das Popover: oben der Root selbst, darunter der Baum seiner Unterordner.
    let root_row_label = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    let root_row = gtk::Button::builder().child(&root_row_label).build();
    root_row.add_css_class("flat");

    let tree_view = gtk::ListView::builder()
        .factory(&folder_row_factory())
        .single_click_activate(true)
        .build();
    tree_view.add_css_class("navigation-sidebar");
    let tree_scroller = gtk::ScrolledWindow::builder()
        .child(&tree_view)
        .min_content_width(300)
        .min_content_height(340)
        .build();

    let popover_content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    popover_content.append(&root_row);
    popover_content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    popover_content.append(&tree_scroller);
    let popover = gtk::Popover::builder().child(&popover_content).build();

    let folder_button = gtk::MenuButton::builder()
        .child(&folder_content)
        .popover(&popover)
        .hexpand(true)
        .build();
    folder_button.add_css_class("flat");

    set_root(&tree_view, &root_row_label, &root_path.borrow());

    let top: gtk::Box = gtk::Box::builder().spacing(6).build();
    top.add_css_class("toolbar");
    // Farbiger Strich unter der Kopfzeile: zeigt, zu welcher Farbe das Panel gehört.
    top.add_css_class(&format!("panel-accent-{index}"));
    top.append(&root_button);
    top.append(&folder_button);

    // --- Mitte: Raster ---
    // MultiSelection: erlaubt Mehrfachauswahl (Strg/Umschalt), brauchen wir später.
    let selection = gtk::MultiSelection::new(Some(store.clone()));
    let clicked: Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>> = Rc::default();
    let grid = gtk::GridView::builder()
        .model(&selection)
        .factory(&thumbnail_factory(&zoom, &clicked))
        .max_columns(12)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&grid)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    // --- Fußzeile ---
    let zoom_scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&zoom));
    zoom_scale.set_hexpand(true);
    zoom_scale.set_draw_value(false);
    let count_label = gtk::Label::new(None);
    count_label.add_css_class("dim-label");
    let bottom = gtk::Box::builder().spacing(6).build();
    bottom.add_css_class("toolbar");
    bottom.append(&gtk::Image::from_icon_name("zoom-in-symbolic"));
    bottom.append(&zoom_scale);
    bottom.append(&count_label);

    // --- Verdrahten ---
    // `clone!` ist ein Makro, das die Variablen für den Closure kopiert.
    //   #[strong] = echte Kopie der Referenz (hält das Objekt am Leben)
    //   #[weak]   = schwache Referenz: bricht Referenzzyklen
    //
    // Warum weak bei den Labels? Der Button lebt im selben Widget-Baum wie die
    // Labels. Hielte der Closure (im Button) sie stark fest, würden sich Button
    // und Labels gegenseitig am Leben halten und nie freigegeben werden. Das
    // ist ein Speicherleck, das der Compiler NICHT verhindert. Den Store dagegen
    // kennt der Button nicht zurück, also reicht `strong`.
    //
    // "Ordner öffnen" wird von mehreren Stellen gebraucht (Baum, Root-Zeile,
    // Root-Dialog). Wir bauen den Closure einmal und teilen ihn:
    // `Rc<dyn Fn(&Path)>` = geteilte Funktion, die einen Pfad nimmt.
    // (Java: ein `Consumer<Path>`, den man herumreicht.)
    let load_generation = Rc::new(Cell::new(0u32));
    let open_folder: Rc<dyn Fn(&Path)> = Rc::new(clone!(
        #[strong]
        store,
        #[strong(rename_to = generation)]
        load_generation,
        #[weak]
        folder_label,
        #[weak]
        count_label,
        #[weak]
        popover,
        move |path: &Path| {
            popover.popdown();
            load_folder(path, &store, &folder_label, &count_label, &generation, index);
        }
    ));

    // Klick auf einen Eintrag im Baum:
    //   - Ordner ohne Unterordner            -> sofort die Fotos laden
    //   - Ordner mit Unterordnern, zugeklappt -> aufklappen
    //   - Ordner mit Unterordnern, aufgeklappt -> die Fotos laden
    // Der aufgeklappte Zustand ist zugleich das "Merken": Der erste Klick
    // klappt auf, der zweite lädt. Das funktioniert auch, wenn der Ordner
    // vorher über den Pfeil geöffnet wurde.
    tree_view.connect_activate(clone!(
        #[strong]
        open_folder,
        move |view, position| {
            let Some(row) = row_at(view, position) else {
                return;
            };
            let Some(path) = file_of(&row).and_then(|file| file.path()) else {
                return;
            };

            if row.is_expanded() || !photo::has_subfolders(&path) {
                open_folder(&path);
            } else {
                row.set_expanded(true);
            }
        }
    ));

    // Klick auf die Root-Zeile oben im Popover
    root_row.connect_clicked(clone!(
        #[strong]
        open_folder,
        #[strong]
        root_path,
        move |_| {
            // Erst kopieren, dann freigeben: `borrow()` sperrt die RefCell,
            // solange das Ergebnis lebt. Lange Sperren sind eine Fehlerquelle.
            let path = root_path.borrow().clone();
            open_folder(&path);
        }
    ));

    // Icon-Knopf: neuen Root wählen
    root_button.connect_clicked(clone!(
        #[strong]
        open_folder,
        #[strong]
        root_path,
        #[weak]
        tree_view,
        #[weak]
        root_row_label,
        move |button| choose_root(
            button,
            &root_path,
            &tree_view,
            &root_row_label,
            &open_folder
        )
    ));

    let view = adw::ToolbarView::new();
    view.add_top_bar(&top);
    view.add_bottom_bar(&bottom);
    view.set_content(Some(&scroller));

    // `store` wird hier verschoben (Move). Das geht, weil keine Referenz mehr
    // auf ihn lebt: die Closures oben haben eigene Kopien (`#[strong]`).
    PhotoPanel {
        widget: view,
        store,
        selection,
        clicked,
    }
}

/// Standard-Root: der "Bilder"-Ordner des Benutzers. `user_special_dir` fragt
/// das System und kennt deshalb auch die lokalisierten Namen ("Bilder",
/// "Pictures", …). Ohne Ergebnis nehmen wir das Home-Verzeichnis.
fn default_root() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(glib::home_dir)
}

/// Öffnet den Dialog für einen neuen Root, setzt den Baum neu auf und lädt
/// den Root selbst als Ordner.
fn choose_root(
    button: &gtk::Button,
    root_path: &Rc<RefCell<PathBuf>>,
    tree_view: &gtk::ListView,
    root_row_label: &gtk::Label,
    open_folder: &Rc<dyn Fn(&Path)>,
) {
    // Das Fenster, in dem der Button sitzt (als Eltern für den Dialog).
    // `root()` liefert ein `Option<Root>`; `and_downcast` wandelt in den
    // gewünschten Typ um, falls er passt. Das ist ein `instanceof` plus Cast.
    let parent = button.root().and_downcast::<gtk::Window>();

    let dialog = gtk::FileDialog::builder()
        .title("Root-Ordner wählen")
        .initial_folder(&gio::File::for_path(&*root_path.borrow()))
        .build();

    // Der Dialog ruft uns später auf (asynchron), deshalb `move` und eigene
    // Kopien: der Closure überlebt diese Funktion. `Rc::clone` kopiert nur den
    // Zähler, nicht den Inhalt.
    let root_path = Rc::clone(root_path);
    let tree_view = tree_view.clone();
    let root_row_label = root_row_label.clone();
    let open_folder = Rc::clone(open_folder);

    dialog.select_folder(parent.as_ref(), gio::Cancellable::NONE, move |result| {
        // `Err` heißt meistens: Benutzer hat abgebrochen. Dann nichts tun.
        let Ok(folder) = result else { return };
        let Some(path) = folder.path() else { return };

        set_root(&tree_view, &root_row_label, &path);
        open_folder(&path);
        *root_path.borrow_mut() = path; // `*`: den Inhalt der RefCell ersetzen
    });
}

/// Baut den Unterordner-Baum für einen neuen Root und hängt ihn ans ListView.
fn set_root(tree_view: &gtk::ListView, root_row_label: &gtk::Label, root: &Path) {
    let root_file = gio::File::for_path(root);

    // TreeListModel: macht aus einer flachen Liste einen aufklappbaren Baum.
    // Der Closure bekommt einen Eintrag und liefert dessen Kinder zurück, aber
    // erst beim Aufklappen (lazy). Deshalb ist es auch bei Tausenden Ordnern
    // schnell.
    let tree = gtk::TreeListModel::new(
        directory_model(&root_file),
        false, // passthrough: nein, wir wollen die TreeListRows sehen
        false, // autoexpand: nein
        |item| {
            let info = item.downcast_ref::<gio::FileInfo>()?;
            let file = info
                .attribute_object("standard::file")
                .and_downcast::<gio::File>()?;
            Some(directory_model(&file))
        },
    );

    // NoSelection: nichts bleibt markiert, ein Klick löst nur "activate" aus.
    tree_view.set_model(Some(&gtk::NoSelection::new(Some(tree))));

    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    root_row_label.set_text(&name);
}

/// Die Unterordner eines Ordners als Listenmodell: sortiert, ohne versteckte
/// Ordner und ohne Dateien. Der Aufbau ist eine Pipeline aus drei Modellen,
/// jedes schaut auf das vorherige:
///   DirectoryList (lädt asynchron) -> Filter -> Sortierung
fn directory_model(dir: &gio::File) -> gio::ListModel {
    let list = gtk::DirectoryList::new(
        Some("standard::name,standard::display-name,standard::type,standard::is-hidden"),
        Some(dir),
    );

    let only_visible_dirs = gtk::CustomFilter::new(|item| {
        item.downcast_ref::<gio::FileInfo>()
            .is_some_and(|info| info.file_type() == gio::FileType::Directory && !info.is_hidden())
    });
    let filtered = gtk::FilterListModel::new(Some(list), Some(only_visible_dirs));

    let by_name = gtk::CustomSorter::new(|a, b| {
        let name = |obj: &glib::Object| {
            obj.downcast_ref::<gio::FileInfo>()
                .map(|info| info.display_name().to_lowercase())
                .unwrap_or_default()
        };
        name(a).cmp(&name(b)).into() // std::cmp::Ordering -> gtk::Ordering
    });

    gtk::SortListModel::new(Some(filtered), Some(by_name)).upcast()
}

/// Aus einem Klick (Position in der Liste) wird die angeklickte Zeile des Baums.
fn row_at(view: &gtk::ListView, position: u32) -> Option<gtk::TreeListRow> {
    // Jeder Schritt kann fehlschlagen, `?` bricht dann mit `None` ab.
    view.model()?
        .item(position)
        .and_downcast::<gtk::TreeListRow>()
}

/// Der Ordner hinter einer Zeile des Baums.
fn file_of(row: &gtk::TreeListRow) -> Option<gio::File> {
    let info = row.item().and_downcast::<gio::FileInfo>()?;
    info.attribute_object("standard::file")
        .and_downcast::<gio::File>()
}

/// Wie eine Zeile im Baum aussieht: Aufklapp-Pfeil plus Ordnername.
fn folder_row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();

    factory.connect_setup(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("Eintrag ist ein ListItem");
        let label = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        let expander = gtk::TreeExpander::new();
        expander.set_child(Some(&label));
        item.set_child(Some(&expander));
    });

    factory.connect_bind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("Eintrag ist ein ListItem");
        let Some(row) = item.item().and_downcast::<gtk::TreeListRow>() else {
            return;
        };
        let Some(expander) = item.child().and_downcast::<gtk::TreeExpander>() else {
            return;
        };
        // Der Expander kümmert sich selbst um Einrückung und Pfeil.
        expander.set_list_row(Some(&row));

        let name = row
            .item()
            .and_downcast::<gio::FileInfo>()
            .map(|info| info.display_name().to_string())
            .unwrap_or_default();
        if let Some(label) = expander.child().and_downcast::<gtk::Label>() {
            label.set_text(&name);
        }
    });

    factory
}

/// So viele Dateien werden pro Häppchen im Hintergrund gelesen. Nach jedem
/// Häppchen erscheinen die Fotos im Panel und der Zähler läuft hoch.
const LOAD_CHUNK: usize = 40;

/// Lädt den Ordner im Hintergrund, ohne die Oberfläche anzuhalten.
///
/// Die Arbeit ist aufgeteilt:
///   - Dateien lesen und EXIF auswerten laufen in Threads (`spawn_blocking`).
///     `Photo` ist ein einfaches Datenobjekt und darf deshalb zwischen Threads
///     wandern (das Merkmal dafür heißt `Send`; Java kennt nichts Vergleichbares,
///     dort entscheidet man selbst, ob etwas thread-sicher ist).
///   - `PhotoObject` ist ein GObject und darf NUR im UI-Thread angefasst werden.
///     Es wird deshalb erst hier im UI-Thread aus dem `Photo` gebaut.
/// `spawn_future_local` führt den `async`-Block im UI-Thread aus. An jedem
/// `.await` gibt er die Kontrolle ab (die Oberfläche läuft weiter) und macht
/// weiter, sobald das Ergebnis da ist. Wie `CompletableFuture`, nur lesbarer.
fn load_folder(
    path: &Path,
    store: &gio::ListStore,
    folder_label: &gtk::Label,
    count_label: &gtk::Label,
    generation: &Rc<Cell<u32>>,
    panel: usize,
) {
    // Wählt man während des Ladens einen anderen Ordner, soll der alte Ladevorgang
    // aufhören. Jeder Vorgang bekommt eine Nummer und prüft nach jedem `.await`,
    // ob er noch der aktuelle ist.
    let my_generation = generation.get() + 1;
    generation.set(my_generation);

    store.remove_all();
    folder_label.set_text(
        &path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    count_label.set_text("Lese Ordner…");

    let path = path.to_path_buf();
    glib::spawn_future_local(clone!(
        #[strong]
        store,
        #[weak]
        count_label,
        #[strong]
        generation,
        async move {
            // Ergebnis von `spawn_blocking`: `Result<T, Panic>`. Der äußere Fehler
            // heißt, dass der Thread abgestürzt ist, der innere ist unser eigener.
            let listing = gio::spawn_blocking(move || photo::find_jpegs(&path)).await;
            let files = match listing {
                Ok(Ok(files)) => files,
                Ok(Err(e)) => {
                    count_label.set_text(&format!("Fehler: {e}"));
                    return;
                }
                Err(_) => {
                    count_label.set_text("Fehler beim Lesen des Ordners");
                    return;
                }
            };
            if generation.get() != my_generation {
                return;
            }

            let total = files.len();
            let mut loaded = 0;
            let mut with_gps = 0;
            for chunk in files.chunks(LOAD_CHUNK) {
                let chunk = chunk.to_vec();
                let Ok(photos) = gio::spawn_blocking(move || {
                    chunk.into_iter().map(Photo::load).collect::<Vec<_>>()
                })
                .await
                else {
                    count_label.set_text("Fehler beim Lesen der Fotos");
                    return;
                };
                if generation.get() != my_generation {
                    return;
                }

                with_gps += photos.iter().filter(|p| p.gps.is_some()).count();
                loaded += photos.len();
                let objects: Vec<PhotoObject> = photos
                    .into_iter()
                    .map(|photo| {
                        let object = PhotoObject::new(photo);
                        object.set_panel(panel);
                        object
                    })
                    .collect();

                // Hinten anfügen. (`store.extend()` ginge nicht: der
                // `Extend`-Trait will `&mut self`, wir haben nur `&store`.)
                store.splice(store.n_items(), 0, &objects);

                if loaded < total {
                    count_label.set_text(&format!("Lade {loaded} von {total}…"));
                }
            }
            count_label.set_text(&format!("{total} Fotos, {with_gps} mit GPS"));
        }
    ));
}

/// Die Factory sagt dem GridView, wie ein Eintrag aussieht und wie er mit
/// Daten gefüllt wird. Das GridView erzeugt nur so viele Zellen, wie sichtbar
/// sind, und recycelt sie beim Scrollen (wie ein RecyclerView auf Android).
/// Deshalb gibt es drei Phasen:
///   setup  = Zelle EINMAL bauen
///   bind   = Zelle mit den Daten eines Fotos füllen (passiert oft)
///   unbind = aufräumen, bevor die Zelle ein anderes Foto bekommt
fn thumbnail_factory(
    zoom: &gtk::Adjustment,
    clicked: &Rc<RefCell<Option<Rc<dyn Fn(&PhotoObject)>>>>,
) -> gtk::SignalListItemFactory {
    install_panel_css();
    let factory = gtk::SignalListItemFactory::new();
    let zoom = zoom.clone();
    let clicked = Rc::clone(clicked);

    factory.connect_setup(move |_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("Eintrag ist ein ListItem");

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .build();
        let label = gtk::Label::builder()
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(1)
            .build();
        label.add_css_class("caption");

        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();

        // Blaues Symbol oben rechts im Bild: "dieses Foto hat GPS-Daten".
        // Fotos ohne Symbol brauchen noch welche. Overlay = Widgets übereinander (wie im Marker auf der Karte).
        let badge = gtk::Image::from_icon_name("mark-location-symbolic");
        badge.set_pixel_size(16);
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::Start);
        badge.set_margin_top(4);
        badge.set_margin_end(4);
        badge.set_tooltip_text(Some("Hat GPS-Daten"));
        badge.add_css_class("gps-present");
        let overlay = gtk::Overlay::builder().child(&picture).build();
        overlay.add_overlay(&badge);

        cell.append(&overlay);
        cell.append(&label);

        // Zoom -> Größe des Bildes. Der Zoom ist ein f64, die Größe ein i32;
        // `transform_to` rechnet dazwischen um.
        for property in ["width-request", "height-request"] {
            zoom.bind_property("value", &picture, property)
                .transform_to(|_, value: f64| Some(value as i32))
                .sync_create()
                .build();
        }

        // Ein Klick meldet das Foto der Zelle an die Karte. Die Geste "verbraucht"
        // das Ereignis nicht, die Auswahl funktioniert also wie vorher. Die Zelle
        // hält sie, deshalb nur eine schwache Referenz auf das ListItem (sonst
        // ein Zyklus: Item -> Zelle -> Geste -> Item).
        let click = gtk::GestureClick::new();
        click.connect_pressed(clone!(
            #[weak]
            item,
            #[strong]
            clicked,
            move |_, n_press, _, _| {
                if n_press != 1 {
                    return;
                }
                let Some(photo) = item.item().and_downcast::<PhotoObject>() else {
                    return;
                };
                // Funktion kopieren und erst danach aufrufen, damit die RefCell
                // nicht gesperrt ist, während fremder Code läuft.
                let callback = clicked.borrow().clone();
                if let Some(callback) = callback {
                    callback(&photo);
                }
            }
        ));
        cell.add_controller(click);

        item.set_child(Some(&cell));

        // Das Symbol hängt direkt an der Property `has-gps` des angezeigten
        // Fotos. Der Ausdruck "item -> has-gps" folgt von selbst, wenn die Zelle
        // ein anderes Foto bekommt, und wenn sich die Property ändert (nach dem
        // Schreiben der Koordinaten). Kein Auf- und Abmelden nötig.
        item.property_expression("item")
            .chain_property::<PhotoObject>("has-gps")
            .bind(&badge, "visible", Some(item));
    });

    factory.connect_bind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("Eintrag ist ein ListItem");
        let Some(photo_object) = item.item().and_downcast::<PhotoObject>() else {
            return;
        };
        let Some((picture, label, _)) = cell_widgets(item) else {
            return;
        };

        let photo = photo_object.photo();
        label.set_text(&photo.file_name());

        // Bis das Thumbnail da ist, bleibt die Zelle leer (die Zelle kann noch
        // das Bild eines früheren Fotos tragen).
        picture.set_paintable(None::<&gdk::Paintable>);

        // Das Dekodieren läuft im Hintergrund. Bis es fertig ist, kann der Benutzer
        // weitergescrollt haben, und die Zelle zeigt längst ein anderes Foto
        // (GridView recycelt Zellen). Darum prüft der Callback, ob die Zelle noch
        // zu diesem Foto gehört. Zellen und Bild hält er nur schwach fest.
        let weak_item = ObjectExt::downgrade(item);
        let weak_picture = ObjectExt::downgrade(&picture);
        let expected = photo_object.clone();
        thumbnails::request(&photo.path, move |texture| {
            let (Some(item), Some(picture)) = (weak_item.upgrade(), weak_picture.upgrade()) else {
                return;
            };
            if item.item().as_ref() == Some(expected.upcast_ref::<glib::Object>()) {
                picture.set_paintable(texture.as_ref());
            }
        });
    });

    factory.connect_unbind(|_, item| {
        let item = item
            .downcast_ref::<gtk::ListItem>()
            .expect("Eintrag ist ein ListItem");
        if let Some((picture, _, _)) = cell_widgets(item) {
            // Altes Bild entfernen, sonst blitzt es beim Recyceln kurz auf.
            picture.set_paintable(None::<&gdk::Paintable>);
        }
    });

    factory
}

/// Holt Bild, Label und GPS-Symbol aus der Zelle, die in `setup` gebaut wurde.
fn cell_widgets(item: &gtk::ListItem) -> Option<(gtk::Picture, gtk::Label, gtk::Image)> {
    let cell = item.child().and_downcast::<gtk::Box>()?;
    let overlay = cell.first_child().and_downcast::<gtk::Overlay>()?;
    let picture = overlay.child().and_downcast::<gtk::Picture>()?;
    // Ein Overlay hat zuerst das Hauptkind, danach die aufgelegten Widgets.
    let badge = overlay.last_child().and_downcast::<gtk::Image>()?;
    let label = overlay.next_sibling().and_downcast::<gtk::Label>()?;
    Some((picture, label, badge))
}

/// Aussehen des GPS-Symbols (CSS, siehe auch `map_view::MARKER_CSS`).
fn install_panel_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(
        ".gps-present {
            background: #3584e4;
            color: white;
            padding: 3px;
            border-radius: 99px;
            box-shadow: 0 1px 3px rgba(0, 0, 0, 0.5);
        }",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
