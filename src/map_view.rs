use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use glib::clone;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use shumate::prelude::*;

use crate::photo_object::PhotoObject;
use crate::{group_dialog, grouping, locate, thumbnails};

/// Fotos innerhalb dieses Abstands gelten als "am selben Ort". Das fängt die
/// normale GPS-Unschärfe auf. Unabhängig vom Zoom.
const GROUP_RADIUS_M: f64 = 10.0;

/// Kantenlänge des Vorschaubilds im Marker (Pixel).
const MARKER_PX: i32 = 60;

/// Breite des weißen Rahmens um das Bild.
const FRAME_PX: i32 = 3;

/// Größe der Spitze links neben dem Rahmen (Breite und Höhe).
const TIP_PX: i32 = 10;

/// Größe des quadratischen Rahmens samt Bild.
const MARKER_WIDTH: i32 = MARKER_PX + 2 * FRAME_PX;

/// Gesamtbreite eines exakten Markers: Spitze plus Rahmen. Die Höhe ist die
/// des Rahmens, denn die Spitze liegt neben ihm.
const EXACT_WIDTH: i32 = TIP_PX + MARKER_WIDTH;

/// Näher als das (in Bildschirmpixeln, in x UND y) werden Gruppen zu einer
/// unscharfen Gruppe verschmolzen. Je kleiner der Wert, desto früher löst sich
/// eine Gruppe beim Hineinzoomen auf, und desto stärker dürfen sich Marker
/// überlappen. Bei 1.0 würden sie sich gar nicht überdecken, bei 0.65 darf sich
/// etwa ein Drittel der Kantenlänge überlappen.
const MERGE_FACTOR: f64 = 0.65;
const MERGE_RADIUS_PX: f64 = MARKER_PX as f64 * MERGE_FACTOR;

/// Dauer des Kartenflugs beim Einpassen und bei der Startansicht (Millisekunden).
const VIEW_CHANGE_MS: u32 = 1000;

/// Freier Rand um die Marker, wenn die Karte auf alle Fotos eingepasst wird.
const FIT_MARGIN_PX: f64 = 24.0;

/// Mindestabstand der Marker-Mitten im Fächer. Ein Marker ist 64 px breit,
/// seine Diagonale gut 90 px; 84 lässt nur an den Ecken ein wenig Überlapp zu.
const FAN_SPACING_PX: f64 = 84.0;

/// Bei großem Maßstab (siehe `FAN_LIMIT_FROM_M_PER_PX`) werden Gruppen mit mehr
/// Untergruppen nicht aufgefächert. Später per Einstellungsdialog änderbar.
const FAN_MAX_CELLS: usize = 12;

/// Ab diesem Maßstab gilt das Limit: Meter pro Bildschirmpixel. 10 m/px heißt,
/// dass die Maßstabsleiste (ca. 100 px) etwa 1 km zeigt.
const FAN_LIMIT_FROM_M_PER_PX: f64 = 10.0;

/// Wie lange nach einem Klick auf einen Doppelklick gewartet wird, bevor
/// aufgefächert wird (Millisekunden).
const DOUBLE_CLICK_MS: u64 = 250;

/// Aussehen der Marker. GTK-Widgets werden über CSS gestaltet, ähnlich wie
/// bei einer Webseite. Die Klassennamen sind unsere eigenen.
const MARKER_CSS: &str = "
.photo-marker-frame {
    background: white;
    padding: 3px;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.55);
}
.photo-marker-tip {
    color: white;
}
.photo-marker-merged {
    background: #c0bfbc;
    box-shadow: 3px 3px 0 0 white,
                3px 3px 0 1px rgba(0, 0, 0, 0.45),
                0 1px 3px rgba(0, 0, 0, 0.55);
}
.photo-marker-pin {
    background: #e01b24;
    border: 3px solid white;
    border-radius: 50%;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.7);
}
.photo-marker-dot {
    background: #3584e4;
    border: 2px solid white;
    border-radius: 50%;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.55);
}
.photo-marker-hint {
    background: rgba(0, 0, 0, 0.75);
    color: white;
    padding: 2px;
}
.photo-marker-count {
    background: rgba(0, 0, 0, 0.75);
    color: white;
    font-weight: bold;
    font-size: 12px;
    padding: 0 4px;
}
";

/// Registriert das CSS für die ganze Anwendung (für alle Fenster dieser Anzeige).
fn install_marker_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(MARKER_CSS);

    // `Display::default()` ist ein `Option`: ohne Anzeige (z. B. in Tests)
    // gibt es nichts zu gestalten, dann überspringen wir es.
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Ein Marker kann zwei Dinge bedeuten.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MarkerKind {
    /// Genau eine 10-m-Zelle: die Position ist genau, die Spitze zeigt darauf.
    /// Nur solche Gruppen taugen später als Quelle für Koordinaten.
    Exact,
    /// Mehrere Zellen, die bei diesem Zoom übereinanderliegen. Die Position ist
    /// nur ein Mittelwert, deshalb keine Spitze und gestapelter Rahmen. Der
    /// Rahmen sitzt aber an derselben Stelle wie bei einem exakten Marker
    /// (Platzhalter statt Spitze), damit beim Verschmelzen nichts springt.
    Merged,
    /// Wie `Merged`, aber das Auffächern ist bei diesem Maßstab gesperrt (zu
    /// viele Untergruppen). Eine Lupe zeigt: erst hineinzoomen.
    MergedNeedsZoom,
    /// Im aufgefächerten Zustand: weder Spitze noch Platzhalter. Der Marker
    /// sitzt mit seiner Mitte auf dem Kreisplatz, eine Linie führt zur Koordinate.
    Fanned,
}

/// Das Aussehen einer Gruppe: quadratisches Vorschaubild mit weißem Rahmen,
/// bei mehreren Fotos ein Zähler unten rechts, und bei exakten Gruppen links
/// oben eine Spitze, die nach links auf die Koordinate zeigt. Das Bild liegt
/// also rechts neben dem Ort:
///
/// ```text
///   ◀──────────┐
///   ╲  Bild    │
///    ╲         │
///     ┘      3 │
///      └───────┘
///   ↑ Spitze = Koordinate
/// ```
fn group_widget(texture: Option<&gdk::Texture>, count: usize, kind: MarkerKind) -> gtk::Box {
    group_widget_with_picture(texture, count, kind, None).0
}

/// Lädt das Thumbnail im Hintergrund und setzt es in `picture`, sobald es da
/// ist. Nimmt das erste Foto der Liste, das sich lesen lässt. Das Bild wird nur
/// schwach gehalten: Wurde der Marker inzwischen abgebaut (Zoom, Fächer
/// geschlossen), passiert nichts.
fn fill_picture(picture: &gtk::Picture, photos: &[&PhotoObject]) {
    let paths: Vec<PathBuf> = photos.iter().map(|p| p.photo().path.clone()).collect();
    let weak = ObjectExt::downgrade(picture);
    thumbnails::request_first(paths, move |texture| {
        if let Some(picture) = weak.upgrade() {
            picture.set_paintable(texture.as_ref());
        }
    });
}

