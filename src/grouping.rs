// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Grouping photos by distance.
//!
//! Pure Rust code without GTK, so it can be checked with `cargo test`.
//!
//! Method: "leader clustering" with a spatial index.
//!   - The first photo of a group is its "leader".
//!   - Another photo joins the NEAREST group whose leader is at most `radius_m`
//!     meters away. If there is none, it starts a new group.
//!   - So that not every photo has to be compared with all leaders, the leaders
//!     are kept in a grid (cell size = radius). A hit can only be in the own cell
//!     or one of the 8 neighbors.
//! Unlike "close enough to any member" this creates no chains: a walk with a
//! photo every 8 m does not turn into a single group over kilometers.

use std::collections::HashMap;

const METERS_PER_DEGREE: f64 = 111_320.0;

/// A group of photos. The photos themselves are not stored, only their positions
/// (indices) in the list the function was called with. This keeps the module
/// independent of `Photo` and free of copies.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Mean position of all members (latitude, longitude).
    pub lat: f64,
    pub lon: f64,
    /// Indices into the input list, in input order.
    pub members: Vec<usize>,
}

/// Splits points `(latitude, longitude)` into groups with at most `radius_m`
/// distance to the leader. The groups are ordered by their first member.
pub fn group_by_distance(points: &[(f64, f64)], radius_m: f64) -> Vec<Group> {
    // `assert!` panics if the condition is false. Here that is a programming error
    // of the caller (no radius), not a run-time error.
    assert!(radius_m > 0.0, "radius_m must be positive");

    let mut groups: Vec<Group> = Vec::new();
    // Parallel to `groups`: the leader position of each group (never changes).
    let mut leaders: Vec<(f64, f64)> = Vec::new();
    // Grid: cell -> indices of the groups whose leader lies in that cell.
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();

    // `enumerate()` yields (index, element). The pattern `&(lat, lon)` unpacks the
    // tuple right away; the `&` copies it out of the reference.
    for (index, &(lat, lon)) in points.iter().enumerate() {
        // The search only borrows `grid` and `leaders` and returns a number. After that
        // the borrow is over and we may modify.
        match nearest_group(&grid, &leaders, (lat, lon), radius_m) {
            Some(g) => {
                let group = &mut groups[g];
                group.members.push(index);
                // Sums for now; they are divided at the end.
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
                // `entry().or_default()`: "the list for this key, or create a new empty one".
                grid.entry(cell_of(lat, lon, radius_m)).or_default().push(g);
            }
        }
    }

    // Turn the sums into means. `&mut` on all elements.
    for group in &mut groups {
        let n = group.members.len() as f64;
        group.lat /= n;
        group.lon /= n;
    }

    groups
}

/// Distance in meters. For a few meters up to kilometers Pythagoras on a local
/// approximation is enough: degrees of latitude have about the same length
/// everywhere, degrees of longitude get shorter towards the poles (factor cos of
/// the latitude). (Not meant for points across the date line.)
pub fn distance_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let dy = (a.0 - b.0) * METERS_PER_DEGREE;
    let mean_lat = ((a.0 + b.0) / 2.0).to_radians();
    let dx = (a.1 - b.1) * METERS_PER_DEGREE * mean_lat.cos();
    dx.hypot(dy) // sqrt(dx² + dy²)
}

/// The nearest group whose leader is at most `radius_m` away.
fn nearest_group(
    grid: &HashMap<(i64, i64), Vec<usize>>,
    leaders: &[(f64, f64)],
    point: (f64, f64),
    radius_m: f64,
) -> Option<usize> {
    let (lat, lon) = point;
    let row: i64 = row_of(lat, radius_m);
    let mut best: Option<(usize, f64)> = None; // (group, distance)

    // Three rows (own, above, below) with three columns each. The column is computed
    // per row because the cell width depends on the latitude (see `lon_scale`).
    for r in row - 1..=row + 1 {
        let col = col_of(lon, r, radius_m);
        for c in col - 1..=col + 1 {
            let Some(candidates) = grid.get(&(r, c)) else {
                continue;
            };
            for &g in candidates {
                let d = distance_m(leaders[g], point);
                // `is_none_or`: true if there is no hit yet OR the new one is better. On a tie
                // the earlier one wins.
                if d <= radius_m && best.is_none_or(|(_, best_d)| d < best_d) {
                    best = Some((g, d));
                }
            }
        }
    }

    best.map(|(g, _)| g)
}

