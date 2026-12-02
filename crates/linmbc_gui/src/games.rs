//! Installed games, to create a profile for one without typing its window class.
//!
//! Steam (native and Flatpak): libraries from `steamapps/libraryfolders.vdf`,
//! games from `appmanifest_<appid>.acf`. A Proton game's window reports the
//! class `steam_app_<appid>`. Lutris (native and Flatpak): `games/*.yml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use linmbc_core::config::home_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub matches: Vec<String>,
}

/// Valve's text `KeyValues`: a string or a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Text(String),
    Block(BTreeMap<String, Vdf>),
}

impl Vdf {
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Block(map) => map.get(key),
            Vdf::Text(_) => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Vdf::Text(text) => Some(text),
            Vdf::Block(_) => None,
        }
    }
}

pub fn steam_roots() -> Vec<PathBuf> {
    let home = home_dir();
    vec![
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/data/Steam"),
    ]
}

/// Tools and runtimes Steam installs as "apps"; never something to play.
fn is_tool(name: &str) -> bool {
    let word = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    word("Proton")
        || word("SteamVR")
        || name.starts_with("Steam Linux Runtime")
        || name.starts_with("Steamworks Common Redistributables")
}

enum Token {
    Text(String),
    Open,
    Close,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            '"' => {
                let mut value = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some('n') => value.push('\n'),
                            Some('t') => value.push('\t'),
                            Some(other) => value.push(other),
                            None => break,
                        },
                        other => value.push(other),
                    }
                }
                if closed {
                    out.push(Token::Text(value));
                }
            }
            _ => {}
        }
    }
    out
}

/// Parse quoted keys/values and braces; an error if braces do not balance.
pub fn parse_vdf(text: &str) -> Result<Vdf, String> {
    let mut stack: Vec<(Option<String>, BTreeMap<String, Vdf>)> = vec![(None, BTreeMap::new())];
    let mut key: Option<String> = None;
    for token in tokens(text) {
        match token {
            Token::Open => {
                let Some(name) = key.take() else {
                    return Err("block without a key".into());
                };
                stack.push((Some(name), BTreeMap::new()));
            }
            Token::Close => {
                if stack.len() == 1 {
                    return Err("unbalanced '}'".into());
                }
                let (name, block) = stack.pop().ok_or("unbalanced '}'")?;
                let parent = &mut stack.last_mut().ok_or("unbalanced '}'")?.1;
                parent.insert(name.unwrap_or_default(), Vdf::Block(block));
            }
            Token::Text(text) => match key.take() {
                None => key = Some(text),
                Some(name) => {
                    stack
                        .last_mut()
                        .ok_or("broken")?
                        .1
                        .insert(name, Vdf::Text(text));
                }
            },
        }
    }
    if stack.len() != 1 {
        return Err("unbalanced '{'".into());
    }
    Ok(Vdf::Block(stack.pop().map_or_default(|(_, b)| b)))
}

fn read_vdf(path: &Path) -> Option<Vdf> {
    let bytes = std::fs::read(path).ok()?;
    parse_vdf(&String::from_utf8_lossy(&bytes)).ok()
}

fn libraries(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut add = |path: &Path| {
        if let Ok(real) = path.canonicalize()
            && !seen.contains(&real)
        {
            seen.push(real);
        }
    };
    for root in roots {
        if !root.join("steamapps").is_dir() {
            continue;
        }
        add(root);
        let folders = read_vdf(&root.join("steamapps/libraryfolders.vdf"));
        let Some(Vdf::Block(entries)) = folders.as_ref().and_then(|v| v.get("libraryfolders"))
        else {
            continue;
        };
        for entry in entries.values() {
            if let Some(path) = entry.get("path").and_then(Vdf::text)
                && Path::new(path).join("steamapps").is_dir()
            {
                add(Path::new(path));
            }
        }
    }
    seen
}

