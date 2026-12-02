//! Interface translations: one JSON catalog per language, compiled in.
//!
//! English (en.json) is the source; every other catalog carries the same keys
//! and the same {placeholders} (tests). The shipped set is the one most ARPGs
//! on Steam support (research 2026-10-07, see the roadmap). The catalogs and
//! flags are shared with the Python GUI in `src/linmbc/` until it is removed.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub const SOURCE: &str = "en";
pub const AUTO: &str = "auto";

/// Code, native name, flag-icons file (English uses the US flag).
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "English", "us"),
    ("pt_BR", "Português (Brasil)", "br"),
    ("es", "Español", "es"),
    ("fr", "Français", "fr"),
    ("de", "Deutsch", "de"),
    ("ru", "Русский", "ru"),
    ("pl", "Polski", "pl"),
    ("ja", "日本語", "jp"),
    ("ko", "한국어", "kr"),
    ("zh_CN", "简体中文", "cn"),
];

macro_rules! catalogs {
    ($($code:literal),*) => {
        &[$(($code, include_str!(concat!("../../../src/linmbc/locales/", $code, ".json")))),*]
    };
}

const CATALOG_SOURCES: &[(&str, &str)] = catalogs!(
    "en", "pt_BR", "es", "fr", "de", "ru", "pl", "ja", "ko", "zh_CN"
);

macro_rules! flags {
    ($($file:literal),*) => {
        &[$(($file, include_bytes!(concat!("../../../src/linmbc/flags/", $file, ".svg")).as_slice())),*]
    };
}

/// SVG flags from lipis/flag-icons v7.5.0 (MIT).
pub const FLAGS: &[(&str, &[u8])] =
    flags!("us", "br", "es", "fr", "de", "ru", "pl", "jp", "kr", "cn");

type Catalog = HashMap<String, String>;

pub fn catalog(code: &str) -> &'static Catalog {
    static CATALOGS: OnceLock<HashMap<&'static str, Catalog>> = OnceLock::new();
    static EMPTY: OnceLock<Catalog> = OnceLock::new();
    let all = CATALOGS.get_or_init(|| {
        CATALOG_SOURCES
            .iter()
            .map(|(code, text)| (*code, serde_json::from_str(text).unwrap_or_default()))
            .collect()
    });
    all.get(code)
        .unwrap_or_else(|| EMPTY.get_or_init(Catalog::new))
}

pub fn is_language(code: &str) -> bool {
    LANGUAGES.iter().any(|(c, _, _)| *c == code)
}

pub fn flag_svg(code: &str) -> Option<&'static [u8]> {
    let (_, _, file) = LANGUAGES.iter().find(|(c, _, _)| *c == code)?;
    FLAGS
        .iter()
        .find(|(f, _)| f == file)
        .map(|(_, bytes)| *bytes)
}

/// The system language from the environment (`LC_ALL`, `LC_MESSAGES`, `LANG`).
pub fn system_locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| SOURCE.to_owned())
}

/// "auto" follows the system locale ("`pt_BR.UTF-8`" -> "`pt_BR`", "`pt_PT`" -> "`pt_BR`").
pub fn resolve(setting: &str, system: &str) -> String {
    if setting != AUTO {
        return if is_language(setting) {
            setting
        } else {
            SOURCE
        }
        .to_owned();
    }
    let tag = system.split('.').next().unwrap_or("");
    let tag = tag.split('@').next().unwrap_or("").replace('-', "_");
    if is_language(&tag) {
        return tag;
    }
    let base = tag.split('_').next().unwrap_or("");
    LANGUAGES
        .iter()
        .map(|(code, _, _)| *code)
        .find(|code| code.split('_').next() == Some(base))
        .unwrap_or(SOURCE)
        .to_owned()
}

fn current() -> &'static RwLock<String> {
    static LANGUAGE: OnceLock<RwLock<String>> = OnceLock::new();
    LANGUAGE.get_or_init(|| RwLock::new(SOURCE.to_owned()))
}

pub fn set_language(code: &str) {
    let code = if is_language(code) { code } else { SOURCE };
    if let Ok(mut language) = current().write() {
        code.clone_into(&mut language);
    }
}

pub fn language() -> String {
    current()
        .read()
        .map_or_else(|_| SOURCE.to_owned(), |l| l.clone())
}

/// Text for `key` in the current language, falling back to English, then the key.
pub fn tr(key: &str) -> String {
    tr_in(&language(), key)
}

/// `tr` for a given language.
pub fn tr_in(language: &str, key: &str) -> String {
    catalog(language)
        .get(key)
        .or_else(|| catalog(SOURCE).get(key))
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

/// Fill `{name}` placeholders.
pub fn fill(text: &str, fields: &[(&str, &str)]) -> String {
    fields.iter().fold(text.to_owned(), |text, (name, value)| {
        text.replace(&format!("{{{name}}}"), value)
    })
}

/// `tr` with `{name}` placeholders filled in.
pub fn tr_with(key: &str, fields: &[(&str, &str)]) -> String {
    fill(&tr(key), fields)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn placeholders(text: &str) -> BTreeSet<String> {
        text.split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}').map(|(n, _)| n.to_owned()))
            .collect()
    }

    #[test]
    fn every_language_has_a_catalog_and_a_flag() {
        for (code, _, _) in LANGUAGES {
            assert!(!catalog(code).is_empty(), "{code}");
            let svg = std::str::from_utf8(flag_svg(code).unwrap()).unwrap();
            assert!(svg.trim_start().starts_with("<svg"), "{code}");
        }
    }

    #[test]
    fn catalogs_match_english_keys_and_placeholders() {
        let source = catalog(SOURCE);
        for (code, _, _) in LANGUAGES.iter().skip(1) {
            let other = catalog(code);
            let keys: BTreeSet<&String> = other.keys().collect();
            assert_eq!(keys, source.keys().collect(), "{code}");
            for (key, text) in source {
                assert_eq!(
                    placeholders(&other[key]),
                    placeholders(text),
                    "{code} {key}"
                );
                assert!(!other[key].trim().is_empty(), "{code} {key}");
            }
        }
    }

    #[test]
    fn resolve_follows_the_system_locale() {
        let cases = [
            ("auto", "pt_BR.UTF-8", "pt_BR"),
            ("auto", "pt_PT.UTF-8", "pt_BR"),
            ("auto", "es_AR.UTF-8", "es"),
            ("auto", "zh_CN.UTF-8", "zh_CN"),
            ("auto", "zh_TW.UTF-8", "zh_CN"),
            ("auto", "de_DE@euro", "de"),
            ("auto", "C", "en"),
            ("auto", "it_IT.UTF-8", "en"),
            ("ja", "pt_BR.UTF-8", "ja"),
            ("xx", "pt_BR.UTF-8", "en"),
        ];
        for (setting, system, expected) in cases {
            assert_eq!(resolve(setting, system), expected, "{setting} {system}");
        }
    }

    #[test]
    fn tr_formats_and_falls_back() {
        // tests run in parallel: never change the global language here
        assert_eq!(tr_in("pt_BR", "toggle.turn_on"), "Ligar");
        let repeat = fill(&tr_in("pt_BR", "mode.repeat"), &[("count", "3")]);
        assert_eq!(repeat, "Repetir 3 vezes");
        assert_eq!(tr_in("pt_BR", "no.such.key"), "no.such.key");
        assert_eq!(tr_in("xx", "toggle.turn_on"), "Turn on");
    }
}
