// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Shows all photos of a group (one location) as thumbnails.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr_f;
use crate::photo_object::PhotoObject;
use crate::thumbnails;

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
        let photo = photo.photo();
        // Picture (the thumbnail arrives in the background) above the file name.
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .css_classes(["photo-box"])
            .width_request(CELL_PX)
            .height_request(CELL_PX)
            .build();
        // `width_request` only sets the MINIMUM. The marker layer asks for the natural
        // size, which for a Picture is the image size (256 px). `adw::Clamp` caps the
        // natural size: one for the width, one for the height. Without this cap every
        // marker would be as large as its thumbnail (see the test below).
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
            .build();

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
        cell.append(&clamp_height);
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

    let dialog = adw::Dialog::builder()
        .title(glib::markup_escape_text(&tr_f(
            "Photos at this location ({n})",
            &[("n", &photos.len().to_string())],
        )))
        .content_width(760)
        .content_height(520)
        .child(&view)
        .build();
    dialog.present(Some(parent));
}
