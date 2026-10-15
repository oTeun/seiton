// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Runs habari's golden test data (MATCH-02; `test/data.json`, 218 cases) against the Rust port.
//!
//! Every field of every case is compared; a failure prints a readable diff of all differing
//! fields for all failing cases.

use seiton_parse::{Metadata, parse};
use std::fmt::Write as _;
use std::time::Instant;

const DATA: &str = include_str!("data/data.json");

fn load() -> Vec<Metadata> {
    serde_json::from_str(DATA).expect("data.json deserializes into Metadata")
}

/// Golden files whose list fields hold the right elements in a different order than habari
/// actually produces (habari's own test uses testify's `ElementsMatch`, i.e. ignores order).
/// Verified against habari v0.1.12 itself: it returns the same order as this port.
const ORDER_ONLY_DIFFERENCES: [&str; 3] = [
    "Hyouka (2012) [Season 1+OVA] [BD 1080p HEVC OPUS] [Dual-Audio]",
    "Hyouka (2012) S1-2 [BD 1080p HEVC OPUS] [Dual-Audio]",
    "Jujutsu Kaisen S03E02 One More Time 1080p NF WEB-DL AAC2.0 H 264-VARYG (Jujutsu Kaisen: Shimetsu Kaiyuu - Zenpen, Multi-Subs)",
];

fn sorted(v: &[String]) -> Vec<&String> {
    let mut v: Vec<&String> = v.iter().collect();
    v.sort();
    v
}

/// Field-by-field comparison; returns human readable differences. With `ordered == false`
/// list fields are compared as multisets (like habari's test).
fn diff(expected: &Metadata, got: &Metadata, ordered: bool) -> Vec<String> {
    let mut out = Vec::new();
    macro_rules! cmp {
        ($($f:ident),* $(,)?) => {$(
            if !fields_equal(&expected.$f, &got.$f, ordered) {
                out.push(format!(
                    "  {:<22} expected {:?}\n  {:<22} got      {:?}",
                    stringify!($f), expected.$f, "", got.$f
                ));
            }
        )*};
    }
    cmp!(
        season_number,
        part_number,
        title,
        formatted_title,
        anime_type,
        year,
        audio_term,
        device_compatibility,
        episode_number,
        other_episode_number,
        episode_number_alt,
        episode_title,
        file_checksum,
        file_extension,
        file_name,
        language,
        release_group,
        release_information,
        release_version,
        source,
        subtitles,
        video_resolution,
        video_term,
        volume_number,
    );
    out
}

trait Field {
    fn same(&self, other: &Self, ordered: bool) -> bool;
}

impl Field for String {
    fn same(&self, other: &Self, _ordered: bool) -> bool {
        self == other
    }
}

impl Field for Vec<String> {
    fn same(&self, other: &Self, ordered: bool) -> bool {
        if ordered {
            self == other
        } else {
            sorted(self) == sorted(other)
        }
    }
}

fn fields_equal<T: Field>(a: &T, b: &T, ordered: bool) -> bool {
    a.same(b, ordered)
}

#[test]
fn golden_data_has_218_cases() {
    assert_eq!(load().len(), 218);
}

#[test]
fn habari_golden_data() {
    let cases = load();
    let mut report = String::new();
    let mut failed = 0;
    for expected in &cases {
        let got = parse(&expected.file_name);
        let d = diff(expected, &got, false);
        if !d.is_empty() {
            failed += 1;
            writeln!(report, "\n{}", expected.file_name).unwrap();
            for line in d {
                writeln!(report, "{line}").unwrap();
            }
        }
    }
    assert!(
        failed == 0,
        "{failed}/{} cases differ from habari's golden data:{report}",
        cases.len()
    );
}

/// Exactly the documented cases differ from the golden files when order matters.
#[test]
fn golden_data_order_only_differences_are_known() {
    let mut differing = Vec::new();
    for expected in load() {
        let got = parse(&expected.file_name);
        if !diff(&expected, &got, true).is_empty() {
            differing.push(expected.file_name);
        }
    }
    assert_eq!(differing, ORDER_ONLY_DIFFERENCES);
}

/// The output of `parse` must survive a JSON round trip with habari's field names.
#[test]
fn json_round_trip() {
    for expected in load() {
        let got = parse(&expected.file_name);
        let json = serde_json::to_string(&got).unwrap();
        let back: Metadata = serde_json::from_str(&json).unwrap();
        assert_eq!(got, back);
        // `omitempty` behaviour: no empty fields are serialized.
        assert!(!json.contains("\"\""), "{json}");
        assert!(!json.contains("[]"), "{json}");
    }
}

/// Simple timing note: parse all 218 golden filenames repeatedly.
/// (Run with `--release -- --nocapture` for meaningful numbers.)
#[test]
fn parse_timing() {
    let names: Vec<String> = load().into_iter().map(|m| m.file_name).collect();
    let rounds = 20;
    let start = Instant::now();
    let mut sink = 0usize;
    for _ in 0..rounds {
        for n in &names {
            sink += parse(n).title.len();
        }
    }
    let elapsed = start.elapsed();
    let per_file = elapsed / (rounds * names.len()) as u32;
    println!(
        "parsed {} filenames x{rounds} in {elapsed:?} ({per_file:?}/file, sink={sink})",
        names.len()
    );
    // Very generous bound so debug builds on slow CI machines pass.
    assert!(
        per_file.as_millis() < 50,
        "parse is unexpectedly slow: {per_file:?}"
    );
}
