//! User matching and hydration rules (MATCH-17, Seanime's scanner config).
//!
//! * Matching rules: a regex over the file's full path (with `/` separators) assigns the
//!   anime before the matcher runs. The first matching rule in list order wins (Seanime picks
//!   one in map order, which is random).
//! * Hydration rules: a regex over the file name sets the episode with an integer expression
//!   over the capture groups (`$1 - 12`, `calc($1 + $2)`, `{calc($1*2)}`), and optionally the
//!   kind (main/special/nc). A rule with an anime id only applies to files of that anime (or
//!   unmatched files, which it then assigns).

use regex::Regex;
use seiton_core::AnimeId;
use seiton_matching::FileKind;
use seiton_store::settings::{HydrationRule, MatchRule};

struct Hydration {
    re: Regex,
    media: Option<AnimeId>,
    episode: String,
    kind: FileKind,
}

/// Compiled rules; invalid rules are skipped and reported by [`CompiledRules::compile`].
#[derive(Default)]
pub struct CompiledRules {
    matching: Vec<(Regex, AnimeId)>,
    hydration: Vec<Hydration>,
}

/// What a hydration rule decided for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HydrationHit {
    /// The rule's anime, for files that were unmatched.
    pub media: Option<AnimeId>,
    pub episode: i32,
    pub kind: FileKind,
}

fn kind_of(s: &str) -> FileKind {
    match s.trim().to_ascii_lowercase().as_str() {
        "special" | "sp" | "ova" => FileKind::Special,
        "nc" | "op" | "ed" => FileKind::Nc,
        _ => FileKind::Main,
    }
}

fn short_regex_error(e: &regex::Error) -> String {
    let msg = e.to_string();
    let line = msg
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(msg.trim());
    let clean = line.strip_prefix("error: ").unwrap_or(line);
    format!("invalid pattern ({clean})")
}

impl CompiledRules {
    /// Compile the settings' rules. Returns the rules plus one message per invalid rule.
    pub fn compile(matching: &[MatchRule], hydration: &[HydrationRule]) -> (Self, Vec<String>) {
        let mut errors = Vec::new();
        let mut out = CompiledRules::default();
        for (i, r) in matching.iter().enumerate() {
            if r.pattern.trim().is_empty() || r.media_id == 0 {
                errors.push(format!(
                    "Matching rule {}: needs a pattern and an Anime ID",
                    i + 1
                ));
                continue;
            }
            match Regex::new(&r.pattern) {
                Ok(re) => out.matching.push((re, AnimeId(r.media_id))),
                Err(e) => errors.push(format!(
                    "Matching rule {}: {}",
                    i + 1,
                    short_regex_error(&e)
                )),
            }
        }
        for (i, r) in hydration.iter().enumerate() {
            if r.pattern.trim().is_empty() || r.episode.trim().is_empty() {
                errors.push(format!(
                    "Episode rule {}: needs a pattern and an episode",
                    i + 1
                ));
                continue;
            }
            match Regex::new(&r.pattern) {
                Ok(re) => out.hydration.push(Hydration {
                    re,
                    media: (r.media_id != 0).then_some(AnimeId(r.media_id)),
                    episode: r.episode.clone(),
                    kind: kind_of(&r.kind),
                }),
                Err(e) => errors.push(format!("Episode rule {}: {}", i + 1, short_regex_error(&e))),
            }
        }
        (out, errors)
    }

    pub fn is_empty(&self) -> bool {
        self.matching.is_empty() && self.hydration.is_empty()
    }

    /// Anime of the first matching rule whose pattern matches `path`.
    pub fn match_path(&self, path: &str) -> Option<AnimeId> {
        let p = path.replace('\\', "/");
        self.matching
            .iter()
            .find(|(re, _)| re.is_match(&p))
            .map(|(_, id)| *id)
    }

    /// Episode assignment of the first hydration rule matching `file_name` (and `media`).
    pub fn hydrate(&self, file_name: &str, media: Option<AnimeId>) -> Option<HydrationHit> {
        for h in &self.hydration {
            if h.media.is_some() && media.is_some() && h.media != media {
                continue;
            }
            let Some(caps) = h.re.captures(file_name) else {
                continue;
            };
            let mut expr = String::new();
            caps.expand(&h.episode, &mut expr);
            let Some(episode) = eval_expr(&expr) else {
                continue;
            };
            return Some(HydrationHit {
                media: if media.is_none() { h.media } else { None },
                episode: episode.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                kind: h.kind,
            });
        }
        None
    }
}