/// Wie `group_widget`, gibt aber zusätzlich das Bild zurück, damit man das
/// Thumbnail später nachliefern kann. `panel` ist das Panel, aus dem das Foto
/// stammt: Es bestimmt die Rahmenfarbe (aus den Einstellungen).
fn group_widget_with_picture(
    texture: Option<&gdk::Texture>,
    count: usize,
    kind: MarkerKind,
    panel: Option<usize>,
) -> (gtk::Box, gtk::Picture) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .width_request(MARKER_PX)
        .height_request(MARKER_PX)
        .build();

    picture.set_paintable(texture);

    // `width_request` setzt nur das MINIMUM. Die Marker-Ebene fragt aber nach
    // der natürlichen Größe, und die ist beim Picture die Bildgröße (256 px).
    // `adw::Clamp` deckelt die natürliche Größe: einer für die Breite, einer
    // für die Höhe. Ohne diese Deckelung wäre jeder Marker so groß wie sein
    // Thumbnail (siehe Test unten).
    let clamp_width = adw::Clamp::builder()
        .orientation(gtk::Orientation::Horizontal)
        .maximum_size(MARKER_PX)
        .tightening_threshold(MARKER_PX)
        .child(&picture)
        .build();
    let clamp_height = adw::Clamp::builder()
        .orientation(gtk::Orientation::Vertical)
        .maximum_size(MARKER_PX)
        .tightening_threshold(MARKER_PX)
        .child(&clamp_width)
        .build();

    // `Overlay` legt Widgets übereinander: Bild unten, Zähler obendrauf.
    let overlay = gtk::Overlay::builder().child(&clamp_height).build();
    if count > 1 {
        let badge = gtk::Label::builder()
            .label(count.to_string())
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .build();
        badge.add_css_class("photo-marker-count");
        overlay.add_overlay(&badge);
    }

    if kind == MarkerKind::MergedNeedsZoom {
        // Lupe oben links im Bild.
        let hint = gtk::Image::from_icon_name("zoom-in-symbolic");
        hint.set_pixel_size(14);
        hint.set_halign(gtk::Align::Start);
        hint.set_valign(gtk::Align::Start);
        hint.add_css_class("photo-marker-hint");
        overlay.add_overlay(&hint);
    }

    // Der Rahmen ist eine Box, weil GtkBox Innenabstand (padding) aus dem CSS
    // übernimmt.
    let frame = gtk::Box::builder().build();
    frame.add_css_class("photo-marker-frame");
    if let Some(panel) = panel {
        frame.add_css_class(&format!("panel-{panel}"));
    }
    let is_merged = matches!(kind, MarkerKind::Merged | MarkerKind::MergedNeedsZoom);
    if is_merged {
        frame.add_css_class("photo-marker-merged");
    }
    frame.append(&overlay);

    // Nebeneinander statt untereinander: links die Spitze (nur bei exakten
    // Markern), rechts der Rahmen.
    let widget = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .build();
    if kind == MarkerKind::Exact {
        widget.append(&tip_widget(panel));
    } else if is_merged {
        // Unsichtbarer Platzhalter in der Breite der Spitze. Dadurch liegt der
        // Rahmen eines unscharfen Markers relativ zur Koordinate genau dort, wo
        // der eines exakten läge. Ohne ihn säße er um die Spitzenbreite weiter
        // links, und der Abstand, nach dem wir verschmelzen, passte nicht mehr
        // zu dem, was man auf dem Bildschirm sieht.
        widget.append(&gtk::Box::builder().width_request(TIP_PX).build());
    }
    widget.append(&frame);
    (widget, picture)
}

/// Die Spitze: ein Dreieck, das die obere Kante des Rahmens nach links
/// verlängert. Die Spitze liegt ganz links oben. Gezeichnet mit Cairo
/// (2D-Grafikbibliothek).
fn tip_widget(panel: Option<usize>) -> gtk::DrawingArea {
    let tip = gtk::DrawingArea::builder()
        .content_width(TIP_PX)
        .content_height(TIP_PX)
        .valign(gtk::Align::Start) // oben, nicht in der Mitte der Rahmenhöhe
        .build();
    // Die Farbe der Spitze kommt aus dem CSS (`color`), damit sie mit dem Rahmen
    // wechselt, wenn der Benutzer die Panel-Farbe ändert.
    tip.add_css_class("photo-marker-tip");
    if let Some(panel) = panel {
        tip.add_css_class(&format!("panel-{panel}"));
    }
    tip.set_draw_func(|area, cr, width, height| {
        let color = area.color();
        let (w, h) = (f64::from(width), f64::from(height));

        // Füllung: ein geschlossenes Dreieck.
        cr.move_to(w, 0.0); // oben rechts (Ecke des Rahmens)
        cr.line_to(0.0, 0.0); // die Spitze: ganz links oben
        cr.line_to(w, h); // unten rechts (an der linken Kante des Rahmens)
        cr.close_path();
        cr.set_source_rgb(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
        );
        // Cairo-Aufrufe liefern ein `Result`. Fehler beim Zeichnen sind hier
        // unwichtig, deshalb `let _ =` (bewusst ignorieren).
        let _ = cr.fill();

        // Umriss: nur die zwei Außenkanten, nicht die Kante zum Rahmen hin.
        cr.move_to(w, 0.0);
        cr.line_to(0.0, 0.0);
        cr.line_to(w, h);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    });
    tip
}

fn tooltip(photos: &[&PhotoObject]) -> String {
    match photos {
        // Muster auf Slices: genau ein Element, und gleich benannt.
        [only] => only.photo().file_name(),
        _ => format!("{} Fotos", photos.len()),
    }
}

/// Setzt das bevorzugte Foto (falls in der Liste) an den Anfang. Das erste Foto
/// liefert Vorschaubild und Rahmenfarbe des Markers.
fn preferred_first<'a>(
    mut photos: Vec<&'a PhotoObject>,
    preferred: Option<&PhotoObject>,
) -> Vec<&'a PhotoObject> {
    if let Some(preferred) = preferred
        && let Some(index) = photos.iter().position(|photo| *photo == preferred)
    {
        photos.swap(0, index);
    }
    photos
}

/// Die Rahmenfarbe eines Markers: die des Panels, aus dem ALLE seine Fotos
/// stammen. Kommen sie aus beiden, bleibt der Rahmen neutral (weiß).
fn common_panel(photos: &[&PhotoObject]) -> Option<usize> {
    let first = photos.first()?.panel();
    photos
        .iter()
        .all(|photo| photo.panel() == first)
        .then_some(first)
}

