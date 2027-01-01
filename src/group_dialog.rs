// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Shows all photos of a group (one location) as thumbnails. A click on one opens
//! the large view.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::{tr, tr_f};
use crate::photo_object::PhotoObject;
use crate::photo_viewer;
use crate::thumbnails;

/// Edge length of a thumbnail in this dialog (pixels).
const CELL_PX: i32 = 128;

pub fn show(parent: &impl IsA<gtk::Widget>, photos: &[PhotoObject]) {
    let grid = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .max_children_per_line(6)
        .row_spacing(8)
        .column_spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .valign(gtk::Align::Start)
        .build();

    for photo in photos {
        let panel = photo.panel();
        let photo = photo.photo();
        // Picture (the thumbnail arrives in the background) above the file name.
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .css_classes(["photo-box"])
            .width_request(CELL_PX)
            .height_request(CELL_PX)
            .build();
        // The size request is the minimum, the two clamps are the maximum: a fixed
        // square.
        let clamp_width = adw::Clamp::builder()
            .orientation(gtk::Orientation::Horizontal)
            .maximum_size(CELL_PX)
            .tightening_threshold(CELL_PX)
            .child(&picture)
            .build();
        let clamp_height = adw::Clamp::builder()
            .orientation(gtk::Orientation::Vertical)
            .maximum_size(CELL_PX)
            .tightening_threshold(CELL_PX)
            .child(&clamp_width)
            .css_classes(["photo-frame-inner"])
            .build();

        // The same split frame as on the map: left half = left panel, right half =
        // right panel. The screen reader gets it in words.
        let frame = gtk::Box::builder().halign(gtk::Align::Center).build();
        frame.add_css_class("photo-marker-frame");
        frame.add_css_class(&format!("panel-{panel}"));
        frame.append(&clamp_height);
        let side = if panel == 0 { tr("left panel") } else { tr("right panel") };
        picture.set_alternative_text(Some(&format!("{}, {side}", photo.file_name())));

        let weak = ObjectExt::downgrade(&picture);
        thumbnails::request(&photo.path, move |texture| {
            if let Some(picture) = weak.upgrade() {
                picture.set_paintable(texture.as_ref());
            }
        });
        let name = gtk::Label::builder()
            .label(photo.file_name())
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .max_width_chars(1)
            .css_classes(["caption"])
            .build();
        let cell = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        cell.append(&frame);
        cell.append(&name);
        grid.append(&cell);
    }

    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .child(&grid)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    ));

    let list = photo_viewer::list_of(photos);
    let dialog = adw::Dialog::builder()
        .title(glib::markup_escape_text(&tr_f(
            "Photos at this location ({n})",
            &[("n", &photos.len().to_string())],
        )))
        .content_width(760)
        .content_height(520)
        .child(&view)
        .build();
    // A click or `Enter` on a thumbnail. The dialog closes, because it would keep
    // the map locked next to the large view.
    let weak = ObjectExt::downgrade(&dialog);
    grid.connect_child_activated(move |_, child| {
        let photo = u32::try_from(child.index())
            .ok()
            .and_then(|i| list.item(i))
            .and_downcast::<PhotoObject>();
        if let Some(photo) = photo {
            photo_viewer::show(&photo, &list);
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        }
    });
    dialog.present(Some(parent));
}
