// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use glib::clone;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use shumate::prelude::*;

use crate::i18n::{ntr_f, tr, tr_f};
use crate::photo_object::PhotoObject;
use crate::photo_panel::remove_label;
use crate::photo_viewer;
use crate::favorites::{self, Favorite};
use crate::{coordinates, group_dialog, grouping, locate, thumbnails};

/// Photos within this distance count as "at the same place". This absorbs the
/// usual GPS inaccuracy. Independent of the zoom.
pub const GROUP_RADIUS_M: f64 = 10.0;

/// Edge length of the thumbnail in a marker (pixels).
const MARKER_PX: i32 = 60;

/// Width of the frame around the picture.
const FRAME_PX: i32 = 3;

/// Size of the tip to the left of the frame (width and height).
const TIP_PX: i32 = 10;

/// Size of the square frame including the picture.
const MARKER_WIDTH: i32 = MARKER_PX + 2 * FRAME_PX;

/// Total width of an exact marker: tip plus frame. Its height is that of the
/// frame, since the tip lies beside it.
const EXACT_WIDTH: i32 = TIP_PX + MARKER_WIDTH;

/// Groups closer than this (in screen pixels, in x AND y) are merged into a fuzzy
/// group. The smaller the value, the earlier a group splits up when zooming in,
/// and the more markers may overlap. At 1.0 they would not overlap at all, at
/// 0.65 about a third of the edge length may overlap.
const MERGE_FACTOR: f64 = 0.65;
const MERGE_RADIUS_PX: f64 = MARKER_PX as f64 * MERGE_FACTOR;

/// Duration of the map flight when fitting and for the start view (milliseconds).
const VIEW_CHANGE_MS: u32 = 1000;

/// How far the arrow keys move the map (pixels).
const PAN_STEP: f64 = 80.0;

/// Duration of a zoom step from the keyboard (milliseconds).
const KEY_ZOOM_MS: u32 = 200;

/// Free margin around the markers when the map is fitted to all photos.
const FIT_MARGIN_PX: f64 = 24.0;

/// Minimum distance of the marker centers in the fan. A marker is 64 px wide, its
/// diagonal about 90 px; 84 allows only a little overlap at the corners.
const FAN_SPACING_PX: f64 = 84.0;

/// At large scales (see `FAN_LIMIT_FROM_M_PER_PX`) groups with more subgroups
/// than this are not fanned out. To be made configurable later.
const FAN_MAX_CELLS: usize = 12;

/// From this scale on the limit applies: meters per screen pixel. 10 m/px means
/// that the scale bar (about 100 px) shows about 1 km.
const FAN_LIMIT_FROM_M_PER_PX: f64 = 10.0;

/// Look of the markers. GTK widgets are styled with CSS, much like a web page.
/// The class names are our own.
const MARKER_CSS: &str = "
.photo-map:focus-visible {
    outline: 3px solid #3584e4;
    outline-offset: -3px;
}
.favorite-button:drop(active),
.photo-marker:drop(active) {
    outline: 4px solid #33d17a;
    outline-offset: 2px;
    box-shadow: none;
}
.photo-marker:focus-visible {
    outline: 3px solid #3584e4;
    outline-offset: 2px;
}
.photo-marker-frame {
    background: white;
    padding: 3px;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.55);
}
.photo-marker-tip {
    color: white;
}
/* Group window: keeps the frame colors from showing through beside the picture. */
.photo-frame-inner {
    background: @dialog_bg_color;
}
.photo-marker-merged {
    background: #c0bfbc;
    box-shadow: 3px 3px 0 0 white,
                3px 3px 0 1px rgba(0, 0, 0, 0.45),
                0 1px 3px rgba(0, 0, 0, 0.55);
}
/* Favorites: large in place of a picture, small in the corner of one. */
.photo-marker-emoji-big {
    font-size: 40px;
}
.photo-marker-emoji {
    font-size: 16px;
    background: white;
    border-radius: 50%;
    padding: 1px 3px;
}
.photo-marker-pin {
    background: #e01b24;
    border: 3px solid white;
    border-radius: 50%;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.7);
}
.photo-marker-dot {
    background: #3584e4;
    border: 2px solid white;
    border-radius: 50%;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.55);
}
.photo-marker-hint {
    background: rgba(0, 0, 0, 0.75);
    color: white;
    padding: 2px;
}
.photo-marker-count {
    background: rgba(0, 0, 0, 0.75);
    color: white;
    font-weight: bold;
    font-size: 12px;
    padding: 0 4px;
}
";

/// Registers the CSS for the whole application (all windows of this display).
fn install_marker_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(MARKER_CSS);

    // `Display::default()` is an `Option`: without a display (e.g. in tests) there
    // is nothing to style, so we skip it.
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// A marker can mean different things.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MarkerKind {
    /// Exactly one 10 m cell: the position is precise and the tip points at it. Only
    /// such groups serve as a source of coordinates.
    Exact,
    /// Several cells that overlap at this zoom. The position is only a mean, so there
    /// is no tip and the frame looks stacked. The frame sits at the same place as on
    /// an exact marker (placeholder instead of the tip) so nothing jumps on merging.
    Merged,
    /// Like `Merged`, but fanning out is blocked at this scale (too many subgroups).
    /// A magnifier shows: zoom in first.
    MergedNeedsZoom,
    /// In the fanned-out state: neither tip nor placeholder. The marker sits with its
    /// center on the slot of the circle, a line leads to the coordinate.
    Fanned,
}

/// The look of a group: square thumbnail with a frame, a counter at the bottom
/// right for several photos, and for exact groups a tip at the top left that
/// points left at the coordinate. So the picture lies to the right of the place:
///
/// ```text
///   ◀──────────┐
///   ╲  picture │
///    ╲         │
///     ┘      3 │
///      └───────┘
///   ↑ tip = coordinate
/// ```
fn group_widget(texture: Option<&gdk::Texture>, count: usize, kind: MarkerKind) -> gtk::Box {
    group_widget_with_picture(texture, count, kind, [false; 2]).0
}

/// Loads the thumbnail in the background and puts it into `picture` once it is
/// there. Takes the first photo of the list that can be read. The picture is only
/// held weakly: if the marker has been removed meanwhile (zoom, fan closed),
/// nothing happens.
fn fill_picture(picture: &gtk::Picture, photos: &[&PhotoObject]) {
    let paths: Vec<PathBuf> = photos.iter().map(|p| p.photo().path.clone()).collect();
    let weak = ObjectExt::downgrade(picture);
    thumbnails::request_first(paths, move |texture| {
        if let Some(picture) = weak.upgrade() {
            picture.set_paintable(texture.as_ref());
        }
    });
}

/// Like `group_widget`, but also returns the picture so the thumbnail can be
/// delivered later. `panels` says which panels the photos come from: it determines
/// the frame colors (from the settings).
fn group_widget_with_picture(
    texture: Option<&gdk::Texture>,
    count: usize,
    kind: MarkerKind,
    panels: [bool; 2],
) -> (gtk::Box, gtk::Picture) {
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Cover)
        .can_shrink(true)
        .width_request(MARKER_PX)
        .height_request(MARKER_PX)
        .build();

    picture.set_paintable(texture);

    // `width_request` only sets the MINIMUM. The marker layer asks for the natural
    // size, which for a Picture is the image size (256 px). `adw::Clamp` caps the
    // natural size: one for the width, one for the height. Without this cap every
    // marker would be as large as its thumbnail (see the test below).
    let clamp_width = adw::Clamp::builder()
        .orientation(gtk::Orientation::Horizontal)
        .maximum_size(MARKER_PX)
        .tightening_threshold(MARKER_PX)
        .child(&picture)
        .build();
    let clamp_height = adw::Clamp::builder()
        .orientation(gtk::Orientation::Vertical)
        .maximum_size(MARKER_PX)
        .tightening_threshold(MARKER_PX)
        .child(&clamp_width)
        .build();

    // `Overlay` stacks widgets: picture at the bottom, counter on top.
    let overlay = gtk::Overlay::builder().child(&clamp_height).build();
    if count > 1 {
        let badge = gtk::Label::builder()
            .label(count.to_string())
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .build();
        badge.add_css_class("photo-marker-count");
        overlay.add_overlay(&badge);
    }

    if kind == MarkerKind::MergedNeedsZoom {
        // Magnifier at the top left of the picture.
        let hint = gtk::Image::from_icon_name("zoom-in-symbolic");
        hint.set_pixel_size(14);
        hint.set_halign(gtk::Align::Start);
        hint.set_valign(gtk::Align::Start);
        hint.add_css_class("photo-marker-hint");
        overlay.add_overlay(&hint);
    }

    // The frame is a Box because GtkBox honors the padding from the CSS.
    let frame = gtk::Box::builder().build();
    frame.add_css_class("photo-marker-frame");
    add_panel_classes(&frame, panels);
    let is_merged = matches!(kind, MarkerKind::Merged | MarkerKind::MergedNeedsZoom);
    if is_merged {
        frame.add_css_class("photo-marker-merged");
    }
    frame.append(&overlay);

    // Side by side: the tip on the left (exact markers only), the frame on the right.
    let widget = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .accessible_role(gtk::AccessibleRole::Button)
        .build();
    if kind == MarkerKind::Exact {
        widget.append(&tip_widget(panels));
    } else if is_merged {
        // Invisible placeholder as wide as the tip. So the frame of a fuzzy marker sits
        // relative to the coordinate exactly where that of an exact one would. Without
        // it, it would sit one tip width further left, and the distance we merge by
        // would no longer match what is seen on screen.
        widget.append(&gtk::Box::builder().width_request(TIP_PX).build());
    }
    widget.append(&frame);
    (widget, picture)
}

