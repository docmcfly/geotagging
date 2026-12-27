// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Writes and removes GPS coordinates in the EXIF data of an image file (via gexiv2).

use std::path::Path;

/// Writes latitude and longitude (decimal degrees) into the file. Other
/// metadata is preserved. Errors are returned as readable text.
pub fn write_gps(path: &Path, lat: f64, lon: f64) -> Result<(), String> {
    let meta = rexiv2::Metadata::new_from_path(path).map_err(|e| e.to_string())?;

    // gexiv2 insists on an altitude. We do not know one, so we write 0 and delete
    // the altitude tags again right away; otherwise an invented "altitude 0 m"
    // would be stored.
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

/// Removes all GPS data from the file. Other metadata is preserved.
pub fn remove_gps(path: &Path) -> Result<(), String> {
    let meta = rexiv2::Metadata::new_from_path(path).map_err(|e| e.to_string())?;
    meta.delete_gps_info();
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

        // A tiny JPEG without metadata.
        let pixbuf = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 16, 16).unwrap();
        pixbuf.savev(&path, "jpeg", &[]).unwrap();
        assert_eq!(Photo::load(path.clone()).gps, None);

        write_gps(&path, 52.3948, -9.6346).unwrap();

        let (lat, lon) = Photo::load(path.clone()).gps.expect("GPS read");
        assert!((lat - 52.3948).abs() < 1e-4, "lat = {lat}");
        assert!((lon + 9.6346).abs() < 1e-4, "lon = {lon}");

        // Overwriting replaces the old position.
        write_gps(&path, -10.5, 20.25).unwrap();
        let (lat, lon) = Photo::load(path.clone()).gps.expect("GPS read");
        assert!((lat + 10.5).abs() < 1e-4, "lat = {lat}");
        assert!((lon - 20.25).abs() < 1e-4, "lon = {lon}");

        remove_gps(&path).unwrap();
        assert_eq!(Photo::load(path.clone()).gps, None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_file_is_an_error_not_a_panic() {
        assert!(write_gps(Path::new("/nonexistent/x.jpg"), 1.0, 2.0).is_err());
    }
}
