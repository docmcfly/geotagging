//! Fotos nach Abstand zu Gruppen zusammenfassen.
//!
//! Reiner Rust-Code ohne GTK. Deshalb lässt er sich mit `cargo test` prüfen.
//! (`//!` ist ein Doc-Kommentar für das ganze Modul, `///` einer für das
//! Item darunter. Beide landen in `cargo doc`.)
//!
//! Verfahren: "Leader-Clustering" mit räumlichem Index.
//!   - Das erste Foto einer Gruppe ist ihr "Leader" (Anführer).
//!   - Ein weiteres Foto kommt in die NÄCHSTE Gruppe, deren Leader höchstens
//!     `radius_m` Meter entfernt ist. Gibt es keine, beginnt es eine neue.
//!   - Damit nicht jedes Foto gegen alle Leader geprüft werden muss, liegen
//!     die Leader in einem Raster (Zellgröße = Radius). Ein Treffer kann nur
//!     in der eigenen oder den 8 Nachbarzellen liegen.
//! Gegenüber "ist einem beliebigen Mitglied nahe genug" entstehen so keine
//! Ketten: ein Spaziergang mit einem Foto alle 8 m wird nicht zu einer
//! einzigen Gruppe über Kilometer.

use std::collections::HashMap;

const METERS_PER_DEGREE: f64 = 111_320.0;

/// Eine Gruppe von Fotos. Die Fotos selbst stehen nicht drin, nur ihre
/// Positionen (Indizes) in der Liste, mit der die Funktion aufgerufen wurde.
/// So bleibt das Modul unabhängig von `Photo` und ohne Kopien.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Mittelwert der Positionen aller Mitglieder (Breite, Länge).
    pub lat: f64,
    pub lon: f64,
    /// Indizes in die Eingabeliste, in Eingabereihenfolge.
    pub members: Vec<usize>,
}

/// Teilt Punkte `(Breite, Länge)` in Gruppen mit höchstens `radius_m` Abstand
/// zum Leader. Die Gruppen sind nach ihrem ersten Mitglied geordnet.
pub fn group_by_distance(points: &[(f64, f64)], radius_m: f64) -> Vec<Group> {
    // `assert!` bricht mit Panic ab, wenn die Bedingung falsch ist. Hier ist das
    // ein Programmierfehler des Aufrufers (kein Radius), kein Laufzeitfehler.
    assert!(radius_m > 0.0, "radius_m muss positiv sein");

    let mut groups: Vec<Group> = Vec::new();
    // Parallel zu `groups`: die Leader-Position jeder Gruppe (unverändert).
    let mut leaders: Vec<(f64, f64)> = Vec::new();
    // Raster: Zelle -> Indizes der Gruppen, deren Leader in dieser Zelle liegt.
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();

    // `enumerate()` liefert (Index, Element). Das Muster `&(lat, lon)` packt
    // das Tupel gleich aus; das `&` kopiert es aus der Referenz heraus.
    for (index, &(lat, lon)) in points.iter().enumerate() {
        // Die Suche leiht `grid` und `leaders` nur aus und gibt eine Zahl
        // zurück. Danach ist die Leihe vorbei, und wir dürfen ändern.
        match nearest_group(&grid, &leaders, (lat, lon), radius_m) {
            Some(g) => {
                let group = &mut groups[g];
                group.members.push(index);
                // Vorerst Summen; geteilt wird erst am Ende.
                group.lat += lat;
                group.lon += lon;
            }
            None => {
                let g = groups.len();
                groups.push(Group {
                    lat,
                    lon,
                    members: vec![index],
                });
                leaders.push((lat, lon));
                // `entry().or_default()`: "Liste zu diesem Schlüssel, oder eine
                // leere neue anlegen". Java: `computeIfAbsent(key, k -> new ArrayList<>())`.
                grid.entry(cell_of(lat, lon, radius_m)).or_default().push(g);
            }
        }
    }

    // Aus den Summen werden Mittelwerte. `&mut` auf alle Elemente.
    for group in &mut groups {
        let n = group.members.len() as f64;
        group.lat /= n;
        group.lon /= n;
    }

    groups
}

