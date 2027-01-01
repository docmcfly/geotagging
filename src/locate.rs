// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Where should the map be at startup? First via GeoClue (the real location, if
//! the system hands it out), otherwise via the time zone.

use std::path::Path;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

/// The identifier under which we register with GeoClue.
const DESKTOP_ID: &str = "net.cylancer.Geotagging";

/// Zoom level at which a window of `width_px` pixels is about `span_km`
/// kilometers wide (at latitude `lat`).
pub fn zoom_for_span(lat: f64, width_px: f64, span_km: f64) -> f64 {
    const EARTH_CIRCUMFERENCE_M: f64 = 40_075_016.686;
    (EARTH_CIRCUMFERENCE_M * lat.to_radians().cos() * width_px / (256.0 * span_km * 1000.0)).log2()
}

/// Reads a coordinate in the format of the time zone table (ISO 6709):
/// `+5230+01322` or `+523045+0132210` (degrees, minutes, optionally seconds).
fn parse_iso6709(text: &str) -> Option<(f64, f64)> {
    // The second sign character separates latitude and longitude.
    let split = text.char_indices().skip(1).find(|(_, c)| matches!(c, '+' | '-'))?.0;
    let (lat, lon) = text.split_at(split);

    let part = |s: &str, degree_digits: usize| -> Option<f64> {
        let sign = if s.starts_with('-') { -1.0 } else { 1.0 };
        let digits = &s[1..];
        if !digits.chars().all(|c| c.is_ascii_digit()) || digits.len() < degree_digits + 2 {
            return None;
        }
        let degrees: f64 = digits[..degree_digits].parse().ok()?;
        let minutes: f64 = digits[degree_digits..degree_digits + 2].parse().ok()?;
        let seconds: f64 = match digits.get(degree_digits + 2..) {
            Some("") | None => 0.0,
            Some(rest) => rest.parse().ok()?,
        };
        Some(sign * (degrees + minutes / 60.0 + seconds / 3600.0))
    };
    Some((part(lat, 2)?, part(lon, 3)?))
}

/// Looks up the time zone (e.g. `Europe/Berlin`) in a `zone.tab` and returns its
/// coordinate. The columns are separated by tabs.
fn lookup_in_tab(tab: &str, zone: &str) -> Option<(f64, f64)> {
    tab.lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let mut columns = line.split('\t');
            let (_, coordinates, name) = (columns.next()?, columns.next()?, columns.next()?);
            (name == zone).then(|| parse_iso6709(coordinates)).flatten()
        })
}

/// The time zone of this computer, as far as it can be determined.
fn timezone_id() -> Option<String> {
    // On Linux /etc/localtime is usually a link to .../zoneinfo/Europe/Berlin.
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let target = target.to_string_lossy().into_owned();
        if let Some((_, zone)) = target.split_once("zoneinfo/") {
            return Some(zone.to_string());
        }
    }
    if let Ok(tz) = std::env::var("TZ") {
        return Some(tz.trim_start_matches(':').to_string());
    }
    std::fs::read_to_string("/etc/timezone")
        .ok()
        .map(|s| s.trim().to_string())
}

/// Approximate position based on the time zone. If it cannot be determined, the
/// longitude is estimated from the offset to UTC (15° per hour).
pub fn timezone_position() -> (f64, f64) {
    if let Some(zone) = timezone_id() {
        for table in ["zone.tab", "zone1970.tab"] {
            let path = Path::new("/usr/share/zoneinfo").join(table);
            if let Some(position) = std::fs::read_to_string(path)
                .ok()
                .and_then(|text| lookup_in_tab(&text, &zone))
            {
                return position;
            }
        }
    }
    let offset_hours = glib::DateTime::now_local()
        .map(|now| now.utc_offset().as_seconds() as f64 / 3600.0)
        .unwrap_or(0.0);
    (45.0, offset_hours * 15.0)
}

/// Asks GeoClue (the system's location service) for the location. `None` if the
/// service is missing, the request is denied or takes too long.
pub async fn current_location() -> Option<(f64, f64)> {
    const SERVICE: &str = "org.freedesktop.GeoClue2";
    let proxy = |path: String, interface: &'static str| async move {
        gio::DBusProxy::for_bus_future(
            gio::BusType::System,
            gio::DBusProxyFlags::NONE,
            None,
            SERVICE,
            &path,
            interface,
        )
        .await
        .ok()
    };
    let call = |proxy: gio::DBusProxy, method: &'static str, args: Option<glib::Variant>| async move {
        proxy
            .call_future(method, args.as_ref(), gio::DBusCallFlags::NONE, 5000)
            .await
            .ok()
    };

    let manager = proxy("/org/freedesktop/GeoClue2/Manager".into(), "org.freedesktop.GeoClue2.Manager").await?;
    let client_path = call(manager, "GetClient", None).await?.child_value(0);
    let client_path = client_path.str()?.to_string();
    let client = proxy(client_path, "org.freedesktop.GeoClue2.Client").await?;

    // Tell the service who we are and how precise it should be (4 = city).
    for (name, value) in [
        ("DesktopId", DESKTOP_ID.to_variant()),
        ("RequestedAccuracyLevel", 4u32.to_variant()),
    ] {
        let args = ("org.freedesktop.GeoClue2.Client", name, glib::Variant::from_variant(&value)).to_variant();
        call(client.clone(), "org.freedesktop.DBus.Properties.Set", Some(args)).await?;
    }
    call(client.clone(), "Start", None).await?;

    // The location arrives as soon as the service has it: wait a little and watch
    // the cached `Location` property.
    let mut result = None;
    for _ in 0..16 {
        glib::timeout_future(Duration::from_millis(500)).await;
        let Some(location) = client.cached_property("Location") else {
            continue;
        };
        let Some(path) = location.str().filter(|p| *p != "/") else {
            continue;
        };
        let Some(location) = proxy(path.to_string(), "org.freedesktop.GeoClue2.Location").await else {
            break;
        };
        let value = |name: &str| location.cached_property(name)?.get::<f64>();
        result = value("Latitude").zip(value("Longitude"));
        break;
    }
    call(client, "Stop", None).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso6709_with_minutes_and_seconds() {
        let (lat, lon) = parse_iso6709("+5230+01322").unwrap();
        assert!((lat - 52.5).abs() < 1e-9 && (lon - 13.3667).abs() < 1e-3);
        let (lat, lon) = parse_iso6709("-3352+15113").unwrap();
        assert!(lat < 0.0 && lon > 0.0);
        let (lat, _) = parse_iso6709("+523045+0132210").unwrap();
        assert!((lat - 52.5125).abs() < 1e-4);
        assert_eq!(parse_iso6709("nonsense"), None);
    }

    #[test]
    fn zone_is_found_in_the_table() {
        let tab = "# Kommentar\nDE\t+5230+01322\tEurope/Berlin\tmost of Germany\nFR\t+4852+00220\tEurope/Paris\n";
        assert!(lookup_in_tab(tab, "Europe/Paris").is_some());
        assert_eq!(lookup_in_tab(tab, "Europe/Nowhere"), None);
    }

    #[test]
    fn zoom_matches_span() {
        // At the equator 256 px at level 0 are the whole circumference of the earth.
        assert!((zoom_for_span(0.0, 256.0, 40_075.016686) - 0.0).abs() < 1e-9);
        // Twice the width of the view = one level less.
        let a = zoom_for_span(52.0, 900.0, 100.0);
        let b = zoom_for_span(52.0, 900.0, 200.0);
        assert!((a - b - 1.0).abs() < 1e-9);
    }
}
