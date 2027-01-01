// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! A window that shows one photo large, with zoom, to find details that tell
//! where it was taken. It is not modal: the map stays usable next to it.
//!
//! There is at most one such window; the next photo is shown in the same one.
//! From there one can page through all photos of the panel it came from.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};

use crate::i18n::{tr, tr_f};
use crate::photo_object::PhotoObject;

/// Zoom factor of one wheel notch, key press or button click.
const ZOOM_STEP: f64 = 1.25;
/// Largest zoom: 1.0 means one image pixel per screen pixel.
const MAX_ZOOM: f64 = 4.0;
/// How far the arrow keys move a zoomed picture (pixels).
const PAN_STEP: f64 = 80.0;

struct Viewer {
    window: adw::Window,
    title: adw::WindowTitle,
    scroller: gtk::ScrolledWindow,
    picture: gtk::Picture,
    spinner: gtk::Spinner,
    error: gtk::Label,
    /// `None`: the picture fits into the window. Otherwise the zoom factor.
    zoom: Cell<Option<f64>>,
    /// Where the mouse pointer is, relative to `scroller`.
    pointer: Cell<Option<(f64, f64)>>,
    path: RefCell<PathBuf>,
    /// The photos to page through (those of one panel) and the one shown.
    photos: RefCell<Option<(gio::ListModel, PhotoObject)>>,
    previous: gtk::Button,
    next: gtk::Button,
    /// Counts the requested photos, so a late result of an earlier one is ignored.
    generation: Cell<u32>,
}

thread_local! {
    // The only strong reference. The closures on the widgets hold weak ones,
    // otherwise window and viewer would keep each other alive.
    static VIEWER: RefCell<Option<Rc<Viewer>>> = const { RefCell::new(None) };
}

/// Shows the photo in the viewer window, which is created if necessary. `photos`
/// is the list it belongs to, for paging.
pub fn show(photo: &PhotoObject, photos: &impl IsA<gio::ListModel>) {
    let existing = VIEWER.with_borrow(Clone::clone);
    let viewer = existing.unwrap_or_else(|| {
        let viewer = Viewer::new();
        VIEWER.set(Some(Rc::clone(&viewer)));
        viewer
    });

    viewer.display(photos.upcast_ref(), photo);
    viewer.window.present();
}

/// A list the viewer can page through, made of some photos.
pub fn list_of(photos: &[PhotoObject]) -> gio::ListStore {
    let list = gio::ListStore::new::<PhotoObject>();
    list.extend_from_slice(photos);
    list
}

/// Closes the viewer window, if it is open.
pub fn close() {
    let viewer = VIEWER.with_borrow(Clone::clone);
    if let Some(viewer) = viewer {
        viewer.window.close();
    }
}

/// Opens the file with the image viewer of the system.
pub fn open_externally(parent: &impl IsA<gtk::Widget>, path: &Path) {
    let parent = parent.upcast_ref::<gtk::Widget>().clone();
    let window = parent.root().and_downcast::<gtk::Window>();
    let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
    launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |result| {
        // Closing the "open with" dialog of the system is not an error.
        if let Err(error) = result
            && !error.matches(gtk::DialogError::Dismissed)
        {
            let dialog = adw::AlertDialog::builder()
                .heading(tr("The photo could not be opened"))
                .body(error.to_string())
                .build();
            dialog.add_response("ok", &tr("OK"));
            dialog.present(Some(&parent));
        }
    });
}

