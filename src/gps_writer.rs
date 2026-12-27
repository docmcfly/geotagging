//! Schreibt GPS-Koordinaten in die EXIF-Daten einer Bilddatei (über gexiv2).

use std::path::Path;

/// Schreibt Breite und Länge (Dezimalgrad) in die Datei. Andere Metadaten
/// bleiben erhalten. Fehler kommen als lesbarer Text zurück.
pub fn write_gps(path: &Path, lat: f64, lon: f64) -> Result<(), String> {
    let meta = rexiv2::Metadata::new_from_path(path).map_err(|e| e.to_string())?;

    // gexiv2 verlangt eine Höhe. Wir kennen keine und schreiben deshalb
    // 0 und löschen die Höhen-Tags gleich wieder, sonst steht dort eine
    // erfundene "Höhe 0 m".
    meta.set_gps_info(&rexiv2::GpsInfo {
        longitude: lon,
        latitude: lat,
        altitude: 0.0,
    })
    .map_err(|e| e.to_string())?;
    meta.clear_tag("Exif.GPSInfo.GPSAltitude");
    meta.clear_tag("Exif.GPSInfo.GPSAltitudeRef");

    meta.save_to_file(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo::Photo;
    use gtk::gdk_pixbuf;

    #[test]
    fn written_coordinates_can_be_read_back() {
        let dir = std::env::temp_dir().join(format!("geotagging-gps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.jpg");

        // Ein winziges JPEG ohne Metadaten.
        let pixbuf = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 16, 16).unwrap();
        pixbuf.savev(&path, "jpeg", &[]).unwrap();
        assert_eq!(Photo::load(path.clone()).gps, None);

        write_gps(&path, 52.3948, -9.6346).unwrap();

        let (lat, lon) = Photo::load(path.clone()).gps.expect("GPS gelesen");
        assert!((lat - 52.3948).abs() < 1e-4, "lat = {lat}");
        assert!((lon + 9.6346).abs() < 1e-4, "lon = {lon}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_file_is_an_error_not_a_panic() {
        assert!(write_gps(Path::new("/nonexistent/x.jpg"), 1.0, 2.0).is_err());
    }
}
