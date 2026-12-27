//! Der Bestätigungsdialog vor dem Schreiben von GPS-Daten.

use adw::prelude::*;
use gtk::glib;

use crate::photo_object::PhotoObject;
use crate::thumbnails;

/// Koordinate lesbar, mit Himmelsrichtung statt Vorzeichen:
/// `52.394800° N, 9.634600° E`.
pub fn format_coordinate(lat: f64, lon: f64) -> String {
    let ns = if lat >= 0.0 { 'N' } else { 'S' };
    let ew = if lon >= 0.0 { 'E' } else { 'W' };
    format!("{:.6}° {ns}, {:.6}° {ew}", lat.abs(), lon.abs())
}

/// Fragt nach, ob die Koordinate wirklich auf die Fotos übernommen werden soll.
/// Nur bei "Übernehmen" wird `on_confirm` aufgerufen; Abbrechen, Escape oder
/// Schließen tun nichts.
pub fn confirm(
    parent: &impl IsA<gtk::Widget>,
    targets: Vec<PhotoObject>,
    lat: f64,
    lon: f64,
    on_confirm: impl Fn(&[PhotoObject], f64, f64) + 'static,
) {
    let count = targets.len();
    let body = match count {
        1 => "Dieses Foto erhält die Position. Die Datei wird verändert.".to_string(),
        n => format!("Diese {n} Fotos erhalten die Position. Die Dateien werden verändert."),
    };

    let dialog = adw::AlertDialog::builder()
        .heading(format!("Koordinaten übernehmen?\n{}", format_coordinate(lat, lon)))
        .body(body)
        .close_response("cancel")
        // Vorbelegt ist das Sichere: Enter bricht ab.
        .default_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Abbrechen"), ("apply", "Übernehmen")]);
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);

    // Liste der betroffenen Fotos, scrollbar bei vielen.
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for target in &targets {
        let photo = target.photo();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&photo.file_name()))
            .subtitle(glib::markup_escape_text(
                photo.taken.as_deref().unwrap_or("Aufnahmedatum unbekannt"),
            ))
            .build();
        // Thumbnail kommt im Hintergrund nach (bei vielen Fotos).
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
    dialog.set_extra_child(Some(&scroller));

    dialog.connect_response(None, move |_, response| {
        if response == "apply" {
            on_confirm(&targets, lat, lon);
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_use_compass_directions() {
        assert_eq!(format_coordinate(52.3948, 9.6346), "52.394800° N, 9.634600° E");
        assert_eq!(format_coordinate(-33.9, -70.5), "33.900000° S, 70.500000° W");
    }
}
