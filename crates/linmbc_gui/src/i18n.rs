//! Translations live in `linmbc_core::i18n` (the daemon's tray menu uses them
//! too); the language picker's flags are the window's own.

pub use linmbc_core::i18n::*;

macro_rules! flags {
    ($($file:literal),*) => {
        &[$(($file, include_bytes!(concat!("../flags/", $file, ".svg")).as_slice())),*]
    };
}

/// SVG flags from lipis/flag-icons v7.5.0 (MIT).
pub const FLAGS: &[(&str, &[u8])] =
    flags!("us", "br", "es", "fr", "de", "ru", "pl", "jp", "kr", "cn");

pub fn flag_svg(code: &str) -> Option<&'static [u8]> {
    let (_, _, file) = LANGUAGES.iter().find(|(c, _, _)| *c == code)?;
    FLAGS
        .iter()
        .find(|(f, _)| f == file)
        .map(|(_, bytes)| *bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_a_flag() {
        for (code, _, _) in LANGUAGES {
            let svg = std::str::from_utf8(flag_svg(code).unwrap()).unwrap();
            assert!(svg.trim_start().starts_with("<svg"), "{code}");
        }
    }
}
