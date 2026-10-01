//! SHELL-13: localization. Gettext-style: the English text is the key, so a string without a
//! translation (or with no language chosen) shows as written and pages can adopt [`tr`]
//! gradually. A catalog is a flat JSON object, `{"_language": "Nederlands", "Play next
//! episode": "Volgende aflevering afspelen", ...}`; placeholders are `{name}` (see [`trf`]).
//! Catalogs ship in `locales/` and users can add or override them in `<data dir>/locales/`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::RwLock;

use gpui::SharedString;

/// Catalogs compiled into the binary: (code, JSON).
const BUNDLED: &[(&str, &str)] = &[("nl", include_str!("../../../locales/nl.json"))];

/// A parsed translation catalog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    /// Language code (`nl`), from the file name.
    pub code: String,
    /// Display name from `_language`, else the code.
    pub name: String,
    map: HashMap<String, String>,
}

impl Catalog {
    /// Parse a catalog. Keys starting with `_` are metadata; empty translations are skipped.
    pub fn parse(code: &str, json: &str) -> Result<Catalog, String> {
        let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let obj = value
            .as_object()
            .ok_or_else(|| "a catalog must be a JSON object".to_string())?;
        let mut map = HashMap::with_capacity(obj.len());
        let mut name = code.to_string();
        for (k, v) in obj {
            let Some(v) = v.as_str() else { continue };
            if k == "_language" {
                name = v.to_string();
            } else if !k.starts_with('_') && !v.is_empty() {
                map.insert(k.clone(), v.to_string());
            }
        }
        Ok(Catalog {
            code: code.to_string(),
            name,
            map,
        })
    }

    pub fn get(&self, english: &str) -> Option<&str> {
        self.map.get(english).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

static ACTIVE: RwLock<Option<Catalog>> = RwLock::new(None);

/// Translate `english` into the active language.
pub fn tr(english: &'static str) -> SharedString {
    match ACTIVE
        .read()
        .ok()
        .as_ref()
        .and_then(|c| c.as_ref()?.get(english))
    {
        Some(t) => SharedString::from(t.to_string()),
        None => SharedString::new_static(english),
    }
}

/// [`tr`] for text that is not `'static` (built at runtime).
pub fn tr_owned(english: &str) -> String {
    ACTIVE
        .read()
        .ok()
        .as_ref()
        .and_then(|c| c.as_ref()?.get(english).map(str::to_string))
        .unwrap_or_else(|| english.to_string())
}

/// Translate, then fill `{name}` placeholders: `trf("{n} episodes", &[("n", "12")])`.
pub fn trf(english: &str, args: &[(&str, &str)]) -> String {
    let mut s = tr_owned(english);
    for (k, v) in args {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// The active language code, `""` for English.
pub fn active_language() -> String {
    ACTIVE
        .read()
        .ok()
        .and_then(|c| c.as_ref().map(|c| c.code.clone()))
        .unwrap_or_default()
}

/// Languages to offer: English, the bundled catalogs and `*.json` in `user_dir`, as
/// `(code, name)` sorted by name with English first. A user file overrides a bundled code.
pub fn available(user_dir: Option<&Path>) -> Vec<(String, String)> {
    let mut by_code: HashMap<String, String> = HashMap::new();
    for (code, json) in BUNDLED {
        if let Ok(c) = Catalog::parse(code, json) {
            by_code.insert(c.code, c.name);
        }
    }
    for (code, json) in user_catalogs(user_dir) {
        if let Ok(c) = Catalog::parse(&code, &json) {
            by_code.insert(c.code, c.name);
        }
    }
    let mut out: Vec<(String, String)> = by_code.into_iter().collect();
    out.sort_by_key(|a| a.1.to_lowercase());
    out.insert(0, (String::new(), "English".to_string()));
    out
}

fn user_catalogs(dir: Option<&Path>) -> Vec<(String, String)> {
    let Some(rd) = dir.and_then(|d| std::fs::read_dir(d).ok()) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? != "json" {
                return None;
            }
            let code = p.file_stem()?.to_str()?.to_string();
            Some((code, std::fs::read_to_string(&p).ok()?))
        })
        .collect()
}

/// Activate `code` (`""` = English): a user catalog in `user_dir` wins over the bundled one,
/// and a user catalog only overriding some strings falls back to the bundled ones.
/// Returns an error text for an unreadable catalog; English stays active then.
pub fn set_language(code: &str, user_dir: Option<&Path>) -> Result<(), String> {
    let catalog = if code.is_empty() {
        None
    } else {
        let bundled = BUNDLED
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(c, json)| Catalog::parse(c, json))
            .transpose()?;
        let user = user_catalogs(user_dir)
            .into_iter()
            .find(|(c, _)| c == code)
            .map(|(c, json)| Catalog::parse(&c, &json))
            .transpose()?;
        match (bundled, user) {
            (Some(mut b), Some(u)) => {
                b.map.extend(u.map);
                if u.name != u.code {
                    b.name = u.name;
                }
                Some(b)
            }
            (b, u) => Some(
                u.or(b)
                    .ok_or_else(|| format!("No catalog for language \"{code}\""))?,
            ),
        }
    };
    if let Ok(mut a) = ACTIVE.write() {
        *a = catalog;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_skips_metadata_and_empty() {
        let c = Catalog::parse("xx", r#"{"_language":"Test","A":"B","C":"","_note":"x"}"#).unwrap();
        assert_eq!(c.name, "Test");
        assert_eq!(c.get("A"), Some("B"));
        assert_eq!(c.get("C"), None);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn bundled_catalogs_parse() {
        for (code, json) in BUNDLED {
            let c = Catalog::parse(code, json).unwrap();
            assert!(!c.is_empty(), "{code}");
        }
        let langs = available(None);
        assert_eq!(langs[0], (String::new(), "English".to_string()));
        assert!(langs.iter().any(|(c, _)| c == "nl"));
    }

    #[test]
    fn translate_and_fall_back() {
        let dir = std::env::temp_dir().join(format!("seiton-i18n-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("zz.json"),
            r#"{"_language":"Zed","Settings":"Zettings","{n} episodes":"{n} eps"}"#,
        )
        .unwrap();
        set_language("zz", Some(&dir)).unwrap();
        assert_eq!(tr("Settings"), "Zettings");
        assert_eq!(tr("Untranslated"), "Untranslated");
        assert_eq!(trf("{n} episodes", &[("n", "12")]), "12 eps");
        assert_eq!(active_language(), "zz");
        assert!(set_language("missing", Some(&dir)).is_err());
        set_language("", None).unwrap();
        assert_eq!(tr("Settings"), "Settings");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