pub fn installed_steam_games(roots: &[PathBuf]) -> Vec<Game> {
    let mut games: BTreeMap<String, Game> = BTreeMap::new();
    for library in libraries(roots) {
        let Ok(entries) = std::fs::read_dir(library.join("steamapps")) else {
            continue;
        };
        let mut manifests: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy())
                    .is_some_and(|n| n.starts_with("appmanifest_") && n.ends_with(".acf"))
            })
            .collect();
        manifests.sort();
        for manifest in manifests {
            let state = read_vdf(&manifest);
            let state = state.as_ref().and_then(|v| v.get("AppState"));
            let appid = state.and_then(|s| s.get("appid")).and_then(Vdf::text);
            let name = state.and_then(|s| s.get("name")).and_then(Vdf::text);
            let (Some(appid), Some(name)) = (appid, name) else {
                continue;
            };
            if appid.is_empty() || !appid.chars().all(|c| c.is_ascii_digit()) || is_tool(name) {
                continue;
            }
            let game = Game {
                name: name.to_owned(),
                matches: vec![format!("steam_app_{appid}")],
            };
            games.insert(appid.to_owned(), game);
        }
    }
    let mut list: Vec<Game> = games.into_values().collect();
    list.sort_by_key(|g| g.name.to_lowercase());
    list
}

/// Lutris data folders (native and Flatpak); each holds `games/<slug>.yml`.
pub fn lutris_roots() -> Vec<PathBuf> {
    let home = home_dir();
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home.join(".local/share"), PathBuf::from);
    vec![
        data.join("lutris"),
        home.join(".var/app/net.lutris.Lutris/data/lutris"),
    ]
}

/// A YAML scalar as Lutris writes it: plain, 'single' ('' = ') or "double" (\" \\).
fn yaml_scalar(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    if let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        return inner.replace("\\\"", "\"").replace("\\\\", "\\");
    }
    raw.to_owned()
}

/// Installed Lutris games: the top-level `name:` of each game config (only
/// installed games have one). No YAML or SQLite library for one line.
pub fn installed_lutris_games(roots: &[PathBuf]) -> Vec<Game> {
    let mut games = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root.join("games")) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "yml") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let name = text
                .lines()
                .find_map(|line| line.strip_prefix("name:"))
                .map(yaml_scalar)
                .filter(|n| !n.is_empty());
            if let Some(name) = name {
                // shared class steam_app_default: matched by the window title
                games.push(Game {
                    matches: vec![name.clone()],
                    name,
                });
            }
        }
    }
    games.sort_by_key(|g| g.name.to_lowercase());
    games
}

