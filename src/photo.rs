// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use exif::{Exif, In, Tag, Value};

/// A `struct` only holds data; methods go into a separate `impl` block. Fields
/// are private by default, `pub` makes them visible from outside.
///
/// `Option<T>` instead of `null`: "no EXIF date" is `None`, not a null pointer
/// that you trip over later.
#[derive(Debug)]
pub struct Photo {
    pub path: PathBuf,
    pub taken: Option<String>,
    /// (latitude, longitude) in decimal degrees.
    pub gps: Option<(f64, f64)>,
    pub size: Option<u64>, // Size in bytes, if available
}

impl Photo {
    /// "Constructor": Rust has none, only the convention. `new`/`load` are ordinary
    /// associated functions (no `self` parameter).
    ///
    /// `path: PathBuf` means we take ownership: the caller hands the path over and
    /// we store it in the struct.
    pub fn load(path: PathBuf) -> Photo {
        // `Option<Exif>`: a missing file or missing EXIF is not an error, it is a photo
        // without metadata (the normal case for old pictures).
        let exif = read_exif(&path);

        // `as_ref()`: without it `.and_then` would CONSUME the option (move), and we
        // still need `exif` below.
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

        // Field name = variable name: shorthand for `path: path`.
        Photo {
            path,
            taken,
            gps,
            size,
        }
    }

    /// `&self` = "I only borrow the object". With `self` (without &) the method
    /// would consume the photo, with `&mut self` it could change it.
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

/// - `&Path` = borrowed reference: we only read, the caller keeps ownership.
/// - `io::Result<...>` = Result<..., io::Error>. There are no exceptions; the
///   error is part of the return type and the caller HAS to deal with it.
pub fn find_jpegs(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut result = Vec::new();

    for entry in fs::read_dir(dir)? {
        // `?` = "on error, return from the function immediately", visible at every
        // place where it can happen.
        let path = entry?.path();

        if is_jpeg(&path) {
            result.push(path);
        }
    }

    result.sort();
    Ok(result)
}

/// Does the folder have at least one visible subfolder?
///
/// Needed for clicks in the folder tree: without subfolders a click loads the
/// photos right away, with subfolders it expands first. Hidden folders (names
/// starting with a dot) do not count, just as the tree does not show them.
pub fn has_subfolders(dir: &Path) -> bool {
    // Not readable (permissions, deleted): treat as "no subfolders". The click then
    // tries to load the photos and reports the error there.
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };

    // `any` stops at the first hit. For a folder full of photos without subfolders
    // all entries are still inspected. That is cheap because `file_type()` usually
    // knows the type without an extra file access.
    entries.flatten().any(|entry| {
        if entry.file_name().to_string_lossy().starts_with('.') {
            return false;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => true,
            // A symlink to a folder counts too (the tree follows it as well).
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            _ => false,
        }
    })
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"))
        .unwrap_or(false) // no extension -> false
}

/// A free function, not public (no `pub`): only visible inside this module.
fn read_exif(path: &Path) -> Option<Exif> {
    // `.ok()` turns a Result<T, E> into an Option<T>: an error becomes None.
    // `?` works for Option too: on None, return `None` immediately.
    let file = File::open(path).ok()?;
    exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()
}

/// EXIF stores GPS as three fractions (degrees, minutes, seconds) plus the
/// compass direction ("N"/"S"/"E"/"W") in a tag of its own.
fn gps_coordinate(exif: &Exif, value_tag: Tag, ref_tag: Tag) -> Option<f64> {
    let field = exif.get_field(value_tag, In::PRIMARY)?;

    // `let ... else`: the pattern matches, otherwise the else branch has to leave
    // the function. An enum value is "unpacked" here (pattern matching).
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
    let direction = values.first()?.first()?; // &u8, first byte, e.g. b'S'

    // South and west are negative. `b'S'` is a byte literal.
    Some(if *direction == b'S' || *direction == b'W' {
        -degrees
    } else {
        degrees
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder just for this test. The name contains the process ID so
    /// that parallel test runs do not get in each other's way.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("geotagging-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test folder");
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
        assert!(!has_subfolders(Path::new("/does/not/exist")));
    }
}
