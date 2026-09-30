//! HTML description stripping (AniList descriptions contain `<br>`, `<i>`, `<b>`, entities).

/// Convert an AniList HTML description to plain text.
///
/// * `<br>` variants become newlines; `</p>`, `</div>`, `</li>` become paragraph breaks
/// * every other tag is dropped (content kept)
/// * HTML comments and `<script>`/`<style>` bodies are dropped
/// * entities (`&amp; &lt; &gt; &quot; &apos; &#39; &#x27; &nbsp;` ...) are decoded
/// * runs of 3+ newlines collapse to a blank line; source newlines are plain whitespace; spaces are collapsed per line; result is trimmed
pub fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(['<', '&']) {
        push_text(&mut out, &rest[..pos]);
        rest = &rest[pos..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |e| &after[e + 3..]);
        } else if rest.starts_with('<') {
            match parse_tag(rest) {
                Some((len, tag)) => {
                    rest = &rest[len..];
                    match tag.name.as_str() {
                        "br" => out.push('\n'),
                        "p" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul"
                        | "ol"
                            if tag.closing =>
                        {
                            out.push_str("\n\n")
                        }
                        "script" | "style" if !tag.closing => {
                            let close = format!("</{}", tag.name);
                            let lower = rest.to_ascii_lowercase();
                            rest = match lower.find(&close) {
                                Some(i) => &rest[i..],
                                None => "",
                            };
                        }
                        _ => {}
                    }
                }
                None => {
                    // A lone '<' that is not a tag.
                    out.push('<');
                    rest = &rest[1..];
                }
            }
        } else {
            match decode_entity(rest) {
                Some((len, ch)) => {
                    out.push(ch);
                    rest = &rest[len..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    push_text(&mut out, rest);
    normalize_whitespace(&out)
}

/// Literal newlines in HTML source are just whitespace; only `<br>`/block ends break lines.
fn push_text(out: &mut String, s: &str) {
    out.extend(s.chars().map(|c| {
        if c == '\n' || c == '\r' || c == '\t' {
            ' '
        } else {
            c
        }
    }));
}

struct Tag {
    name: String,
    closing: bool,
}

/// Parse a tag at the start of `s` (which begins with '<'). Returns (byte length, tag).
fn parse_tag(s: &str) -> Option<(usize, Tag)> {
    let end = s.find('>')?;
    let inner = &s[1..end];
    let (closing, body) = match inner.strip_prefix('/') {
        Some(b) => (true, b),
        None => (false, inner),
    };
    let name: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    // Must look like a tag: starts with a letter (so "1 < 2 > 0" is left alone).
    if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    // Char after the name must end the name (space, '/', or end).
    let after = &body[name.len()..];
    if !after.is_empty() && !after.starts_with(|c: char| c.is_whitespace() || c == '/') {
        return None;
    }
    Some((end + 1, Tag { name, closing }))
}

fn decode_entity(s: &str) -> Option<(usize, char)> {
    let semi = s.find(';')?;
    if semi > 10 {
        return None;
    }
    let name = &s[1..semi];
    let ch = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            let c = char::from_u32(code)?;
            if c == '\0' { return None } else { c }
        }
    };
    Some((semi + 1, ch))
}

fn normalize_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut newlines = 0;
    for line in s.split('\n') {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            newlines += 1;
            continue;
        }
        if !out.is_empty() {
            for _ in 0..(newlines + 1).min(2) {
                out.push('\n');
            }
        }
        newlines = 0;
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn br_and_inline_tags() {
        assert_eq!(strip_html("Hello<br>World"), "Hello\nWorld");
        assert_eq!(strip_html("a<br/>b<BR />c"), "a\nb\nc");
        assert_eq!(
            strip_html("<i>Italic</i> and <b>bold</b>"),
            "Italic and bold"
        );
    }

    #[test]
    fn collapses_blank_lines() {
        assert_eq!(strip_html("a<br><br><br><br>b"), "a\n\nb");
        assert_eq!(strip_html("<br>lead<br>"), "lead");
        assert_eq!(strip_html("<p>one</p><p>two</p>"), "one\n\ntwo");
    }

    #[test]
    fn entities() {
        assert_eq!(strip_html("Tom &amp; Jerry"), "Tom & Jerry");
        assert_eq!(
            strip_html("&lt;3 &quot;q&quot; &#39;x&#39; &#x41;"),
            "<3 \"q\" 'x' A"
        );
        assert_eq!(strip_html("a&nbsp;b"), "a b");
        // unknown entity and stray ampersand are kept
        assert_eq!(strip_html("R&D &bogus; & co"), "R&D &bogus; & co");
        // entity-encoded tags decode to text, not markup
        assert_eq!(strip_html("&lt;br&gt;"), "<br>");
        assert_eq!(strip_html("&#0;x"), "&#0;x");
    }

    #[test]
    fn non_tags_survive() {
        assert_eq!(strip_html("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
        assert_eq!(strip_html("a <3 b"), "a <3 b");
        assert_eq!(strip_html("dangling <b"), "dangling <b");
    }

    #[test]
    fn comments_and_scripts() {
        assert_eq!(strip_html("a<!-- hidden -->b"), "ab");
        assert_eq!(strip_html("a<!-- unterminated"), "a");
        assert_eq!(strip_html("a<script>alert(1)</script>b"), "ab");
    }

    #[test]
    fn attributes_and_misc() {
        assert_eq!(
            strip_html(r#"<a href="https://x.y?a=1&b=2">link</a>"#),
            "link"
        );
        assert_eq!(strip_html(""), "");
        assert_eq!(strip_html("  spaced  \r\n next "), "spaced next");
        assert_eq!(strip_html("a<br> \n b"), "a\nb");
        assert_eq!(strip_html("日本語<br>テキスト"), "日本語\nテキスト");
    }

    #[test]
    fn realistic_anilist() {
        let d = "Line one.<br><br>\n<i>(Source: MAL Rewrite)</i><br>\n~!Spoiler!~";
        assert_eq!(
            strip_html(d),
            "Line one.\n\n(Source: MAL Rewrite)\n~!Spoiler!~"
        );
    }
}