/// Abstand in Metern. Für wenige Meter bis Kilometer genügt Pythagoras auf einer
/// lokalen Näherung: Breitengrade sind überall etwa gleich lang, Längengrade
/// werden zu den Polen hin kürzer (Faktor cos der Breite).
/// (Nicht gedacht für Punkte über die Datumsgrenze hinweg.)
pub fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dy = (a.0 - b.0) * METERS_PER_DEGREE;
    let mean_lat = ((a.0 + b.0) / 2.0).to_radians();
    let dx = (a.1 - b.1) * METERS_PER_DEGREE * mean_lat.cos();
    dx.hypot(dy) // sqrt(dx² + dy²)
}

/// Die nächste Gruppe, deren Leader höchstens `radius_m` entfernt ist.
fn nearest_group(
    grid: &HashMap<(i64, i64), Vec<usize>>,
    leaders: &[(f64, f64)],
    point: (f64, f64),
    radius_m: f64,
) -> Option<usize> {
    let (lat, lon) = point;
    let row: i64 = row_of(lat, radius_m);
    let mut best: Option<(usize, f64)> = None; // (Gruppe, Abstand)

    // Drei Zeilen (eigene, darüber, darunter) und in jeder drei Spalten.
    // Die Spalte rechnen wir je Zeile neu, weil die Zellbreite von der
    // Breite abhängt (siehe `lon_scale`).
    for r in row - 1..=row + 1 {
        let col = col_of(lon, r, radius_m);
        for c in col - 1..=col + 1 {
            let Some(candidates) = grid.get(&(r, c)) else {
                continue;
            };
            for &g in candidates {
                let d = distance_m(leaders[g], point);
                // `is_none_or`: wahr, wenn noch kein Treffer da ist ODER der
                // neue besser ist. Bei Gleichstand gewinnt der frühere.
                if d <= radius_m && best.is_none_or(|(_, best_d)| d < best_d) {
                    best = Some((g, d));
                }
            }
        }
    }

    best.map(|(g, _)| g)
}

/// Position auf der Weltkarte in Pixeln bei einer Zoomstufe (Web-Mercator, so
/// wie OpenStreetMap-Kacheln aufgebaut sind: 256 Pixel breite Kacheln, bei
/// Zoom 0 ist die ganze Welt eine Kachel). Gebraucht wird es, um zu wissen,
/// wie weit zwei Orte auf dem BILDSCHIRM auseinander liegen.
///
/// Die Rechnung hängt nicht vom Fenster ab. Nur die DIFFERENZ zweier Punkte
/// zählt, und die ändert sich nur beim Zoomen, nicht beim Verschieben.
pub fn web_mercator_px(lat: f64, lon: f64, zoom: f64) -> (f64, f64) {
    // Mercator ist an den Polen nicht definiert, Karten schneiden bei ~85°.
    let lat = lat.clamp(-85.0511, 85.0511).to_radians();
    let world = 256.0 * 2f64.powf(zoom);
    let x = (lon + 180.0) / 360.0 * world;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * world;
    (x, y)
}

/// Die Umkehrung von `web_mercator_px`: aus Weltpixeln wieder `(Breite, Länge)`.
pub fn web_mercator_inverse(x: f64, y: f64, zoom: f64) -> (f64, f64) {
    let world = 256.0 * 2f64.powf(zoom);
    let lon = x / world * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * y / world))
        .sinh()
        .atan()
        .to_degrees();
    (lat, lon)
}

/// Was beim Einpassen der Karte zu beachten ist (alles in Bildschirmpixeln).
pub struct FitSpec {
    /// Größe des sichtbaren Kartenfensters.
    pub width: f64,
    pub height: f64,
    /// Freier Rand rundherum.
    pub margin: f64,
    /// Wie weit ein Marker über seine Koordinate nach rechts und nach unten
    /// hinausragt. Marker hängen mit der Ecke an der Koordinate, ihr Bild
    /// liegt rechts darunter. Ohne diese Angabe würden Marker am rechten und
    /// unteren Rand abgeschnitten.
    pub extra_right: f64,
    pub extra_below: f64,
    pub min_zoom: f64,
    pub max_zoom: f64,
}