/// `panel-N` for every panel the marker has photos from (see `colors_css`).
fn add_panel_classes(widget: &impl IsA<gtk::Widget>, panels: [bool; 2]) {
    for (panel, present) in panels.into_iter().enumerate() {
        if present {
            widget.add_css_class(&format!("panel-{panel}"));
        }
    }
}

/// The tip: a triangle that extends the upper edge of the frame to the left. Its
/// apex is at the far top left. Drawn with Cairo (2D graphics library).
fn tip_widget(panels: [bool; 2]) -> gtk::DrawingArea {
    let tip = gtk::DrawingArea::builder()
        .content_width(TIP_PX)
        .content_height(TIP_PX)
        .valign(gtk::Align::Start) // at the top, not centered on the frame height
        .build();
    // The color of the tip comes from the CSS (`color`), so it changes together with
    // the frame when the user changes the panel color.
    tip.add_css_class("photo-marker-tip");
    add_panel_classes(&tip, panels);
    tip.set_draw_func(|area, cr, width, height| {
        let color = area.color();
        let (w, h) = (f64::from(width), f64::from(height));

        // Fill: a closed triangle.
        cr.move_to(w, 0.0); // top right (corner of the frame)
        cr.line_to(0.0, 0.0); // the tip: top left
        cr.line_to(w, h); // bottom right (on the left edge of the frame)
        cr.close_path();
        cr.set_source_rgb(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
        );
        // Cairo calls return a `Result`. Drawing errors do not matter here, hence
        // `let _ =` (deliberately ignored).
        let _ = cr.fill();

        // Outline: only the two outer edges, not the edge towards the frame.
        cr.move_to(w, 0.0);
        cr.line_to(0.0, 0.0);
        cr.line_to(w, h);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    });
    tip
}

fn tooltip(photos: &[&PhotoObject]) -> String {
    match photos {
        // Slice patterns: exactly one element, bound to a name.
        [only] => only.photo().file_name(),
        _ => tr_f("{n} photos", &[("n", &photos.len().to_string())]),
    }
}

/// Moves the preferred photo (if in the list) to the front. The first photo
/// provides thumbnail and frame color of the marker.
fn preferred_first<'a>(
    mut photos: Vec<&'a PhotoObject>,
    preferred: Option<&PhotoObject>,
) -> Vec<&'a PhotoObject> {
    if let Some(preferred) = preferred
        && let Some(index) = photos.iter().position(|photo| *photo == preferred)
    {
        photos.swap(0, index);
    }
    photos
}

/// Which panels the photos of a marker come from: `[left, right]`. The left half
/// of the frame stands for the left panel, the right half for the right one.
fn panels_of(photos: &[&PhotoObject]) -> [bool; 2] {
    std::array::from_fn(|panel| photos.iter().any(|photo| photo.panel() == panel))
}

/// One mouse pointer per widget of `PhotoMap::cursor_widgets`.
type Cursors = [Option<gdk::Cursor>; 3];

/// Runs `action` on a double click on a marker. A single click does nothing, but
/// is claimed too: otherwise the map would react (double click zoom, closing the
/// fan).
fn on_double_click(widget: &gtk::Box, action: Rc<dyn Fn()>) {
    let gesture = gtk::GestureClick::new();
    gesture.connect_pressed(|gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
    });
    // On release, and only once GTK is idle: the action removes this very marker.
    // Done on press, the release would reach the map and close the fan again.
    gesture.connect_released(move |_, n_press, _, _| {
        if n_press == 2 {
            let action = Rc::clone(&action);
            glib::idle_add_local_once(move || action());
        }
    });
    widget.add_controller(gesture);
}

/// The key for a context menu, or `Shift+F10`.
fn is_menu_key(key: gdk::Key, state: gdk::ModifierType) -> bool {
    key == gdk::Key::Menu || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK))
}

/// Tooltip of a marker: the favorites by name, below them the photos.
fn marker_title(favorites: &[&Favorite], photos: &[&PhotoObject]) -> String {
    let mut lines: Vec<String> = favorites.iter().map(|f| f.title()).collect();
    if !photos.is_empty() {
        lines.push(tooltip(photos));
    }
    lines.join("\n")
}

/// Puts the emoji of the first favorite on a marker: large if there is no photo,
/// else small in the free corner. "…" stands for further favorites.
fn add_favorite_emoji(picture: &gtk::Picture, favorites: &[&Favorite], large: bool) {
    let (Some(first), Some(overlay)) = (
        favorites.first(),
        picture
            .ancestor(gtk::Overlay::static_type())
            .and_downcast::<gtk::Overlay>(),
    ) else {
        return;
    };
    let more = if favorites.len() > 1 { "…" } else { "" };
    let label = gtk::Label::new(Some(&format!("{}{more}", first.emoji)));
    if large {
        label.add_css_class("photo-marker-emoji-big");
    } else {
        label.set_halign(gtk::Align::End);
        label.set_valign(gtk::Align::Start);
        label.add_css_class("photo-marker-emoji");
    }
    overlay.add_overlay(&label);
}

/// What a screen reader says for a marker. The panel is only visible as a color.
fn spoken_name(favorites: &[&Favorite], photos: &[&PhotoObject]) -> String {
    let favorites: Vec<String> = favorites
        .iter()
        .map(|f| tr_f("Favorite {name}", &[("name", &f.title())]))
        .collect();
    if photos.is_empty() {
        return favorites.join(", ");
    }
    let panel = match panels_of(photos) {
        [true, false] => tr("left panel"),
        [false, true] => tr("right panel"),
        _ => tr("both panels"),
    };
    let photos = format!("{}, {panel}", tooltip(photos));
    favorites
        .into_iter()
        .chain([photos])
        .collect::<Vec<_>>()
        .join(", ")
}

/// All photos of a 10 m cell with their mean position. A favorite leads its cell:
/// then the position is that of the favorite, and there may be no photos at all.
struct CellGroup {
    lat: f64,
    lon: f64,
    favorite: Option<Favorite>,
    photos: Vec<PhotoObject>,
}

/// What the map has to remember so it can merge again when zooming without
/// grouping the photos again.
#[derive(Default)]
struct State {
    favorites: Rc<Vec<Favorite>>,
    /// The photos with a position, and that position.
    photos: Rc<Vec<(PhotoObject, (f64, f64))>>,
    /// `Rc`: borrowed briefly when zooming without locking the `RefCell` (the call
    /// copies the counter, not the list).
    cells: Rc<Vec<CellGroup>>,
    /// The partition into markers currently on the map. If zooming does not change
    /// it, nothing is rebuilt.
    shown: Option<Vec<Vec<usize>>>,
    /// The cells (indices into `cells`) of the fanned-out group while a fan is open.
    /// The map then shows only that.
    fan: Option<Vec<usize>>,
    /// The photo last activated in a panel: its group shows it as the thumbnail.
    preferred: Option<PhotoObject>,
}

/// Connections to the outside, set by `main`. The map does not know the panels;
/// it only asks through these functions.
#[derive(Default)]
struct Hooks {
    /// How many photos are selected as targets?
    target_count: Option<Rc<dyn Fn() -> usize>>,
    /// The user wants to apply the coordinate (latitude, longitude) to the targets.
    apply: Option<Rc<dyn Fn(f64, f64)>>,
    /// Photos were dragged onto a marker: give them its position.
    drop: Option<Rc<dyn Fn(Vec<PhotoObject>, f64, f64)>>,
    /// The user wants to remove the position of these photos.
    remove: Option<Rc<dyn Fn(Vec<PhotoObject>)>>,
    /// What the user wants to do with favorites.
    favorite: Option<Rc<dyn Fn(FavoriteRequest)>>,
}

/// From the context menu: create a favorite at a position, or change or delete
/// the one with this index.
#[derive(Clone, Copy, Debug)]
pub enum FavoriteRequest {
    Create(f64, f64),
    Edit(usize),
    Delete(usize),
}

/// The map in the middle. Holds the widget, the layer with the markers and the
/// state.
///
/// `#[derive(Clone)]` is cheap here: GObjects and `Rc` only copy a reference
/// count. All clones point to the same map.
#[derive(Clone)]
pub struct PhotoMap {
    widget: shumate::SimpleMap,
    /// The map and below it the buttons of the favorites.
    view: gtk::Box,
    bar: gtk::Box,
    layer: shumate::MarkerLayer,
    state: Rc<RefCell<State>>,
    /// The lines of the fan, one layer per line (a `PathLayer` draws only a single
    /// polyline). Only layers, no closures: no cycle.
    lines: Rc<RefCell<Vec<shumate::PathLayer>>>,
    hooks: Rc<RefCell<Hooks>>,
}

/// The weak variant of `PhotoMap`: does not keep the map alive. `WeakRef<T>` is a
/// weak reference to a GObject. The state may stay strong: it holds photos but no
/// widgets, so there is no cycle.
pub struct PhotoMapWeak {
    widget: glib::WeakRef<shumate::SimpleMap>,
    view: glib::WeakRef<gtk::Box>,
    bar: glib::WeakRef<gtk::Box>,
    layer: glib::WeakRef<shumate::MarkerLayer>,
    state: Rc<RefCell<State>>,
    lines: Rc<RefCell<Vec<shumate::PathLayer>>>,
    hooks: Rc<RefCell<Hooks>>,
}

