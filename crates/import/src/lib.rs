//! seiton-import: bring existing Taiga data into Seiton (SHELL-14).
//!
//! Sources, all read-only:
//! * Taiga v1 (`data/` folder): `user/<name>@anilist/anime.xml` (list), `.../history.xml`
//!   (watch log + unsent queue), `settings.xml` (folders, per-anime folder/synonyms,
//!   application and update options), `db/anime.xml` (cached titles, for offline display).
//! * Taiga v2 (Qt): `settings.json` / `accounts.json` where the keys map. The v2 list lives in
//!   `media.sqlite`, which is not read.
//!
//! Parsing ([`parse`]) and the merge decisions ([`plan`]) are pure and unit-tested; [`read_dir`]
//! reads the files, and [`apply`] writes a plan into the store (list edits go through
//! `Store::apply_edit`, so they are queued for AniList like any other edit).

pub mod parse;
mod plan;

use std::path::{Path, PathBuf};

pub use parse::{
    TaigaAnimeSettings, TaigaEntry, TaigaHistory, TaigaHistoryItem, TaigaQueueItem, TaigaSettings,
};
pub use plan::{ImportPlan, ImportSummary, apply, apply_settings, plan};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0} is not a Taiga data folder (no settings.xml, settings.json or user folder)")]
    NotTaiga(PathBuf),
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{file}: {message}")]
    Parse { file: String, message: String },
    #[error(transparent)]
    Store(#[from] seiton_store::StoreError),
}

pub type Result<T> = std::result::Result<T, ImportError>;

/// Everything read from a Taiga folder.
#[derive(Clone, Debug, Default)]
pub struct TaigaData {
    /// Taiga data folder that was read.
    pub root: PathBuf,
    /// AniList user whose list was read (`<name>` of `user/<name>@anilist`).
    pub user: Option<String>,
    pub list: Vec<TaigaEntry>,
    pub history: TaigaHistory,
    pub settings: Option<TaigaSettings>,
    /// Cached metadata of AniList anime (titles for offline display).
    pub anime: Vec<seiton_core::Anime>,
    /// Non-fatal problems (unreadable optional files, other services' lists).
    pub warnings: Vec<String>,
}

/// The Taiga data folder for a user's pick: the folder itself, or its `data` subfolder (the
/// Taiga program folder was picked).
pub fn locate(dir: &Path) -> Option<PathBuf> {
    let is_data = |d: &Path| {
        d.join("settings.xml").is_file()
            || d.join("settings.json").is_file()
            || d.join("user").is_dir()
    };
    [dir.to_path_buf(), dir.join("data")]
        .into_iter()
        .find(|d| is_data(d))
}

/// `user/<name>@<service>` folders: (name, service, path), sorted by name.
pub fn user_dirs(data: &Path) -> Vec<(String, String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(data.join("user")) else {
        return Vec::new();
    };
    let mut users: Vec<_> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let (user, service) = name.rsplit_once('@')?;
            Some((user.to_owned(), service.to_lowercase(), e.path()))
        })
        .collect();
    users.sort();
    users
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ImportError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Read a Taiga folder. `utc_offset_secs` converts the local times in `history.xml`.
pub fn read_dir(dir: &Path, utc_offset_secs: i32) -> Result<TaigaData> {
    let root = locate(dir).ok_or_else(|| ImportError::NotTaiga(dir.to_path_buf()))?;
    let mut data = TaigaData {
        root: root.clone(),
        ..Default::default()
    };
    let users = user_dirs(&root);
    for (name, service, _) in &users {
        if service != "anilist" {
            data.warnings.push(format!(
                "Skipped the {service} list of {name}: Seiton only uses AniList."
            ));
        }
    }
    let file_err = |file: &str, e: String| ImportError::Parse {
        file: file.to_owned(),
        message: e,
    };
    if let Some((name, _, path)) = users.iter().find(|(_, s, _)| s == "anilist") {
        data.user = Some(name.clone());
        if let Some(xml) = read_text(&path.join("anime.xml"))? {
            data.list = parse::parse_list(&xml).map_err(|e| file_err("anime.xml", e))?;
        }
        if let Some(xml) = read_text(&path.join("history.xml"))? {
            match parse::parse_history(&xml, utc_offset_secs) {
                Ok(h) => data.history = h,
                Err(e) => data.warnings.push(format!("history.xml: {e}")),
            }
        }
    }
    if let Some(xml) = read_text(&root.join("settings.xml"))? {
        data.settings =
            Some(parse::parse_settings_xml(&xml).map_err(|e| file_err("settings.xml", e))?);
    } else if let Some(json) = read_text(&root.join("settings.json"))? {
        let accounts = read_text(&root.join("accounts.json"))?;
        data.settings = Some(
            parse::parse_settings_json(&json, accounts.as_deref())
                .map_err(|e| file_err("settings.json", e))?,
        );
        if root.join("media.sqlite").is_file() {
            data.warnings
                .push("The Taiga 2 list (media.sqlite) is not imported; synchronize it with AniList first.".into());
        }
    }
    if let Some(xml) = read_text(&root.join("db").join("anime.xml"))? {
        match parse::parse_anime_db(&xml) {
            Ok(a) => data.anime = a,
            Err(e) => data.warnings.push(format!("db/anime.xml: {e}")),
        }
    }
    if data.user.is_none() && data.settings.is_none() {
        return Err(ImportError::NotTaiga(dir.to_path_buf()));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn reads_a_v1_folder_from_the_program_folder() {
        let data = read_dir(&fixtures().join("v1"), 0).unwrap();
        assert!(data.root.ends_with("data"));
        assert_eq!(data.user.as_deref(), Some("tester"));
        assert_eq!(data.list.len(), 4, "status 0 is skipped");
        assert_eq!(data.history.items.len(), 3);
        assert_eq!(data.history.queue.len(), 3);
        assert_eq!(data.anime.len(), 1);
        let s = data.settings.unwrap();
        assert_eq!(s.library_folders.len(), 2);
        assert!(data.warnings.iter().any(|w| w.contains("myanimelist")));
    }

    #[test]
    fn reads_v2_settings() {
        let data = read_dir(&fixtures().join("v2"), 0).unwrap();
        assert!(data.list.is_empty());
        let s = data.settings.unwrap();
        assert_eq!(s.anilist_username.as_deref(), Some("tester2"));
        assert_eq!(s.library_folders, [PathBuf::from("/home/me/Anime")]);
    }

    #[test]
    fn other_folders_are_rejected() {
        assert!(matches!(
            read_dir(&fixtures().join("v1/data/db"), 0),
            Err(ImportError::NotTaiga(_))
        ));
    }
}
