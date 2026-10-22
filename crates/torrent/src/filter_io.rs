//! Filter export (8.8): Seiton XML, Seiton JSON and Taiga's share string. Seiton does not
//! import filters (#153).

use crate::filter::Filter;
use crate::util::xml_escape;
use base64::Engine;
use serde::Serialize;
use std::io::Write;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FilterIoError {
    #[error("The filters are too large for a share string; save them to a file instead.")]
    TooLarge,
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

#[derive(Serialize)]
struct JsonCondition {
    element: String,
    operator: String,
    value: String,
}

#[derive(Serialize)]
struct JsonFilter {
    name: String,
    enabled: bool,
    action: String,
    #[serde(rename = "match")]
    match_mode: String,
    option: String,
    anime: Vec<u32>,
    conditions: Vec<JsonCondition>,
}

#[derive(Serialize)]
struct JsonFile {
    version: u32,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::default_filters;
    use crate::model::MediaId;
    use std::io::Read;

    #[test]
    fn exports() {
        let mut fs = default_filters();
        fs[0].anime_ids = vec![MediaId(154587)];
        fs[1].name = "a \"quoted\" & <name>".into();
        let x = export_xml(&fs);
        assert!(x.starts_with("<filters version=\"1\" service=\"anilist\">"));
        assert!(x.contains("<anime id=\"154587\"/>"));
        assert!(x.contains("name=\"a &quot;quoted&quot; &amp; &lt;name&gt;\""));
        assert_eq!(x.matches("<item ").count(), fs.len());
        let j: serde_json::Value = serde_json::from_str(&export_json(&fs)).unwrap();
        assert_eq!(j["service"], "anilist");
        assert_eq!(j["filters"].as_array().unwrap().len(), fs.len());
        assert_eq!(j["filters"][0]["anime"][0], 154587);
    }

    #[test]
    fn share_string_layout() {
        let fs = default_filters();
        let s = encode_share_string(&fs, "Seiton").unwrap();
        let b = base64::engine::general_purpose::STANDARD.decode(s).unwrap();
        assert_eq!(&b[..4], b"TAI\x01");
        assert_eq!(u16::from_le_bytes([b[4], b[5]]), 6);
        assert_eq!(&b[6..12], b"Seiton");
        let z = u16::from_le_bytes([b[12], b[13]]) as usize;
        let xml_len = u16::from_le_bytes([b[14], b[15]]) as usize;
        let mut out = String::new();
        flate2::read::ZlibDecoder::new(&b[16..16 + z])
            .read_to_string(&mut out)
            .unwrap();
        assert_eq!(out.len(), xml_len);
        assert_eq!(out, export_xml(&fs));
        let big = "x".repeat(70_000);
        assert_eq!(
            encode_raw(big.as_bytes(), "m"),
            Err(FilterIoError::TooLarge)
        );
    }
}