// With these two traits the `clone!` macro understands `#[weak]` for our own
// type too. A trait can be implemented afterwards, for foreign or own types.
impl glib::clone::Downgrade for PhotoMap {
    type Weak = PhotoMapWeak;

    fn downgrade(&self) -> Self::Weak {
        // `ObjectExt::downgrade(&x)` instead of `x.downgrade()`: two traits have a
        // method of this name. The full call says which one is meant.
        PhotoMapWeak {
            widget: ObjectExt::downgrade(&self.widget),
            view: ObjectExt::downgrade(&self.view),
            bar: ObjectExt::downgrade(&self.bar),
            layer: ObjectExt::downgrade(&self.layer),
            state: Rc::clone(&self.state),
            lines: Rc::clone(&self.lines),
            hooks: Rc::clone(&self.hooks),
        }
    }
}

impl glib::clone::Upgrade for PhotoMapWeak {
    type Strong = PhotoMap;

    /// `None` once the map has been freed. All parts must still be alive, otherwise
    /// there is nothing left to update.
    fn upgrade(&self) -> Option<PhotoMap> {
        Some(PhotoMap {
            widget: self.widget.upgrade()?,
            view: self.view.upgrade()?,
            bar: self.bar.upgrade()?,
            layer: self.layer.upgrade()?,
            state: Rc::clone(&self.state),
            lines: Rc::clone(&self.lines),
            hooks: Rc::clone(&self.hooks),
        })
    }
}

impl PhotoMap {
    pub fn new() -> Self {
        install_marker_css();

        // SimpleMap = map plus zoom buttons, compass, scale and license notice.
        let widget = shumate::SimpleMap::new();

        // Map source: OpenStreetMap. The registry knows the common sources. `by_id`
        // returns an `Option` (unknown ID -> None), and `set_map_source` takes an
        // `Option<&…>`, hence `.as_ref()`.
        let registry = shumate::MapSourceRegistry::with_defaults();
        widget.set_map_source(registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK).as_ref());

        // The markers live on a layer of their own above the tiles. It needs the
        // viewport, which knows which part of the map is visible.
        let viewport = widget.viewport().expect("SimpleMap has a viewport");
        let layer = shumate::MarkerLayer::new(&viewport);
        widget.add_overlay_layer(&layer);