/// Alle Fotos einer 10-m-Zelle samt ihrer mittleren Position.
struct CellGroup {
    lat: f64,
    lon: f64,
    photos: Vec<PhotoObject>,
}

/// Was die Karte sich merken muss, damit sie beim Zoomen neu verschmelzen kann,
/// ohne die Fotos neu zu gruppieren.
#[derive(Default)]
struct State {
    /// `Rc`: wird beim Zoomen kurz ausgeliehen, ohne die `RefCell` zu sperren
    /// (der Aufruf ist eine Kopie des Zählers, nicht der Liste).
    cells: Rc<Vec<CellGroup>>,
    /// Die Aufteilung in Marker, die gerade auf der Karte steht. Ändert sich
    /// beim Zoomen nichts daran, bauen wir nichts neu.
    shown: Option<Vec<Vec<usize>>>,
    /// Die Zellen (Indizes in `cells`) der aufgefächerten Gruppe, solange ein
    /// Fächer offen ist. Dann zeigt die Karte nur ihn.
    fan: Option<Vec<usize>>,
    /// Zählt Klicks auf unscharfe Marker. Ein Doppelklick erhöht ihn ein
    /// zweites Mal und macht damit das verzögerte Auffächern des ersten Klicks
    /// ungültig.
    click_generation: u32,
    /// Das zuletzt im Panel angeklickte Foto: Seine Gruppe zeigt es als
    /// Vorschaubild.
    preferred: Option<PhotoObject>,
}

/// Verbindungen nach außen, die `main` setzt. Die Karte kennt die Panels nicht;
/// sie fragt nur über diese Funktionen. (Java: zwei kleine Callback-Interfaces.)
#[derive(Default)]
struct Hooks {
    /// Wie viele Fotos sind als Ziel ausgewählt?
    target_count: Option<Rc<dyn Fn() -> usize>>,
    /// Der Benutzer will die Koordinate (Breite, Länge) auf die Ziele übernehmen.
    apply: Option<Rc<dyn Fn(f64, f64)>>,
}

/// Die Karte in der Mitte. Hält das Widget, die Ebene mit den Markern und den
/// Zustand.
///
/// `#[derive(Clone)]` ist hier billig: GObjects und `Rc` kopieren nur einen
/// Referenzzähler. Alle Klone zeigen auf dieselbe Karte.
#[derive(Clone)]
pub struct PhotoMap {
    widget: shumate::SimpleMap,
    layer: shumate::MarkerLayer,
    state: Rc<RefCell<State>>,
    /// Die Linien des Fächers, eine Ebene je Linie (ein `PathLayer` zeichnet nur
    /// einen Linienzug). Nur Ebenen, keine Closures: kein Zyklus.
    lines: Rc<RefCell<Vec<shumate::PathLayer>>>,
    hooks: Rc<RefCell<Hooks>>,
}

/// Die schwache Variante von `PhotoMap`: hält die Karte nicht am Leben.
/// `WeakRef<T>` ist die GObject-Version von Javas `WeakReference<T>`.
/// Der Zustand darf stark bleiben: er enthält Fotos, aber keine Widgets, es
/// entsteht also kein Zyklus.
pub struct PhotoMapWeak {
    widget: glib::WeakRef<shumate::SimpleMap>,
    layer: glib::WeakRef<shumate::MarkerLayer>,
    state: Rc<RefCell<State>>,
    lines: Rc<RefCell<Vec<shumate::PathLayer>>>,
    hooks: Rc<RefCell<Hooks>>,
}

// Mit diesen zwei Traits versteht das `clone!`-Makro `#[weak]` auch für unseren
// eigenen Typ. Ein Trait ist wie ein Java-Interface, das man auch für fremde
// oder eigene Typen NACHTRÄGLICH implementieren kann.
impl glib::clone::Downgrade for PhotoMap {
    type Weak = PhotoMapWeak;

    fn downgrade(&self) -> Self::Weak {
        // `ObjectExt::downgrade(&x)` statt `x.downgrade()`: zwei Traits haben
        // eine Methode dieses Namens. Der volle Aufruf sagt, welche gemeint ist
        // (in Java gäbe es das Problem bei zwei Interfaces mit gleicher Default-Methode).
        PhotoMapWeak {
            widget: ObjectExt::downgrade(&self.widget),
            layer: ObjectExt::downgrade(&self.layer),
            state: Rc::clone(&self.state),
            lines: Rc::clone(&self.lines),
            hooks: Rc::clone(&self.hooks),
        }
    }
}

impl glib::clone::Upgrade for PhotoMapWeak {
    type Strong = PhotoMap;

    /// `None`, sobald die Karte schon freigegeben wurde. Beide Teile müssen
    /// noch leben, sonst gibt es nichts mehr zu aktualisieren.
    fn upgrade(&self) -> Option<PhotoMap> {
        Some(PhotoMap {
            widget: self.widget.upgrade()?,
            layer: self.layer.upgrade()?,
            state: Rc::clone(&self.state),
            lines: Rc::clone(&self.lines),
            hooks: Rc::clone(&self.hooks),
        })
    }
}

impl PhotoMap {
    pub fn new() -> Self {
        install_marker_css();

        // SimpleMap = Karte plus Zoom-Knöpfe, Kompass, Maßstab und Lizenzhinweis.
        let widget = shumate::SimpleMap::new();

        // Kartenquelle: OpenStreetMap. Die Registry kennt die gängigen Quellen.
        // `by_id` gibt ein `Option` zurück (ID unbekannt -> None), und
        // `set_map_source` nimmt ein `Option<&…>`, deshalb `.as_ref()`.
        let registry = shumate::MapSourceRegistry::with_defaults();
        widget.set_map_source(registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK).as_ref());

        // Die Marker leben auf einer eigenen Ebene über den Kacheln. Sie braucht
        // den Viewport, der weiß, welcher Kartenausschnitt gerade sichtbar ist.
        let viewport = widget.viewport().expect("SimpleMap hat einen Viewport");
        let layer = shumate::MarkerLayer::new(&viewport);
        widget.add_overlay_layer(&layer);

        let map = Self {
            widget,
            layer,
            state: Rc::default(),
            lines: Rc::default(),
            hooks: Rc::default(),
        };

        // Bei jeder Zoomänderung neu verschmelzen. Der Viewport gehört der
        // Karte, deshalb `#[weak]`: der Closure soll sie nicht am Leben halten.
        viewport.connect_zoom_level_notify(clone!(
            #[weak]
            map,
            move |_| map.on_zoom_changed()
        ));