/// Position on the world map in pixels at a zoom level (Web Mercator, the way
/// OpenStreetMap tiles are built: tiles 256 pixels wide, at zoom 0 the whole world
/// is one tile). Needed to know how far apart two places are on the SCREEN.
///
/// The calculation does not depend on the window. Only the DIFFERENCE between two
/// points matters, and that only changes when zooming, not when panning.
pub fn web_mercator_px(lat: f64, lon: f64, zoom: f64) -> (f64, f64) {
    // Mercator is undefined at the poles; maps cut off at about 85°.
    let lat = lat.clamp(-85.0511, 85.0511).to_radians();
    let world = 256.0 * 2f64.powf(zoom);
    let x = (lon + 180.0) / 360.0 * world;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * world;
    (x, y)
}

/// The inverse of `web_mercator_px`: from world pixels back to `(latitude, longitude)`.
pub fn web_mercator_inverse(x: f64, y: f64, zoom: f64) -> (f64, f64) {
    let world = 256.0 * 2f64.powf(zoom);
    let lon = x / world * 360.0 - 180.0;
    let lat = (std::f64::consts::PI * (1.0 - 2.0 * y / world))
        .sinh()
        .atan()
        .to_degrees();
    (lat, lon)
}

/// What to consider when fitting the map (everything in screen pixels).
pub struct FitSpec {
    /// Size of the visible map window.
    pub width: f64,
    pub height: f64,
    /// Free margin all around.
    pub margin: f64,
    /// How far a marker reaches beyond its coordinate to the right and downwards.
    /// Markers are anchored with a corner at the coordinate, their image lies to the
    /// right below it. Without this, markers at the right and bottom edge would be cut
    /// off.
    pub extra_right: f64,
    pub extra_below: f64,
    pub min_zoom: f64,
    pub max_zoom: f64,
}

/// Map view: center and zoom level.
#[derive(Debug, PartialEq)]
pub struct View {
    pub lat: f64,
    pub lon: f64,
    pub zoom: f64,
}

/// The largest zoom level at which all points including their markers fit into
/// the window, and the center that shows them in the middle. Without points there
/// is no view.
///
/// The calculation is done in world pixels. At zoom level `z` everything is `2^z`
/// times as large as at level 0. Solved for `z` this gives the level directly,
/// without trial and error.
pub fn fit_view(points: &[(f64, f64)], spec: &FitSpec) -> Option<View> {
    if points.is_empty() {
        return None;
    }

    // Bounding box of the points at zoom level 0.
    let pixels: Vec<(f64, f64)> = points
        .iter()
        .map(|&(lat, lon)| web_mercator_px(lat, lon, 0.0))
        .collect();
    let min_x = pixels.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let max_x = pixels.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = pixels.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = pixels.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);

    // Room the coordinates themselves may use: window minus margin minus what the
    // markers reach beyond the coordinates.
    let room_x = (spec.width - 2.0 * spec.margin - spec.extra_right).max(1.0);
    let room_y = (spec.height - 2.0 * spec.margin - spec.extra_below).max(1.0);

    // For each axis the level at which the box fits exactly. If the box has width 0
    // (all points equal) there is no limit.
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

    // Center of the VISIBLE area (coordinates plus the protruding markers) at this
    // level, converted back to latitude and longitude.
    let scale = 2f64.powf(zoom);
    let center_x = (min_x * scale + max_x * scale + spec.extra_right) / 2.0;
    let center_y = (min_y * scale + max_y * scale + spec.extra_below) / 2.0;
    let (lat, lon) = web_mercator_inverse(center_x, center_y, zoom);

    Some(View { lat, lon, zoom })
}

