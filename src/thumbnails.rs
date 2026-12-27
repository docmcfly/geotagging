//! Thumbnails laden und zwischenspeichern. Panel und Karte teilen sich den
//! Zwischenspeicher: Ein Foto, das schon im Raster sichtbar war, muss für
//! den Marker nicht noch einmal dekodiert werden.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gtk::{gdk, gdk_pixbuf, gio, glib};

/// Kantenlänge, in der Thumbnails dekodiert werden. Angezeigt werden sie
/// kleiner oder gleich groß (Zoom-Regler, Marker).
const THUMB_PIXELS: i32 = 256;

/// Obergrenze für den Zwischenspeicher. Ein Thumbnail belegt rund 200 KB.
const MAX_ENTRIES: usize = 300;

// `thread_local!`: eine Variable, die es pro Thread einmal gibt. Es ist das
// Rust-Gegenstück zu einem `static`-Feld (oder Singleton) in Java, nur für
// einen einzigen Thread. Das passt: `gdk::Texture` darf nur im GTK-Thread
// benutzt werden, und der Compiler würde eine globale `static`-Variable
// dafür ohnehin ablehnen, weil sie nicht thread-sicher ist.
//
// `RefCell` brauchen wir, weil man `static`s nur lesen darf. Die Zelle erlaubt
// das Ändern zur Laufzeit.
thread_local! {
    // Wert `None` heißt: "Dekodieren war schon einmal erfolglos". Das merken wir
    // uns auch, damit eine kaputte Datei nicht bei jedem Zeichnen erneut
    // versucht wird.
    static CACHE: RefCell<HashMap<PathBuf, Option<gdk::Texture>>> = RefCell::new(HashMap::new());
}

/// Was passiert, wenn ein Thumbnail fertig ist.
type Callback = Box<dyn FnOnce(Option<gdk::Texture>)>;

thread_local! {
    /// Aufträge, die gerade laufen, mit allen, die auf das Ergebnis warten.
    /// Fragen Panel und Karte dasselbe Foto an, wird es nur einmal dekodiert.
    static PENDING: RefCell<HashMap<PathBuf, Vec<Callback>>> = RefCell::new(HashMap::new());
}

/// Fordert das Thumbnail zu einem Foto an. `callback` wird mit dem Ergebnis
/// aufgerufen (`None` = nicht lesbar):
///   - sofort, wenn es im Zwischenspeicher liegt,
///   - sonst später im UI-Thread, nachdem ein Hintergrund-Thread es dekodiert hat.
/// Der Aufrufer muss damit rechnen, dass sein Widget bis dahin verschwunden
/// oder für etwas anderes wiederverwendet ist, und das im Callback prüfen.
pub fn request(path: &Path, callback: impl FnOnce(Option<gdk::Texture>) + 'static) {
    // `with_borrow` leiht den Inhalt der RefCell nur für diesen Block. `cloned()`
    // kopiert den Treffer heraus: bei einer `Texture` ist das nur ein
    // Referenzzähler, kein Bild.
    if let Some(cached) = CACHE.with_borrow(|cache| cache.get(path).cloned()) {
        callback(cached);
        return;
    }

    // Anmelden. War schon jemand vor uns da, läuft der Auftrag bereits.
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
        // Das Dekodieren läuft im Thread-Pool. Nur der Pfad geht hinein, nur das
        // Ergebnis kommt heraus. `Err` hieße: der Thread ist abgestürzt.
        let worker_path = path.clone();
        let texture = gio::spawn_blocking(move || load(&worker_path))
            .await
            .ok()
            .flatten();

        CACHE.with_borrow_mut(|cache| {
            // Grobe Bremse gegen Speicherwachstum: Ist der Speicher voll, wird er
            // ganz geleert. Einfach, und bei sichtbaren Elementen ist ein
            // Nachladen billig.
            if cache.len() >= MAX_ENTRIES {
                cache.clear();
            }
            cache.insert(path.clone(), texture.clone());
        });

        // Erst die Wartenden herausnehmen, dann aufrufen: ein Callback darf
        // selbst wieder `request` aufrufen, ohne die RefCell doppelt zu leihen.
        let waiting = PENDING
            .with_borrow_mut(|pending| pending.remove(&path))
            .unwrap_or_default();
        for callback in waiting {
            callback(texture.clone());
        }
    });
}

/// Wie `request`, aber für mehrere Fotos: das erste, von dem sich ein
/// Thumbnail laden lässt, gewinnt. Gibt es keins, kommt `None`.
pub fn request_first(mut paths: Vec<PathBuf>, callback: impl FnOnce(Option<gdk::Texture>) + 'static) {
    // Von hinten abarbeiten ist billig (`pop`), deshalb vorher umdrehen.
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
        None => request_next(paths, callback), // nicht lesbar: das nächste probieren
    });
}

/// Lädt ein Foto direkt in Thumbnail-Größe. Der JPEG-Dekoder kann das
/// beim Lesen herunterskalieren, daher ist es schnell.
fn load(path: &Path) -> Option<gdk::Texture> {
    let pixbuf =
        gdk_pixbuf::Pixbuf::from_file_at_scale(path, THUMB_PIXELS, THUMB_PIXELS, true).ok()?;
    // Hochformat-Fotos tragen die Drehung im EXIF. Falls keine da ist: das
    // Original nehmen.
    let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
    Some(gdk::Texture::for_pixbuf(&pixbuf))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::prelude::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// Lässt die Ereignisschleife laufen, bis `done()` stimmt (oder 5 s vorbei sind).
    fn run_until(context: &glib::MainContext, done: impl Fn() -> bool) {
        for _ in 0..500 {
            while context.iteration(false) {}
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("Thumbnail nicht rechtzeitig geladen");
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
        std::fs::write(&broken, b"kein JPEG").unwrap();

        // Eigene Ereignisschleife für diesen Test: die Standard-Schleife gehört
        // dem ersten Thread, der sie benutzt, und Tests laufen parallel.
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let done = Rc::new(Cell::new(0));
                let hits = Rc::new(Cell::new(0));

                // Zwei Anfragen für dasselbe Foto: beide bekommen das Ergebnis.
                for _ in 0..2 {
                    let (done, hits) = (done.clone(), hits.clone());
                    request(&good, move |texture| {
                        hits.set(hits.get() + texture.map_or(0, |t| (t.width() <= 256) as u32));
                        done.set(done.get() + 1);
                    });
                }
                // Nichts ist synchron passiert: der Aufruf kehrt sofort zurück.
                assert_eq!(done.get(), 0);
                run_until(&context, || done.get() >= 2);
                assert_eq!(hits.get(), 2);

                // Das erste lesbare gewinnt, das kaputte davor wird übersprungen.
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
