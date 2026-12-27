// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 C. Gogolin

//! Translations via gettext, as used by all GNOME applications.
//!
//! The code contains ENGLISH texts (the source language). At run time gettext
//! looks them up in the user's language. Without a translation the English text
//! appears.
//!
//! Placeholders are named `{name}` and are replaced by `tr_f` and `ntr_f`.
//! (`format!` does not work: it needs a fixed text at compile time.)

use std::path::PathBuf;

use gettextrs::{
    LocaleCategory, bind_textdomain_codeset, bindtextdomain, gettext, ngettext, setlocale,
    textdomain,
};

/// Name of the translation file (`geotagging.mo`).
const DOMAIN: &str = "geotagging";

/// Sets up the language. Call once at startup, before the first `tr`.
pub fn init() {
    // Take the language from the environment (LANG, LC_ALL, ...). `unsafe` because
    // `setlocale` applies to the whole process and is not thread-safe: it must only
    // run at startup while no other thread exists. That is exactly what we do.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    if let Err(error) = bindtextdomain(DOMAIN, locale_dir()) {
        eprintln!("Translations not found: {error}");
    }
    let _ = bind_textdomain_codeset(DOMAIN, "UTF-8");
    let _ = textdomain(DOMAIN);
}

/// Where are the `.mo` files?
///   1. `GEOTAGGING_LOCALEDIR`, if set (for experiments),
///   2. during development: `po/locale` in the project (see `po/build.sh`),
///   3. otherwise the system folder (after installation).
fn locale_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("GEOTAGGING_LOCALEDIR") {
        return dir.into();
    }
    let development = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("po/locale");
    if development.is_dir() {
        return development;
    }
    PathBuf::from("/usr/share/locale")
}

/// Translates a text.
pub fn tr(msgid: &str) -> String {
    gettext(msgid)
}

/// Translates a text with placeholders: `tr_f("Hello {name}", &[("name", "Ada")])`.
pub fn tr_f(msgid: &str, args: &[(&str, &str)]) -> String {
    fill(gettext(msgid), args)
}

/// Translates into singular or plural depending on the number (every language
/// has its own rules, Polish for example has three forms).
pub fn ntr(singular: &str, plural: &str, n: u32) -> String {
    ngettext(singular, plural, n)
}

/// Like `ntr`, with placeholders.
pub fn ntr_f(singular: &str, plural: &str, n: u32, args: &[(&str, &str)]) -> String {
    fill(ngettext(singular, plural, n), args)
}

fn fill(mut text: String, args: &[(&str, &str)]) -> String {
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(
            fill("{a} von {b}, {a} mal".into(), &[("a", "1"), ("b", "2")]),
            "1 von 2, 1 mal"
        );
    }

    /// Checks the real German translation. It changes the language of the whole
    /// process and therefore only runs on its own:
    /// `LC_ALL=de_DE.UTF-8 cargo test german_translation -- --ignored` (after `po/build.sh`).
    #[test]
    #[ignore = "changes the language of the process; run alone and with LC_ALL=de_DE.UTF-8"]
    fn german_translation_is_used() {
        init();
        assert_eq!(tr("Cancel"), "Abbrechen");
        assert_eq!(
            ntr_f("{n} photo without GPS selected", "{n} photos without GPS selected", 1, &[("n", "1")]),
            "1 Foto ohne GPS ausgewählt"
        );
        assert_eq!(
            ntr_f("{n} photo without GPS selected", "{n} photos without GPS selected", 3, &[("n", "3")]),
            "3 Fotos ohne GPS ausgewählt"
        );
    }

    #[test]
    fn untranslated_text_stays_english() {
        // Without a configured text domain the original text is returned.
        assert_eq!(tr("Cancel"), "Cancel");
        assert_eq!(ntr("{n} photo", "{n} photos", 1), "{n} photo");
        assert_eq!(ntr_f("{n} photo", "{n} photos", 3, &[("n", "3")]), "3 photos");
    }
}