/// Distributes `count` centers on rings around the origin (0, 0), all at least
/// `spacing` apart. The first ring has the radius `spacing`, each further one lies
/// `spacing` farther out. Returns offsets in pixels (x to the right, y down); the
/// first point is at the top.
pub fn fan_layout(count: usize, spacing: f64) -> Vec<(f64, f64)> {
    let mut offsets = Vec::with_capacity(count);
    let mut radius = spacing;
    let mut ring = 0;
    while offsets.len() < count {
        // This many points fit on the circumference with distance `spacing`.
        let capacity = ((2.0 * std::f64::consts::PI * radius / spacing).floor() as usize).max(1);
        let take = capacity.min(count - offsets.len());
        // Every second ring is rotated by half a gap so that the points do not line up
        // radially.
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

/// Assigns a slot to every point (`result[i]` = index of the slot for point `i`).
/// Points and slots are offsets from the same center. Both are sorted by angle and
/// assigned in order, using the rotation with the shortest total distance. That
/// way the connecting lines cross as little as possible.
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

/// The same leader method as `group_by_distance`, but for points in a plane
/// (pixels). Returns the member indices of each group. Used when zooming to merge
/// overlapping markers.
///
/// It measures the SQUARE distance (the larger of |dx| and |dy|, "Chebyshev
/// distance") rather than the circular one: markers are squares, and two equal
/// squares overlap exactly when their distance in x AND in y is smaller than the
/// edge length. A circle would merge diagonal neighbors too late.
pub fn cluster_planar(points: &[(f64, f64)], radius: f64) -> Vec<Vec<usize>> {
    assert!(radius > 0.0, "radius must be positive");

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

// --- The grid -----------------------------------------------------------
//
// Rows are 1 radius high everywhere. The columns, however, depend on the latitude
// so that a cell is still about radius meters wide at 70° north (not narrower,
// otherwise the 8 neighbors would not be enough).

fn row_of(lat: f64, radius_m: f64) -> i64 {
    (lat * METERS_PER_DEGREE / radius_m).floor() as i64
}

/// How many cells one degree of longitude is divided into, in the given row.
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
// `#[cfg(test)]`: this block is only compiled for `cargo test`, not into the
// finished app. Every function with `#[test]` is a test case. A test passes if it
// does not panic; `assert_eq!` panics on inequality.
#[cfg(test)]
mod tests {
    use super::*; // everything from the module above, private items too

    const BASE: (f64, f64) = (52.3745, 9.7386); // Hanover, Kröpcke

    /// Moves a point by meters to the north and east.
    fn offset(p: (f64, f64), north_m: f64, east_m: f64) -> (f64, f64) {
        (
            p.0 + north_m / METERS_PER_DEGREE,
            p.1 + east_m / (METERS_PER_DEGREE * p.0.to_radians().cos()),
        )
    }

    #[test]
    fn distance_of_one_degree_latitude() {
        let d = distance_m((52.0, 9.0), (53.0, 9.0));
        assert!((d - 111_320.0).abs() < 1.0, "distance was {d}");
    }

    #[test]
    fn distance_east_west_shrinks_with_latitude() {
        // 100 m to the east must be 100 m at 52° north too.
        let d = distance_m(BASE, offset(BASE, 0.0, 100.0));
        assert!((d - 100.0).abs() < 0.01, "distance was {d}");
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
        // Exactly on the row boundary: 1 m before and 1 m behind it.
        let r = 10.0;
        let border_lat = (BASE.0 * METERS_PER_DEGREE / r).ceil() * r / METERS_PER_DEGREE;
        let south = (border_lat - 1.0 / METERS_PER_DEGREE, BASE.1);
        let north = (border_lat + 1.0 / METERS_PER_DEGREE, BASE.1);

        // Precondition: they REALLY lie in different cells. Otherwise the test would
        // prove nothing.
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
        // A photo every 8 m, ten times. With chaining this would be ONE group.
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

    /// The most important test: the grid is only a shortcut and must give exactly the
    /// same result as the naive comparison with all leaders.
    #[test]
    fn grid_gives_same_result_as_brute_force() {
        let pts = pseudo_random_points(2000, 300.0);
        let fast = group_by_distance(&pts, 10.0);
        let slow = brute_force(&pts, 10.0);

        // Precondition: the data must be meaningful, neither everything in one group nor
        // every photo on its own.
        assert!(
            slow.len() > 100 && slow.len() < 1500,
            "useless test data: {} groups",
            slow.len()
        );
        assert!(slow.iter().any(|g| g.len() > 1));

        let fast_members: Vec<_> = fast.iter().map(|g| g.members.clone()).collect();
        assert_eq!(fast_members, slow);
    }

    /// Naive version: every photo against ALL leaders. Slow but obviously correct,
    /// which makes it a good cross-check.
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
        // Zoom 0: the whole world is a square of 256 pixels.
        let (x, y) = web_mercator_px(0.0, 0.0, 0.0);
        assert!((x - 128.0).abs() < 1e-9 && (y - 128.0).abs() < 1e-9);
        let (x, _) = web_mercator_px(0.0, 180.0, 0.0);
        assert!((x - 256.0).abs() < 1e-9);
        // Every zoom level doubles the pixels.
        let (x1, y1) = web_mercator_px(52.4, 9.6, 10.0);
        let (x2, y2) = web_mercator_px(52.4, 9.6, 11.0);
        assert!((x2 - 2.0 * x1).abs() < 1e-6 && (y2 - 2.0 * y1).abs() < 1e-6);
    }

    #[test]
    fn mercator_distance_matches_meters_at_high_zoom() {
        // 100 m to the east is about 100 / (156543 * cos(lat) / 2^18) pixels at zoom 18.
        let a = web_mercator_px(BASE.0, BASE.1, 18.0);
        let b_pos = offset(BASE, 0.0, 100.0);
        let b = web_mercator_px(b_pos.0, b_pos.1, 18.0);
        let meters_per_pixel = 156_543.03 * BASE.0.to_radians().cos() / 2f64.powi(18);
        let expected = 100.0 / meters_per_pixel;
        assert!(((b.0 - a.0) - expected).abs() < 0.5, "pixels: {}", b.0 - a.0);
    }

    #[test]
    fn mercator_inverse_roundtrip() {
        for &(lat, lon, zoom) in &[(52.37, 9.74, 5.0), (-33.9, 151.2, 12.5), (0.0, 0.0, 0.0)] {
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

    /// Where does a point lie in the window when the map shows `view`?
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
        // Flensburg to Hanover.
        let points = [(54.8, 9.4), (52.4, 9.7), (52.5, 10.6), (53.6, 10.0)];
        let view = fit_view(&points, &spec).unwrap();

        for &p in &points {
            let (x, y) = on_screen(&view, &spec, p);
            // The coordinate is inside the window, and so is the marker to the right and
            // below it.
            assert!(x >= 0.0 && x + spec.extra_right <= spec.width, "x = {x}");
            assert!(y >= 0.0 && y + spec.extra_below <= spec.height, "y = {y}");
        }

        // One level closer must not fit any more (otherwise we were too far out).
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
        assert!(!fits, "the view was not as close as possible");
    }

    #[test]
    fn fit_view_of_a_single_point_uses_max_zoom_and_keeps_the_marker_centered() {
        let spec = spec();
        let point = (52.3745, 9.7386);
        let view = fit_view(&[point], &spec).unwrap();
        assert_eq!(view.zoom, spec.max_zoom);

        // The visible marker (coordinate to coordinate + overhang) should be in the
        // middle of the window.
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
                    assert!(d >= 80.0 - 1e-6, "count {count}: distance {d}");
                }
            }
        }
    }

    #[test]
    fn slots_follow_the_direction_of_the_points() {
        // The points lie top, right, bottom, left, but in mixed order.
        let points = [(0.0, 10.0), (10.0, 0.0), (0.0, -10.0), (-10.0, 0.0)];
        let slots = [(-80.0, 0.0), (0.0, -80.0), (80.0, 0.0), (0.0, 80.0)];
        let assigned = assign_to_slots(&points, &slots);
        // Every point gets the slot in its direction.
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
        // Diagonal 50/50: as a circle 70.7 (> 60, separate), as a square 50 (<= 60, the
        // markers would overlap, so they are merged).
        let pts = [(0.0, 0.0), (50.0, 50.0)];
        assert_eq!(cluster_planar(&pts, 60.0), vec![vec![0, 1]]);
        // Nothing changes along an axis.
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

        // naive: each against all leaders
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
            "{} groups",
            actual.len()
        );
        assert_eq!(actual, expected);
    }

    /// Repeatable "random numbers" without an extra library: a simple linear
    /// congruential generator. Same start, same sequence, so the test is identical on
    /// every run.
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
