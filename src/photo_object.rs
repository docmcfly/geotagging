// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

use std::cell::{Cell, OnceCell, Ref, RefCell};

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::photo::Photo;

// Why does this exist?
//
// `gio::ListStore` (the data model behind GridView/ListView) can only store
// GObjects, not arbitrary Rust structs. `PhotoObject` is therefore a thin
// GObject wrapper around our `Photo`.
//
// The pattern always has two parts:
//   1. `mod imp`: the inner part (the data)
//   2. `glib::wrapper!`: the outer shell the rest of the app works with
mod imp {
    use super::*;

    /// `OnceCell<Photo>`: a field that may be set exactly ONCE and is read-only
    /// afterwards. GObject first builds an empty object (`Default`), and the data is
    /// filled in afterwards.
    ///
    /// The `Photo` sits in a `RefCell` because its GPS data can change (after it has
    /// been written to the file). `has_gps` is additionally a GObject property:
    /// widgets can listen to it and update themselves when it changes.
    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::PhotoObject)]
    pub struct PhotoObject {
        pub photo: OnceCell<RefCell<Photo>>,
        #[property(get)]
        pub has_gps: Cell<bool>,
        /// Which panel the photo comes from (0 = left, 1 = right). Determines the
        /// frame color on the map.
        pub panel: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PhotoObject {
        const NAME: &'static str = "GeotaggingPhotoObject";
        type Type = super::PhotoObject;
        type ParentType = glib::Object;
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
        // `.set()` returns a `Result`: an error if it was already set.
        // That cannot happen here, hence `expect` (panic with a message).
        obj.imp().has_gps.set(photo.gps.is_some());
        obj.imp()
            .photo
            .set(RefCell::new(photo))
            .expect("photo is set only once");
        obj
    }

    pub fn panel(&self) -> usize {
        self.imp().panel.get()
    }

    pub fn set_panel(&self, panel: usize) {
        self.imp().panel.set(panel);
    }

    /// Read access to the photo. `Ref` is a "loan slip" from the `RefCell`: while
    /// it lives, nobody may call `set_gps` (otherwise: panic). So do not hold on to
    /// it for long.
    pub fn photo(&self) -> Ref<'_, Photo> {
        self.imp().photo.get().expect("photo is set").borrow()
    }

    /// Stores the position (after it has been written to the file) and notifies
    /// everyone listening to `has-gps`.
    pub fn set_gps(&self, lat: f64, lon: f64) {
        self.imp()
            .photo
            .get()
            .expect("photo is set")
            .borrow_mut()
            .gps = Some((lat, lon));
        self.imp().has_gps.set(true);
        self.notify_has_gps();
    }

    /// Forgets the position (after it has been removed from the file).
    pub fn clear_gps(&self) {
        self.imp()
            .photo
            .get()
            .expect("photo is set")
            .borrow_mut()
            .gps = None;
        self.imp().has_gps.set(false);
        self.notify_has_gps();
    }
}