/// Ansicht der Karte: Mittelpunkt und Zoomstufe.
#[derive(Debug, PartialEq)]
pub struct View {
    pub lat: f64,
    pub lon: f64,
    pub zoom: f64,
}

/// Die größte Zoomstufe, bei der alle Punkte samt Marker ins Fenster passen,
/// und der Mittelpunkt, der sie mittig zeigt. Ohne Punkte gibt es keine Ansicht.
///
/// Es wird in Weltpixeln gerechnet. Bei Zoomstufe `z` ist alles `2^z`-mal so
/// groß wie bei Stufe 0. Das umgestellt ergibt die Stufe direkt, ohne zu
/// probieren.
pub fn fit_view(points: &[(f64, f64)], spec: &FitSpec) -> Option<View> {
    if points.is_empty() {
        return None;
    }

    // Umrandung der Punkte bei Zoomstufe 0.
    let pixels: Vec<(f64, f64)> = points
        .iter()
        .map(|&(lat, lon)| web_mercator_px(lat, lon, 0.0))
        .collect();
    let min_x = pixels.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let max_x = pixels.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = pixels.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = pixels.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);

    // Platz, den die Koordinaten selbst haben dürfen: Fenster minus Rand minus
    // das, was die Marker über die Koordinaten hinausragen.
    let room_x = (spec.width - 2.0 * spec.margin - spec.extra_right).max(1.0);
    let room_y = (spec.height - 2.0 * spec.margin - spec.extra_below).max(1.0);

    // Je Achse die Stufe, bei der die Umrandung genau hineinpasst. Ist die
    // Umrandung 0 breit (alle Punkte gleich), gilt keine Grenze.
    let fit = |room: f64, extent: f64| {
        if extent > 0.0 {
            (room / extent).log2()
        } else {
            f64::INFINITY
        }
    };
    let zoom = fit(room_x, max_x - min_x)
        .min(fit(room_y, max_y - min_y))
        .clamp(spec.min_zoom, spec.max_zoom);

    // Mittelpunkt der SICHTBAREN Fläche (Koordinaten plus herausragende
    // Marker) bei dieser Stufe, zurückgerechnet in Breite und Länge.
    let scale = 2f64.powf(zoom);
    let center_x = (min_x * scale + max_x * scale + spec.extra_right) / 2.0;
    let center_y = (min_y * scale + max_y * scale + spec.extra_below) / 2.0;
    let (lat, lon) = web_mercator_inverse(center_x, center_y, zoom);

    Some(View { lat, lon, zoom })
}

/// Verteilt `count` Mittelpunkte auf Ringen um den Ursprung (0, 0), alle
/// mindestens `spacing` voneinander entfernt. Der erste Ring hat den Radius
/// `spacing`, jeder weitere liegt `spacing` weiter außen. Gibt Versätze in
/// Pixeln zurück (x nach rechts, y nach unten); der erste Punkt liegt oben.
pub fn fan_layout(count: usize, spacing: f64) -> Vec<(f64, f64)> {
    let mut offsets = Vec::with_capacity(count);
    let mut radius = spacing;
    let mut ring = 0;
    while offsets.len() < count {
        // So viele Punkte passen mit Abstand `spacing` auf den Umfang.
        let capacity = ((2.0 * std::f64::consts::PI * radius / spacing).floor() as usize).max(1);
        let take = capacity.min(count - offsets.len());
        // Jeder zweite Ring wird um eine halbe Lücke gedreht, damit die Punkte
        // nicht radial hintereinander stehen.
        let phase = if ring % 2 == 1 { 0.5 } else { 0.0 };
        for i in 0..take {
            let angle = -std::f64::consts::FRAC_PI_2
                + (i as f64 + phase) / take as f64 * 2.0 * std::f64::consts::PI;
            offsets.push((radius * angle.cos(), radius * angle.sin()));
        }
        radius += spacing;
        ring += 1;
    }
    offsets
}

