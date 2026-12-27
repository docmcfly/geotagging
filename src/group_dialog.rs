// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Shows all photos of a group (one location) as thumbnails.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::tr_f;
use crate::photo_object::PhotoObject;
use crate::thumbnails;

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
        .build();

    for photo in photos {
        let photo = photo.photo();
        // Picture (the thumbnail arrives in the background) above the file name.
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Cover)
            .can_shrink(true)
            .width_request(128)
            .height_request(128)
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
        cell.append(&picture);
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