/// Decodes the whole file, turned the way EXIF says. Runs in a background thread.
fn decode(path: &Path) -> Option<gdk::Texture> {
    let pixbuf = gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

/// Where the photo is in the list, if it is still in it.
fn position_of(photos: &gio::ListModel, photo: &PhotoObject) -> Option<u32> {
    (0..photos.n_items()).find(|&i| photos.item(i).and_downcast::<PhotoObject>().as_ref() == Some(photo))
}

/// The new scroll position in one direction so that the image point under
/// `pointer` stays there when the zoom changes. `image` is the length of the
/// image in pixels, `view` that of the visible area. A picture smaller than the
/// view is centered.
fn scroll_after_zoom(
    scroll: f64,
    pointer: f64,
    view: f64,
    image: f64,
    old_zoom: f64,
    new_zoom: f64,
) -> f64 {
    let margin = |zoom: f64| ((view - image * zoom) / 2.0).max(0.0);
    let point = (scroll + pointer - margin(old_zoom)) / old_zoom;
    let target = point * new_zoom + margin(new_zoom) - pointer;
    target.clamp(0.0, (image * new_zoom - view).max(0.0))
}

impl Viewer {
    fn new() -> Rc<Self> {
        let title = adw::WindowTitle::new("", "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        let button = |icon: &str, tooltip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .build()
        };
        let zoom_out = button("zoom-out-symbolic", &tr("Zoom out (-)"));
        let fit = button("zoom-fit-best-symbolic", &tr("Fit to window (0)"));
        let zoom_in = button("zoom-in-symbolic", &tr("Zoom in (+)"));
        let external = button("document-open-symbolic", &tr("Open externally…"));
        let previous = button("go-previous-symbolic", &tr("Previous photo (Page Up)"));
        let next = button("go-next-symbolic", &tr("Next photo (Page Down)"));
        // "linked": the two buttons look like one control.
        let paging = gtk::Box::builder().css_classes(["linked"]).build();
        paging.append(&previous);
        paging.append(&next);
        header.pack_start(&paging);
        header.pack_start(&zoom_out);
        header.pack_start(&fit);
        header.pack_start(&zoom_in);
        header.pack_end(&external);

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&picture)
            .hexpand(true)
            .vexpand(true)
            .build();
        let spinner = gtk::Spinner::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_request(48)
            .height_request(48)
            .build();
        let error = gtk::Label::builder()
            .label(tr("The picture could not be loaded"))
            .visible(false)
            .build();
        let content = gtk::Overlay::builder().child(&scroller).build();
        content.add_overlay(&spinner);
        content.add_overlay(&error);

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&content));
        let window = adw::Window::builder()
            .default_width(900)
            .default_height(700)
            .content(&view)
            .build();

        let viewer = Rc::new(Viewer {
            window,
            title,
            scroller,
            picture,
            spinner,
            error,
            zoom: Cell::new(None),
            pointer: Cell::new(None),
            path: RefCell::default(),
            photos: RefCell::default(),
            previous,
            next,
            generation: Cell::new(0),
        });
        viewer.connect_buttons(&zoom_out, &fit, &zoom_in, &external);
        viewer.connect_pointer();
        viewer.connect_keys();
        viewer.window.connect_close_request(|_| {
            VIEWER.set(None);
            glib::Propagation::Proceed
        });
        viewer
    }

    fn connect_buttons(
        self: &Rc<Self>,
        zoom_out: &gtk::Button,
        fit: &gtk::Button,
        zoom_in: &gtk::Button,
        external: &gtk::Button,
    ) {
        let weak: Weak<Self> = Rc::downgrade(self);
        let on_click = |button: &gtk::Button, action: fn(&Viewer)| {
            let weak = weak.clone();
            button.connect_clicked(move |_| {
                if let Some(viewer) = weak.upgrade() {
                    action(&viewer);
                }
            });
        };
        on_click(zoom_out, |v| v.zoom_by(1.0 / ZOOM_STEP, None));
        on_click(fit, |v| v.set_zoom(None, None));
        on_click(zoom_in, |v| v.zoom_by(ZOOM_STEP, None));
        on_click(external, |v| open_externally(&v.window, &v.path.borrow()));
        for (button, offset) in [(&self.previous, -1), (&self.next, 1)] {
            let weak = weak.clone();
            button.connect_clicked(move |_| {
                if let Some(viewer) = weak.upgrade() {
                    viewer.page(offset);
                }
            });
        }
    }

    /// Wheel zooms, dragging moves, a double click switches between "fit" and the
    /// original size.
    fn connect_pointer(self: &Rc<Self>) {
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            if let Some(viewer) = weak.upgrade() {
                viewer.pointer.set(Some((x, y)));
            }
        });
        self.scroller.add_controller(motion);

        // Capture phase: before the ScrolledWindow uses the wheel for scrolling.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        wheel.connect_scroll(move |_, _, dy| {
            if let Some(viewer) = weak.upgrade() {
                // `powf`: a touchpad delivers many small steps.
                viewer.zoom_by(ZOOM_STEP.powf(-dy), viewer.pointer.get());
            }
            glib::Propagation::Stop
        });
        self.scroller.add_controller(wheel);

        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new((0.0, 0.0)));
        let weak = Rc::downgrade(self);
        let from = Rc::clone(&start);
        drag.connect_drag_begin(move |_, _, _| {
            if let Some(viewer) = weak.upgrade() {
                from.set((
                    viewer.scroller.hadjustment().value(),
                    viewer.scroller.vadjustment().value(),
                ));
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |_, dx, dy| {
            if let Some(viewer) = weak.upgrade() {
                let (x, y) = start.get();
                viewer.scroller.hadjustment().set_value(x - dx);
                viewer.scroller.vadjustment().set_value(y - dy);
            }
        });
        self.scroller.add_controller(drag);

        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |_, n_press, x, y| {
            let Some(viewer) = weak.upgrade().filter(|_| n_press == 2) else {
                return;
            };
            if viewer.zoom.get().is_some() {
                viewer.set_zoom(None, None);
            } else {
                // A picture smaller than the window: 100 % would change nothing.
                let target = if viewer.fit_zoom() < 1.0 { 1.0 } else { 2.0 };
                viewer.set_zoom(Some(target), Some((x, y)));
            }
        });
        self.scroller.add_controller(click);
    }

    fn connect_keys(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(viewer) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let pan = |adjustment: gtk::Adjustment, by: f64| {
                adjustment.set_value(adjustment.value() + by);
            };
            // Left and right move a zoomed picture, otherwise they page.
            let zoomed = viewer.zoom.get().is_some();
            match key {
                gdk::Key::Page_Up => viewer.page(-1),
                gdk::Key::Page_Down => viewer.page(1),
                gdk::Key::Left if !zoomed => viewer.page(-1),
                gdk::Key::Right if !zoomed => viewer.page(1),
                gdk::Key::Escape => viewer.window.close(),
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                    viewer.zoom_by(ZOOM_STEP, None)
                }
                gdk::Key::minus | gdk::Key::KP_Subtract => viewer.zoom_by(1.0 / ZOOM_STEP, None),
                gdk::Key::_0 | gdk::Key::KP_0 => viewer.set_zoom(None, None),
                gdk::Key::_1 | gdk::Key::KP_1 => viewer.set_zoom(Some(1.0), None),
                gdk::Key::Left => pan(viewer.scroller.hadjustment(), -PAN_STEP),
                gdk::Key::Right => pan(viewer.scroller.hadjustment(), PAN_STEP),
                gdk::Key::Up => pan(viewer.scroller.vadjustment(), -PAN_STEP),
                gdk::Key::Down => pan(viewer.scroller.vadjustment(), PAN_STEP),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.window.add_controller(keys);
    }

    /// Shows `photo` with its name, date and place in the list.
    fn display(self: &Rc<Self>, photos: &gio::ListModel, photo: &PhotoObject) {
        *self.photos.borrow_mut() = Some((photos.clone(), photo.clone()));
        let position = position_of(photos, photo);
        let count = photos.n_items();
        self.previous.set_sensitive(position.is_some_and(|p| p > 0));
        self.next
            .set_sensitive(position.is_some_and(|p| p + 1 < count));

        let data = photo.photo();
        self.title.set_title(&data.file_name());
        self.picture.set_alternative_text(Some(&data.file_name()));
        let date = data.taken.clone().unwrap_or_else(|| tr("Date unknown"));
        let subtitle = match position {
            Some(position) => tr_f(
                "{position} of {count} · {date}",
                &[
                    ("position", &(position + 1).to_string()),
                    ("count", &count.to_string()),
                    ("date", &date),
                ],
            ),
            None => date,
        };
        self.title.set_subtitle(&subtitle);
        self.load(data.path.clone());
    }

    /// Goes `offset` photos further. Stops at both ends, and does nothing if the
    /// panel shows another folder by now.
    fn page(self: &Rc<Self>, offset: i64) {
        let Some((photos, current)) = self.photos.borrow().clone() else {
            return;
        };
        let target = position_of(&photos, &current)
            .and_then(|p| u32::try_from(i64::from(p) + offset).ok())
            .and_then(|p| photos.item(p))
            .and_downcast::<PhotoObject>();
        if let Some(photo) = target {
            self.display(&photos, &photo);
        }
    }

    fn load(self: &Rc<Self>, path: PathBuf) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        *self.path.borrow_mut() = path.clone();
        self.picture.set_paintable(None::<&gdk::Paintable>);
        self.set_zoom(None, None);
        self.error.set_visible(false);
        self.spinner.start();

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let texture = gio::spawn_blocking(move || decode(&path))
                .await
                .ok()
                .flatten();
            let Some(viewer) = weak.upgrade() else {
                return; // window closed meanwhile
            };
            if viewer.generation.get() != generation {
                return; // another photo was chosen meanwhile
            }
            viewer.spinner.stop();
            viewer.error.set_visible(texture.is_none());
            viewer.picture.set_paintable(texture.as_ref());
        });
    }

    /// Size of the loaded image in pixels.
    fn image_size(&self) -> Option<(f64, f64)> {
        let image = self.picture.paintable()?;
        let (width, height) = (image.intrinsic_width(), image.intrinsic_height());
        (width > 0 && height > 0).then(|| (f64::from(width), f64::from(height)))
    }

    /// The zoom factor at which the picture just fits into the window.
    fn fit_zoom(&self) -> f64 {
        let Some((width, height)) = self.image_size() else {
            return 1.0;
        };
        let x = f64::from(self.scroller.width()) / width;
        let y = f64::from(self.scroller.height()) / height;
        x.min(y)
    }

    fn zoom_by(&self, factor: f64, at: Option<(f64, f64)>) {
        let current = self.zoom.get().unwrap_or_else(|| self.fit_zoom());
        self.set_zoom(Some(current * factor), at);
    }

    /// Changes the zoom. The image point at `at` (default: the middle) stays where
    /// it is. Zooming out to the fitting size or below returns to "fit".
    fn set_zoom(&self, zoom: Option<f64>, at: Option<(f64, f64)>) {
        let fit = self.fit_zoom();
        let zoom = zoom
            .map(|z| z.min(MAX_ZOOM))
            .filter(|&z| z > fit && self.image_size().is_some());
        let old = self.zoom.replace(zoom).unwrap_or(fit);

        let (Some(zoom), Some((width, height))) = (zoom, self.image_size()) else {
            self.picture.set_size_request(-1, -1);
            self.picture.set_cursor_from_name(None);
            return;
        };
        self.picture
            .set_size_request((width * zoom) as i32, (height * zoom) as i32);
        self.picture.set_cursor_from_name(Some("grab"));

        let (view_width, view_height) = (
            f64::from(self.scroller.width()),
            f64::from(self.scroller.height()),
        );
        let (x, y) = at.unwrap_or((view_width / 2.0, view_height / 2.0));
        for (adjustment, pointer, view, image) in [
            (self.scroller.hadjustment(), x, view_width, width),
            (self.scroller.vadjustment(), y, view_height, height),
        ] {
            let target = scroll_after_zoom(adjustment.value(), pointer, view, image, old, zoom);
            // The new size is only laid out later: announce it now, otherwise the
            // position would be cut off at the old size.
            adjustment.set_upper((image * zoom).max(view));
            adjustment.set_value(target);
        }
    }
}

