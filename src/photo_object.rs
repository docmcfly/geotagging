use std::cell::{Cell, OnceCell, Ref, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::photo::Photo;

// Warum gibt es das?
//
// `gio::ListStore` (das Datenmodell für GridView/ListView) kann nur
// GObjects speichern, kein beliebiges Rust-Struct. `PhotoObject` ist deshalb
// ein dünner GObject-Wrapper um unser `Photo`.
//
// Das Muster hat immer zwei Teile:
//   1. `mod imp`: das Innenleben (die Daten)
//   2. `glib::wrapper!`: die Hülle, mit der der Rest der App arbeitet
// In Java wäre das eine Klasse. Hier sind es zwei, weil GObject (C) das so will.
mod imp {
    use super::*;

    /// `OnceCell<Photo>`: ein Feld, das genau EINMAL gesetzt werden darf.
    /// Danach ist es nur noch lesbar. Wir brauchen das, weil GObject erst das
    /// leere Objekt baut (`Default`) und wir die Daten erst danach einfüllen.
    ///
    /// Darin sitzt eine `RefCell<Photo>`, weil sich die GPS-Daten ändern können
    /// (nach dem Schreiben in die Datei). `has_gps` ist zusätzlich eine
    /// GObject-Property: Widgets können darauf lauschen (wie ein
    /// `PropertyChangeListener` in Java) und sich selbst aktualisieren.
    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::PhotoObject)]
    pub struct PhotoObject {
        pub photo: OnceCell<RefCell<Photo>>,
        #[property(get)]
        pub has_gps: Cell<bool>,
        /// Aus welchem Panel stammt das Foto (0 = links, 1 = rechts)? Bestimmt
        /// die Rahmenfarbe auf der Karte.
        pub panel: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PhotoObject {
        const NAME: &'static str = "GeotaggingPhotoObject";
        type Type = super::PhotoObject;
        type ParentType = glib::Object; // Java: extends Object
    }

    #[glib::derived_properties]
    impl ObjectImpl for PhotoObject {}
}

glib::wrapper! {
    pub struct PhotoObject(ObjectSubclass<imp::PhotoObject>);
}

impl PhotoObject {
    pub fn new(photo: Photo) -> Self {
        let obj: Self = glib::Object::new();
        // `.set()` gibt ein `Result` zurück: Fehler, falls schon gesetzt.
        // Das kann hier nicht passieren, daher `expect` (Panic mit Nachricht).
        obj.imp().has_gps.set(photo.gps.is_some());
        obj.imp()
            .photo
            .set(RefCell::new(photo))
            .expect("Photo wird nur einmal gesetzt");
        obj
    }

    pub fn panel(&self) -> usize {
        self.imp().panel.get()
    }

    pub fn set_panel(&self, panel: usize) {
        self.imp().panel.set(panel);
    }

    /// Gibt Lesezugriff auf das Photo zurück. `Ref` ist ein "Leihschein" der
    /// `RefCell`: solange er lebt, darf niemand `set_gps` aufrufen (sonst Panic).
    /// Deshalb den Wert nicht lange festhalten.
    pub fn photo(&self) -> Ref<'_, Photo> {
        self.imp().photo.get().expect("Photo ist gesetzt").borrow()
    }

    /// Setzt die Position (nachdem sie in die Datei geschrieben wurde) und
    /// meldet die Änderung allen, die auf `has-gps` lauschen.
    pub fn set_gps(&self, lat: f64, lon: f64) {
        self.imp()
            .photo
            .get()
            .expect("Photo ist gesetzt")
            .borrow_mut()
            .gps = Some((lat, lon));
        self.imp().has_gps.set(true);
        self.notify_has_gps();
    }
}
