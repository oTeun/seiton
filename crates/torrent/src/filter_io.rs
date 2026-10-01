//! Filter import/export (8.8): Taiga XML, Seiton JSON and Taiga's share string.

use crate::filter::{Condition, DiscardOption, Element, Filter, FilterAction, MatchMode, Operator};
use crate::model::MediaId;
use crate::util::xml_escape;
use crate::xml;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FilterIoError {
    #[error(
        "Could not parse the filter string. It may be missing characters, or encoded with an incompatible version of the application."
    )]
    BadShareString,
    #[error("The filters are too large for a share string; save them to a file instead.")]
    TooLarge,
    #[error("Could not read the filter file: {0}")]
    BadFile(String),
}

/// Result of an import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportResult {
    pub filters: Vec<Filter>,
    /// User-visible warnings (rejected filters, dropped MyAnimeList ids...).
    pub warnings: Vec<String>,
    /// Number of filters that referenced anime by foreign (MyAnimeList) ids.
    pub foreign_scoped: usize,
}

fn as_bool(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

/// Import Taiga/Seiton filter XML (`<filters>` wrapper or bare `<item>` fragments).
pub fn import_xml(text: &str) -> ImportResult {
    let doc = xml::parse(text);
    let (items, anilist): (Vec<&xml::Element>, bool) = match doc.child("filters") {
        Some(w) => (
            w.children_named("item").collect(),
            w.attr("service")
                .is_some_and(|s| s.eq_ignore_ascii_case("anilist")),
        ),
        None => (doc.children_named("item").collect(), false),
    };
    let mut out = ImportResult::default();
    for it in items {
        let name = it.attr("name").unwrap_or_default().to_string();
        let parsed = (|| {
            let action = FilterAction::from_shortcode(it.attr("action")?)?;
            let match_mode = MatchMode::from_shortcode(it.attr("match").unwrap_or("all"))?;
            let option = DiscardOption::from_shortcode(it.attr("option").unwrap_or("default"))?;
            let mut conditions = Vec::new();
            for c in it.children_named("condition") {
                conditions.push(Condition {
                    element: Element::from_shortcode(c.attr("element")?)?,
                    op: Operator::from_shortcode(c.attr("operator")?)?,
                    value: c.attr("value").unwrap_or_default().to_string(),
                });
            }
            let anime_ids: Vec<MediaId> = it
                .children_named("anime")
                .filter_map(|a| a.attr("id")?.trim().parse().ok().map(MediaId))
                .collect();
            Some(Filter {
                id: 0,
                name: name.clone(),
                enabled: it.attr("enabled").is_none_or(as_bool),
                action,
                match_mode,
                option,
                anime_ids,
                conditions,
            })
        })();
        match parsed {
            Some(f) => out.filters.push(f.normalized()),
            None => out.warnings.push(format!(
                "Skipped filter \"{name}\": invalid action, option or condition."
            )),
        }
    }
    if !anilist {
        foreign(&mut out);
    }
    out
}

/// D-21: anime ids of non-AniList files are dropped; prefer filters that lose their scope
/// would turn weak, so they are imported disabled.
fn foreign(out: &mut ImportResult) {
    for f in &mut out.filters {
        if f.anime_ids.is_empty() {
            continue;
        }
        out.foreign_scoped += 1;
        f.anime_ids.clear();
        if f.action == FilterAction::Prefer {
            f.enabled = false;
        }
    }
    if out.foreign_scoped > 0 {
        out.warnings.push(format!(
            "{} filters reference anime by MyAnimeList ID. They were imported without anime restrictions.",
            out.foreign_scoped
        ));
    }
}

/// Seiton XML export (`<filters version="1" service="anilist">`).
pub fn export_xml(filters: &[Filter]) -> String {
    let mut s = String::from("<filters version=\"1\" service=\"anilist\">\n");
    for f in filters {
        s.push_str(&item_xml(f));
    }
    s.push_str("</filters>\n");
    s
}

fn item_xml(f: &Filter) -> String {
    let mut s = format!(
        "<item action=\"{}\" match=\"{}\" option=\"{}\" enabled=\"{}\" name=\"{}\">",
        f.action.shortcode(),
        f.match_mode.shortcode(),
        f.option.shortcode(),
        f.enabled,
        xml_escape(&f.name)
    );
    for a in &f.anime_ids {
        s.push_str(&format!("<anime id=\"{}\"/>", a.0));
    }
    for c in &f.conditions {
        s.push_str(&format!(
            "<condition element=\"{}\" operator=\"{}\" value=\"{}\"/>",
            c.element.shortcode(),
            c.op.shortcode(),
            xml_escape(&c.value)
        ));
    }
    s.push_str("</item>\n");
    s
}

#[derive(Serialize, Deserialize)]
struct JsonCondition {
    element: String,
    operator: String,
    value: String,
}

#[derive(Serialize, Deserialize)]
struct JsonFilter {
    name: String,
    #[serde(default = "yes")]
    enabled: bool,
    action: String,
    #[serde(rename = "match", default = "all")]
    match_mode: String,
    #[serde(default = "default_opt")]
    option: String,
    #[serde(default)]
    anime: Vec<u32>,
    #[serde(default)]
    conditions: Vec<JsonCondition>,
}

fn yes() -> bool {
    true
}
fn all() -> String {
    "all".into()
}
fn default_opt() -> String {
    "default".into()
}

#[derive(Serialize, Deserialize)]
struct JsonFile {
    version: u32,
    #[serde(default)]
    service: String,
    filters: Vec<JsonFilter>,
}

/// Seiton JSON export.
pub fn export_json(filters: &[Filter]) -> String {
    let file = JsonFile {
        version: 1,
        service: "anilist".into(),
        filters: filters
            .iter()
            .map(|f| JsonFilter {
                name: f.name.clone(),
                enabled: f.enabled,
                action: f.action.shortcode().into(),
                match_mode: f.match_mode.shortcode().into(),
                option: f.option.shortcode().into(),
                anime: f.anime_ids.iter().map(|a| a.0).collect(),
                conditions: f
                    .conditions
                    .iter()
                    .map(|c| JsonCondition {
                        element: c.element.shortcode().into(),
                        operator: c.op.shortcode().into(),
                        value: c.value.clone(),
                    })
                    .collect(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// Seiton JSON import.
pub fn import_json(text: &str) -> Result<ImportResult, FilterIoError> {
    let file: JsonFile =
        serde_json::from_str(text).map_err(|e| FilterIoError::BadFile(e.to_string()))?;
    let mut out = ImportResult::default();
    for jf in file.filters {
        let parsed = (|| {
            let mut conditions = Vec::new();
            for c in &jf.conditions {
                conditions.push(Condition {
                    element: Element::from_shortcode(&c.element)?,
                    op: Operator::from_shortcode(&c.operator)?,
                    value: c.value.clone(),
                });
            }
            Some(Filter {
                id: 0,
                name: jf.name.clone(),
                enabled: jf.enabled,
                action: FilterAction::from_shortcode(&jf.action)?,
                match_mode: MatchMode::from_shortcode(&jf.match_mode)?,
                option: DiscardOption::from_shortcode(&jf.option)?,
                anime_ids: jf.anime.iter().map(|&a| MediaId(a)).collect(),
                conditions,
            })
        })();
        match parsed {
            Some(f) => out.filters.push(f.normalized()),
            None => out.warnings.push(format!(
                "Skipped filter \"{}\": invalid action, option or condition.",
                jf.name
            )),
        }
    }
    if !file.service.eq_ignore_ascii_case("anilist") {
        foreign(&mut out);
    }
    Ok(out)
}

/// Encode the share string (`StringCoder`). The payload is the Seiton XML.
pub fn encode_share_string(filters: &[Filter], meta: &str) -> Result<String, FilterIoError> {
    let xml = export_xml(filters);
    encode_raw(xml.as_bytes(), meta)
}

fn encode_raw(xml: &[u8], meta: &str) -> Result<String, FilterIoError> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(xml).map_err(|_| FilterIoError::TooLarge)?;
    let z = enc.finish().map_err(|_| FilterIoError::TooLarge)?;
    let u16len = |n: usize| u16::try_from(n).map_err(|_| FilterIoError::TooLarge);
    let mut b = b"TAI".to_vec();
    b.push(1);
    b.extend_from_slice(&u16len(meta.len())?.to_le_bytes());
    b.extend_from_slice(meta.as_bytes());
    b.extend_from_slice(&u16len(z.len())?.to_le_bytes());
    b.extend_from_slice(&u16len(xml.len())?.to_le_bytes());
    b.extend_from_slice(&z);
    Ok(base64::engine::general_purpose::STANDARD.encode(b))
}

/// Decode a share string to its XML payload.
pub fn decode_share_string_xml(text: &str) -> Result<String, FilterIoError> {
    let bad = || FilterIoError::BadShareString;
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return Err(bad());
    }
    let b = base64::engine::general_purpose::STANDARD
        .decode(text.as_bytes())
        .map_err(|_| bad())?;
    if b.len() < 3 + 1 + 2 + 2 + 2 || &b[..3] != b"TAI" || b[3] != 1 {
        return Err(bad());
    }
    let rd = |at: usize| -> Result<usize, FilterIoError> {
        Ok(
            u16::from_le_bytes([*b.get(at).ok_or_else(bad)?, *b.get(at + 1).ok_or_else(bad)?])
                as usize,
        )
    };
    let meta_len = rd(4)?;
    let mut p = 6 + meta_len;
    let data_len = rd(p)?;
    let xml_len = rd(p + 2)?;
    p += 4;
    if data_len == 0 || xml_len == 0 || b.len() < p + data_len {
        return Err(bad());
    }
    let mut dec = flate2::read::ZlibDecoder::new(&b[p..p + data_len]);
    let mut out = Vec::new();
    dec.by_ref()
        .take(65_536)
        .read_to_end(&mut out)
        .map_err(|_| bad())?;
    if out.len() != xml_len {
        return Err(bad());
    }
    String::from_utf8(out).map_err(|_| bad())
}

/// Decode a share string to filters.
pub fn decode_share_string(text: &str) -> Result<ImportResult, FilterIoError> {
    Ok(import_xml(&decode_share_string_xml(text)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::default_filters;

    const APPENDIX_C: &str = include_str!("../tests/fixtures/default_filters.xml");

    #[test]
    fn appendix_c_matches_presets() {
        let r = import_xml(APPENDIX_C);
        assert!(r.warnings.is_empty());
        assert_eq!(r.filters, default_filters());
    }

    #[test]
    fn round_trips() {
        let mut fs = default_filters();
        fs[0].anime_ids = vec![MediaId(154587)];
        fs[1].name = "a \"quoted\" & <name>".into();
        assert_eq!(import_xml(&export_xml(&fs)).filters, fs);
        assert_eq!(import_json(&export_json(&fs)).unwrap().filters, fs);
        let s = encode_share_string(&fs, "Seiton 0.1.0").unwrap();
        assert_eq!(decode_share_string(&s).unwrap().filters, fs);
    }

    #[test]
    fn foreign_and_invalid() {
        let x = r#"<item action="prefer" match="all" name="[Fansub] X"><anime id="1"/><condition element="episode_group" operator="equals" value="G"/></item>
<item action="bogus" name="Bad"/>"#;
        let r = import_xml(x);
        assert_eq!(r.filters.len(), 1);
        assert!(r.filters[0].anime_ids.is_empty());
        assert!(!r.filters[0].enabled);
        assert_eq!(r.foreign_scoped, 1);
        assert_eq!(r.warnings.len(), 2);
        // enabled missing = enabled (D-20)
        let r = import_xml(
            r#"<item action="discard" name="x"><condition element="file_title" operator="contains" value="a"/></item>"#,
        );
        assert!(r.filters[0].enabled);
    }

    #[test]
    fn share_string_failures() {
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        for s in [
            String::new(),
            "!!!not base64".into(),
            enc(b"TAX\x01\x00\x00\x01\x00\x01\x00x"),
            enc(b"TAI\x02\x00\x00\x01\x00\x01\x00x"),
            enc(b"TAI\x01\x00"),
            enc(b"TAI\x01\x00\x00\x00\x00\x05\x00"),
            enc(b"TAI\x01\x00\x00\x03\x00\x05\x00abc"),
        ] {
            assert_eq!(
                decode_share_string(&s),
                Err(FilterIoError::BadShareString),
                "{s}"
            );
        }
        // inflated size mismatch
        let good = encode_raw(b"<item/>", "m").unwrap();
        let mut raw = base64::engine::general_purpose::STANDARD
            .decode(good)
            .unwrap();
        let at = 4 + 2 + 1 + 2;
        raw[at] = 99;
        assert_eq!(
            decode_share_string(&enc(&raw)),
            Err(FilterIoError::BadShareString)
        );
        let big = "x".repeat(70_000);
        assert_eq!(
            encode_raw(big.as_bytes(), "m"),
            Err(FilterIoError::TooLarge)
        );
    }
}