/// Ordnet jedem Punkt einen Platz zu (`result[i]` = Index des Platzes für
/// Punkt `i`). Punkte und Plätze sind Versätze zum selben Mittelpunkt.
/// Beide werden nach Winkel sortiert und der Reihe nach zugeordnet, und zwar mit
/// der Drehung, bei der die Strecken insgesamt am kürzesten sind. So laufen die
/// Verbindungslinien möglichst nicht übereinander.
pub fn assign_to_slots(points: &[(f64, f64)], slots: &[(f64, f64)]) -> Vec<usize> {
    assert_eq!(points.len(), slots.len());
    let n = points.len();
    let angle = |p: &(f64, f64)| p.1.atan2(p.0);
    let sorted = |items: &[(f64, f64)]| {
        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by(|&a, &b| angle(&items[a]).total_cmp(&angle(&items[b])));
        order
    };
    let (by_point, by_slot) = (sorted(points), sorted(slots));

    let cost = |shift: usize| -> f64 {
        (0..n)
            .map(|k| {
                let p = points[by_point[k]];
                let q = slots[by_slot[(k + shift) % n]];
                (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)
            })
            .sum()
    };
    let best = (0..n.max(1))
        .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
        .unwrap_or(0);

    let mut result = vec![0; n];
    for k in 0..n {
        result[by_point[k]] = by_slot[(k + best) % n];
    }
    result
}

/// Dasselbe Leader-Verfahren wie `group_by_distance`, aber für Punkte in einer
/// Ebene (Pixel). Liefert pro Gruppe die Indizes der Mitglieder.
/// Wird beim Zoomen benutzt, um sich überlappende Marker zusammenzulegen.
///
/// Gemessen wird der QUADRATISCHE Abstand (der größere von |dx| und |dy|,
/// "Chebyshev-Abstand") und nicht der Kreisabstand: Marker sind Quadrate, und
/// zwei gleich große Quadrate überdecken sich genau dann, wenn ihr Abstand in
/// x UND in y kleiner als die Kantenlänge ist. Der Kreis würde diagonale
/// Nachbarn zu spät verschmelzen.
pub fn cluster_planar(points: &[(f64, f64)], radius: f64) -> Vec<Vec<usize>> {
    assert!(radius > 0.0, "radius muss positiv sein");

    let cell_of = |(x, y): (f64, f64)| ((x / radius).floor() as i64, (y / radius).floor() as i64);

    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut leaders: Vec<(f64, f64)> = Vec::new();
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();

    for (index, &point) in points.iter().enumerate() {
        let (col, row) = cell_of(point);
        let mut best: Option<(usize, f64)> = None;

        for c in col - 1..=col + 1 {
            for r in row - 1..=row + 1 {
                let Some(candidates) = grid.get(&(c, r)) else {
                    continue;
                };
                for &g in candidates {
                    let d = (leaders[g].0 - point.0)
                        .abs()
                        .max((leaders[g].1 - point.1).abs());
                    if d <= radius && best.is_none_or(|(_, best_d)| d < best_d) {
                        best = Some((g, d));
                    }
                }
            }
        }

        match best {
            Some((g, _)) => members[g].push(index),
            None => {
                grid.entry(cell_of(point)).or_default().push(members.len());
                members.push(vec![index]);
                leaders.push(point);
            }
        }
    }

    members
}

// --- Das Raster ---------------------------------------------------------
//
// Zeilen sind überall 1 Radius hoch. Die Spalten dagegen werden von der
// Breite abhängig gemacht, damit eine Zelle auch bei 70° Nord noch ~Radius
// Meter breit ist (und nicht schmaler, sonst reichten die 8 Nachbarn nicht).

