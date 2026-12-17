//! Design token ratchet (UX.md 4.1): raw spacing, on the `layout::SPACE_*` scale or off it,
//! and raw `wash`/`ink`/`hairline` alphas may only become rarer, and no text is drawn below
//! the `TEXT_TINY` floor (A3). Pure file scans, no gpui.
//!
//! The baselines are exact counts. When a count drops, the test fails too and names the new
//! number: lower the baseline to it, so the room you made cannot be used up again (#262).

use std::path::{Path, PathBuf};

use seiton_ui::theme::layout;

/// Raw `px(..)` spacing literals equal to a spacing token. Lower it when you move call sites
/// onto the tokens; never raise it.
const RAW_SPACING_BASELINE: usize = 601;

/// Raw `px(..)` spacing literals that are not on the spacing scale (5, 7, 14, ...; zero is
/// not spacing and is left out). UX.md 4.1 sends these to the nearest step. Never raise it:
/// without this count, changing `px(8.0)` to `px(7.0)` would look like progress.
const OFF_SCALE_SPACING_BASELINE: usize = 194;

/// `wash(..)`, `ink(..)` and `hairline(..)` calls with a literal alpha. Never raise it: use
/// a `theme::wash_level` strength, or name the alpha in `seiton_ui::theme`.
const RAW_ALPHA_BASELINE: usize = 165;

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

/// The part of a source file the ratchets count: its code without `//` comments, up to its
/// `#[cfg(test)]` module (theme tests call `ink(0.06)` on purpose). `lines` also drops the
/// `\r` of Windows line endings.
fn code(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim_start();
        if line == "#[cfg(test)]"
            && lines
                .peek()
                .is_some_and(|next| next.trim_start().starts_with("mod "))
        {
            break;
        }
        if !line.starts_with("//") {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Raw spacing literals in `text`: (equal to a spacing token, off the scale). A negative
/// margin counts by its size, so `.mt(px(-7.0))` is off the scale too.
fn raw_spacing(text: &str) -> (usize, usize) {
    let tokens = [
        layout::SPACE_2XS,
        layout::SPACE_XS,
        layout::SPACE_XS_SM,
        layout::SPACE_SM,
        layout::SPACE_SM_MD,
        layout::SPACE_MD,
        layout::SPACE_LG,
        layout::SPACE_XL,
        layout::SPACE_2XL,
        layout::SPACE_3XL,
    ];
    let (mut on, mut off) = (0, 0);
    for m in SPACING_METHODS {
        let pat = format!(".{m}(px(");
        for (at, _) in text.match_indices(&pat) {
            let arg = &text[at + pat.len()..];
            match leading_number(arg.strip_prefix('-').unwrap_or(arg)) {
                Some(n) if tokens.contains(&n) => on += 1,
                Some(n) if n != 0.0 => off += 1,
                _ => {}
            }
        }
    }
    (on, off)
}

/// `wash(0.05)`, `theme.ink(0.5)`, `hairline(0.04)`: calls with a literal alpha.
fn raw_alphas(text: &str) -> usize {
    ["wash(", "ink(", "hairline("]
        .iter()
        .map(|pat| {
            text.match_indices(pat)
                .filter(|(at, _)| {
                    // A call of that function, not the tail of another name (`whitewash(`).
                    let own_name = !text[..*at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                    own_name && leading_number(&text[at + pat.len()..]).is_some()
                })
                .count()
        })
        .sum()
}

/// A ratchet: `count` must equal `baseline`. Above it something raw was added; below it the
/// baseline has to follow, or the gap could be filled again unnoticed.
fn ratchet(what: &str, count: usize, baseline: usize, name: &str, instead: &str) {
    assert!(
        count <= baseline,
        "{count} {what} (baseline {baseline}, +{}); {instead}",
        count - baseline
    );
    assert!(
        count == baseline,
        "{count} {what}, below the baseline of {baseline}: lower {name} to {count} in \
         crates/ui/tests/tokens.rs"
    );
}

fn total_raw_spacing() -> (usize, usize) {
    sources()
        .iter()
        .map(|p| raw_spacing(&code(&std::fs::read_to_string(p).unwrap())))
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

#[test]
fn raw_spacing_only_shrinks() {
    let (on, _) = total_raw_spacing();
    ratchet(
        "raw px spacing literals match a layout::SPACE_* token",
        on,
        RAW_SPACING_BASELINE,
        "RAW_SPACING_BASELINE",
        "use the token instead",
    );
}

#[test]
fn off_scale_spacing_only_shrinks() {
    let (_, off) = total_raw_spacing();
    ratchet(
        "raw px spacing literals are off the spacing scale",
        off,
        OFF_SCALE_SPACING_BASELINE,
        "OFF_SCALE_SPACING_BASELINE",
        "use the nearest layout::SPACE_* token instead",
    );
}

#[test]
fn raw_alphas_only_shrink() {
    let count: usize = sources()
        .iter()
        .map(|p| raw_alphas(&code(&std::fs::read_to_string(p).unwrap())))
        .sum();
    ratchet(
        "wash/ink/hairline calls take a literal alpha",
        count,
        RAW_ALPHA_BASELINE,
        "RAW_ALPHA_BASELINE",
        "use a seiton_ui::theme::wash_level strength, or name the alpha in seiton_ui::theme",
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
fn spacing_scan_splits_token_and_off_scale_values() {
    assert_eq!(
        raw_spacing("div().gap(px(12.0)).p(px(13.0)).mt(px(4.0)).ml(px(0.0)).px(px(w))"),
        (2, 1)
    );
    // Moving off the scale does not look like progress (#262).
    assert_eq!(raw_spacing("div().gap(px(8.0))"), (1, 0));
    assert_eq!(raw_spacing("div().gap(px(7.0))"), (0, 1));
    // Negative margins count by their size; named ones stay out.
    assert_eq!(
        raw_spacing("div().mt(px(-4.0)).ml(px(-9.0)).mb(px(-ROW_OVERLAP))"),
        (1, 1)
    );
}

#[test]
fn scans_skip_comments_and_the_test_module() {
    let src = "//! Alphas like `ink(0.06)`\r\n\
               div().bg(wash(0.05))\r\n\
               \x20   /// rests on `wash(0.0)`, `.p(px(8.0))`\r\n\
               \x20   .p(px(8.0))\r\n\
               #[cfg(test)]\r\n\
               mod tests {\r\n\
               \x20   fn t() { ink(0.06); div().p(px(7.0)); }\r\n\
               }\r\n";
    let kept = code(src);
    assert!(!kept.contains('\r'));
    assert_eq!(raw_alphas(&kept), 1);
    assert_eq!(raw_spacing(&kept), (1, 0));
}

#[test]
fn alpha_scan_counts_literal_alphas_only() {
    assert_eq!(
        raw_alphas("bg(wash(0.05)).border_color(theme.hairline(0.04)).bg(ink(alpha))"),
        2
    );
    assert_eq!(raw_alphas("whitewash(0.5) fn wash(alpha: f32)"), 0);
}

#[test]
fn ratchet_passes_when_equal() {
    ratchet("items", 10, 10, "BASELINE", "use a token");
}

#[test]
#[should_panic(expected = "11 items (baseline 10, +1); use a token")]
fn ratchet_fails_when_count_grows() {
    ratchet("items", 11, 10, "BASELINE", "use a token");
}

#[test]
#[should_panic(
    expected = "9 items, below the baseline of 10: lower BASELINE to 9 in crates/ui/tests/tokens.rs"
)]
fn ratchet_fails_when_count_drops_and_names_new_baseline() {
    ratchet("items", 9, 10, "BASELINE", "use a token");
}
