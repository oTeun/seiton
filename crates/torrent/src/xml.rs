//! A small, lenient XML reader producing an element tree. Feeds are often slightly broken;
//! this parser never fails: unknown constructs are skipped, mismatched end tags close up to
//! the matching open element, and text is entity-decoded once (XML level).

use crate::util::decode_entities;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Element {
    /// Qualified name as written (`nyaa:seeders`).
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Concatenated direct text (and CDATA) content.
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }
    pub fn child_text(&self, name: &str) -> String {
        self.child(name)
            .map(|c| c.text.trim().to_string())
            .unwrap_or_default()
    }
}

fn parse_attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        if start == i {
            break;
        }
        let name = s[start..i].to_string();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = decode_entities(&s[vs..i], false);
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = decode_entities(&s[vs..i], false);
            }
        }
        out.push((name, value));
    }
    out
}

/// Parse a document into a synthetic root element whose children are the top-level elements.
pub fn parse(input: &str) -> Element {
    let input = input.trim_start_matches('\u{feff}');
    let mut stack: Vec<Element> = vec![Element::default()];
    let mut rest = input;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut stack, &decode_entities(rest, false));
            break;
        };
        if lt > 0 {
            push_text(&mut stack, &decode_entities(&rest[..lt], false));
        }
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").unwrap_or(r.len());
            push_text(&mut stack, &r[..end]);
            rest = r.get(end + 3..).unwrap_or("");
        } else if rest.starts_with("<?") {
            rest = rest.find("?>").map_or("", |e| &rest[e + 2..]);
        } else if rest.starts_with("<!") {
            rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').unwrap_or(r.len());
            let name = r[..end].trim();
            if stack[1..].iter().any(|e| e.name == name) {
                while stack.len() > 1 {
                    let el = stack.pop().unwrap_or_default();
                    let done = el.name == name;
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(el);
                    }
                    if done {
                        break;
                    }
                }
            }
            rest = r.get(end + 1..).unwrap_or("");
        } else {
            let body = &rest[1..];
            // Find the closing '>' outside quotes.
            let mut end = None;
            let mut quote: Option<char> = None;
            for (i, c) in body.char_indices() {
                match (quote, c) {
                    (Some(q), c) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '\'') => quote = Some(c),
                    (None, '>') => {
                        end = Some(i);
                        break;
                    }
                    _ => {}
                }
            }
            let Some(end) = end else {
                push_text(&mut stack, rest);
                break;
            };
            let tag = &body[..end];
            let self_closing = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let name_end = tag
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(tag.len());
            let name = tag[..name_end].to_string();
            rest = &body[end + 1..];
            if name.is_empty() {
                push_text(&mut stack, "<");
                continue;
            }
            let el = Element {
                name,
                attrs: parse_attrs(&tag[name_end..]),
                ..Default::default()
            };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(el);
                }
            } else {
                stack.push(el);
            }
        }
    }
    while stack.len() > 1 {
        let el = stack.pop().unwrap_or_default();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(el);
        }
    }
    stack.pop().unwrap_or_default()
}

fn push_text(stack: &mut [Element], t: &str) {
    if let Some(top) = stack.last_mut() {
        top.text.push_str(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_tree() {
        let doc = parse(
            "\u{feff}<?xml version=\"1.0\"?><!DOCTYPE x><a k='v &amp; w'><b>1 &lt; 2</b><c/><![CDATA[<raw>]]><!-- c --><d><e>x</a>",
        );
        let a = &doc.children[0];
        assert_eq!(a.attr("k"), Some("v & w"));
        assert_eq!(a.child_text("b"), "1 < 2");
        assert!(a.child("c").is_some());
        assert_eq!(a.text, "<raw>");
        assert_eq!(a.child("d").unwrap().child_text("e"), "x");
    }
}