fn row_of(lat: f64, radius_m: f64) -> i64 {
    (lat * METERS_PER_DEGREE / radius_m).floor() as i64
}

/// Wie viele Zellen auf ein Grad Länge gehen, in der gegebenen Zeile.
fn lon_scale(row: i64, radius_m: f64) -> f64 {
    let mid_lat = (row as f64 + 0.5) * radius_m / METERS_PER_DEGREE;
    METERS_PER_DEGREE * mid_lat.to_radians().cos() / radius_m
}

fn col_of(lon: f64, row: i64, radius_m: f64) -> i64 {
    (lon * lon_scale(row, radius_m)).floor() as i64
}

fn cell_of(lat: f64, lon: f64, radius_m: f64) -> (i64, i64) {
    let row = row_of(lat, radius_m);
    (row, col_of(lon, row, radius_m))
}

// --- Tests --------------------------------------------------------------
//
// `#[cfg(test)]`: dieser Block wird nur bei `cargo test` mitkompiliert, nicht
// in die fertige App. Jede Funktion mit `#[test]` ist ein Testfall (JUnit:
// @Test). Ein Test besteht, wenn er nicht panict; `assert_eq!` panict bei
// Ungleichheit.
#[cfg(test)]
mod tests {
    use super::*; // alles aus dem Modul darüber, auch Private

    const BASE: (f64, f64) = (52.3948, 9.6346); // Hannover

    /// Verschiebt einen Punkt um Meter nach Norden und Osten.
    fn offset(p: (f64, f64), north_m: f64, east_m: f64) -> (f64, f64) {
        (
            p.0 + north_m / METERS_PER_DEGREE,
            p.1 + east_m / (METERS_PER_DEGREE * p.0.to_radians().cos()),
        )
    }

    #[test]
    fn distance_of_one_degree_latitude() {
        let d = distance_m((52.0, 9.0), (53.0, 9.0));
        assert!((d - 111_320.0).abs() < 1.0, "Abstand war {d}");
    }

    #[test]
    fn distance_east_west_shrinks_with_latitude() {
        // 100 m nach Osten müssen auch bei 52° Nord 100 m ergeben.
        let d = distance_m(BASE, offset(BASE, 0.0, 100.0));
        assert!((d - 100.0).abs() < 0.01, "Abstand war {d}");
    }

    #[test]
    fn empty_input_gives_no_groups() {
        assert!(group_by_distance(&[], 10.0).is_empty());
    }