/// Loading and zooming with a real window. Needs GTK, therefore it is called from
/// the single GTK test in `map_view`.
#[cfg(test)]
pub fn check_viewer() {
    let path = std::env::temp_dir().join(format!("geotagging-viewer-{}.jpg", std::process::id()));
    gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 3000, 2000)
        .unwrap()
        .savev(&path, "jpeg", &[])
        .unwrap();
    let new_photo = || {
        PhotoObject::new(crate::photo::Photo {
            path: path.clone(),
            taken: None,
            gps: None,
            size: None,
        })
    };
    let (photo, second) = (new_photo(), new_photo());
    let photos = gio::ListStore::new::<PhotoObject>();
    photos.append(&photo);
    photos.append(&second);

    let wait = |done: &dyn Fn() -> bool| {
        let context = glib::MainContext::default();
        for _ in 0..1000 {
            context.iteration(false);
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("viewer did not get there in time");
    };

    show(&photo, &photos);
    let viewer = VIEWER.with_borrow(Clone::clone).expect("viewer exists");
    wait(&|| viewer.image_size().is_some() && viewer.scroller.width() > 100);

    viewer.set_zoom(Some(1.0), None);
    wait(&|| viewer.picture.width() == 3000);
    // The middle of the picture stays in the middle.
    let h = viewer.scroller.hadjustment();
    assert!((h.value() + h.page_size() / 2.0 - 1500.0).abs() < 5.0);

    viewer.set_zoom(Some(100.0), None);
    assert_eq!(viewer.zoom.get(), Some(MAX_ZOOM));
    viewer.zoom_by(0.001, None);
    assert_eq!(viewer.zoom.get(), None);

    // Paging stops at both ends.
    let shown = || viewer.photos.borrow().as_ref().map(|(_, p)| p.clone());
    assert!(!viewer.previous.is_sensitive() && viewer.next.is_sensitive());
    viewer.page(-1);
    assert_eq!(shown().as_ref(), Some(&photo));
    viewer.page(1);
    assert_eq!(shown().as_ref(), Some(&second));
    assert!(viewer.previous.is_sensitive() && !viewer.next.is_sensitive());
    viewer.page(1);
    assert_eq!(shown().as_ref(), Some(&second));
    // Another folder: nothing to page to.
    photos.remove_all();
    viewer.page(-1);
    assert_eq!(shown().as_ref(), Some(&second));

    // The same window is used for the next photo.
    show(&photo, &photos);
    let again = VIEWER.with_borrow(Clone::clone).expect("viewer exists");
    assert!(Rc::ptr_eq(&viewer, &again));
    close();
    assert!(VIEWER.with_borrow(Option::is_none));

    std::fs::remove_file(&path).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        // Image 1000 px, view 500 px, scrolled to 100: the pointer at 200 is on image
        // pixel 300. At twice the size it is at 600, so scroll to 400.
        assert_eq!(scroll_after_zoom(100.0, 200.0, 500.0, 1000.0, 1.0, 2.0), 400.0);
        // From a centered, small picture: the middle stays the middle.
        assert_eq!(scroll_after_zoom(0.0, 250.0, 500.0, 1000.0, 0.4, 1.0), 250.0);
        // Never beyond the edges.
        assert_eq!(scroll_after_zoom(0.0, 500.0, 500.0, 1000.0, 2.0, 1.0), 0.0);
    }
}
