//! The profiles directory as the GUI sees it: list, create, edit, rename, delete.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use linmbc_core::profile::{Profile, load, save};

/// File stem for a profile name: "Path of Exile 2" -> "path-of-exile-2".
pub fn slug(name: &str) -> String {
    let text: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let mut collapsed = String::new();
    for c in text.chars() {
        if !(c == '-' && collapsed.ends_with('-')) {
            collapsed.push(c);
        }
    }
    let trimmed = collapsed.trim_matches('-');
    if trimmed.is_empty() {
        "profile".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[derive(Debug, Clone)]
pub struct ProfileStore {
    directory: PathBuf,
}

impl ProfileStore {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Valid profiles by name; broken files are skipped (the daemon logs them).
    pub fn list(&self) -> BTreeMap<String, Profile> {
        self.scan()
            .into_iter()
            .map(|(name, (_, profile))| (name, profile))
            .collect()
    }

    /// Create, or (with `previous_name`) edit/rename in place.
    pub fn save(&self, profile: &Profile, previous_name: Option<&str>) -> Result<PathBuf, String> {
        let entries = self.scan();
        let exists = |name: &str| format!("profile '{name}' already exists");
        let path = if let Some((previous, (path, _))) =
            previous_name.and_then(|p| entries.get(p).map(|e| (p, e)))
        {
            if profile.name != previous && entries.contains_key(&profile.name) {
                return Err(exists(&profile.name));
            }
            path.clone()
        } else {
            if entries.contains_key(&profile.name) {
                return Err(exists(&profile.name));
            }
            self.free_path(&slug(&profile.name))
        };
        save(profile, &path).map_err(|e| e.0)?;
        Ok(path)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let entries = self.scan();
        let (path, _) = entries
            .get(name)
            .ok_or_else(|| format!("no profile '{name}'"))?;
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn scan(&self) -> BTreeMap<String, (PathBuf, Profile)> {
        let mut paths: Vec<PathBuf> =
            std::fs::read_dir(&self.directory).map_or_default(|entries| {
                entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                    .collect()
            });
        paths.sort();
        let mut entries = BTreeMap::new();
        for path in paths {
            if let Ok(profile) = load(&path) {
                entries
                    .entry(profile.name.clone())
                    .or_insert((path, profile));
            }
        }
        entries
    }

    fn free_path(&self, stem: &str) -> PathBuf {
        let at = |name: String| self.directory.join(name);
        let mut path = at(format!("{stem}.toml"));
        let mut n = 2;
        while path.exists() {
            path = at(format!("{stem}-{n}.toml"));
            n += 1;
        }
        path
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use linmbc_core::keys::code::{BTN_EXTRA, BTN_SIDE, KEY_1, KEY_E};
    use linmbc_core::profile::Action;

    use super::*;

    fn named(name: &str) -> Profile {
        Profile {
            name: name.into(),
            ..Profile::default()
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| {
                std::path::Path::new(n)
                    .extension()
                    .is_some_and(|x| x == "toml")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Path of Exile 2"), "path-of-exile-2");
        assert_eq!(slug("Diablo IV: ção!"), "diablo-iv-ção");
        assert_eq!(slug("???"), "profile");
    }

    #[test]
    fn list_reads_profiles_and_skips_broken() {
        let dir = tempfile::tempdir().unwrap();
        save(&named("A"), &dir.path().join("a.toml")).unwrap();
        std::fs::write(dir.path().join("broken.toml"), "name = ").unwrap();
        let store = ProfileStore::new(dir.path().into());
        assert_eq!(store.list().keys().collect::<Vec<_>>(), vec!["A"]);
    }

    #[test]
    fn save_new_profile_creates_file_from_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        let profile = Profile {
            name: "Last Epoch".into(),
            buttons: BTreeMap::from([(BTN_SIDE, Action::hold(vec![KEY_1]))]),
            ..Profile::default()
        };
        store.save(&profile, None).unwrap();
        assert_eq!(load(&dir.path().join("last-epoch.toml")).unwrap(), profile);
    }

    #[test]
    fn save_does_not_overwrite_another_profile_with_same_slug() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        store.save(&named("Game"), None).unwrap();
        store.save(&named("game"), None).unwrap();
        assert_eq!(files(dir.path()), vec!["game-2.toml", "game.toml"]);
    }

    #[test]
    fn edit_keeps_file_and_rename_moves_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        store.save(&named("Old"), None).unwrap();
        let renamed = Profile {
            name: "New".into(),
            buttons: BTreeMap::from([(BTN_EXTRA, Action::hold(vec![KEY_E]))]),
            ..Profile::default()
        };
        store.save(&renamed, Some("Old")).unwrap();
        assert_eq!(store.list().keys().collect::<Vec<_>>(), vec!["New"]);
        assert_eq!(files(dir.path()), vec!["old.toml"]);
    }

    #[test]
    fn rename_onto_existing_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        store.save(&named("A"), None).unwrap();
        store.save(&named("B"), None).unwrap();
        assert!(
            store
                .save(&named("A"), Some("B"))
                .unwrap_err()
                .contains("already exists")
        );
        assert!(
            store
                .save(&named("A"), None)
                .unwrap_err()
                .contains("already exists")
        );
    }

    #[test]
    fn delete_removes_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(dir.path().into());
        store.save(&named("A"), None).unwrap();
        store.delete("A").unwrap();
        assert!(store.list().is_empty());
        assert_eq!(files(dir.path()), Vec::<String>::new());
    }
}