    #[test]
    fn photos_within_radius_form_one_group() {
        let pts = [BASE, offset(BASE, 3.0, 0.0), offset(BASE, 0.0, 4.0)];
        let groups = group_by_distance(&pts, 10.0);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].members, vec![0, 1, 2]);
    }

    #[test]
    fn photos_far_apart_form_separate_groups() {
        let pts = [BASE, offset(BASE, 50.0, 0.0)];
        let groups = group_by_distance(&pts, 10.0);
        assert_eq!(groups.len(), 2);
    }

    #[test]
    fn group_position_is_the_mean() {
        let a = BASE;
        let b = offset(BASE, 4.0, 0.0);
        let groups = group_by_distance(&[a, b], 10.0);
        assert!((groups[0].lat - (a.0 + b.0) / 2.0).abs() < 1e-12);
        assert!((groups[0].lon - (a.1 + b.1) / 2.0).abs() < 1e-12);
    }

    #[test]
    fn neighbours_across_a_row_border_are_still_joined() {
        // Genau auf der Zeilengrenze: 1 m davor und 1 m dahinter.
        let r = 10.0;
        let border_lat = (BASE.0 * METERS_PER_DEGREE / r).ceil() * r / METERS_PER_DEGREE;
        let south = (border_lat - 1.0 / METERS_PER_DEGREE, BASE.1);
        let north = (border_lat + 1.0 / METERS_PER_DEGREE, BASE.1);

        // Vorbedingung: sie liegen WIRKLICH in verschiedenen Zellen. Sonst
        // würde der Test nichts beweisen.
        assert_ne!(cell_of(south.0, south.1, r), cell_of(north.0, north.1, r));

        let groups = group_by_distance(&[south, north], r);
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn neighbours_across_a_column_border_are_still_joined() {
        let r = 10.0;
        let row = row_of(BASE.0, r);
        let scale = lon_scale(row, r);
        let border_lon = (BASE.1 * scale).ceil() / scale;
        let step = 1.0 / (METERS_PER_DEGREE * BASE.0.to_radians().cos());
        let west = (BASE.0, border_lon - step);
        let east = (BASE.0, border_lon + step);

        assert_ne!(cell_of(west.0, west.1, r), cell_of(east.0, east.1, r));

        let groups = group_by_distance(&[west, east], r);
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn a_walk_does_not_chain_into_one_group() {
        // Ein Foto alle 8 m, zehnmal. Mit Verkettung wäre das EINE Gruppe.
        let pts: Vec<_> = (0..10).map(|i| offset(BASE, 0.0, 8.0 * i as f64)).collect();
        let groups = group_by_distance(&pts, 10.0);

        assert_eq!(groups.len(), 5);
        assert!(groups.iter().all(|g| g.members.len() == 2));
    }

    #[test]
    fn every_photo_lands_in_exactly_one_group() {
        let pts = pseudo_random_points(500, 200.0);
        let groups = group_by_distance(&pts, 10.0);

        let mut seen = vec![0; pts.len()];
        for g in &groups {
            for &m in &g.members {
                seen[m] += 1;
            }
        }
        assert!(seen.iter().all(|&n| n == 1));
    }

    /// Der wichtigste Test: das Raster ist nur eine Abkürzung und muss exakt
    /// dasselbe Ergebnis liefern wie der naive Vergleich mit allen Leadern.
    #[test]
    fn grid_gives_same_result_as_brute_force() {
        let pts = pseudo_random_points(2000, 300.0);
        let fast = group_by_distance(&pts, 10.0);
        let slow = brute_force(&pts, 10.0);

        // Vorbedingung: Die Daten müssen aussagekräftig sein, also weder alles
        // in einer Gruppe noch jedes Foto allein.
        assert!(
            slow.len() > 100 && slow.len() < 1500,
            "unbrauchbare Testdaten: {} Gruppen",
            slow.len()
        );
        assert!(slow.iter().any(|g| g.len() > 1));

        let fast_members: Vec<_> = fast.iter().map(|g| g.members.clone()).collect();
        assert_eq!(fast_members, slow);
    }

    /// Naive Variante: jedes Foto gegen ALLE Leader. Langsam, aber offensichtlich
    /// richtig, deshalb taugt sie als Gegenprobe.
    fn brute_force(points: &[(f64, f64)], radius_m: f64) -> Vec<Vec<usize>> {
        let mut leaders: Vec<(f64, f64)> = Vec::new();
        let mut members: Vec<Vec<usize>> = Vec::new();
        for (i, &p) in points.iter().enumerate() {
            let mut best: Option<(usize, f64)> = None;
            for (g, &leader) in leaders.iter().enumerate() {
                let d = distance_m(leader, p);
                if d <= radius_m && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((g, d));
                }
            }
            match best {
                Some((g, _)) => members[g].push(i),
                None => {
                    leaders.push(p);
                    members.push(vec![i]);
                }
            }
        }
        members
    }

    #[test]
    fn mercator_known_points() {
        // Zoom 0: die ganze Welt ist ein 256-Pixel-Quadrat.
        let (x, y) = web_mercator_px(0.0, 0.0, 0.0);
        assert!((x - 128.0).abs() < 1e-9 && (y - 128.0).abs() < 1e-9);
        let (x, _) = web_mercator_px(0.0, 180.0, 0.0);
        assert!((x - 256.0).abs() < 1e-9);
        // Jede Zoomstufe verdoppelt die Pixel.
        let (x1, y1) = web_mercator_px(52.4, 9.6, 10.0);
        let (x2, y2) = web_mercator_px(52.4, 9.6, 11.0);
        assert!((x2 - 2.0 * x1).abs() < 1e-6 && (y2 - 2.0 * y1).abs() < 1e-6);
    }

    #[test]
    fn mercator_distance_matches_meters_at_high_zoom() {
        // 100 m nach Osten sind bei Zoom 18 etwa 100 / (156543 * cos(lat) / 2^18) Pixel.
        let a = web_mercator_px(BASE.0, BASE.1, 18.0);
        let b_pos = offset(BASE, 0.0, 100.0);
        let b = web_mercator_px(b_pos.0, b_pos.1, 18.0);
        let meters_per_pixel = 156_543.03 * BASE.0.to_radians().cos() / 2f64.powi(18);
        let expected = 100.0 / meters_per_pixel;
        assert!(((b.0 - a.0) - expected).abs() < 0.5, "Pixel: {}", b.0 - a.0);
    }

    #[test]
    fn mercator_inverse_roundtrip() {
        for &(lat, lon, zoom) in &[(52.39, 9.63, 5.0), (-33.9, 151.2, 12.5), (0.0, 0.0, 0.0)] {
            let (x, y) = web_mercator_px(lat, lon, zoom);
            let (lat2, lon2) = web_mercator_inverse(x, y, zoom);
            assert!((lat - lat2).abs() < 1e-9 && (lon - lon2).abs() < 1e-9);
        }
    }

    fn spec() -> FitSpec {
        FitSpec {
            width: 800.0,
            height: 600.0,
            margin: 20.0,
            extra_right: 74.0,
            extra_below: 64.0,
            min_zoom: 2.0,
            max_zoom: 16.0,
        }
    }

    /// Wo liegt ein Punkt im Fenster, wenn die Karte `view` zeigt?
    fn on_screen(view: &View, spec: &FitSpec, point: (f64, f64)) -> (f64, f64) {
        let (cx, cy) = web_mercator_px(view.lat, view.lon, view.zoom);
        let (px, py) = web_mercator_px(point.0, point.1, view.zoom);
        (px - cx + spec.width / 2.0, py - cy + spec.height / 2.0)
    }

    #[test]
    fn fit_view_of_nothing_is_none() {
        assert_eq!(fit_view(&[], &spec()), None);
    }

    #[test]
    fn fit_view_shows_every_marker_completely_and_as_large_as_possible() {
        let spec = spec();
        // Die Punkte aus dem Screenshot: Flensburg bis Hannover.
        let points = [(54.8, 9.4), (52.4, 9.7), (52.5, 10.6), (53.6, 10.0)];
        let view = fit_view(&points, &spec).unwrap();

        for &p in &points {
            let (x, y) = on_screen(&view, &spec, p);
            // Koordinate liegt im Fenster, und der Marker rechts und unterhalb
            // ebenfalls.
            assert!(x >= 0.0 && x + spec.extra_right <= spec.width, "x = {x}");
            assert!(y >= 0.0 && y + spec.extra_below <= spec.height, "y = {y}");
        }

        // Eine Stufe näher würde nicht mehr passen (sonst wäre es zu weit weg).
        let closer = View {
            zoom: view.zoom + 1.0,
            ..view
        };
        let fits = points.iter().all(|&p| {
            let (x, y) = on_screen(&closer, &spec, p);
            x >= 0.0
                && x + spec.extra_right <= spec.width
                && y >= 0.0
                && y + spec.extra_below <= spec.height
        });
        assert!(!fits, "die Ansicht war nicht so nah wie möglich");
    }

    #[test]
    fn fit_view_of_a_single_point_uses_max_zoom_and_keeps_the_marker_centered() {
        let spec = spec();
        let point = (52.3948, 9.6346);
        let view = fit_view(&[point], &spec).unwrap();
        assert_eq!(view.zoom, spec.max_zoom);

        // Der sichtbare Marker (Koordinate bis Koordinate + Überstand) soll in
        // der Fenstermitte liegen.
        let (x, y) = on_screen(&view, &spec, point);
        assert!((x + spec.extra_right / 2.0 - spec.width / 2.0).abs() < 1e-6);
        assert!((y + spec.extra_below / 2.0 - spec.height / 2.0).abs() < 1e-6);
    }

    #[test]
    fn fan_layout_keeps_spacing_and_count() {
        for count in [1, 2, 3, 5, 8, 9, 20, 50] {
            let points = fan_layout(count, 80.0);
            assert_eq!(points.len(), count);
            for (i, a) in points.iter().enumerate() {
                for b in &points[i + 1..] {
                    let d = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
                    assert!(d >= 80.0 - 1e-6, "count {count}: Abstand {d}");
                }
            }
        }
    }

    #[test]
    fn slots_follow_the_direction_of_the_points() {
        // Punkte liegen oben, rechts, unten, links, aber in gemischter Reihenfolge.
        let points = [(0.0, 10.0), (10.0, 0.0), (0.0, -10.0), (-10.0, 0.0)];
        let slots = [(-80.0, 0.0), (0.0, -80.0), (80.0, 0.0), (0.0, 80.0)];
        let assigned = assign_to_slots(&points, &slots);
        // Jeder Punkt bekommt den Platz in seiner Richtung.
        assert_eq!(assigned, vec![3, 2, 1, 0]);
    }

    #[test]
    fn planar_cluster_joins_close_and_keeps_far_apart() {
        let pts = [(0.0, 0.0), (30.0, 0.0), (200.0, 0.0)];
        let clusters = cluster_planar(&pts, 60.0);
        assert_eq!(clusters, vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn planar_cluster_uses_square_distance() {
        // Diagonal 50/50: als Kreis 70,7 (> 60, getrennt), als Quadrat 50 (<= 60,
        // die Marker würden sich überdecken, also verschmolzen).
        let pts = [(0.0, 0.0), (50.0, 50.0)];
        assert_eq!(cluster_planar(&pts, 60.0), vec![vec![0, 1]]);
        // Auf einer Achse ändert sich nichts.
        let pts = [(0.0, 0.0), (70.0, 0.0)];
        assert_eq!(cluster_planar(&pts, 60.0).len(), 2);
    }

    #[test]
    fn planar_cluster_equals_brute_force() {
        let mut state: u64 = 7;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let pts: Vec<(f64, f64)> = (0..1500)
            .map(|_| (next() * 800.0, next() * 800.0))
            .collect();
        let radius = 60.0;

        // naiv: jedes gegen alle Leader
        let mut leaders: Vec<(f64, f64)> = Vec::new();
        let mut expected: Vec<Vec<usize>> = Vec::new();
        for (i, &p) in pts.iter().enumerate() {
            let mut best: Option<(usize, f64)> = None;
            for (g, &l) in leaders.iter().enumerate() {
                let d = (l.0 - p.0).abs().max((l.1 - p.1).abs());
                if d <= radius && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((g, d));
                }
            }
            match best {
                Some((g, _)) => expected[g].push(i),
                None => {
                    leaders.push(p);
                    expected.push(vec![i]);
                }
            }
        }

        let actual = cluster_planar(&pts, radius);
        assert!(
            actual.len() > 20 && actual.len() < 1000,
            "{} Gruppen",
            actual.len()
        );
        assert_eq!(actual, expected);
    }

    /// Wiederholbare "Zufallszahlen" ohne Zusatz-Bibliothek: ein einfacher
    /// linearer Kongruenzgenerator. Gleicher Start, gleiche Folge, also ist
    /// der Test bei jedem Lauf identisch.
    fn pseudo_random_points(count: usize, area_m: f64) -> Vec<(f64, f64)> {
        let mut state: u64 = 42;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64 // 0.0 .. 1.0
        };
        (0..count)
            .map(|_| offset(BASE, next() * area_m, next() * area_m))
            .collect()
    }
}
