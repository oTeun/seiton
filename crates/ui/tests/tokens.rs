//! Design token ratchet (UX.md 4.1): raw spacing that matches a `layout::SPACE_*` token may
//! only become rarer, and no text is drawn below the `TEXT_TINY` floor (A3). Pure file scans,
//! no gpui.

use std::path::{Path, PathBuf};

use seiton_ui::theme::layout;

/// Raw `px(..)` spacing literals equal to a spacing token, as of the UX overhaul. Lower it
/// when you move call sites onto the tokens; never raise it.
const RAW_SPACING_BASELINE: usize = 446;

const SPACING_METHODS: &[&str] = &[
    "gap", "gap_x", "gap_y", "p", "px", "py", "pt", "pb", "pl", "pr", "m", "mx", "my", "mt", "mb",
    "ml", "mr",
];

fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    let mut stack = vec![root.join("src"), root.join("../../app/src")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).expect("source dir").flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "rs") {
                out.push(path);
            }
        }
    }
    out
}

/// The number literal at the start of `s` ("12.0))" -> 12.0).
fn leading_number(s: &str) -> Option<f32> {
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    s[..end].parse().ok()
}

fn raw_spacing(text: &str) -> usize {
    let tokens = [
        layout::SPACE_2XS,
        layout::SPACE_XS,
        layout::SPACE_SM,
        layout::SPACE_MD,
        layout::SPACE_LG,
        layout::SPACE_XL,
        layout::SPACE_2XL,
        layout::SPACE_3XL,
    ];
    SPACING_METHODS
        .iter()
        .map(|m| {
            let pat = format!(".{m}(px(");
            text.match_indices(&pat)
                .filter(|(at, _)| {
                    leading_number(&text[at + pat.len()..]).is_some_and(|n| tokens.contains(&n))
                })
                .count()
        })
        .sum()
}

#[test]
fn raw_spacing_only_shrinks() {
    let count: usize = sources()
        .iter()
        .map(|p| raw_spacing(&std::fs::read_to_string(p).unwrap()))
        .sum();
    assert!(
        count <= RAW_SPACING_BASELINE,
        "{count} raw px spacing literals match a layout::SPACE_* token (baseline \
         {RAW_SPACING_BASELINE}); use the token instead"
    );
}

#[test]
fn no_text_below_the_floor() {
    for path in sources() {
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains(".text_size(px("),
            "{}: text sizes go through ui_size",
            path.display()
        );
        for (at, _) in text.match_indices("ui_size(") {
            if let Some(n) = leading_number(&text[at + "ui_size(".len()..]) {
                assert!(
                    n >= layout::TEXT_TINY
                        || text[..at].ends_with(".line_height(")
                        || text[..at].ends_with(".h("),
                    "{}: ui_size({n}) is below the {} px text floor",
                    path.display(),
                    layout::TEXT_TINY
                );
            }
        }
    }
}

#[test]
fn spacing_scan_counts_token_values_only() {
    assert_eq!(
        raw_spacing("div().gap(px(12.0)).p(px(13.0)).mt(px(4.0))"),
        2
    );
}
