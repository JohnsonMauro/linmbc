//! The little TOML writing `LinMBC` needs (reading uses the `toml` crate).

use std::io;
use std::path::Path;

/// A TOML basic string. JSON string escapes are a subset of TOML's.
pub fn toml_str(value: &str) -> String {
    serde_json::Value::String(value.to_owned()).to_string()
}

pub fn toml_str_list(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|v| toml_str(v)).collect();
    format!("[{}]", items.join(", "))
}

/// A crash mid-write never leaves a half file behind.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_owned();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_escape_quotes_and_controls_and_keep_unicode() {
        assert_eq!(toml_str("A \"q\" \\ ção\n"), r#""A \"q\" \\ ção\n""#);
        let parsed: toml::Table = format!("x = {}", toml_str("a\u{1}\t\"b\""))
            .parse()
            .unwrap();
        assert_eq!(parsed["x"].as_str(), Some("a\u{1}\t\"b\""));
    }
}
