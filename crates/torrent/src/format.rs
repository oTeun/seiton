//! Taiga's format-string engine (`base/atf.cpp`, `taiga/script.cpp`; TOR-15, section 20):
//! `%variables%` and `$functions(...)`. Used for filter values, subfolder templates and the
//! episode notification format.

use std::collections::HashMap;

/// Variable values. `None` removes the whole `%name%`; unknown names stay literal.
pub type FieldMap = HashMap<String, Option<String>>;

const SPECIAL: &[char] = &['$', ',', '(', ')', '%', '\\'];

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if SPECIAL.contains(&c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn replace_variables(s: &str, fields: &FieldMap) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                let name = &after[..j];
                match fields.get(name) {
                    Some(Some(v)) => {
                        out.push_str(&escape(v));
                        rest = &after[j + 1..];
                    }
                    Some(None) => rest = &after[j + 1..],
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                        rest = &after[j + 1..];
                    }
                }
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Find the last unescaped `$name(` with its matching `)`: (start, name end, args start, end).
fn find_last_function(s: &str) -> Option<(usize, usize, usize)> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut escaped = vec![false; chars.len()];
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1 == '\\' && i + 1 < chars.len() {
            escaped[i + 1] = true;
            i += 2;
        } else {
            i += 1;
        }
    }
    for k in (0..chars.len()).rev() {
        if chars[k].1 != '$' || escaped[k] {
            continue;
        }
        let mut j = k + 1;
        while j < chars.len() && chars[j].1.is_ascii_alphanumeric() {
            j += 1;
        }
        if j == k + 1 || j >= chars.len() || chars[j].1 != '(' || escaped[j] {
            continue;
        }
        let mut depth = 0;
        for m in j..chars.len() {
            if escaped[m] {
                continue;
            }
            match chars[m].1 {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((chars[k].0, chars[j].0, chars[m].0));
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Split on unescaped commas; each part is unescaped.
fn split_params(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ',' => out.push(unescape(&std::mem::take(&mut cur))),
            c => cur.push(c),
        }
    }
    out.push(unescape(&cur));
    out
}

fn truth(b: bool) -> String {
    if b { "true".into() } else { String::new() }
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    if is_numeric(a) && is_numeric(b) {
        crate::util::atoi(a).cmp(&crate::util::atoi(b))
    } else {
        crate::util::cmp_ignore_case_n(a, b, 260)
    }
}

fn pad(s: &str, len: usize, chars: &str) -> String {
    let n = s.chars().count();
    if n >= len || chars.is_empty() {
        return s.to_string();
    }
    let fill: String = chars.chars().cycle().take(len - n).collect();
    format!("{fill}{s}")
}

fn evaluate(name: &str, p: &[String]) -> String {
    use std::cmp::Ordering::*;
    let arg = |i: usize| p.get(i).map(String::as_str).unwrap_or("");
    let num = |i: usize| crate::util::atoi(arg(i)).max(0) as usize;
    match name {
        "and" => truth(p.iter().all(|a| !a.is_empty())),
        "or" => truth(p.iter().any(|a| !a.is_empty())),
        "not" => truth(arg(0).is_empty()),
        "if" => match p.len() {
            1 => arg(0).into(),
            2 => {
                if arg(0).is_empty() {
                    String::new()
                } else {
                    arg(1).into()
                }
            }
            _ => {
                if arg(0).is_empty() {
                    arg(2).into()
                } else {
                    arg(1).into()
                }
            }
        },
        "if2" => {
            if arg(0).is_empty() {
                arg(1).into()
            } else {
                arg(0).into()
            }
        }
        "ifequal" => {
            if arg(0) == arg(1) {
                arg(2).into()
            } else {
                arg(3).into()
            }
        }
        "equal" => truth(compare(arg(0), arg(1)) == Equal),
        "gequal" => truth(compare(arg(0), arg(1)) != Less),
        "greater" => truth(compare(arg(0), arg(1)) == Greater),
        "lequal" => truth(compare(arg(0), arg(1)) != Greater),
        "less" => truth(compare(arg(0), arg(1)) == Less),
        "len" => arg(0).chars().count().to_string(),
        "lower" => arg(0).to_lowercase(),
        "upper" => arg(0).to_uppercase(),
        "num" => pad(arg(0), num(1), "0"),
        "pad" => pad(arg(0), num(1), if p.len() > 2 { arg(2) } else { " " }),
        "cut" => {
            let n = num(1);
            arg(0).chars().take(n).collect()
        }
        "replace" => {
            let (a, b, c) = (arg(0), arg(1), arg(2));
            if b.is_empty() || c.contains(b) {
                a.replace(b, c)
            } else {
                let mut s = a.to_string();
                while s.contains(b) {
                    s = s.replace(b, c);
                }
                s
            }
        }
        "substr" => {
            let s: Vec<char> = arg(0).chars().collect();
            let pos = num(1);
            if pos > s.len() {
                return String::new();
            }
            let n = if p.len() > 2 { num(2) } else { s.len() };
            s[pos..].iter().take(n).collect()
        }
        "triml" | "trimr" => {
            let set: Vec<char> = if p.len() > 1 && !arg(1).is_empty() {
                arg(1).chars().collect()
            } else {
                vec![' ', '\t', '\n', '\r']
            };
            if name == "triml" {
                arg(0).trim_start_matches(set.as_slice()).into()
            } else {
                arg(0).trim_end_matches(set.as_slice()).into()
            }
        }
        _ => String::new(),
    }
}

/// Evaluate a template (`atf::Replace` pipeline, 20.1).
pub fn replace(template: &str, fields: &FieldMap) -> String {
    let mut s = replace_variables(template, fields);
    s = s.replace("\\n", "\n").replace("\\t", "\t");
    let mut guard = 0;
    while let Some((start, name_end, close)) = find_last_function(&s) {
        guard += 1;
        if guard > 10_000 {
            break;
        }
        let name = s[start + 1..name_end].to_string();
        let params = split_params(&s[name_end + 1..close]);
        let result = escape(&evaluate(&name, &params));
        s.replace_range(start..close + 1, &result);
    }
    let mut s = unescape(&s);
    while s.contains("\n\n") {
        s = s.replace("\n\n", "\n");
    }
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    s.trim_matches(|c| matches!(c, '\t' | '\n' | '\r' | ' '))
        .to_string()
}

/// Taiga `TranslateNumber(value, "")`: empty for 0 / unknown.
pub fn translate_number(n: Option<u32>) -> Option<String> {
    match n {
        Some(n) if n > 0 => Some(n.to_string()),
        _ => Some(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(pairs: &[(&str, &str)]) -> FieldMap {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), Some(v.to_string())))
            .collect()
    }

    #[test]
    fn atf_rows() {
        let base = f(&[
            ("title", "Show A"),
            ("episode", "4"),
            ("total", ""),
            ("group", "SubsPlease"),
            ("x", "a,b(c)"),
        ]);
        let r = |t: &str| replace(t, &base);
        assert_eq!(r("%title% - $num(%episode%,2)"), "Show A - 04");
        assert_eq!(r("$if(%total%,/%total%)"), "");
        assert_eq!(
            replace("$if(%total%,/%total%)", &f(&[("total", "12")])),
            "/12"
        );
        assert_eq!(r("$if(%group%,by %group%,no group)"), "by SubsPlease");
        assert_eq!(r("$if2(%x%,def)"), "a,b(c)");
        assert_eq!(r("$upper(abc)"), "ABC");
        assert_eq!(r("$pad(7,3,0)"), "007");
        assert_eq!(r("$pad(7,4,ab)"), "aba7");
        assert_eq!(r("$replace(a-b-c,-,_)"), "a_b_c");
        assert_eq!(r("$substr(abcdef,1,3)"), "bcd");
        assert_eq!(r("$cut(abcdef,3)"), "abc");
        assert_eq!(r("$len(abc)"), "3");
        assert_eq!(r("$triml(xxab,x)"), "ab");
        assert_eq!(r("$and(a,b)"), "true");
        assert_eq!(r("$and(a,)"), "");
        assert_eq!(r("$or(,)"), "");
        assert_eq!(r("$not()"), "true");
        assert_eq!(r("$equal(4,04)"), "true");
        assert_eq!(r("$equal(a,A)"), "true");
        assert_eq!(r("$greater(10,9)"), "true");
        assert_eq!(r("$ifequal(1,1,yes,no)"), "yes");
        assert_eq!(r("line1\\nline2"), "line1\nline2");
        assert_eq!(r("  a   b  "), "a b");
        assert_eq!(r("%zzz% stays"), "%zzz% stays");
        assert_eq!(r("100 % sure"), "100 % sure");
        assert_eq!(r("$if($equal(1,1),$upper(x))"), "X");
        let mut none = FieldMap::new();
        none.insert("v".into(), None);
        assert_eq!(replace("a%v%b", &none), "ab");
    }
}