/// Steam and Lutris games in one list by name; a game in both keeps Steam's
/// entry (its window class is exact).
pub fn merge_games(steam: Vec<Game>, lutris: Vec<Game>) -> Vec<Game> {
    let mut all = steam;
    for game in lutris {
        if !all.iter().any(|g| g.name.eq_ignore_ascii_case(&game.name)) {
            all.push(game);
        }
    }
    all.sort_by_key(|g| g.name.to_lowercase());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARYFOLDERS: &str = "
\"libraryfolders\"
{
\t\"0\"
\t{
\t\t\"path\"\t\t\"{main}\"
\t\t\"apps\" { \"899770\" \"123\" }
\t}
\t\"1\"
\t{
\t\t\"path\"\t\t\"{extra}\"
\t}
}
";

    fn manifest(appid: &str, name: &str) -> String {
        format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n}}\n")
    }

    fn make_library(root: &Path, games: &[(&str, &str)]) -> PathBuf {
        let apps = root.join("steamapps");
        std::fs::create_dir_all(&apps).unwrap();
        for (appid, name) in games {
            std::fs::write(
                apps.join(format!("appmanifest_{appid}.acf")),
                manifest(appid, name),
            )
            .unwrap();
        }
        apps
    }

    fn game(name: &str, appid: &str) -> Game {
        Game {
            name: name.into(),
            matches: vec![format!("steam_app_{appid}")],
        }
    }

    fn text(s: &str) -> Vdf {
        Vdf::Text(s.into())
    }

    #[test]
    fn parse_vdf_nested_and_escaped() {
        let data = parse_vdf(r#""a" { "b" "c \"q\"" "d" { "e" "f" } }"#).unwrap();
        let inner = Vdf::Block(BTreeMap::from([("e".into(), text("f"))]));
        let a = Vdf::Block(BTreeMap::from([
            ("b".into(), text("c \"q\"")),
            ("d".into(), inner),
        ]));
        assert_eq!(data, Vdf::Block(BTreeMap::from([("a".into(), a)])));
    }

    #[test]
    fn lists_games_from_every_library_and_skips_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("Steam");
        let extra = tmp.path().join("SSD/SteamLibrary");
        let apps = make_library(
            &main,
            &[
                ("899770", "Last Epoch"),
                ("1493710", "Proton Experimental"),
                ("4183110", "Steam Linux Runtime 4.0"),
                ("228980", "Steamworks Common Redistributables"),
            ],
        );
        make_library(&extra, &[("2694490", "Path of Exile 2")]);
        let folders = LIBRARYFOLDERS
            .replace("{main}", &main.to_string_lossy())
            .replace("{extra}", &extra.to_string_lossy());
        std::fs::write(apps.join("libraryfolders.vdf"), folders).unwrap();

        let games = installed_steam_games(&[main]);

        assert_eq!(
            games,
            vec![
                game("Last Epoch", "899770"),
                game("Path of Exile 2", "2694490")
            ]
        );
    }

    #[test]
    fn same_library_reached_through_a_symlink_is_listed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("Steam");
        let apps = make_library(&main, &[("899770", "Last Epoch")]);
        let folders = LIBRARYFOLDERS
            .replace("{main}", &main.to_string_lossy())
            .replace("{extra}", &main.to_string_lossy());
        std::fs::write(apps.join("libraryfolders.vdf"), folders).unwrap();
        let link = tmp.path().join("steam-link");
        std::os::unix::fs::symlink(&main, &link).unwrap();
        assert_eq!(installed_steam_games(&[main, link]).len(), 1);
    }

    #[test]
    fn missing_or_broken_files_give_an_empty_list() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(installed_steam_games(&[tmp.path().join("nope")]), vec![]);
        let apps = make_library(&tmp.path().join("Steam"), &[]);
        std::fs::write(apps.join("libraryfolders.vdf"), "\"libraryfolders\" {").unwrap();
        std::fs::write(apps.join("appmanifest_1.acf"), "garbage").unwrap();
        assert_eq!(installed_steam_games(&[tmp.path().join("Steam")]), vec![]);
    }

    #[test]
    fn parse_vdf_keeps_non_ascii_names() {
        let data = parse_vdf(r#""name" "Pokémon \\ ção""#).unwrap();
        assert_eq!(data.get("name"), Some(&text("Pokémon \\ ção")));
    }

    #[test]
    fn tools_are_matched_as_words() {
        assert!(is_tool("Proton 9.0") && is_tool("Proton") && is_tool("SteamVR"));
        assert!(!is_tool("Protonaut") && !is_tool("Last Epoch"));
    }

    #[test]
    fn lutris_games_come_from_the_top_level_name_of_each_config() {
        let dir = tempfile::tempdir().unwrap();
        let games = dir.path().join("lutris/games");
        std::fs::create_dir_all(&games).unwrap();
        let write = |file: &str, text: &str| std::fs::write(games.join(file), text).unwrap();
        write(
            "battlenet-1.yml",
            "game:\n  exe: x.exe\n  name: nested, not this\ngame_slug: battlenet\nname: Battle.net\n",
        );
        write("quoted-2.yml", "name: 'Path of Exile: ''Settlers'''\n");
        write("double-3.yml", "name: \"Grim \\\"Dawn\\\"\"\n");
        write("noname-4.yml", "game_slug: x\n");
        write("notes.txt", "name: Not a game\n");
        let found = installed_lutris_games(&[dir.path().join("lutris")]);
        let names: Vec<&str> = found.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Battle.net", "Grim \"Dawn\"", "Path of Exile: 'Settlers'"]
        );
        // Lutris/umu games share the class steam_app_default: the name is
        // matched against the window title too
        assert_eq!(found[0].matches, vec!["Battle.net"]);
    }

    #[test]
    fn a_game_in_both_stores_is_listed_once_from_steam() {
        let steam = vec![Game {
            name: "Last Epoch".into(),
            matches: vec!["steam_app_899770".into()],
        }];
        let lutris = vec![
            Game {
                name: "last epoch".into(),
                matches: vec!["last epoch".into()],
            },
            Game {
                name: "Battle.net".into(),
                matches: vec!["Battle.net".into()],
            },
        ];
        let all = merge_games(steam, lutris);
        let names: Vec<&str> = all.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["Battle.net", "Last Epoch"]);
        assert_eq!(all[1].matches, vec!["steam_app_899770"]);
    }
}
