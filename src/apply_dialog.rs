// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! The confirmation dialogs shown before GPS data is written or removed.

use adw::prelude::*;
use gtk::glib;

use crate::i18n::{ntr_f, tr};
use crate::photo_object::PhotoObject;
use crate::thumbnails;

/// Readable coordinate with compass directions instead of signs:
/// `52.374500° N, 9.738600° E`.
pub fn format_coordinate(lat: f64, lon: f64) -> String {
    let ns = if lat >= 0.0 { 'N' } else { 'S' };
    let ew = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:.6}° {ns}, {:.6}° {ew}", lat.abs(), lon.abs())
}

/// Asks whether the coordinate should really be applied to the photos.
/// `on_confirm` is only called on "Apply"; Cancel, Escape or closing do nothing.
pub fn confirm(
    parent: &impl IsA<gtk::Widget>,
    targets: Vec<PhotoObject>,
    lat: f64,
    lon: f64,
    on_confirm: impl Fn(&[PhotoObject], f64, f64) + 'static,
) {
    let count = targets.len();
    let mut body = ntr_f(
        "This photo will receive the position. The file will be modified.",
        "These {n} photos will receive the position. The files will be modified.",
        count as u32,
        &[("n", &count.to_string())],
    );
    // Overwriting cannot be undone: say so.
    let replaced = targets.iter().filter(|t| t.photo().gps.is_some()).count();
    if replaced > 0 {
        body.push_str("\n\n");
        body.push_str(&ntr_f(
            "{n} photo already has a position, which will be replaced.",
            "{n} photos already have a position, which will be replaced.",
            replaced as u32,
            &[("n", &replaced.to_string())],
        ));
    }

    let dialog = adw::AlertDialog::builder()
        .heading(format!("{}\n{}", tr("Apply coordinates?"), format_coordinate(lat, lon)))
        .body(body)
        .close_response("cancel")
        // The safe choice is preselected: Enter cancels.
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &tr("Cancel")), ("apply", &tr("Apply"))]);
    dialog.set_response_appearance(
        "apply",
        if replaced > 0 {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    dialog.set_extra_child(Some(&photo_list(&targets)));

    dialog.connect_response(None, move |_, response| {
        if response == "apply" {
            on_confirm(&targets, lat, lon);
        }
    });
    dialog.present(Some(parent));
}

/// Asks whether the position should really be removed from the photos.
pub fn confirm_removal(
    parent: &impl IsA<gtk::Widget>,
    targets: Vec<PhotoObject>,
    on_confirm: impl Fn(&[PhotoObject]) + 'static,
) {
    let count = targets.len();
    let body = ntr_f(
        "This photo loses its position. The file will be modified.",
        "These {n} photos lose their position. The files will be modified.",
        count as u32,
        &[("n", &count.to_string())],
    );
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Remove coordinates?"))
        .body(body)
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &tr("Cancel")), ("remove", &tr("Remove"))]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_extra_child(Some(&photo_list(&targets)));

    dialog.connect_response(None, move |_, response| {
        if response == "remove" {
            on_confirm(&targets);
        }
    });
    dialog.present(Some(parent));
}

/// List of the affected photos, scrollable when there are many.
fn photo_list(targets: &[PhotoObject]) -> gtk::ScrolledWindow {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for target in targets {
        let photo = target.photo();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&photo.file_name()))
            .subtitle(glib::markup_escape_text(
                &photo.taken.clone().unwrap_or_else(|| tr("Date unknown")),
            ))
            .build();
        // The thumbnail arrives in the background (matters with many photos).
        let image = gtk::Image::builder().pixel_size(48).build();
        row.add_prefix(&image);
        let weak_image = ObjectExt::downgrade(&image);
        thumbnails::request(&photo.path, move |texture| {
            if let (Some(image), Some(texture)) = (weak_image.upgrade(), texture) {
                image.set_paintable(Some(&texture));
            }
        });
        list.append(&row);
    }
    let scroller = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(60)
        .max_content_height(260)
        .propagate_natural_height(true)
        .build();
    scroller
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_use_compass_directions() {
        assert_eq!(format_coordinate(52.3745, 9.7386), "52.374500° N, 9.738600° E");
        assert_eq!(format_coordinate(-33.9, -70.5), "33.900000° S, 70.500000° W");
    }
}
