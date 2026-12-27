use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use exif::{Exif, In, Tag, Value};

/// Java: public class Photo { Path path; String taken; Coordinates gps; }
///
/// Ein `struct` hält nur Daten. Methoden kommen separat in einen `impl`-Block.
/// Felder sind standardmäßig privat; `pub` macht sie von außen sichtbar.
///
/// `Option<T>` statt `null`: "kein EXIF-Datum" ist `None`, nicht ein
/// Nullzeiger, über den man später stolpert.
#[derive(Debug)] // erzeugt automatisch eine toString()-artige Debug-Ausgabe
pub struct Photo {
    pub path: PathBuf,
    pub taken: Option<String>,
    /// (Breite, Länge) in Dezimalgrad. Ein Tupel ist ein anonymer Mini-Record.
    pub gps: Option<(f64, f64)>,
    pub size: Option<u64>, // Größe in Bytes, falls verfügbar
}

impl Photo {
    /// "Konstruktor": Rust hat keine, nur Konvention. `new`/`load` sind
    /// ganz normale statische Funktionen (kein `self`-Parameter).
    ///
    /// `path: PathBuf` heißt: wir übernehmen den Besitz. Der Aufrufer gibt
    /// den Pfad ab, und wir speichern ihn im Struct.
    pub fn load(path: PathBuf) -> Photo {
        // `Option<Exif>`: fehlt die Datei oder das EXIF, ist das kein Fehler,
        // sondern ein Foto ohne Metadaten (bei alten Bildern der Normalfall).
        let exif = read_exif(&path);

        // `as_ref()`: ohne es würde `.and_then` die Option VERBRAUCHEN
        // (move), und wir bräuchten `exif` unten noch einmal.
        let taken = exif.as_ref().and_then(|e| {
            e.get_field(Tag::DateTimeOriginal, In::PRIMARY)
                .map(|f| f.display_value().to_string())
        });

        let gps = exif.as_ref().and_then(|e| {
            let lat = gps_coordinate(e, Tag::GPSLatitude, Tag::GPSLatitudeRef)?;
            let lon = gps_coordinate(e, Tag::GPSLongitude, Tag::GPSLongitudeRef)?;
            Some((lat, lon))
        });

        let size = std::fs::metadata(&path).ok().map(|m| m.len());

        // Feldname = Variablenname: Kurzschreibweise für `path: path`.
        Photo {
            path,
            taken,
            gps,
            size,
        }
    }

    /// `&self` = "ich leihe mir das Objekt nur", wie ein normales `this`.
    /// Mit `self` (ohne &) würde die Methode das Photo verbrauchen,
    /// mit `&mut self` dürfte sie es ändern.
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub fn describe(&self) -> String {
        let taken = self.taken.as_deref().unwrap_or("kein Datum");
        let gps = match self.gps {
            Some((lat, lon)) => format!("{lat:.5}, {lon:.5}"),
            None => "(kein GPS)".to_string(),
        };
        let size = match self.size {
            Some(size) => format!("{} Bytes", size),
            None => "unbekannt".to_string(),
        };
        format!("{}  {}  {}  Größe: {}", self.file_name(), taken, gps, size)
    }
}

/// Java: static List<Path> findJpegs(Path dir) throws IOException
///
/// - `&Path` = geliehene Referenz: wir lesen nur, der Aufrufer behält den Besitz.
/// - `io::Result<...>` = Result<..., io::Error>. Es gibt keine Exceptions;
///   der Fehler steht im Rückgabetyp und der Aufrufer MUSS damit umgehen.
pub fn find_jpegs(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut result = Vec::new(); // `mut`: Variablen sind standardmäßig final!

    for entry in fs::read_dir(dir)? {
        // `?` = "bei Fehler sofort aus der Funktion zurückgeben" (wie ein
        // automatisches `throws`, nur sichtbar an jeder Stelle).
        let path = entry?.path();

        if is_jpeg(&path) {
            result.push(path); // `path` wird hier in den Vec VERSCHOBEN (move)
        }
    }

    result.sort();
    Ok(result)
}

