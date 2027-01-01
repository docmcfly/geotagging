// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Typing or pasting coordinates instead of pointing at the map: the way to a
//! place without aiming, and handy with values from a web map.

use adw::prelude::*;
use gtk::glib;

use crate::apply_dialog::format_coordinate;
use crate::i18n::tr;

/// A piece of the entered text.
#[derive(Clone, Copy, PartialEq)]
enum Token {
    Number(f64),
    /// `°`, `'` or `"`.
    Mark(char),
    /// N, S, E or W (German O counts as E).
    Hemisphere(char),
}

/// `comma_is_decimal`: "52,37" is one number. Otherwise it is two.
fn tokens(text: &str, comma_is_decimal: bool) -> Option<Vec<Token>> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    let mut result = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() || (matches!(c, '-' | '+') && digit(i + 1)) {
            let mut number = String::from(c);
            i += 1;
            while digit(i)
                || (digit(i + 1) && (chars[i] == '.' || (comma_is_decimal && chars[i] == ',')))
            {
                number.push(if chars[i] == ',' { '.' } else { chars[i] });
                i += 1;
            }
            result.push(Token::Number(number.parse().ok()?));
            continue;
        }
        match c {
            '°' => result.push(Token::Mark('°')),
            '\'' | '′' | '’' => result.push(Token::Mark('\'')),
            '"' | '″' | '”' => result.push(Token::Mark('"')),
            'n' | 'N' => result.push(Token::Hemisphere('N')),
            's' | 'S' => result.push(Token::Hemisphere('S')),
            'e' | 'E' | 'o' | 'O' => result.push(Token::Hemisphere('E')),
            'w' | 'W' => result.push(Token::Hemisphere('W')),
            ',' | ';' | '/' => {}
            c if c.is_whitespace() => {}
            _ => return None,
        }
        i += 1;
    }
    Some(result)
}

/// Latitude or longitude: `[N] 52[°] [23'] [41"] [N]`. Returns the value and the
/// hemisphere, if one was given.
fn part(tokens: &[Token], position: &mut usize) -> Option<(f64, Option<char>)> {
    let next = |position: &mut usize, wanted: Token| {
        let found = tokens.get(*position) == Some(&wanted);
        *position += usize::from(found);
        found
    };
    let mut hemisphere = None;
    if let Some(&Token::Hemisphere(h)) = tokens.get(*position) {
        hemisphere = Some(h);
        *position += 1;
    }
    let Some(&Token::Number(degrees)) = tokens.get(*position) else {
        return None;
    };
    *position += 1;
    next(position, Token::Mark('°'));

    let mut value = degrees.abs();
    for (mark, fraction) in [('\'', 60.0), ('"', 3600.0)] {
        if let Some(&Token::Number(n)) = tokens.get(*position)
            && tokens.get(*position + 1) == Some(&Token::Mark(mark))
        {
            value += n / fraction;
            *position += 2;
        }
    }
    if hemisphere.is_none()
        && let Some(&Token::Hemisphere(h)) = tokens.get(*position)
    {
        hemisphere = Some(h);
        *position += 1;
    }
    if degrees.is_sign_negative() || matches!(hemisphere, Some('S' | 'W')) {
        value = -value;
    }
    Some((value, hemisphere))
}

fn pair(tokens: &[Token]) -> Option<(f64, f64)> {
    let mut position = 0;
    let first = part(tokens, &mut position)?;
    let second = part(tokens, &mut position)?;
    if position != tokens.len() {
        return None;
    }
    // "E 9.6, N 52.4" is the other way round.
    let swapped = matches!(first.1, Some('E' | 'W')) || matches!(second.1, Some('N' | 'S'));
    let (lat, lon) = if swapped {
        (second.0, first.0)
    } else {
        (first.0, second.0)
    };
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some((lat, lon))
}