        // A row of buttons which scrolls sideways; hidden while there is none.
        let bar = gtk::Box::builder()
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&bar)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .visible(false)
            .build();
        let view = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        widget.set_vexpand(true);
        view.append(&widget);
        view.append(&scroller);

        let map = Self {
            widget,
            view,
            bar,
            layer,
            state: Rc::default(),
            lines: Rc::default(),
            hooks: Rc::default(),
        };

        // Merge again on every zoom change. The viewport belongs to the map, hence
        // `#[weak]`: the closure must not keep it alive.
        viewport.connect_zoom_level_notify(clone!(
            #[weak]
            map,
            move |_| map.on_zoom_changed()
        ));

        // A click on the empty map closes the fan. Marker clicks are claimed by the
        // markers' gestures and do not arrive here. We react to the release: dragging
        // the map does not trigger it.
        let click = gtk::GestureClick::new();
        click.connect_released(clone!(
            #[weak]
            map,
            move |_, _, _, _| {
                map.widget.grab_focus();
                map.close_fan();
            }
        ));
        map.widget.add_controller(click);

        // Right click on the empty map: context menu for exactly this point.
        let right_click = gtk::GestureClick::builder().button(3).build();
        // The pointers from before the button was pressed.
        let saved: Rc<RefCell<Option<Cursors>>> = Rc::default();
        right_click.connect_pressed(clone!(
            #[weak]
            map,
            #[strong]
            saved,
            move |_, _, _, _| *saved.borrow_mut() = Some(map.show_arrow())
        ));
        // Also called when the gesture is cancelled, so the arrow never stays.
        right_click.connect_end(clone!(
            #[weak]
            map,
            move |_, _| {
                if let Some(cursors) = saved.borrow_mut().take() {
                    map.restore_cursors(cursors);
                }
            }
        ));
        right_click.connect_released(clone!(
            #[weak]
            map,
            move |_, _, x, y| {
                let Some(viewport) = map.widget.viewport() else {
                    return;
                };
                let coords = viewport.widget_coords_to_location(&map.widget, x, y);
                map.show_context_menu(x, y, Some(coords), Vec::new(), None);
            }
        ));
        map.widget.add_controller(right_click);

        // Escape closes it as well (works when the focus is in the map).
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(clone!(
            #[weak]
            map,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if key == gtk::gdk::Key::Escape {
                    map.close_fan();
                }
                if matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab) {
                    return map.move_to_marker(key == gdk::Key::ISO_Left_Tab);
                }
                // Only if the map itself has the focus, not one of its markers.
                if map.map_is_focused() {
                    return map.map_key(key, state);
                }
                glib::Propagation::Proceed
            }
        ));
        map.widget.add_controller(keys);
        map.widget.set_focusable(true);
        map.widget.add_css_class("photo-map");
        map.widget
            .upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Label(&tr("Map"))]);

        map
    }

    pub fn widget(&self) -> &shumate::SimpleMap {
        &self.widget
    }

    /// The map together with the favorite buttons, for the window layout.
    pub fn view(&self) -> &gtk::Box {
        &self.view
    }

    /// One button per favorite below the map.
    fn fill_bar(&self) {
        while let Some(button) = self.bar.first_child() {
            self.bar.remove(&button);
        }
        let favorites = Rc::clone(&self.state.borrow().favorites);
        for favorite in favorites.iter() {
            self.bar.append(&self.favorite_button(favorite));
        }
        if let Some(scroller) = self.bar.ancestor(gtk::ScrolledWindow::static_type()) {
            scroller.set_visible(!favorites.is_empty());
        }
    }

    /// A click shows the place, photos can be dropped on it, and it has the context
    /// menu of the favorite on the map.
    fn favorite_button(&self, favorite: &Favorite) -> gtk::Button {
        let position = (favorite.lat, favorite.lon);
        let button = gtk::Button::builder()
            .label(favorite.title())
            .tooltip_text(tr("Show on map"))
            .css_classes(["favorite-button"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&tr_f(
            "Favorite {name}",
            &[("name", &favorite.title())],
        ))]);

        let weak = glib::clone::Downgrade::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(map) = glib::clone::Upgrade::upgrade(&weak) {
                map.center_on_place(position);
            }
        });
        self.attach_drop_target(&button, position);

        // The menu opens at the click or, from the keyboard, above the button.
        let weak = glib::clone::Downgrade::downgrade(self);
        let open_menu: Rc<dyn Fn(&gtk::Widget, f32, f32)> = Rc::new(move |button, x, y| {
            let Some(map) = glib::clone::Upgrade::upgrade(&weak) else {
                return;
            };
            if let Some(point) =
                button.compute_point(&map.widget, &gtk::graphene::Point::new(x, y))
            {
                map.show_context_menu(
                    f64::from(point.x()),
                    f64::from(point.y()),
                    Some(position),
                    Vec::new(),
                    None,
                );
            }
        });
        let gesture = gtk::GestureClick::builder().button(3).build();
        gesture.connect_pressed(|gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        });
        let open = Rc::clone(&open_menu);
        gesture.connect_released(move |gesture, _, x, y| {
            if let Some(button) = gesture.widget() {
                open(&button, x as f32, y as f32);
            }
        });
        button.add_controller(gesture);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |keys, key, _, state| {
            if !is_menu_key(key, state) {
                return glib::Propagation::Proceed;
            }
            if let Some(button) = keys.widget() {
                open_menu(&button, button.width() as f32 / 2.0, 0.0);
            }
            glib::Propagation::Stop
        });
        button.add_controller(keys);
        button
    }

    /// Flies to a favorite, close enough to recognize the place.
    fn center_on_place(&self, (lat, lon): (f64, f64)) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        self.close_fan();
        let zoom = viewport.zoom_level().max(15.0);
        map.go_to_full_with_duration(lat, lon, zoom, VIEW_CHANGE_MS);
    }

    /// The widgets that may set a mouse pointer of their own over the map.
    fn cursor_widgets(&self) -> [Option<gtk::Widget>; 3] {
        [
            Some(self.widget.clone().upcast()),
            Some(self.layer.clone().upcast()),
            self.widget.map().map(|map| map.upcast()),
        ]
    }

    /// Shows the arrow over the map and returns the pointers from before.
    fn show_arrow(&self) -> Cursors {
        self.cursor_widgets().map(|widget| {
            let widget = widget?;
            let previous = widget.cursor();
            widget.set_cursor_from_name(Some("default"));
            previous
        })
    }

    /// Puts the pointers back. libshumate sets a hand on the inner map itself, so
    /// simply removing our pointer would lose it.
    fn restore_cursors(&self, cursors: Cursors) {
        for (widget, cursor) in self.cursor_widgets().into_iter().zip(cursors) {
            if let Some(widget) = widget {
                widget.set_cursor(cursor.as_ref());
            }
        }
    }

    /// Are there photos with a position on the map?
    pub fn has_photos(&self) -> bool {
        !self.state.borrow().photos.is_empty()
    }

    /// Start view while there are no photos yet: centered on `(lat, lon)`, zoomed so
    /// that the window is about `span_km` wide.
    pub fn show_start_view(&self, lat: f64, lon: f64, span_km: f64) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        // At startup the window size is often still unknown: use a usual width then.
        let width = if self.widget.width() > 100 {
            self.widget.width()
        } else {
            900
        };
        let zoom = locate::zoom_for_span(lat, f64::from(width), span_km)
            .clamp(2.0, f64::from(viewport.max_zoom_level()));
        // A short flight instead of a jump: `set_zoom_level` + `center_on` sometimes left
        // the tile layer with old, coarsely magnified tiles (empty or blurry map until
        // the mouse wheel was used). During the flight the map reports every step and
        // reloads the tiles.
        map.go_to_full_with_duration(lat, lon, zoom, VIEW_CHANGE_MS);
    }

    /// A photo was activated in a panel: center the map on it, and the group it belongs
    /// to shows it as its thumbnail. Photos without a position have nothing to show.
    pub fn focus_photo(&self, photo: &PhotoObject) {
        let Some((lat, lon)) = photo.photo().gps else {
            return;
        };
        let Some(map) = self.widget.map() else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            state.preferred = Some(photo.clone());
            state.fan = None; // an open fan no longer fits
        }
        self.clear_lines();
        map.go_to(lat, lon);
        self.rebuild_markers(true);
    }

    /// Tells the map how to learn the number of selected target photos.
    pub fn set_target_counter(&self, counter: impl Fn() -> usize + 'static) {
        self.hooks.borrow_mut().target_count = Some(Rc::new(counter));
    }

    /// Called when "Apply coordinates…" is chosen in the context menu, with latitude
    /// and longitude of the chosen place.
    pub fn connect_apply_coordinates(&self, callback: impl Fn(f64, f64) + 'static) {
        self.hooks.borrow_mut().apply = Some(Rc::new(callback));
    }

    /// Called when photos are dropped on a marker with a precise position, with
    /// the photos and that position.
    pub fn connect_drop_photos(&self, callback: impl Fn(Vec<PhotoObject>, f64, f64) + 'static) {
        self.hooks.borrow_mut().drop = Some(Rc::new(callback));
    }

    /// A marker accepts photos dragged from a panel.
    fn attach_drop_target(&self, widget: &impl IsA<gtk::Widget>, (lat, lon): (f64, f64)) {
        let target = gtk::DropTarget::new(gio::ListStore::static_type(), gdk::DragAction::COPY);
        let map = glib::clone::Downgrade::downgrade(self);
        target.connect_drop(move |_, value, _, _| {
            let (Some(map), Ok(list)) = (
                glib::clone::Upgrade::upgrade(&map),
                value.get::<gio::ListStore>(),
            ) else {
                return false;
            };
            let photos: Vec<PhotoObject> = (0..list.n_items())
                .filter_map(|i| list.item(i).and_downcast())
                .collect();
            let drop = map.hooks.borrow().drop.clone();
            let Some(drop) = drop else {
                return false;
            };
            // Once GTK is done with the drag: the confirmation dialog comes up.
            glib::idle_add_local_once(move || drop(photos, lat, lon));
            true
        });
        widget.add_controller(target);
    }

    /// Called for the favorite entries of the context menu.
    pub fn connect_favorite_requests(&self, callback: impl Fn(FavoriteRequest) + 'static) {
        self.hooks.borrow_mut().favorite = Some(Rc::new(callback));
    }

    /// Shows these favorites, without moving the view.
    pub fn set_favorites(&self, favorites: Vec<Favorite>) {
        self.state.borrow_mut().favorites = Rc::new(favorites);
        self.fill_bar();
        self.regroup();
        self.rebuild_markers(true);
    }

    /// Called when "Remove coordinates…" is chosen in the context menu of a marker.
    pub fn connect_remove_coordinates(&self, callback: impl Fn(Vec<PhotoObject>) + 'static) {
        self.hooks.borrow_mut().remove = Some(Rc::new(callback));
    }

    /// Context menu at position (x, y) of the map.
    ///
    /// With `coords` "Apply coordinates…" is offered. `None` for fuzzy markers:
    /// their position is only a mean, so they are no source.
    ///
    /// `group` are the photos at this place. It is empty for an empty map point;
    /// then a red dot shows which point is meant. With more than one photo "Show
    /// group photos…" is offered too.
    ///
    /// `expand` is the label and action of the double click on a fuzzy marker.
    fn show_context_menu(
        &self,
        x: f64,
        y: f64,
        coords: Option<(f64, f64)>,
        group: Vec<PhotoObject>,
        expand: Option<(String, Rc<dyn Fn()>)>,
    ) {
        // Borrow the hooks only briefly and copy the functions (`Rc::clone`) so the
        // RefCell is not locked while foreign code runs.
        let (counter, apply, remove, favorite_hook) = {
            let hooks = self.hooks.borrow();
            (
                hooks.target_count.clone(),
                hooks.apply.clone(),
                hooks.remove.clone(),
                hooks.favorite.clone(),
            )
        };
        // The favorite at this place, if there is one.
        let favorite = coords.and_then(|c| favorites::near(&self.state.borrow().favorites, c));
        let count = counter.map_or(0, |f| f());

        let label_apply_coordinates = if count == 0 {
            tr("Apply coordinates…")
        } else {
            ntr_f(
                "Apply coordinates… ({n} photo)",
                "Apply coordinates… ({n} photos)",
                count as u32,
                &[("n", &count.to_string())],
            )
        };

        let menu = gio::Menu::new();
        // The entry that names the double click always comes first.
        if let Some((label, _)) = &expand {
            menu.append(Some(label), Some("ctx.expand"));
        }
        if coords.is_some() {
            menu.append(Some(&label_apply_coordinates), Some("ctx.apply"));
        }
        if !group.is_empty() {
            menu.append(Some(&tr("View large")), Some("ctx.view"));
        }
        // With more than one photo at the place: view the photos. `append` returns
        // nothing, so there is no `?` here (that only exists for `Result`/`Option`).
        if group.len() > 1 {
            menu.append(Some(&tr("Show group photos…")), Some("ctx.group-view"));
        }
        let mut favorite_entries = Vec::new();
        if favorite_hook.is_some()
            && let Some((lat, lon)) = coords
        {
            let section = gio::Menu::new();
            match favorite {
                Some(index) => {
                    favorite_entries.push((
                        "favorite-edit",
                        tr("Edit favorite…"),
                        FavoriteRequest::Edit(index),
                    ));
                    favorite_entries.push((
                        "favorite-delete",
                        tr("Delete favorite…"),
                        FavoriteRequest::Delete(index),
                    ));
                }
                None => favorite_entries.push((
                    "favorite-create",
                    tr("Create favorite…"),
                    FavoriteRequest::Create(lat, lon),
                )),
            }
            for (name, label, _) in &favorite_entries {
                section.append(Some(label), Some(&format!("ctx.{name}")));
            }
            menu.append_section(None, &section);
        }
        let show_pin = group.is_empty() && favorite.is_none();
        // Only for markers with a precise position, not for fuzzy ones. A section of
        // its own separates the destructive entry.
        // A merged marker (`expand`) has photos from several places, even if a
        // favorite gives it a position.
        let removable = coords.is_some() && !group.is_empty() && expand.is_none();
        if removable {
            let danger = gio::Menu::new();
            danger.append(Some(&remove_label(group.len())), Some("ctx.remove"));
            menu.append_section(None, &danger);
        }

        // Without selected photos there is nothing to apply: the entry stays
        // greyed out.
        let action = gio::SimpleAction::new("apply", None);
        action.set_enabled(count > 0);
        action.connect_activate(move |_, _| {
            if let (Some(apply), Some(coords)) = (&apply, coords) {
                apply(coords.0, coords.1);
            }
        });
        let remove_action = gio::SimpleAction::new("remove", None);
        let targets = group.clone();
        remove_action.connect_activate(move |_, _| {
            if let Some(remove) = &remove {
                remove(targets.clone());
            }
        });
        // The large view starts with the photo the marker shows and pages through the
        // photos of this place.
        let large_action = gio::SimpleAction::new("view", None);
        let photos = group.clone();
        let preferred = self.state.borrow().preferred.clone();
        large_action.connect_activate(move |_, _| {
            let first = preferred
                .as_ref()
                .filter(|p| photos.contains(p))
                .or_else(|| photos.first());
            if let Some(first) = first {
                photo_viewer::show(first, &photo_viewer::list_of(&photos));
            }
        });
        let view_action = gio::SimpleAction::new("group-view", None);
        let parent = ObjectExt::downgrade(&self.widget); // weak: the menu hangs on the map
        view_action.connect_activate(move |_, _| {
            if let Some(parent) = parent.upgrade() {
                group_dialog::show(&parent, &group);
            }
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&action);
        actions.add_action(&view_action);
        actions.add_action(&large_action);
        actions.add_action(&remove_action);
        for (name, _, request) in favorite_entries {
            let action = gio::SimpleAction::new(name, None);
            let hook = favorite_hook.clone();
            action.connect_activate(move |_, _| {
                if let Some(hook) = &hook {
                    hook(request);
                }
            });
            actions.add_action(&action);
        }
        if let Some((_, expand)) = expand {
            let expand_action = gio::SimpleAction::new("expand", None);
            expand_action.connect_activate(move |_, _| expand());
            actions.add_action(&expand_action);
        }

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group("ctx", Some(&actions));
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.set_parent(&self.widget);
        // A popover attached with `set_parent` has to be unparented again. Only after it
        // closed and not in the middle of it, otherwise the action gets lost.
        let pin = coords.filter(|_| show_pin).map(|coords| {
            let pin = shumate::Marker::new();
            pin.set_location(coords.0, coords.1);
            pin.set_hotspot(9.0, 9.0); // center of the 18 px dot
            let dot = gtk::Box::builder()
                .width_request(18)
                .height_request(18)
                .build();
            dot.add_css_class("photo-marker-pin");
            pin.set_child(Some(&dot));
            self.layer.add_marker(&pin);
            pin
        });
        let layer = self.layer.clone();
        popover.connect_closed(move |popover| {
            if let Some(pin) = &pin {
                layer.remove_marker(pin);
            }
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    /// Right click on a marker: context menu, see `show_context_menu`.
    fn attach_context_menu(
        &self,
        widget: &gtk::Box,
        coords: Option<(f64, f64)>,
        group: Vec<PhotoObject>,
        expand: Option<(String, Rc<dyn Fn()>)>,
    ) {
        self.attach_marker_keys(widget, coords, group.clone(), expand.clone());
        // Merged groups have no precise position, so nothing can be dropped there.
        if let Some(coords) = coords {
            self.attach_drop_target(widget, coords);
        }
        let gesture = gtk::GestureClick::builder().button(3).build();
        let map = self.clone();
        gesture.connect_pressed(|gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        });
        gesture.connect_released(clone!(
            #[weak]
            map,
            move |gesture, _, x, y| {
                let Some(marker) = gesture.widget() else {
                    return;
                };
                // Convert the click position from the marker into map coordinates.
                let Some(point) = marker
                    .compute_point(&map.widget, &gtk::graphene::Point::new(x as f32, y as f32))
                else {
                    return;
                };
                map.show_context_menu(
                    f64::from(point.x()),
                    f64::from(point.y()),
                    coords,
                    group.clone(),
                    expand.clone(),
                );
            }
        ));
        widget.add_controller(gesture);
    }

    /// A marker is reached with `Tab`. `Enter` does what a double click does, or
    /// opens the context menu where there is no double click; `Menu` and
    /// `Shift+F10` always open the menu.
    fn attach_marker_keys(
        &self,
        widget: &gtk::Box,
        coords: Option<(f64, f64)>,
        group: Vec<PhotoObject>,
        expand: Option<(String, Rc<dyn Fn()>)>,
    ) {
        widget.add_css_class("photo-marker");
        widget.set_focusable(true);

        let keys = gtk::EventControllerKey::new();
        let map = glib::clone::Downgrade::downgrade(self);
        keys.connect_key_pressed(move |keys, key, _, state| {
            let enter = matches!(
                key,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space
            );
            if !enter && !is_menu_key(key, state) {
                return glib::Propagation::Proceed;
            }
            let (Some(map), Some(marker)) =
                (glib::clone::Upgrade::upgrade(&map), keys.widget())
            else {
                return glib::Propagation::Proceed;
            };
            if let Some((_, expand)) = expand.as_ref().filter(|_| enter) {
                // Later: the action removes the very marker that has the focus.
                let expand = Rc::clone(expand);
                glib::idle_add_local_once(move || {
                    expand();
                    map.widget.grab_focus();
                });
            } else if let Some(bounds) = marker.compute_bounds(&map.widget) {
                map.show_context_menu(
                    f64::from(bounds.center().x()),
                    f64::from(bounds.center().y()),
                    coords,
                    group.clone(),
                    expand.clone(),
                );
            }
            glib::Propagation::Stop
        });
        widget.add_controller(keys);
    }

    /// The widget that has the keyboard focus in the window of the map.
    fn focused(&self) -> Option<gtk::Widget> {
        self.widget.root().and_then(|root| root.focus())
    }

    /// Is it the map itself? The inner map can take the focus as well.
    fn map_is_focused(&self) -> bool {
        let focused = self.focused();
        focused.as_ref() == Some(self.widget.upcast_ref())
            || focused == self.widget.map().map(|map| map.upcast())
    }

    /// The markers that can be seen, in the order of the layer.
    fn marker_widgets(&self) -> Vec<gtk::Widget> {
        let mut result = Vec::new();
        let mut marker = self.layer.first_child();
        while let Some(current) = marker {
            if current.is_child_visible()
                && let Some(widget) = current.first_child()
                && widget.has_css_class("photo-marker")
            {
                result.push(widget);
            }
            marker = current.next_sibling();
        }
        result
    }

    /// `Tab` from the map goes through the markers. GTK does not do that by itself:
    /// it does not look inside a widget that can take the focus. After the last
    /// marker the focus moves on as usual.
    fn move_to_marker(&self, backwards: bool) -> glib::Propagation {
        let markers = self.marker_widgets();
        let focused = self.focused();
        let current = markers.iter().position(|m| Some(m) == focused.as_ref());
        let target = match (current, backwards) {
            (None, false) if self.map_is_focused() => markers.first().cloned(),
            (Some(i), false) => markers.get(i + 1).cloned(),
            (Some(0), true) => Some(self.widget.clone().upcast()),
            (Some(i), true) => markers.get(i - 1).cloned(),
            _ => None,
        };
        match target {
            Some(widget) => {
                widget.grab_focus();
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    }

    /// The map with the keyboard: arrows move it, `+` and `-` zoom, `Menu` or
    /// `Shift+F10` opens the menu for the middle of the view.
    fn map_key(&self, key: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        let (dx, dy, dz) = match key {
            gdk::Key::Left => (-PAN_STEP, 0.0, 0.0),
            gdk::Key::Right => (PAN_STEP, 0.0, 0.0),
            gdk::Key::Up => (0.0, -PAN_STEP, 0.0),
            gdk::Key::Down => (0.0, PAN_STEP, 0.0),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => (0.0, 0.0, 1.0),
            gdk::Key::minus | gdk::Key::KP_Subtract => (0.0, 0.0, -1.0),
            _ if is_menu_key(key, state) => {
                self.show_menu_in_the_middle();
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return glib::Propagation::Proceed;
        };
        if dz != 0.0 {
            map.go_to_full_with_duration(
                viewport.latitude(),
                viewport.longitude(),
                viewport.zoom_level() + dz,
                KEY_ZOOM_MS,
            );
        } else {
            let (lat, lon) = viewport.widget_coords_to_location(
                &self.widget,
                f64::from(self.widget.width()) / 2.0 + dx,
                f64::from(self.widget.height()) / 2.0 + dy,
            );
            map.center_on(lat, lon);
        }
        glib::Propagation::Stop
    }

    /// The context menu for the middle of the view; the red dot shows the place.
    fn show_menu_in_the_middle(&self) {
        let Some(viewport) = self.widget.viewport() else {
            return;
        };
        let (x, y) = (
            f64::from(self.widget.width()) / 2.0,
            f64::from(self.widget.height()) / 2.0,
        );
        let coords = viewport.widget_coords_to_location(&self.widget, x, y);
        self.show_context_menu(x, y, Some(coords), Vec::new(), None);
    }

    /// "Enter coordinates…": the way to a place without pointing at it.
    pub fn enter_coordinates(&self) {
        let (counter, apply) = {
            let hooks = self.hooks.borrow();
            (hooks.target_count.clone(), hooks.apply.clone())
        };
        let show = glib::clone::Downgrade::downgrade(self);
        coordinates::ask(
            &self.widget,
            counter.map_or(0, |count| count()),
            move |lat, lon| {
                if let Some(map) = glib::clone::Upgrade::upgrade(&show) {
                    map.show_location(lat, lon);
                }
            },
            move |lat, lon| {
                if let Some(apply) = &apply {
                    apply(lat, lon);
                }
            },
        );
    }

    /// Flies to the place and opens the menu there.
    fn show_location(&self, lat: f64, lon: f64) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        self.close_fan();
        let zoom = viewport.zoom_level().max(15.0);
        map.go_to_full_with_duration(lat, lon, zoom, VIEW_CHANGE_MS);
        let weak = glib::clone::Downgrade::downgrade(self);
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(u64::from(VIEW_CHANGE_MS) + 100),
            move || {
                if let Some(map) = glib::clone::Upgrade::upgrade(&weak) {
                    map.widget.grab_focus();
                    map.show_menu_in_the_middle();
                }
            },
        );
    }

    /// Takes the photos with GPS from the model, groups them into 10 m cells and
    /// shows the matching part of the map.
    pub fn show_photos(&self, photos: &gio::ListModel) {
        self.update_photos(photos, true);
    }

    /// Like `show_photos`, but without moving the view. For changes to single photos
    /// (e.g. newly set coordinates).
    pub fn refresh_photos(&self, photos: &gio::ListModel) {
        self.update_photos(photos, false);
    }

    fn update_photos(&self, photos: &gio::ListModel, fit: bool) {
        let mut points: Vec<(f64, f64)> = Vec::new();
        let mut gps_photos: Vec<PhotoObject> = Vec::new();

        // Why not `photos.iter::<PhotoObject>()`? It asserts that the DECLARED item type
        // of the model is PhotoObject. A FlattenListModel only declares "GObject", so it
        // panics although it really only contains PhotoObjects. So we go through it by
        // index and cast each item (`None` = wrong type).
        for index in 0..photos.n_items() {
            let Some(photo_object) = photos.item(index).and_downcast::<PhotoObject>() else {
                continue;
            };

            // Skip photos without GPS (`let … else { continue }`).
            let Some(position) = photo_object.photo().gps else {
                continue;
            };

            // Two lists with the same index: `points[i]` is the position of `gps_photos[i]`.
            // The grouping only knows positions and returns indices, through which we get
            // back to the photos.
            points.push(position);
            gps_photos.push(photo_object); // `photo_object` is moved
        }

        {
            let mut state = self.state.borrow_mut();
            state.photos = Rc::new(gps_photos.into_iter().zip(points.iter().copied()).collect());
            state.preferred = None;
        }
        self.regroup();

        if fit {
            self.fit_to(&points); // photos only: favorites do not widen the view
        }
        self.rebuild_markers(false);
    }

    /// Step 1: fixed cells of 10 m from the favorites and photos of the state. Does
    /// not depend on the zoom and is therefore not computed on every zoom step.
    fn regroup(&self) {
        let (favorites, photos) = {
            let state = self.state.borrow();
            (Rc::clone(&state.favorites), Rc::clone(&state.photos))
        };
        // Favorites come first: the grouping makes the first point of a cell its
        // leader, so photos gather around them.
        let points: Vec<(f64, f64)> = favorites
            .iter()
            .map(|f| (f.lat, f.lon))
            .chain(photos.iter().map(|&(_, position)| position))
            .collect();
        let cells: Vec<CellGroup> = grouping::group_by_distance(&points, GROUP_RADIUS_M)
            .into_iter()
            .map(|group| {
                let favorite = group.members.iter().find_map(|&i| favorites.get(i));
                let (lat, lon) = favorite.map_or((group.lat, group.lon), |f| (f.lat, f.lon));
                CellGroup {
                    lat,
                    lon,
                    favorite: favorite.cloned(),
                    // `clone()` on a GObject only copies the reference count.
                    photos: group
                        .members
                        .iter()
                        .filter_map(|&i| i.checked_sub(favorites.len()))
                        .map(|i| photos[i].0.clone())
                        .collect(),
                }
            })
            .collect();

        self.clear_lines();
        let mut state = self.state.borrow_mut();
        state.cells = Rc::new(cells);
        state.fan = None;
        state.shown = None; // forces `rebuild_markers` to really rebuild
    }

    /// Step 2: merges cells whose markers would overlap at the current zoom level and
    /// rebuilds the markers. With `force` even if the partition did not change.
    fn rebuild_markers(&self, force: bool) {
        let Some(viewport) = self.widget.viewport() else {
            return;
        };
        // While a fan is open the map stays the way the fan built it.
        if self.state.borrow().fan.is_some() {
            return;
        }
        let zoom = viewport.zoom_level();

        // Borrow the state only briefly: `Rc::clone` only copies the counter, afterwards
        // the `RefCell` is free again.
        let cells = Rc::clone(&self.state.borrow().cells);

        // Where are the cells on screen at this zoom level?
        let pixels: Vec<(f64, f64)> = cells
            .iter()
            .map(|cell| grouping::web_mercator_px(cell.lat, cell.lon, zoom))
            .collect();
        let clusters = grouping::cluster_planar(&pixels, MERGE_RADIUS_PX);

        {
            let mut state = self.state.borrow_mut();
            if !force && state.shown.as_ref() == Some(&clusters) {
                return; // Same partition as before: nothing to do.
            }
            state.shown = Some(clusters.clone());
        } // `state` is released here, before we touch widgets

        self.layer.remove_all();
        for cluster in &clusters {
            self.add_cluster_marker(&cells, cluster);
        }
    }

    /// A marker for a cluster: one cell -> exact marker, several -> fuzzy marker that
    /// can be split with a double click.
    fn add_cluster_marker(&self, cells: &[CellGroup], cluster: &[usize]) {
        let members: Vec<&CellGroup> = cluster.iter().map(|&i| &cells[i]).collect();
        let preferred = self.state.borrow().preferred.clone();
        let photos = preferred_first(
            members.iter().flat_map(|c| c.photos.iter()).collect(),
            preferred.as_ref(),
        );
        let panels = panels_of(&photos);
        let favorites: Vec<&Favorite> = members.iter().filter_map(|c| c.favorite.as_ref()).collect();
        let title = marker_title(&favorites, &photos);

        // The thumbnail is the first photo that can be loaded. It arrives in the
        // background (`fill_picture`), the marker is there right away.
        let marker = shumate::Marker::new();
        marker.set_tooltip_text(Some(&title));

        // Slice pattern: if it matches "exactly one element", it is a single cell.
        if let [cell] = members.as_slice() {
            marker.set_location(cell.lat, cell.lon);
            // Hotspot = the pixel of the marker that lies on the coordinate. Without it the
            // widget is centered. We want the tip at the far top left: (0, 0).
            marker.set_hotspot(0.0, 0.0);
            let (widget, picture) =
                group_widget_with_picture(None, photos.len(), MarkerKind::Exact, panels);
            fill_picture(&picture, &photos);
            add_favorite_emoji(&picture, &favorites, photos.is_empty());
            widget.update_property(&[gtk::accessible::Property::Label(&spoken_name(
                &favorites, &photos,
            ))]);
            self.attach_context_menu(
                &widget,
                Some((cell.lat, cell.lon)),
                cell.photos.clone(),
                None,
            );
            marker.set_child(Some(&widget));
        } else {
            // Center, weighted by the number of photos per cell.
            let total = photos.len() as f64;
            let weighted = |value: fn(&CellGroup) -> f64| {
                members
                    .iter()
                    .map(|c| value(c) * c.photos.len() as f64)
                    .sum::<f64>()
                    / total
            };
            // A single favorite leads: the marker sits on it and has its position.
            // With two of them neither is more right than the other.
            let leader = match favorites.as_slice() {
                [favorite] => Some((favorite.lat, favorite.lon)),
                _ => None,
            };
            let center = leader.unwrap_or_else(|| {
                if photos.is_empty() {
                    (members[0].lat, members[0].lon)
                } else {
                    (weighted(|c| c.lat), weighted(|c| c.lon))
                }
            });

            marker.set_location(center.0, center.1);
            // Same anchor as the exact marker: the top left corner of the widget.
            marker.set_hotspot(0.0, 0.0);

            let kind = if self.fan_blocked(members.len(), center.0) {
                MarkerKind::MergedNeedsZoom
            } else {
                MarkerKind::Merged
            };
            let (widget, picture) = group_widget_with_picture(None, photos.len(), kind, panels);
            fill_picture(&picture, &photos);
            add_favorite_emoji(&picture, &favorites, photos.is_empty());
            if kind == MarkerKind::MergedNeedsZoom {
                // Mouse pointer as a magnifier.
                widget.set_cursor_from_name(Some("zoom-in"));
            }
            let positions: Vec<(f64, f64)> = members.iter().map(|c| (c.lat, c.lon)).collect();
            // The same action for double click and menu entry.
            let expand: Rc<dyn Fn()> = {
                let map = glib::clone::Downgrade::downgrade(self);
                let cluster = cluster.to_vec();
                Rc::new(move || {
                    let Some(map) = glib::clone::Upgrade::upgrade(&map) else {
                        return;
                    };
                    if map.fan_blocked(positions.len(), center.0) {
                        map.zoom_to_separate(&positions, center);
                    } else {
                        map.open_fan(cluster.clone());
                    }
                })
            };
            let label = if kind == MarkerKind::MergedNeedsZoom {
                tr("Zoom in (double click)")
            } else {
                tr("Fan out (double click)")
            };
            widget.update_property(&[gtk::accessible::Property::Label(&spoken_name(
                &favorites, &photos,
            ))]);
            let group = photos.iter().map(|&photo| photo.clone()).collect();
            self.attach_context_menu(&widget, leader, group, Some((label, Rc::clone(&expand))));
            on_double_click(&widget, expand);
            marker.set_child(Some(&widget));
        }

        self.layer.add_marker(&marker);
    }

    /// The zoom level changed: an open fan no longer fits (its pixel distances are
    /// only right for the old level) and is closed.
    fn on_zoom_changed(&self) {
        let was_open = self.state.borrow_mut().fan.take().is_some();
        if was_open {
            self.clear_lines();
        }
        self.rebuild_markers(was_open);
    }

    fn clear_lines(&self) {
        for line in self.lines.borrow_mut().drain(..) {
            self.widget.remove_overlay_layer(&line);
        }
    }

    fn close_fan(&self) {
        if self.state.borrow_mut().fan.take().is_some() {
            self.clear_lines();
            self.rebuild_markers(true);
        }
    }

    /// Fans out the cells of a fuzzy marker on a circle around its center. All other
    /// markers disappear. Every cell is an exact marker with a line to its real
    /// coordinate (where a blue dot sits).
    fn open_fan(&self, cluster: Vec<usize>) {
        let Some(viewport) = self.widget.viewport() else {
            return;
        };
        let zoom = viewport.zoom_level();
        let (cells, preferred) = {
            let state = self.state.borrow();
            (Rc::clone(&state.cells), state.preferred.clone())
        };
        self.clear_lines();
        self.state.borrow_mut().fan = Some(cluster.clone());

        let members: Vec<&CellGroup> = cluster.iter().map(|&i| &cells[i]).collect();
        let pixels: Vec<(f64, f64)> = members
            .iter()
            .map(|c| grouping::web_mercator_px(c.lat, c.lon, zoom))
            .collect();

        // Center of the fan: the centroid of the real positions.
        let n = pixels.len() as f64;
        let hub = (
            pixels.iter().map(|p| p.0).sum::<f64>() / n,
            pixels.iter().map(|p| p.1).sum::<f64>() / n,
        );

        // Slots on the circle (offsets from the center). Every cell gets the slot in its
        // direction so the lines do not cross.
        let slots = grouping::fan_layout(members.len(), FAN_SPACING_PX);
        let directions: Vec<(f64, f64)> =
            pixels.iter().map(|p| (p.0 - hub.0, p.1 - hub.1)).collect();
        let assigned = grouping::assign_to_slots(&directions, &slots);

        self.layer.remove_all();
        let half = f64::from(MARKER_WIDTH) / 2.0;

        // The lines first: they belong BELOW the markers, so their layers sit behind the
        // marker layer. They end in the middle of the thumbnail.
        let mut centers = Vec::new();
        for (cell, &slot) in members.iter().zip(&assigned) {
            let center_px = (hub.0 + slots[slot].0, hub.1 + slots[slot].1);
            let (lat, lon) = grouping::web_mercator_inverse(center_px.0, center_px.1, zoom);
            centers.push((lat, lon));

            let line = shumate::PathLayer::new(&viewport);
            line.set_stroke_width(2.0);
            line.set_stroke_color(Some(&gdk::RGBA::new(0.21, 0.52, 0.89, 0.9)));
            line.add_node(&shumate::Coordinate::new_full(lat, lon));
            line.add_node(&shumate::Coordinate::new_full(cell.lat, cell.lon));
            self.widget.insert_overlay_layer_behind(&line, &self.layer);
            self.lines.borrow_mut().push(line);
        }

        // Then the thumbnails, with the hotspot in their center.
        for (cell, &(lat, lon)) in members.iter().zip(&centers) {
            let photos = preferred_first(cell.photos.iter().collect(), preferred.as_ref());
            let marker = shumate::Marker::new();
            let favorites: Vec<&Favorite> = cell.favorite.iter().collect();
            marker.set_tooltip_text(Some(&marker_title(&favorites, &photos)));
            marker.set_location(lat, lon);
            marker.set_hotspot(half, half);
            let (widget, picture) = group_widget_with_picture(
                None,
                photos.len(),
                MarkerKind::Fanned,
                panels_of(&photos),
            );
            fill_picture(&picture, &photos);
            add_favorite_emoji(&picture, &favorites, photos.is_empty());
            // Swallow clicks so the map below does not close the fan.
            let swallow = gtk::GestureClick::new();
            swallow.connect_pressed(|gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            });
            widget.add_controller(swallow);
            widget.update_property(&[gtk::accessible::Property::Label(&spoken_name(
                &favorites, &photos,
            ))]);
            // The real coordinate of the cell, not the slot in the fan.
            self.attach_context_menu(
                &widget,
                Some((cell.lat, cell.lon)),
                cell.photos.clone(),
                None,
            );
            marker.set_child(Some(&widget));
            self.layer.add_marker(&marker);
        }

        // Finally the dots on the real coordinates, so no thumbnail covers them.
        for cell in &members {
            let dot = shumate::Marker::new();
            dot.set_location(cell.lat, cell.lon);
            dot.set_hotspot(6.0, 6.0);
            let dot_widget = gtk::Box::builder()
                .width_request(12)
                .height_request(12)
                .build();
            dot_widget.add_css_class("photo-marker-dot");
            dot.set_child(Some(&dot_widget));
            self.layer.add_marker(&dot);
        }

        self.widget.grab_focus();
    }

    /// Is fanning out blocked? At large scales with too many subgroups.
    fn fan_blocked(&self, cell_count: usize, lat: f64) -> bool {
        cell_count > FAN_MAX_CELLS && self.meters_per_pixel(lat) >= FAN_LIMIT_FROM_M_PER_PX
    }

    /// How many meters one screen pixel shows at latitude `lat`.
    fn meters_per_pixel(&self, lat: f64) -> f64 {
        let zoom = self.widget.viewport().map_or(0.0, |v| v.zoom_level());
        // Earth circumference / (256 px * 2^zoom), compressed east-west by cos(lat).
        40_075_016.686 * lat.to_radians().cos() / (256.0 * 2f64.powf(zoom))
    }

    /// The next whole zoom level at which the positions no longer overlap. `None` if
    /// that does not work even at the highest level.
    fn separation_zoom(&self, positions: &[(f64, f64)]) -> Option<f64> {
        let viewport = self.widget.viewport()?;
        let max = f64::from(viewport.max_zoom_level());
        let mut zoom = viewport.zoom_level().floor() + 1.0;
        while zoom <= max {
            let pixels: Vec<_> = positions
                .iter()
                .map(|&(lat, lon)| grouping::web_mercator_px(lat, lon, zoom))
                .collect();
            if grouping::cluster_planar(&pixels, MERGE_RADIUS_PX).len() == positions.len() {
                return Some(zoom);
            }
            zoom += 1.0;
        }
        None
    }

    /// Zooms in until the positions separate, otherwise up to the highest level.
    fn zoom_to_separate(&self, positions: &[(f64, f64)], center: (f64, f64)) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };
        let target = self
            .separation_zoom(positions)
            .unwrap_or_else(|| f64::from(viewport.max_zoom_level()));
        map.go_to_full(center.0, center.1, target);
    }

    /// Shows the part of the map in which all points including their markers are
    /// visible, as large as possible.
    fn fit_to(&self, points: &[(f64, f64)]) {
        let (Some(viewport), Some(map)) = (self.widget.viewport(), self.widget.map()) else {
            return;
        };

        // Actual size of the map. If it is not known yet (window not drawn), assume a
        // usual size.
        let width = if self.widget.width() > 100 {
            self.widget.width()
        } else {
            800
        };
        let height = if self.widget.height() > 100 {
            self.widget.height()
        } else {
            600
        };

        let spec = grouping::FitSpec {
            width: f64::from(width),
            height: f64::from(height),
            margin: FIT_MARGIN_PX,
            extra_right: f64::from(EXACT_WIDTH),
            extra_below: f64::from(MARKER_WIDTH),
            min_zoom: 2.0,
            // A single place: not up to the highest level, a house and a few streets around
            // it are enough.
            max_zoom: f64::from(viewport.max_zoom_level()).min(16.0),
        };

        let Some(view) = grouping::fit_view(points, &spec) else {
            return;
        };
        map.go_to_full_with_duration(view.lat, view.lon, view.zoom, VIEW_CHANGE_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An artificial image, deliberately large and not square.
    fn big_texture() -> gdk::MemoryTexture {
        let mut pixels = Vec::with_capacity(256 * 170 * 4);
        for y in 0..170u32 {
            for x in 0..256u32 {
                // A color gradient, so there is something to see in the preview.
                pixels.extend_from_slice(&[(x as u8), 120, (y as u8).saturating_mul(2), 255]);
            }
        }
        let bytes = glib::Bytes::from_owned(pixels);
        gdk::MemoryTexture::new(256, 170, gdk::MemoryFormat::R8g8b8a8, &bytes, 256 * 4)
    }

    fn measure(widget: &gtk::Box) -> (i32, i32) {
        // `measure` returns (minimum, natural, …).
        let (_, width, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
        let (_, height, _, _) = widget.measure(gtk::Orientation::Vertical, -1);
        (width, height)
    }

    /// The marker layer asks for the NATURAL size of the widget. A `Picture` reports
    /// the size of its image. Without countermeasures the marker would be as large as
    /// the thumbnail and not as large as `MARKER_PX`.
    ///
    /// GTK needs a display: `xvfb-run -a cargo test`.
    fn marker_size_does_not_depend_on_thumbnail_size() {
        // The padding of the frame comes from the CSS. Without it the marker would be
        // smaller than in the app.
        install_marker_css();

        let texture = big_texture();

        let exact = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Exact);
        assert_eq!(measure(&exact), (EXACT_WIDTH, MARKER_WIDTH));

        // Fuzzy markers have no tip but exactly the same size: only then does the frame
        // sit at the same place with the same hotspot.
        let merged = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Merged);
        assert_eq!(measure(&merged), (EXACT_WIDTH, MARKER_WIDTH));
        let hint = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::MergedNeedsZoom);
        assert_eq!(measure(&hint), (EXACT_WIDTH, MARKER_WIDTH));

        // In the fan: only the frame, hotspot in the center.
        let fanned = group_widget(Some(texture.upcast_ref()), 3, MarkerKind::Fanned);
        assert_eq!(measure(&fanned), (MARKER_WIDTH, MARKER_WIDTH));
    }

    /// GTK can only be started in ONE thread, and every test runs in its own thread.
    /// All tests that need GTK are therefore run one after another inside this single
    /// test.
    #[test]
    fn gtk_marker_tests() {
        gtk::init().expect("GTK needs a display (xvfb-run -a cargo test)");
        marker_size_does_not_depend_on_thumbnail_size();
        marker_frames_carry_the_panel_class();
        right_click_keeps_the_hand_pointer();
        crate::photo_panel::check_menu_targets();
        crate::photo_viewer::check_viewer();
        crate::folder_tree::check_reveal();
        keyboard_reaches_map_markers_and_dialogs();
        panel_color_is_the_visible_color();
        favorites_lead_their_group();
    }

    /// Without a mouse: the map takes the focus and moves with the arrows, `Tab`
    /// reaches the markers, and the new dialogs open.
    fn keyboard_reaches_map_markers_and_dialogs() {
        let map = PhotoMap::new();
        let window = adw::Window::builder()
            .default_width(800)
            .default_height(600)
            .content(map.view())
            .build();
        window.present();
        let spin = || {
            let context = glib::MainContext::default();
            for _ in 0..150 {
                context.iteration(false);
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
        };
        spin();

        let store = gio::ListStore::new::<PhotoObject>();
        store.append(&photo_at(0, 52.0, 9.0, "a.jpg"));
        store.append(&photo_at(1, 48.0, 11.0, "b.jpg"));
        map.show_photos(store.upcast_ref());
        spin();
        spin();

        assert!(map.widget.grab_focus());
        let viewport = map.widget.viewport().unwrap();
        let before = viewport.longitude();
        assert_eq!(
            map.map_key(gdk::Key::Right, gdk::ModifierType::empty()),
            glib::Propagation::Stop
        );
        assert!(viewport.longitude() > before);

        // `Tab` goes from the map through both markers, `Shift+Tab` back.
        let is_marker = || {
            map.focused()
                .is_some_and(|w| w.has_css_class("photo-marker"))
        };
        assert_eq!(map.move_to_marker(false), glib::Propagation::Stop);
        assert!(is_marker());
        let first = map.focused();
        assert_eq!(map.move_to_marker(false), glib::Propagation::Stop);
        assert!(is_marker() && map.focused() != first);
        // After the last one GTK takes over again.
        assert_eq!(map.move_to_marker(false), glib::Propagation::Proceed);
        assert_eq!(map.move_to_marker(true), glib::Propagation::Stop);
        assert_eq!(map.focused(), first);
        assert_eq!(map.move_to_marker(true), glib::Propagation::Stop);
        assert!(map.map_is_focused());

        crate::help::show(&window);
        crate::coordinates::ask(&window, 1, |_, _| {}, |_, _| {});
        map.show_menu_in_the_middle();
        spin();
        window.destroy();

        // A panel with photos: the cells get their spoken names.
        let dir = std::env::temp_dir().join(format!("geotagging-a11y-{}", std::process::id()));
        let settings = crate::settings::Settings::load_from(dir.join("settings.ini"));
        let panel = crate::photo_panel::photo_panel(0, &settings);
        panel.store.append(&photo_at(0, 52.0, 9.0, "a.jpg"));
        let window = adw::Window::builder()
            .default_width(400)
            .default_height(400)
            .content(&panel.widget)
            .build();
        window.present();
        spin();
        window.destroy();
    }

    /// The arrow is only borrowed: afterwards libshumate's hand is back.
    fn right_click_keeps_the_hand_pointer() {
        let map = PhotoMap::new();
        let inner = map.widget.map().expect("SimpleMap has a map");
        let name = || inner.cursor().and_then(|cursor| cursor.name());
        let before = name();

        let saved = map.show_arrow();
        assert_eq!(name().as_deref(), Some("default"));
        map.restore_cursors(saved);
        assert_eq!(name(), before);
    }

    /// All widgets below `widget` that carry the CSS class.
    fn count_with_class(widget: &gtk::Widget, class: &str) -> usize {
        let own = usize::from(widget.has_css_class(class));
        let mut below = 0;
        let mut child = widget.first_child();
        while let Some(current) = child {
            below += count_with_class(&current, class);
            child = current.next_sibling();
        }
        own + below
    }

    fn photo_at(panel: usize, lat: f64, lon: f64, name: &str) -> PhotoObject {
        let object = PhotoObject::new(crate::photo::Photo {
            path: PathBuf::from(name),
            taken: None,
            gps: Some((lat, lon)),
            size: None,
        });
        object.set_panel(panel);
        object
    }

    /// The panel color must make it all the way to the marker frame: photo -> panel
    /// -> class on the frame. Mixed groups carry both.
    fn marker_frames_carry_the_panel_class() {
        let map = PhotoMap::new();

        let store = gio::ListStore::new::<PhotoObject>();
        // Two places far apart: one only from panel 0, one only from panel 1.
        store.append(&photo_at(0, 52.0, 9.0, "a.jpg"));
        store.append(&photo_at(1, 48.0, 11.0, "b.jpg"));
        map.show_photos(store.upcast_ref());
        // The map flight needs a running event loop. In the test we set the zoom
        // ourselves so that the two places do not merge.
        map.widget.viewport().unwrap().set_zoom_level(10.0);
        let layer: gtk::Widget = map.layer.clone().upcast();
        assert_eq!(count_with_class(&layer, "photo-marker-frame"), 2);
        assert_eq!(count_with_class(&layer, "panel-0"), 2); // frame + tip
        assert_eq!(count_with_class(&layer, "panel-1"), 2);

        // One place with photos from BOTH panels: both colors.
        let mixed = gio::ListStore::new::<PhotoObject>();
        mixed.append(&photo_at(0, 52.0, 9.0, "c.jpg"));
        mixed.append(&photo_at(1, 52.0, 9.0, "d.jpg"));
        map.show_photos(mixed.upcast_ref());
        assert_eq!(count_with_class(&layer, "photo-marker-frame"), 1);
        assert_eq!(count_with_class(&layer, "panel-0"), 2);
        assert_eq!(count_with_class(&layer, "panel-1"), 2);
    }

    /// Not a real test but a preview image of the markers, to check the look without
    /// starting the app:
    /// `PREVIEW_PNG=/tmp/marker.png xvfb-run -a cargo test render_marker_preview -- --ignored`
    /// The CSS class alone is not enough, the color has to win against the white
    /// default of the marker CSS. Settings are loaded first, as in the app.
    fn panel_color_is_the_visible_color() {
        let settings = crate::settings::Settings::load_from(
            std::env::temp_dir().join("geotagging-color-test.ini"),
        );
        install_marker_css();
        let tip = gtk::DrawingArea::new();
        tip.add_css_class("photo-marker-tip");
        tip.add_css_class("panel-0");
        assert_eq!(tip.color(), settings.panel_color(0));
    }

    /// A favorite leads its cell: photos close to it gather on its position, and
    /// without photos it is a marker of its own. It never counts as a photo.
    fn favorites_lead_their_group() {
        let map = PhotoMap::new();
        map.set_favorites(vec![Favorite {
            emoji: "🏠".into(),
            name: "Home".into(),
            lat: 52.0,
            lon: 9.0,
        }]);
        assert!(!map.has_photos());
        assert_eq!(map.state.borrow().cells.len(), 1);
        // One button below the map, named like the favorite.
        let button = map.bar.first_child().and_downcast::<gtk::Button>();
        assert_eq!(button.and_then(|b| b.label()).as_deref(), Some("🏠 Home"));
        let scroller = map.bar.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
        assert!(scroller.get_visible());

        // About 6 m from the favorite, and one far away.
        let store = gio::ListStore::new::<PhotoObject>();
        store.append(&photo_at(0, 52.00005, 9.0, "near.jpg"));
        store.append(&photo_at(0, 48.0, 11.0, "far.jpg"));
        map.show_photos(store.upcast_ref());
        let cells = Rc::clone(&map.state.borrow().cells);
        assert_eq!(cells.len(), 2);
        assert_eq!((cells[0].lat, cells[0].lon), (52.0, 9.0));
        assert!(cells[0].favorite.is_some());
        assert_eq!(cells[0].photos.len(), 1);
        assert!(cells[1].favorite.is_none());

        // Deleting it leaves the photos where they are.
        map.set_favorites(Vec::new());
        assert!(map.bar.first_child().is_none() && !scroller.get_visible());
        let cells = Rc::clone(&map.state.borrow().cells);
        assert_eq!(cells.len(), 2);
        assert!(cells.iter().all(|c| c.favorite.is_none() && c.photos.len() == 1));
    }

    #[test]
    #[ignore = "only creates a preview image"]
    fn render_marker_preview() {
        let Ok(out) = std::env::var("PREVIEW_PNG") else {
            return;
        };
        gtk::init().expect("GTK needs a display");
        install_marker_css();

        let texture = big_texture();
        let row = gtk::Box::builder()
            .spacing(30)
            .margin_top(20)
            .margin_bottom(20)
            .margin_start(20)
            .margin_end(20)
            .valign(gtk::Align::End)
            .build();
        // The panel colors as in the app.
        let settings = crate::settings::Settings::load_from(
            std::env::temp_dir().join("geotagging-preview-settings.ini"),
        );
        for (count, kind, panels) in [
            (1, MarkerKind::Exact, [false, false]),
            (12, MarkerKind::Exact, [true, false]),
            (5, MarkerKind::Merged, [true, true]),
            (20, MarkerKind::MergedNeedsZoom, [false, true]),
        ] {
            row.append(
                &group_widget_with_picture(Some(texture.upcast_ref()), count, kind, panels).0,
            );
        }
        let _keep = settings;
        let window = gtk::Window::builder()
            .child(&row)
            .default_width(360)
            .default_height(150)
            .build();
        window.present();

        // Run the event loop briefly so the window gets drawn.
        let context = glib::MainContext::default();
        for _ in 0..60 {
            while context.iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let paintable = gtk::WidgetPaintable::new(Some(&window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, 360.0, 150.0);
        let node = snapshot.to_node().expect("something was drawn");
        let renderer = window
            .native()
            .and_then(|n| n.renderer())
            .expect("Renderer");
        renderer
            .render_texture(&node, None)
            .save_to_png(&out)
            .expect("write PNG");
    }
}