/// Evaluate an integer expression: `+ - * /` (integer division), parentheses, unary minus.
/// Accepts Seanime's `calc(...)` and `{calc(...)}` wrappers. `None` on any syntax error or
/// division by zero.
pub fn eval_expr(s: &str) -> Option<i64> {
    let mut t = s.trim();
    if let Some(inner) = t.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        t = inner.trim();
    }
    if let Some(inner) = t.strip_prefix("calc(").and_then(|x| x.strip_suffix(')')) {
        t = inner;
    }
    let chars: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { s: &chars, i: 0 };
    let v = p.expr()?;
    (p.i == chars.len()).then_some(v)
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<i64> {
        let mut v = self.term()?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if op == '+' {
                v.checked_add(r)?
            } else {
                v.checked_sub(r)?
            };
        }
        Some(v)
    }

    fn term(&mut self) -> Option<i64> {
        let mut v = self.factor()?;
        while let Some(op @ ('*' | '/')) = self.peek() {
            self.i += 1;
            let r = self.factor()?;
            v = if op == '*' {
                v.checked_mul(r)?
            } else {
                v.checked_div(r)?
            };
        }
        Some(v)
    }

    fn factor(&mut self) -> Option<i64> {
        match self.peek()? {
            '-' => {
                self.i += 1;
                self.factor()?.checked_neg()
            }
            '+' => {
                self.i += 1;
                self.factor()
            }
            '(' => {
                self.i += 1;
                let v = self.expr()?;
                if self.peek()? != ')' {
                    return None;
                }
                self.i += 1;
                Some(v)
            }
            c if c.is_ascii_digit() => {
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
                // Decimals ("12.5") are truncated like the hydrator's episode numbers.
                if self.peek() == Some('.') {
                    self.i += 1;
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.i += 1;
                    }
                }
                let digits: String = self.s[start..self.i]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                digits.parse().ok()
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions() {
        assert_eq!(eval_expr("12"), Some(12));
        assert_eq!(eval_expr("calc(13 - 12)"), Some(1));
        assert_eq!(eval_expr("{calc(2*(3+4))}"), Some(14));
        assert_eq!(eval_expr("-3 + 10 / 3"), Some(0));
        assert_eq!(eval_expr("07.5"), Some(7));
        assert_eq!(eval_expr("1 / 0"), None);
        assert_eq!(eval_expr("1 +"), None);
        assert_eq!(eval_expr("(1"), None);
        assert_eq!(eval_expr("abc"), None);
    }

    #[test]
    fn rules() {
        let (r, errors) = CompiledRules::compile(
            &[
                MatchRule {
                    pattern: "(?i)/Mob Psycho/Season 3/".into(),
                    media_id: 140439,
                },
                MatchRule {
                    pattern: "(".into(),
                    media_id: 1,
                },
            ],
            &[
                HydrationRule {
                    pattern: r"(?i)mob psycho 100 - (\d+)".into(),
                    media_id: 140439,
                    episode: "calc($1 - 25)".into(),
                    kind: String::new(),
                },
                HydrationRule {
                    pattern: r"(?i)ncop(\d+)".into(),
                    media_id: 0,
                    episode: "$1".into(),
                    kind: "nc".into(),
                },
            ],
        );
        assert_eq!(errors.len(), 1);
        assert_eq!(
            r.match_path(r"E:\Anime\Mob Psycho\Season 3\Mob Psycho 100 - 26.mkv"),
            Some(AnimeId(140439))
        );
        assert_eq!(r.match_path("E:/Anime/Other/a.mkv"), None);
        let hit = r
            .hydrate("Mob Psycho 100 - 27.mkv", Some(AnimeId(140439)))
            .unwrap();
        assert_eq!(
            (hit.episode, hit.kind, hit.media),
            (2, FileKind::Main, None)
        );
        // Unmatched files take the rule's anime; other anime skip the rule.
        assert_eq!(
            r.hydrate("Mob Psycho 100 - 27.mkv", None).unwrap().media,
            Some(AnimeId(140439))
        );
        assert!(
            r.hydrate("Mob Psycho 100 - 27.mkv", Some(AnimeId(5)))
                .is_none()
        );
        let nc = r.hydrate("Show NCOP2.mkv", Some(AnimeId(5))).unwrap();
        assert_eq!((nc.episode, nc.kind), (2, FileKind::Nc));
    }
}