/// Understands among others `52.3745, 9.7386`, `52,3745 9,7386`,
/// `52.374500° N, 9.738600° E`, `52°22'28"N 9°44'19"E` and `geo:52.37,9.74`.
/// Returns (latitude, longitude).
pub fn parse_coordinates(text: &str) -> Option<(f64, f64)> {
    let text = text.trim();
    // A `geo:` address may carry extras after `?` or `;`.
    let text = match text.strip_prefix("geo:") {
        Some(rest) => rest.split(['?', ';']).next().unwrap_or(rest),
        None => text,
    };
    // With a dot in the text the comma separates. Without, it may be the German
    // decimal comma, unless only that reading fails ("52,9").
    let decimal_comma = !text.contains('.');
    tokens(text, decimal_comma)
        .and_then(|t| pair(&t))
        .or_else(|| tokens(text, false).and_then(|t| pair(&t)))
}

/// The dialog. `selected` is the number of selected photos; without any,
/// coordinates can only be looked at.
pub fn ask(
    parent: &impl IsA<gtk::Widget>,
    selected: usize,
    show: impl Fn(f64, f64) + 'static,
    apply: impl Fn(f64, f64) + 'static,
) {
    let entry = gtk::Entry::builder()
        .placeholder_text("52.3745, 9.7386")
        .activates_default(true)
        .build();
    let preview = gtk::Label::builder().wrap(true).xalign(0.0).build();
    preview.add_css_class("dim-label");
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .build();
    content.append(&entry);
    content.append(&preview);

    let dialog = adw::AlertDialog::builder()
        .heading(tr("Enter coordinates"))
        .body(tr("Latitude and longitude, for example copied from a web map."))
        .extra_child(&content)
        .close_response("cancel")
        .default_response("show")
        .build();
    dialog.add_responses(&[
        ("cancel", &tr("Cancel")),
        ("apply", &tr("Apply to selection")),
        ("show", &tr("Show on map")),
    ]);
    dialog.set_response_enabled("show", false);
    dialog.set_response_enabled("apply", false);

    // `connect_changed` runs on every keystroke.
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| {
            let coordinates = parse_coordinates(&entry.text());
            preview.set_text(&match coordinates {
                Some((lat, lon)) => format_coordinate(lat, lon),
                None if entry.text().is_empty() => String::new(),
                None => tr("Not understood yet"),
            });
            dialog.set_response_enabled("show", coordinates.is_some());
            dialog.set_response_enabled("apply", coordinates.is_some() && selected > 0);
        }
    ));

    let weak = ObjectExt::downgrade(&entry);
    dialog.connect_response(None, move |_, response| {
        let coordinates = weak
            .upgrade()
            .and_then(|entry| parse_coordinates(&entry.text()));
        if let Some((lat, lon)) = coordinates {
            match response {
                "show" => show(lat, lon),
                "apply" => apply(lat, lon),
                _ => {}
            }
        }
    });
    dialog.present(Some(parent));
    entry.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(text: &str, lat: f64, lon: f64) {
        let (a, b) = parse_coordinates(text).unwrap_or_else(|| panic!("not parsed: {text}"));
        assert!(
            (a - lat).abs() < 1e-4 && (b - lon).abs() < 1e-4,
            "{text}: {a}, {b}"
        );
    }

    #[test]
    fn common_notations() {
        close("52.3745, 9.7386", 52.3745, 9.7386);
        close("  52.3745 9.7386 ", 52.3745, 9.7386);
        close("52.3745,9.7386", 52.3745, 9.7386);
        close("52,3745 9,7386", 52.3745, 9.7386);
        close("52,3745, 9,7386", 52.3745, 9.7386);
        close("52, 9", 52.0, 9.0);
        close("52,9", 52.0, 9.0);
        close("-33.9, -70.5", -33.9, -70.5);
        close("52.374500° N, 9.738600° E", 52.3745, 9.7386);
        close("33.9° S, 70.5° W", -33.9, -70.5);
        close("N52.3745 O9.7386", 52.3745, 9.7386);
        close("E 9.7386, N 52.3745", 52.3745, 9.7386);
        close("52°22'28.2\"N 9°44'19.0\"E", 52.3745, 9.7386);
        close("geo:52.3745,9.7386?z=17", 52.3745, 9.7386);
    }

    #[test]
    fn nonsense_is_rejected() {
        for text in [
            "",
            "52.3745",
            "abc",
            "52.4, 9.6, 3.0",
            "91, 0",
            "0, 181",
            "52.4 / x",
        ] {
            assert_eq!(parse_coordinates(text), None, "{text}");
        }
    }
}