        // Klick auf die leere Karte schließt den Fächer. Marker-Klicks werden von
        // den Gesten der Marker "beansprucht" und kommen hier nicht an. Wir
        // reagieren auf das Loslassen: ein Verschieben der Karte löst es nicht aus.
        let click = gtk::GestureClick::new();
        click.connect_released(clone!(
            #[weak]
            map,
            move |_, _, _, _| map.close_fan()
        ));
        map.widget.add_controller(click);

        // Rechtsklick auf die leere Karte: Kontextmenü für genau diesen Punkt.
        let right_click = gtk::GestureClick::builder().button(3).build();
        right_click.connect_pressed(clone!(
            #[weak]
            map,
            move |_, _, x, y| {
                let Some(viewport) = map.widget.viewport() else {
                    return;
                };
                let coords = viewport.widget_coords_to_location(&map.widget, x, y);
                map.show_context_menu(x, y, coords, true, Vec::new());
            }
        ));
        map.widget.add_controller(right_click);

        // Escape schließt ihn auch (wirkt, wenn der Fokus in der Karte liegt).
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak]
            map,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    map.close_fan();
                }
                glib::Propagation::Proceed
            }
        ));
        map.widget.add_controller(keys);

        map
    }

    pub fn widget(&self) -> &shumate::SimpleMap {
        &self.widget
    }

    /// Gibt es Fotos mit Position auf der Karte?
    pub fn has_photos(&self) -> bool {
        !self.state.borrow().cells.is_empty()
    }

    /// Ausgangsansicht, solange noch keine Fotos da sind: um `(lat, lon)`
    /// zentriert, so gezoomt, dass das Fenster etwa `span_km` breit ist.
    pub fn show_start_view(&self, lat: f64, lon: f64, span_km: f64) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        // Die Fenstergröße ist beim Start oft noch unbekannt: dann eine übliche Breite.
        let width = if self.widget.width() > 100 {
            self.widget.width()
        } else {
            900
        };
        let zoom = locate::zoom_for_span(lat, f64::from(width), span_km)
            .clamp(2.0, f64::from(viewport.max_zoom_level()));
        // Kurzer Flug statt Sprung: `set_zoom_level` + `center_on` ließen die
        // Kachelebene manchmal mit alten, grob vergrößerten Kacheln stehen (leere
        // oder unscharfe Karte, bis man das Mausrad benutzt). Beim Flug meldet
        // die Karte jeden Zwischenschritt und lädt die Kacheln neu.
        map.go_to_full_with_duration(lat, lon, zoom, VIEW_CHANGE_MS);
    }

    /// Ein Foto wurde im Panel angeklickt: Karte darauf zentrieren, und die
    /// Gruppe, zu der es gehört, zeigt es als Vorschaubild. Fotos ohne Position
    /// haben nichts zu zeigen.
    pub fn focus_photo(&self, photo: &PhotoObject) {
        let Some((lat, lon)) = photo.photo().gps else {
            return;
        };
        let Some(map) = self.widget.map() else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            state.preferred = Some(photo.clone());
            state.fan = None; // ein offener Fächer passt nicht mehr
        }
        self.clear_lines();
        map.go_to(lat, lon);
        self.rebuild_markers(true);
    }

    /// Sagt der Karte, wie sie die Zahl der ausgewählten Ziel-Fotos erfährt.
    pub fn set_target_counter(&self, counter: impl Fn() -> usize + 'static) {
        self.hooks.borrow_mut().target_count = Some(Rc::new(counter));
    }

    /// Wird aufgerufen, wenn im Kontextmenü "Koordinaten übernehmen…" gewählt
    /// wird, mit Breite und Länge des gewählten Orts.
    pub fn connect_apply_coordinates(&self, callback: impl Fn(f64, f64) + 'static) {
        self.hooks.borrow_mut().apply = Some(Rc::new(callback));
    }

    /// Kontextmenü an der Stelle (x, y) der Karte für die Koordinate `coords`.
    ///
    /// Mit `show_pin` erscheint solange das Menü offen ist ein roter Punkt auf
    /// der Koordinate. Bei einem leeren Kartenpunkt sieht man sonst nicht, was
    /// gemeint ist; ein Marker zeigt seinen Ort selbst.
    ///
    /// `group` sind die Fotos an diesem Ort (leer bei einem leeren Kartenpunkt).
    /// Hat der Ort mehr als ein Foto, gibt es zusätzlich "Gruppenbilder anzeigen…".
    fn show_context_menu(
        &self,
        x: f64,
        y: f64,
        coords: (f64, f64),
        show_pin: bool,
        group: Vec<PhotoObject>,
    ) {
        // Die Hooks nur kurz ausleihen und die Funktionen kopieren (`Rc::clone`),
        // damit die RefCell nicht gesperrt ist, während fremder Code läuft.
        let (counter, apply) = {
            let hooks = self.hooks.borrow();
            (hooks.target_count.clone(), hooks.apply.clone())
        };
        let count = counter.map_or(0, |f| f());

        let label_apply_coordinates = match count {
            0 => "Koordinaten übernehmen…".to_string(),
            1 => "Koordinaten übernehmen… (1 Foto)".to_string(),
            n => format!("Koordinaten übernehmen… ({n} Fotos)"),
        };

        let menu = gio::Menu::new();
        menu.append(Some(&label_apply_coordinates), Some("ctx.apply"));
        // Bei mehr als einem Foto am Ort: die Fotos ansehen. `append` gibt nichts
        // zurück, deshalb steht hier kein `?` (das gibt es nur bei `Result`/`Option`).
        if group.len() > 1 {
            menu.append(Some("Gruppenbilder anzeigen…"), Some("ctx.group-view"));
        }

        // Ohne ausgewählte Fotos ohne GPS gibt es nichts zu übernehmen:
        // der Eintrag bleibt ausgegraut.
        let action = gio::SimpleAction::new("apply", None);
        action.set_enabled(count > 0);
        action.connect_activate(move |_, _| {
            if let Some(apply) = &apply {
                apply(coords.0, coords.1);
            }
        });
        let view_action = gio::SimpleAction::new("group-view", None);
        let parent = ObjectExt::downgrade(&self.widget); // schwach: das Menü hängt an der Karte
        view_action.connect_activate(move |_, _| {
            if let Some(parent) = parent.upgrade() {
                group_dialog::show(&parent, &group);
            }
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&action);
        actions.add_action(&view_action);

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("ctx", Some(&actions));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.set_parent(&self.widget);
        // Ein Popover mit `set_parent` muss man selbst wieder lösen. Erst nach
        // dem Schließen und nicht mittendrin, sonst geht die Aktion verloren.
        let pin = show_pin.then(|| {
            let pin = shumate::Marker::new();
            pin.set_location(coords.0, coords.1);
            pin.set_hotspot(9.0, 9.0); // Mitte des 18-px-Punkts
            let dot = gtk::Box::builder()
                .width_request(18)
                .height_request(18)
                .build();
            dot.add_css_class("photo-marker-pin");
            pin.set_child(Some(&dot));
            self.layer.add_marker(&pin);
            pin
        });
        let layer = self.layer.clone();
        popover.connect_closed(move |popover| {
            if let Some(pin) = &pin {
                layer.remove_marker(pin);
            }
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    /// Rechtsklick auf einen Marker: Kontextmenü mit der Koordinate dieses
    /// Markers (`Some`), oder nur "verbrauchen" (`None`, bei unscharfen
    /// Markern: ihre Position ist nur ein Mittelwert, also keine Quelle).
    fn attach_context_menu(
        &self,
        widget: &gtk::Box,
        coords: Option<(f64, f64)>,
        group: Vec<PhotoObject>,
    ) {
        let gesture = gtk::GestureClick::builder().button(3).build();
        let map = self.clone();
        gesture.connect_pressed(clone!(
            #[weak]
            map,
            move |gesture, _, x, y| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let (Some(coords), Some(marker)) = (coords, gesture.widget()) else {
                    return;
                };
                // Klickposition vom Marker in Koordinaten der Karte umrechnen.
                let Some(point) = marker
                    .compute_point(&map.widget, &gtk::graphene::Point::new(x as f32, y as f32))
                else {
                    return;
                };
                map.show_context_menu(
                    f64::from(point.x()),
                    f64::from(point.y()),
                    coords,
                    false,
                    group.clone(),
                );
            }
        ));
        widget.add_controller(gesture);
    }

    /// Nimmt die Fotos mit GPS aus dem Modell, gruppiert sie nach 10-m-Zellen
    /// und zeigt den passenden Kartenausschnitt.
    pub fn show_photos(&self, photos: &gio::ListModel) {
        self.update_photos(photos, true);
    }

    /// Wie `show_photos`, aber ohne den Kartenausschnitt zu verschieben. Für
    /// Änderungen an einzelnen Fotos (z. B. neu gesetzte Koordinaten).
    pub fn refresh_photos(&self, photos: &gio::ListModel) {
        self.update_photos(photos, false);
    }

    fn update_photos(&self, photos: &gio::ListModel, fit: bool) {
        let mut points: Vec<(f64, f64)> = Vec::new();
        let mut gps_photos: Vec<PhotoObject> = Vec::new();

        // Warum nicht `photos.iter::<PhotoObject>()`? Das prüft per `assert!`, ob
        // der DEKLARIERTE Elementtyp des Modells ein PhotoObject ist. Ein
        // FlattenListModel deklariert nur "GObject", also Panic, obwohl
        // tatsächlich nur PhotoObjects drinstecken. Deshalb gehen wir per Index
        // durch und casten jedes Element einzeln (`None` = falscher Typ).
        for index in 0..photos.n_items() {
            let Some(photo_object) = photos.item(index).and_downcast::<PhotoObject>() else {
                continue;
            };

            // Fotos ohne GPS überspringen. `let … else { continue }` ist das
            // Gegenstück zu `if (gps == null) continue;`.
            let Some(position) = photo_object.photo().gps else {
                continue;
            };

            // Zwei Listen mit gleichem Index: `points[i]` ist die Position von
            // `gps_photos[i]`. Die Gruppierung kennt nur die Positionen und
            // liefert Indizes zurück, über die wir wieder an die Fotos kommen.
            points.push(position);
            gps_photos.push(photo_object); // `photo_object` wird verschoben
        }

        // Stufe 1: feste Zellen von 10 m. Hängt nicht vom Zoom ab und wird
        // deshalb nur hier berechnet, nicht bei jedem Zoomschritt.
        let cells: Vec<CellGroup> = grouping::group_by_distance(&points, GROUP_RADIUS_M)
            .into_iter()
            .map(|group| CellGroup {
                lat: group.lat,
                lon: group.lon,
                // `clone()` auf einem GObject kopiert nur den Referenzzähler.
                photos: group
                    .members
                    .iter()
                    .map(|&i| gps_photos[i].clone())
                    .collect(),
            })
            .collect();

        // `shown: None` erzwingt, dass `rebuild_markers` wirklich neu baut.
        self.clear_lines();
        *self.state.borrow_mut() = State {
            cells: Rc::new(cells),
            ..State::default()
        };

        if fit {
            self.fit_to(&points);
        }
        self.rebuild_markers(false);
    }

    /// Stufe 2: Fasst Zellen zusammen, deren Marker sich bei der aktuellen
    /// Zoomstufe überdecken würden, und baut die Marker neu. Mit `force` auch
    /// dann, wenn sich die Aufteilung nicht geändert hat.
    fn rebuild_markers(&self, force: bool) {
        let Some(viewport) = self.widget.viewport() else {
            return;
        };
        // Solange ein Fächer offen ist, bleibt die Karte so, wie er sie gebaut hat.
        if self.state.borrow().fan.is_some() {
            return;
        }
        let zoom = viewport.zoom_level();

        // Den Zustand nur kurz ausleihen: `Rc::clone` kopiert nur den Zähler,
        // danach ist die `RefCell` wieder frei.
        let cells = Rc::clone(&self.state.borrow().cells);

        // Wo stehen die Zellen bei dieser Zoomstufe auf dem Bildschirm?
        let pixels: Vec<(f64, f64)> = cells
            .iter()
            .map(|cell| grouping::web_mercator_px(cell.lat, cell.lon, zoom))
            .collect();
        let clusters = grouping::cluster_planar(&pixels, MERGE_RADIUS_PX);

        {
            let mut state = self.state.borrow_mut();
            if !force && state.shown.as_ref() == Some(&clusters) {
                return; // Gleiche Aufteilung wie zuvor: nichts zu tun.
            }
            state.shown = Some(clusters.clone());
        } // `state` wird hier freigegeben, bevor wir Widgets anfassen

        self.layer.remove_all();
        for cluster in &clusters {
            self.add_cluster_marker(&cells, cluster);
        }
    }

    /// Ein Marker für ein Cluster: eine Zelle -> exakter Marker, mehrere ->
    /// unscharfer Marker, der sich per Doppelklick auflösen lässt.
    fn add_cluster_marker(&self, cells: &[CellGroup], cluster: &[usize]) {
        let members: Vec<&CellGroup> = cluster.iter().map(|&i| &cells[i]).collect();
        let preferred = self.state.borrow().preferred.clone();
        let photos = preferred_first(
            members.iter().flat_map(|c| c.photos.iter()).collect(),
            preferred.as_ref(),
        );
        let panel = common_panel(&photos);

        // Das Vorschaubild ist das erste Foto, von dem sich ein Thumbnail laden
        // lässt. Es kommt im Hintergrund nach (`fill_picture`), der Marker steht
        // sofort da.
        let marker = shumate::Marker::new();
        marker.set_tooltip_text(Some(&tooltip(&photos)));

        // Muster auf einem Slice: Passt es auf "genau ein Element", ist es
        // eine einzelne Zelle.
        if let [cell] = members.as_slice() {
            marker.set_location(cell.lat, cell.lon);
            // Hotspot = der Pixel des Markers, der auf der Koordinate liegt.
            // Ohne Angabe wird das Widget zentriert. Wir wollen die Spitze
            // ganz links oben: (0, 0).
            marker.set_hotspot(0.0, 0.0);
            let (widget, picture) =
                group_widget_with_picture(None, photos.len(), MarkerKind::Exact, panel);
            fill_picture(&picture, &photos);
            self.attach_context_menu(&widget, Some((cell.lat, cell.lon)), cell.photos.clone());
            marker.set_child(Some(&widget));
        } else {
            // Mittelpunkt, gewichtet nach der Zahl der Fotos je Zelle.
            let total = photos.len() as f64;
            let weighted = |value: fn(&CellGroup) -> f64| {
                members
                    .iter()
                    .map(|c| value(c) * c.photos.len() as f64)
                    .sum::<f64>()
                    / total
            };
            let center = (weighted(|c| c.lat), weighted(|c| c.lon));

            marker.set_location(center.0, center.1);
            // Gleicher Anker wie beim exakten Marker: obere linke Ecke des Widgets.
            marker.set_hotspot(0.0, 0.0);

            let kind = if self.fan_blocked(members.len(), center.0) {
                MarkerKind::MergedNeedsZoom
            } else {
                MarkerKind::Merged
            };
            let (widget, picture) = group_widget_with_picture(None, photos.len(), kind, panel);
            fill_picture(&picture, &photos);
            if kind == MarkerKind::MergedNeedsZoom {
                // Mauszeiger als Lupe.
                widget.set_cursor_from_name(Some("zoom-in"));
            }
            let positions = members.iter().map(|c| (c.lat, c.lon)).collect();
            self.attach_context_menu(&widget, None, Vec::new());
            self.on_merged_click(&widget, cluster.to_vec(), positions, center);
            marker.set_child(Some(&widget));
        }

        self.layer.add_marker(&marker);
    }

    /// Klicks auf einen unscharfen Marker. Doppelklick: so weit hineinzoomen,
    /// bis sich seine Zellen nicht mehr überdecken. Einzelklick: auffächern, aber
    /// erst nach kurzer Wartezeit, damit ein Doppelklick nicht vorher den Marker
    /// wegräumt. Bei großem Maßstab nur bis `FAN_MAX_CELLS` Untergruppen.
    fn on_merged_click(
        &self,
        widget: &gtk::Box,
        cluster: Vec<usize>,
        positions: Vec<(f64, f64)>,
        center: (f64, f64),
    ) {
        let gesture = gtk::GestureClick::new();
        let map = self.clone();
        gesture.connect_pressed(clone!(
            #[weak]
            map,
            move |gesture, n_press, _x, _y| {
                // Dem Ereignis sagen, dass wir es behandeln. Sonst reagiert
                // zusätzlich die Karte selbst (Doppelklick-Zoom, Fächer schließen).
                gesture.set_state(gtk::EventSequenceState::Claimed);

                let generation = {
                    let mut state = map.state.borrow_mut();
                    state.click_generation += 1;
                    state.click_generation
                };
                if n_press == 2 {
                    map.zoom_to_separate(&positions, center);
                } else if n_press == 1 {
                    if map.fan_blocked(positions.len(), center.0) {
                        return;
                    }
                    let cluster = cluster.clone();
                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(DOUBLE_CLICK_MS),
                        clone!(
                            #[weak]
                            map,
                            move || {
                                // Inzwischen ein weiterer Klick? Dann ist das
                                // ein Doppelklick, und der hat Vorrang.
                                if map.state.borrow().click_generation == generation {
                                    map.open_fan(cluster);
                                }
                            }
                        ),
                    );
                }
            }
        ));
        widget.add_controller(gesture);
    }

    /// Die Zoomstufe hat sich geändert: ein offener Fächer passt nicht mehr
    /// (seine Pixelabstände stimmen nur für die alte Stufe) und wird geschlossen.
    fn on_zoom_changed(&self) {
        let was_open = self.state.borrow_mut().fan.take().is_some();
        if was_open {
            self.clear_lines();
        }
        self.rebuild_markers(was_open);
    }

    fn clear_lines(&self) {
        for line in self.lines.borrow_mut().drain(..) {
            self.widget.remove_overlay_layer(&line);
        }
    }

    fn close_fan(&self) {
        if self.state.borrow_mut().fan.take().is_some() {
            self.clear_lines();
            self.rebuild_markers(true);
        }
    }

    /// Fächert die Zellen eines unscharfen Markers auf einem Kreis um dessen
    /// Mittelpunkt auf. Alle anderen Marker verschwinden. Jede Zelle ist ein
    /// exakter Marker, mit einer Linie zu ihrer echten Koordinate (dort sitzt
    /// ein blauer Punkt).
    fn open_fan(&self, cluster: Vec<usize>) {
        let Some(viewport) = self.widget.viewport() else {
            return;
        };
        let zoom = viewport.zoom_level();
        let (cells, preferred) = {
            let state = self.state.borrow();
            (Rc::clone(&state.cells), state.preferred.clone())
        };
        self.clear_lines();
        self.state.borrow_mut().fan = Some(cluster.clone());

        let members: Vec<&CellGroup> = cluster.iter().map(|&i| &cells[i]).collect();
        let pixels: Vec<(f64, f64)> = members
            .iter()
            .map(|c| grouping::web_mercator_px(c.lat, c.lon, zoom))
            .collect();

        // Mittelpunkt des Fächers: der Schwerpunkt der echten Positionen.
        let n = pixels.len() as f64;
        let hub = (
            pixels.iter().map(|p| p.0).sum::<f64>() / n,
            pixels.iter().map(|p| p.1).sum::<f64>() / n,
        );

        // Plätze auf dem Kreis (Versätze zum Mittelpunkt). Jede Zelle bekommt den
        // Platz in ihrer Richtung, damit sich die Linien nicht kreuzen.
        let slots = grouping::fan_layout(members.len(), FAN_SPACING_PX);
        let directions: Vec<(f64, f64)> =
            pixels.iter().map(|p| (p.0 - hub.0, p.1 - hub.1)).collect();
        let assigned = grouping::assign_to_slots(&directions, &slots);

        self.layer.remove_all();
        let half = f64::from(MARKER_WIDTH) / 2.0;

        // Zuerst die Linien: Sie gehören UNTER die Marker. Deshalb stehen ihre
        // Ebenen hinter der Marker-Ebene. Sie enden in der Mitte des Thumbnails.
        let mut centers = Vec::new();
        for (cell, &slot) in members.iter().zip(&assigned) {
            let center_px = (hub.0 + slots[slot].0, hub.1 + slots[slot].1);
            let (lat, lon) = grouping::web_mercator_inverse(center_px.0, center_px.1, zoom);
            centers.push((lat, lon));

            let line = shumate::PathLayer::new(&viewport);
            line.set_stroke_width(2.0);
            line.set_stroke_color(Some(&gdk::RGBA::new(0.21, 0.52, 0.89, 0.9)));
            line.add_node(&shumate::Coordinate::new_full(lat, lon));
            line.add_node(&shumate::Coordinate::new_full(cell.lat, cell.lon));
            self.widget.insert_overlay_layer_behind(&line, &self.layer);
            self.lines.borrow_mut().push(line);
        }

        // Dann die Thumbnails, mit dem Hotspot in ihrer Mitte.
        for (cell, &(lat, lon)) in members.iter().zip(&centers) {
            let photos = preferred_first(cell.photos.iter().collect(), preferred.as_ref());
            let marker = shumate::Marker::new();
            marker.set_tooltip_text(Some(&tooltip(&photos)));
            marker.set_location(lat, lon);
            marker.set_hotspot(half, half);
            let (widget, picture) = group_widget_with_picture(
                None,
                photos.len(),
                MarkerKind::Fanned,
                common_panel(&photos),
            );
            fill_picture(&picture, &photos);
            // Klicks verbrauchen, damit die Karte darunter den Fächer nicht schließt.
            let swallow = gtk::GestureClick::new();
            swallow.connect_pressed(|gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            });
            widget.add_controller(swallow);
            // Die echte Koordinate der Zelle, nicht der Platz im Fächer.
            self.attach_context_menu(&widget, Some((cell.lat, cell.lon)), cell.photos.clone());
            marker.set_child(Some(&widget));
            self.layer.add_marker(&marker);
        }

        // Zuletzt die Punkte auf den echten Koordinaten, damit kein Thumbnail
        // sie verdeckt.
        for cell in &members {
            let dot = shumate::Marker::new();
            dot.set_location(cell.lat, cell.lon);
            dot.set_hotspot(6.0, 6.0);
            let dot_widget = gtk::Box::builder()
                .width_request(12)
                .height_request(12)
                .build();
            dot_widget.add_css_class("photo-marker-dot");
            dot.set_child(Some(&dot_widget));
            self.layer.add_marker(&dot);
        }

        self.widget.grab_focus();
    }

    /// Ist das Auffächern gesperrt? Bei großem Maßstab und zu vielen Untergruppen.
    fn fan_blocked(&self, cell_count: usize, lat: f64) -> bool {
        cell_count > FAN_MAX_CELLS && self.meters_per_pixel(lat) >= FAN_LIMIT_FROM_M_PER_PX
    }

    /// Wie viele Meter ein Bildschirmpixel auf Höhe der Breite `lat` zeigt.
    fn meters_per_pixel(&self, lat: f64) -> f64 {
        let zoom = self.widget.viewport().map_or(0.0, |v| v.zoom_level());
        // Erdumfang / (256 px * 2^zoom), in Ost-West-Richtung mit cos(Breite) gestaucht.
        40_075_016.686 * lat.to_radians().cos() / (256.0 * 2f64.powf(zoom))
    }

    /// Die nächste ganze Zoomstufe, auf der sich die Positionen nicht mehr
    /// überdecken. `None`, wenn das selbst auf der höchsten Stufe nicht klappt.
    fn separation_zoom(&self, positions: &[(f64, f64)]) -> Option<f64> {
        let viewport = self.widget.viewport()?;
        let max = f64::from(viewport.max_zoom_level());
        let mut zoom = viewport.zoom_level().floor() + 1.0;
        while zoom <= max {
            let pixels: Vec<_> = positions
                .iter()
                .map(|&(lat, lon)| grouping::web_mercator_px(lat, lon, zoom))
                .collect();
            if grouping::cluster_planar(&pixels, MERGE_RADIUS_PX).len() == positions.len() {
                return Some(zoom);
            }
            zoom += 1.0;
        }
        None
    }

    /// Zoomt so weit hinein, dass sich die Positionen trennen, sonst bis zur
    /// höchsten Stufe.
    fn zoom_to_separate(&self, positions: &[(f64, f64)], center: (f64, f64)) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        let target = self
            .separation_zoom(positions)
            .unwrap_or_else(|| f64::from(viewport.max_zoom_level()));
        map.go_to_full(center.0, center.1, target);
    }

    /// Zeigt den Kartenausschnitt, in dem alle Punkte samt ihrer Marker
    /// sichtbar sind, so groß wie möglich.
    fn fit_to(&self, points: &[(f64, f64)]) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };

        // Tatsächliche Größe der Karte. Ist sie noch nicht bekannt (Fenster noch
        // nicht gezeichnet), nehmen wir eine übliche Größe an.
        let width = if self.widget.width() > 100 {
            self.widget.width()
        } else {
            800
        };
        let height = if self.widget.height() > 100 {
            self.widget.height()
        } else {
            600
        };

        let spec = grouping::FitSpec {
            width: f64::from(width),
            height: f64::from(height),
            margin: FIT_MARGIN_PX,
            extra_right: f64::from(EXACT_WIDTH),
            extra_below: f64::from(MARKER_WIDTH),
            min_zoom: 2.0,
            // Ein einzelner Ort: nicht bis zur höchsten Stufe, ein Haus und ein
            // paar Straßen drumherum genügen.
            max_zoom: f64::from(viewport.max_zoom_level()).min(16.0),
        };

        let Some(view) = grouping::fit_view(points, &spec) else {
            return;
        };
        map.go_to_full_with_duration(view.lat, view.lon, view.zoom, VIEW_CHANGE_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ein künstliches Bild, absichtlich groß und nicht quadratisch.
    fn big_texture() -> gdk::MemoryTexture {
        let mut pixels = Vec::with_capacity(256 * 170 * 4);
        for y in 0..170u32 {
            for x in 0..256u32 {
                // Ein Farbverlauf, damit man in der Vorschau etwas sieht.
                pixels.extend_from_slice(&[(x as u8), 120, (y as u8).saturating_mul(2), 255]);
            }
        }
        let bytes = glib::Bytes::from_owned(pixels);
        gdk::MemoryTexture::new(256, 170, gdk::MemoryFormat::R8g8b8a8, &bytes, 256 * 4)
    }

    fn measure(widget: &gtk::Box) -> (i32, i32) {
        // `measure` liefert (Minimum, Natürlich, …).
        let (_, width, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
        let (_, height, _, _) = widget.measure(gtk::Orientation::Vertical, -1);
        (width, height)
    }

    /// Die Marker-Ebene fragt die NATÜRLICHE Größe des Widgets ab. Ein `Picture`
    /// meldet dafür die Größe seines Bildes. Ohne Gegenmaßnahme wäre der Marker
    /// also so groß wie das Thumbnail und nicht so groß wie `MARKER_PX`.
    ///
    /// GTK braucht eine Anzeige: `xvfb-run -a cargo test`.
    fn marker_size_does_not_depend_on_thumbnail_size() {
        // Der Innenabstand des Rahmens kommt aus dem CSS. Ohne es wäre der
        // Marker 4 Pixel kleiner als in der App.
        install_marker_css();

        let texture = big_texture();

        let exact = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Exact);
        assert_eq!(measure(&exact), (EXACT_WIDTH, MARKER_WIDTH));

        // Unscharfe Marker haben keine Spitze, aber genau dieselbe Größe: nur so
        // sitzt der Rahmen bei gleichem Hotspot an derselben Stelle.
        let merged = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Merged);
        assert_eq!(measure(&merged), (EXACT_WIDTH, MARKER_WIDTH));
        let hint = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::MergedNeedsZoom);
        assert_eq!(measure(&hint), (EXACT_WIDTH, MARKER_WIDTH));

        // Im Fächer: nur der Rahmen, Hotspot in der Mitte.
        let fanned = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Fanned);
        assert_eq!(measure(&fanned), (MARKER_WIDTH, MARKER_WIDTH));
    }

    /// GTK lässt sich nur in EINEM Thread starten, und Tests laufen jeder in
    /// einem eigenen Thread. Alle Tests, die GTK brauchen, hängen deshalb in
    /// diesem einen Test hintereinander.
    #[test]
    fn gtk_marker_tests() {
        gtk::init().expect("GTK braucht eine Anzeige (xvfb-run -a cargo test)");
        marker_size_does_not_depend_on_thumbnail_size();
        marker_frames_carry_the_panel_class();
    }

    /// Alle Widgets unterhalb von `widget`, die die CSS-Klasse tragen.
    fn count_with_class(widget: &gtk::Widget, class: &str) -> usize {
        let own = usize::from(widget.has_css_class(class));
        let mut below = 0;
        let mut child = widget.first_child();
        while let Some(current) = child {
            below += count_with_class(&current, class);
            child = current.next_sibling();
        }
        own + below
    }

    fn photo_at(panel: usize, lat: f64, lon: f64, name: &str) -> PhotoObject {
        let object = PhotoObject::new(crate::photo::Photo {
            path: PathBuf::from(name),
            taken: None,
            gps: Some((lat, lon)),
            size: None,
        });
        object.set_panel(panel);
        object
    }

    /// Die Panel-Farbe muss bis zum Rahmen des Markers durchkommen: Foto ->
    /// Panel -> Klasse am Rahmen. Gemischte Gruppen bleiben neutral.
    fn marker_frames_carry_the_panel_class() {
        let map = PhotoMap::new();

        let store = gio::ListStore::new::<PhotoObject>();
        // Zwei weit entfernte Orte: einer nur aus Panel 0, einer nur aus Panel 1.
        store.append(&photo_at(0, 52.0, 9.0, "a.jpg"));
        store.append(&photo_at(1, 48.0, 11.0, "b.jpg"));
        map.show_photos(store.upcast_ref());
        // Der Kartenflug braucht eine laufende Ereignisschleife. Im Test setzen wir
        // den Zoom selbst, sodass sich die zwei Orte nicht verschmelzen.
        map.widget.viewport().unwrap().set_zoom_level(10.0);
        let layer: gtk::Widget = map.layer.clone().upcast();
        assert_eq!(count_with_class(&layer, "photo-marker-frame"), 2);
        assert_eq!(count_with_class(&layer, "panel-0"), 2); // Rahmen + Spitze
        assert_eq!(count_with_class(&layer, "panel-1"), 2);

        // Ein Ort mit Fotos aus BEIDEN Panels: weißer Rahmen.
        let mixed = gio::ListStore::new::<PhotoObject>();
        mixed.append(&photo_at(0, 52.0, 9.0, "c.jpg"));
        mixed.append(&photo_at(1, 52.0, 9.0, "d.jpg"));
        map.show_photos(mixed.upcast_ref());
        assert_eq!(count_with_class(&layer, "photo-marker-frame"), 1);
        assert_eq!(count_with_class(&layer, "panel-0"), 0);
        assert_eq!(count_with_class(&layer, "panel-1"), 0);
    }

    /// Kein echter Test, sondern ein Vorschaubild der Marker, damit man das
    /// Aussehen prüfen kann, ohne die App zu starten:
    /// `PREVIEW_PNG=/tmp/marker.png xvfb-run -a cargo test render_marker_preview -- --ignored`
    #[test]
    #[ignore = "erzeugt nur ein Vorschaubild"]
    fn render_marker_preview() {
        let Ok(out) = std::env::var("PREVIEW_PNG") else {
            return;
        };
        gtk::init().expect("GTK braucht eine Anzeige");
        install_marker_css();

        let texture = big_texture();
        let row = gtk::Box::builder()
            .spacing(30)
            .margin_top(20)
            .margin_bottom(20)
            .margin_start(20)
            .margin_end(20)
            .valign(gtk::Align::End)
            .build();
        // Die Panel-Farben wie in der App.
        let settings = crate::settings::Settings::load_from(
            std::env::temp_dir().join("geotagging-preview-settings.ini"),
        );
        for (count, kind, panel) in [
            (1, MarkerKind::Exact, None),
            (12, MarkerKind::Exact, Some(0)),
            (5, MarkerKind::Merged, Some(1)),
            (20, MarkerKind::MergedNeedsZoom, None),
        ] {
            row.append(
                &group_widget_with_picture(Some(texture.upcast_ref()), count, kind, panel).0,
            );
        }
        let _keep = settings;
        let window = gtk::Window::builder()
            .child(&row)
            .default_width(360)
            .default_height(150)
            .build();
        window.present();

        // Ereignisschleife kurz laufen lassen, damit das Fenster gezeichnet wird.
        let context = glib::MainContext::default();
        for _ in 0..60 {
            while context.iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, 360.0, 150.0);
        let node = snapshot.to_node().expect("etwas gezeichnet");
        let renderer = window
            .native()
            .and_then(|n| n.renderer())
            .expect("Renderer");
        renderer
            .render_texture(&node, None)
            .save_to_png(&out)
            .expect("PNG schreiben");
    }
}