/// Hat der Ordner mindestens einen sichtbaren Unterordner?
///
/// Wird beim Klick im Ordnerbaum gebraucht: Ohne Unterordner lädt der Klick
/// sofort die Fotos, mit Unterordnern klappt er zuerst auf. Versteckte Ordner
/// (Name beginnt mit einem Punkt) zählen nicht, so wie der Baum sie auch nicht
/// anzeigt.
pub fn has_subfolders(dir: &Path) -> bool {
    // Nicht lesbar (Rechte, gelöscht): wie "keine Unterordner" behandeln. Dann
    // versucht der Klick, die Fotos zu laden, und meldet dort den Fehler.
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };

    // `any` hört beim ersten Treffer auf. Bei einem Ordner voller Fotos, aber
    // ohne Unterordner, werden trotzdem alle Einträge angesehen. Das ist
    // billig, weil `file_type()` den Typ meist ohne zusätzlichen Dateizugriff
    // kennt.
    entries.flatten().any(|entry| {
        if entry.file_name().to_string_lossy().starts_with('.') {
            return false;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => true,
            // Ein Symlink auf einen Ordner zählt auch (der Baum folgt ihm ebenfalls).
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            _ => false,
        }
    })
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str()) // Option<&OsStr> -> Option<&str>
        .map(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"))
        .unwrap_or(false) // kein Suffix -> false
}

/// Freie Funktion, nicht öffentlich (kein `pub`): nur in diesem Modul sichtbar.
fn read_exif(path: &Path) -> Option<Exif> {
    // `.ok()` macht aus Result<T, E> ein Option<T>: Fehler wird zu None.
    // `?` funktioniert auch bei Option: bei None sofort `None` zurückgeben.
    let file = File::open(path).ok()?;
    exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()
}

/// EXIF speichert GPS als drei Brüche (Grad, Minuten, Sekunden) plus
/// Himmelsrichtung ("N"/"S"/"E"/"W") in einem eigenen Tag.
fn gps_coordinate(exif: &Exif, value_tag: Tag, ref_tag: Tag) -> Option<f64> {
    let field = exif.get_field(value_tag, In::PRIMARY)?;

    // `let ... else`: Muster passt, sonst muss der else-Zweig die Funktion
    // verlassen. Ein Enum-Wert wird hier "ausgepackt" (Pattern-Matching).
    let Value::Rational(parts) = &field.value else {
        return None;
    };
    if parts.len() < 3 {
        return None;
    }

    let degrees = parts[0].to_f64() + parts[1].to_f64() / 60.0 + parts[2].to_f64() / 3600.0;

    let reference = exif.get_field(ref_tag, In::PRIMARY)?;
    let Value::Ascii(values) = &reference.value else {
        return None;
    };
    let direction = values.first()?.first()?; // &u8, erstes Byte, z. B. b'S'

    // Süd und West sind negativ. `b'S'` ist ein Byte-Literal (wie (byte) 'S').
    Some(if *direction == b'S' || *direction == b'W' {
        -degrees
    } else {
        degrees
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ein frischer, leerer Ordner nur für diesen Test. Der Name enthält die
    /// Prozess-ID, damit sich parallele Testläufe nicht in die Quere kommen.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("geotagging-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("Testordner anlegen");
        dir
    }

    #[test]
    fn empty_folder_has_no_subfolders() {
        let dir = scratch_dir("empty");
        assert!(!has_subfolders(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_are_not_subfolders() {
        let dir = scratch_dir("files");
        fs::write(dir.join("a.jpg"), b"x").unwrap();
        fs::write(dir.join("b.txt"), b"x").unwrap();
        assert!(!has_subfolders(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn visible_subfolder_counts() {
        let dir = scratch_dir("visible");
        fs::write(dir.join("a.jpg"), b"x").unwrap();
        fs::create_dir(dir.join("2019")).unwrap();
        assert!(has_subfolders(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hidden_subfolder_does_not_count() {
        let dir = scratch_dir("hidden");
        fs::create_dir(dir.join(".thumbnails")).unwrap();
        assert!(!has_subfolders(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn symlink_to_folder_counts() {
        let dir = scratch_dir("symlink");
        let target = scratch_dir("symlink-target");
        std::os::unix::fs::symlink(&target, dir.join("link")).unwrap();
        assert!(has_subfolders(&dir));
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(target).unwrap();
    }

    #[test]
    fn missing_folder_has_no_subfolders() {
        assert!(!has_subfolders(Path::new("/gibt/es/nicht")));
    }
}
