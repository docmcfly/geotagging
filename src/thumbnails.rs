// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Loading and caching thumbnails. Panel and map share the cache: a photo that
//! was already visible in the grid does not need to be decoded again for a marker.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gtk::{gdk, gdk_pixbuf, gio, glib};

/// Edge length in which thumbnails are decoded. They are displayed at this size
/// or smaller (zoom slider, markers).
const THUMB_PIXELS: i32 = 256;

/// Upper limit of the cache. A thumbnail takes up roughly 200 KB.
const MAX_ENTRIES: usize = 300;

// `thread_local!`: a variable that exists once per thread. That fits here:
// `gdk::Texture` may only be used in the GTK thread, and the compiler would
// reject a global `static` for it anyway because it is not thread-safe.
//
// We need `RefCell` because a `static` can only be read. The cell allows
// changing the value at run time.
thread_local! {
    // The value `None` means "decoding failed before". We remember that too, so a
    // broken file is not retried on every redraw.
    static CACHE: RefCell<HashMap<PathBuf, Option<gdk::Texture>>> = RefCell::new(HashMap::new());
}

/// What happens when a thumbnail is ready.
type Callback = Box<dyn FnOnce(Option<gdk::Texture>)>;

thread_local! {
    /// Jobs that are currently running, with everyone waiting for the result. If
    /// panel and map request the same photo, it is decoded only once.
    static PENDING: RefCell<HashMap<PathBuf, Vec<Callback>>> = RefCell::new(HashMap::new());
}

/// Requests the thumbnail of a photo. `callback` is called with the result
/// (`None` = unreadable):
///   - immediately if it is in the cache,
///   - otherwise later in the UI thread, after a background thread decoded it.
/// The caller must expect that its widget has disappeared or been reused for
/// something else by then, and check that in the callback.
pub fn request(path: &Path, callback: impl FnOnce(Option<gdk::Texture>) + 'static) {
    // `with_borrow` borrows the contents of the RefCell only for this block.
    // `cloned()` copies the hit out: for a `Texture` that is just a reference
    // count, not an image.
    if let Some(cached) = CACHE.with_borrow(|cache| cache.get(path).cloned()) {
        callback(cached);
        return;
    }

    // Register. If someone was here before us, the job is already running.
    let is_first = PENDING.with_borrow_mut(|pending| {
        let waiting = pending.entry(path.to_path_buf()).or_default();
        waiting.push(Box::new(callback));
        waiting.len() == 1
    });
    if !is_first {
        return;
    }

    let path = path.to_path_buf();
    glib::spawn_future_local(async move {
        // Decoding runs in the thread pool. Only the path goes in, only the result
        // comes out. `Err` would mean the thread crashed.
        let worker_path = path.clone();
        let texture = gio::spawn_blocking(move || load(&worker_path))
            .await
            .ok()
            .flatten();

        CACHE.with_borrow_mut(|cache| {
            // Crude brake against memory growth: when the cache is full it is cleared
            // completely. Simple, and reloading visible items is cheap.
            if cache.len() >= MAX_ENTRIES {
                cache.clear();
            }
            cache.insert(path.clone(), texture.clone());
        });

        // Take the waiting callbacks out first, then call them: a callback may call
        // `request` again without borrowing the RefCell twice.
        let waiting = PENDING
            .with_borrow_mut(|pending| pending.remove(&path))
            .unwrap_or_default();
        for callback in waiting {
            callback(texture.clone());
        }
    });
}

/// Like `request`, but for several photos: the first one whose thumbnail can be
/// loaded wins. If there is none, the result is `None`.
pub fn request_first(mut paths: Vec<PathBuf>, callback: impl FnOnce(Option<gdk::Texture>) + 'static) {
    // Working from the back is cheap (`pop`), so reverse first.
    paths.reverse();
    request_next(paths, Box::new(callback));
}

fn request_next(mut paths: Vec<PathBuf>, callback: Callback) {
    let Some(path) = paths.pop() else {
        callback(None);
        return;
    };
    request(&path, move |texture| match texture {
        Some(_) => callback(texture),
        None => request_next(paths, callback), // unreadable: try the next one
    });
}

/// Loads a photo directly at thumbnail size. The JPEG decoder can scale down
/// while reading, so this is fast.
fn load(path: &Path) -> Option<gdk::Texture> {
    let pixbuf =
        gdk_pixbuf::Pixbuf::from_file_at_scale(path, THUMB_PIXELS, THUMB_PIXELS, true).ok()?;
    // Portrait photos carry their rotation in EXIF. If there is none, use the
    // original.
    let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::prelude::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Runs the event loop until `done()` holds (or 5 s have passed).
    fn run_until(context: &glib::MainContext, done: impl Fn() -> bool) {
        for _ in 0..500 {
            while context.iteration(false) {}
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("thumbnail not loaded in time");
    }

    #[test]
    fn thumbnails_arrive_in_the_background_and_are_shared() {
        let dir = std::env::temp_dir().join(format!("geotagging-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.jpg");
        let broken = dir.join("broken.jpg");
        gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 400, 300)
            .unwrap()
            .savev(&good, "jpeg", &[])
            .unwrap();
        std::fs::write(&broken, b"not a JPEG").unwrap();

        // Own event loop for this test: the default loop belongs to the first thread
        // that uses it, and tests run in parallel.
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let done = Rc::new(Cell::new(0));
                let hits = Rc::new(Cell::new(0));

                // Two requests for the same photo: both get the result.
                for _ in 0..2 {
                    let (done, hits) = (done.clone(), hits.clone());
                    request(&good, move |texture| {
                        hits.set(hits.get() + texture.map_or(0, |t| (t.width() <= 256) as u32));
                        done.set(done.get() + 1);
                    });
                }
                // Nothing happened synchronously: the call returns immediately.
                assert_eq!(done.get(), 0);
                run_until(&context, || done.get() >= 2);
                assert_eq!(hits.get(), 2);

                // The first readable one wins, the broken one before it is skipped.
                let got = Rc::new(Cell::new(0));
                {
                    let got = got.clone();
                    request_first(vec![broken.clone(), good.clone()], move |texture| {
                        got.set(if texture.is_some() { 2 } else { 1 });
                    });
                }
                run_until(&context, || got.get() != 0);
                assert_eq!(got.get(), 2);
            })
            .unwrap();

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
