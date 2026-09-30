// Port of habari v0.1.12 (https://github.com/5rahim/habari), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Token list and navigation helpers (port of `token_manager.go`).
//!
//! habari's tokens are `*token` compared by UUID; here tokens are values in a `Vec`
//! addressed by a stable [`TokId`]. Indices follow Go's convention of `-1` meaning
//! "not found" (some helpers behave differently for `-1`, so that is preserved by using
//! `isize` for start positions).

use crate::keyword::KeywordCategory;
use crate::metadata::MetadataCategory;
use crate::token::{NIL, TokId, Token, TokenCategory, TokenKind};
use crate::utils::{eq_upper, is_number_zero_padded};

/// Go's `for _, tkn := range *tokens` iterates the slice header captured at loop start: a fixed
/// length over the backing array, which in-place edits (`append` with spare capacity) keep
/// modifying but a reallocating `append` leaves behind. This tracks that backing array so loops
/// that edit the list while iterating behave exactly like habari's.
#[derive(Debug, Clone)]
struct Shadow {
    /// Contents of the backing array (positions past the live length hold stale entries).
    ids: Vec<TokId>,
    /// False once the live list was moved to a new backing array.
    attached: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Tokens {
    pub v: Vec<Token>,
    next_id: TokId,
    /// Emulated capacity of the Go slice (`cap(*tokens)`).
    cap: usize,
    shadow: Option<Shadow>,
}

/// Go's `append` growth (`runtime.growslice`) for a slice of pointers: the new capacity when
/// `new_len` elements do not fit into `old_cap`.
fn grow_cap(old_cap: usize, new_len: usize) -> usize {
    let mut new_cap = old_cap;
    let double = old_cap * 2;
    if new_len > double {
        new_cap = new_len;
    } else if old_cap < 256 {
        new_cap = double;
    } else {
        while new_cap < new_len {
            new_cap += (new_cap + 3 * 256) >> 2;
        }
    }
    // roundupsize (pointer-containing elements carry an 8 byte malloc header above 512 bytes)
    const CLASSES: &[usize] = &[
        8, 16, 24, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 256, 288, 320,
        352, 384, 416, 448, 480, 512, 576, 640, 704, 768, 896, 1024, 1152, 1280, 1408, 1536, 1792,
        2048, 2304, 2688, 3072, 3200, 3456, 4096, 4864, 5376, 6144, 6528, 6784, 6912, 8192, 9472,
        9728, 10240, 10880, 12288, 13568, 14336, 16384, 18432, 19072, 20480, 21760, 24576, 27264,
        28672, 32768,
    ];
    let size = new_cap * 8;
    let header = if size > 512 { 8 } else { 0 };
    let req = size + header;
    let class = CLASSES
        .iter()
        .copied()
        .find(|&c| c >= req)
        .unwrap_or_else(|| req.div_ceil(8192) * 8192);
    (class - header) / 8
}

/// Bounded scratch for token-category sequences (never longer than a handful of tokens).
type Seq<const N: usize> = [TokId; N];

#[allow(dead_code)] // The full habari helper surface is kept (and unit tested) for fidelity.
impl Tokens {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(n: usize) -> Self {
        Tokens {
            v: Vec::with_capacity(n),
            ..Self::default()
        }
    }

    /// Starts a habari-style `range` loop over the list; returns the loop length.
    pub fn begin_range(&mut self) -> usize {
        let ids: Vec<TokId> = self.v.iter().map(|t| t.id).collect();
        let n = ids.len();
        self.shadow = Some(Shadow {
            ids,
            attached: true,
        });
        n
    }

    /// The token visited at position `k` of the current `range` loop.
    pub fn range_get(&self, k: usize) -> TokId {
        self.shadow
            .as_ref()
            .and_then(|s| s.ids.get(k).copied())
            .unwrap_or(NIL.id)
    }

    pub fn end_range(&mut self) {
        self.shadow = None;
    }

    /// In-place list edit: the backing array now starts with the live list.
    fn sync_shadow(&mut self) {
        if let Some(s) = self.shadow.as_mut().filter(|s| s.attached) {
            if s.ids.len() < self.v.len() {
                s.ids.resize(self.v.len(), NIL.id);
            }
            for (slot, t) in s.ids.iter_mut().zip(&self.v) {
                *slot = t.id;
            }
        }
    }

    /// Creates a fresh token (not yet part of the list).
    pub fn new_token(&mut self, value: impl Into<String>) -> Token {
        let id = self.next_id;
        self.next_id += 1;
        Token::new(id, value)
    }

    pub fn push_new(&mut self, value: impl Into<String>, category: TokenCategory) {
        let mut t = self.new_token(value);
        t.category = category;
        self.v.push(t);
        if self.v.len() > self.cap {
            self.cap = grow_cap(self.cap, self.v.len());
        }
    }

    pub fn len(&self) -> usize {
        self.v.len()
    }

    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    // ------------------------------------------------------------------ lookups

    /// Index of the token, or -1.
    pub fn index_of(&self, id: TokId) -> isize {
        self.v
            .iter()
            .position(|t| t.id == id)
            .map_or(-1, |i| i as isize)
    }

    /// The token, or the nil token (all predicates false, empty value).
    pub fn at(&self, id: TokId) -> &Token {
        self.v.iter().find(|t| t.id == id).unwrap_or(&NIL)
    }

    pub fn at_mut(&mut self, id: TokId) -> Option<&mut Token> {
        self.v.iter_mut().find(|t| t.id == id)
    }

    pub fn get_at_safe(&self, index: isize) -> Option<&Token> {
        if index < 0 || index as usize >= self.v.len() {
            None
        } else {
            Some(&self.v[index as usize])
        }
    }

    pub fn id_at(&self, index: isize) -> Option<TokId> {
        self.get_at_safe(index).map(|t| t.id)
    }

    pub fn set_meta(&mut self, id: TokId, m: MetadataCategory) {
        if let Some(t) = self.at_mut(id) {
            t.set_meta(m);
        }
    }

    pub fn set_value(&mut self, id: TokId, s: impl Into<String>) {
        if let Some(t) = self.at_mut(id) {
            t.value = s.into();
        }
    }

    pub fn set_kind(&mut self, id: TokId, k: TokenKind) {
        if let Some(t) = self.at_mut(id) {
            t.kind = k;
        }
    }

    pub fn set_category(&mut self, id: TokId, c: TokenCategory) {
        if let Some(t) = self.at_mut(id) {
            t.category = c;
        }
    }

    pub fn set_keyword(&mut self, id: TokId, c: KeywordCategory, k: crate::keyword::KeywordKind) {
        if let Some(t) = self.at_mut(id) {
            t.set_keyword(c, k);
        }
    }

    // ------------------------------------------------------------ neighbours

    /// Token right after `id`.
    pub fn get_token_after(&self, id: TokId) -> Option<TokId> {
        let i = self.index_of(id);
        if i == -1 {
            return None;
        }
        self.id_at(i + 1)
    }

    /// Next non-delimiter token after `id`, and the number of skipped delimiters.
    pub fn get_token_after_sd(&self, id: TokId) -> (Option<TokId>, usize) {
        let i = self.index_of(id);
        if i == -1 {
            return (None, 0);
        }
        let mut skipped = 0;
        for t in &self.v[i as usize + 1..] {
            if !t.is_delimiter() {
                return (Some(t.id), skipped);
            }
            skipped += 1;
        }
        (None, skipped)
    }

    pub fn get_token_before(&self, id: TokId) -> Option<TokId> {
        let i = self.index_of(id);
        if i == -1 {
            return None;
        }
        self.id_at(i - 1)
    }

    /// Previous non-delimiter token before `id`, and the number of skipped delimiters.
    pub fn get_token_before_sd(&self, id: TokId) -> (Option<TokId>, usize) {
        let i = self.index_of(id);
        if i == -1 {
            return (None, 0);
        }
        let mut skipped = 0;
        for t in self.v[..i as usize].iter().rev() {
            if !t.is_delimiter() {
                return (Some(t.id), skipped);
            }
            skipped += 1;
        }
        (None, skipped)
    }

    /// True if the token is between parentheses (delimiters ignored).
    pub fn is_between_parentheses(&self, id: TokId) -> bool {
        if self.index_of(id) == -1 {
            return false;
        }
        let left = self
            .get_token_before_sd(id)
            .0
            .is_some_and(|p| self.at(p).is_opening_bracket() && self.at(p).value == "(");
        let right = self
            .get_token_after_sd(id)
            .0
            .is_some_and(|n| self.at(n).is_closing_bracket() && self.at(n).value == ")");
        left && right
    }

    /// True if the token is surrounded by delimiters that are not ".".
    /// e.g. " 01.mkv" -> true, " 01[" -> false, " 01 " -> true, "1.01 " -> false
    pub fn is_isolated(&self, id: TokId) -> bool {
        if self.index_of(id) == -1 {
            return false;
        }
        let prev = self.get_token_before(id);
        // Previous token should be non-existent OR a delimiter that is not "."
        let mut isolated_left = match prev {
            None => true,
            Some(p) => self.at(p).is_delimiter() && self.at(p).value != ".",
        };
        if let Some(p) = prev {
            let pp = self.get_token_before(p);
            // Previous previous token should be non-existent OR a non-number token
            isolated_left = match pp {
                None => true,
                Some(pp) => {
                    (self.at(p).value == "." && !self.at(pp).is_number_kind())
                        || self.at(p).value != "."
                }
            };
        }
        let isolated_right = match self.get_token_after(id) {
            None => true,
            Some(n) => self.at(n).is_delimiter() || self.at(n).is_opening_bracket(),
        };
        isolated_left && isolated_right
    }

    pub fn is_token_in_first_half(&self, id: TokId) -> bool {
        let i = self.index_of(id);
        if i == -1 {
            return false;
        }
        i as usize <= self.v.len() / 2
    }

    /// True if a file-info metadata token, itself not in the first half, precedes the token.
    pub fn is_token_after_file_metadata(&self, id: TokId) -> bool {
        let index = self.index_of(id);
        if index == -1 {
            return false;
        }
        let half = self.v.len() / 2;
        self.v[..index as usize]
            .iter()
            .enumerate()
            .any(|(idx, t)| t.is_file_info_metadata() && idx > half)
    }

    /// Returns (is_after, found_season_token).
    pub fn is_token_after_season(&self, id: TokId) -> (bool, bool) {
        let index = self.index_of(id);
        if index == -1 {
            return (false, false);
        }
        let mut found = false;
        let mut after = false;
        for (idx, t) in self.v.iter().enumerate() {
            if t.is_metadata_category(MetadataCategory::Season) {
                found = true;
            }
            if !t.is_unknown()
                && (idx as isize) < index
                && t.is_metadata_category(MetadataCategory::Season)
            {
                after = true;
            }
        }
        (after, found)
    }

    pub fn is_last_token(&self, id: TokId) -> bool {
        self.index_of(id) == self.v.len() as isize - 1
    }

    pub fn is_first_token(&self, id: TokId) -> bool {
        self.index_of(id) == 0
    }

    /// e.g. "-{tkn}" or "- {tkn}"
    pub fn found_dash_separator_before(&self, id: TokId) -> bool {
        self.get_token_before_sd(id)
            .0
            .is_some_and(|p| self.at(p).is_dash_separator())
    }

    /// e.g. "{tkn}-" or "{tkn} -"
    pub fn found_dash_separator_after(&self, id: TokId) -> bool {
        self.get_token_after_sd(id)
            .0
            .is_some_and(|p| self.at(p).is_dash_separator())
    }

    /// e.g. "01-{tkn}" or "1 ~ {tkn}". Returns [separator, number].
    pub fn check_episode_range_before(&self, id: TokId) -> Option<Seq<2>> {
        let (tkns, skipped) = self.category_sequence_before(
            self.index_of(id),
            [TokenCategory::Separator, TokenCategory::Unknown],
            true,
            false,
        )?;
        let num = self.at(tkns[1]);
        if !num.is_number_or_like_kind() || num.is_keyword() {
            return None;
        }
        // Avoid this case "11 - {tkn}", unless the number is zero padded e.g. "01 - {tkn}"
        if skipped > 0 && self.at(tkns[0]).is_dash_separator() && !is_number_zero_padded(&num.value)
        {
            return None;
        }
        Some(tkns)
    }

    /// e.g. "01-{tkn}" or "1 - {tkn}" (the latter only if `with_delimiters`).
    /// Returns [separator, number].
    pub fn check_number_range_before(&self, id: TokId, with_delimiters: bool) -> Option<Seq<2>> {
        let (tkns, _) = self.category_sequence_before(
            self.index_of(id),
            [TokenCategory::Separator, TokenCategory::Unknown],
            with_delimiters,
            false,
        )?;
        let num = self.at(tkns[1]);
        if !num.is_number_or_like_kind() || num.is_keyword() {
            return None;
        }
        Some(tkns)
    }

    /// e.g. "{tkn}-02" or "{tkn} - 02" (the latter only if `with_delimiters`).
    /// Returns [separator, number].
    pub fn check_number_range_after(&self, id: TokId, with_delimiters: bool) -> Option<Seq<2>> {
        let (tkns, _) = self.category_sequence_after(
            self.index_of(id),
            [TokenCategory::Separator, TokenCategory::Unknown],
            with_delimiters,
            false,
        )?;
        if !self.at(tkns[1]).is_number_kind() {
            return None;
        }
        Some(tkns)
    }

    /// e.g. "[abc][def][ghi].mkv"
    pub fn all_unknown_tokens_are_enclosed(&self) -> bool {
        !self.v.iter().any(|t| {
            !t.is_file_ext() && t.is_unknown() && !t.enclosed && t.value.chars().nth(1).is_some()
        })
    }

    /// True if the token is between `nb_left` unknown tokens on the left and `nb_right` on the
    /// right, ignoring delimiters and separators.
    pub fn is_between_unknown_tokens_sd(&self, id: TokId, nb_left: usize, nb_right: usize) -> bool {
        let idx = self.index_of(id);
        let cats = [TokenCategory::Unknown; 8];
        let mut out = [0; 8];
        if nb_left > 0
            && self
                .sequence_before_core(idx, &cats[..nb_left], true, true, &mut out[..nb_left])
                .is_none()
        {
            return false;
        }
        if nb_right > 0
            && self
                .sequence_after_core(idx, &cats[..nb_right], true, true, &mut out[..nb_right])
                .is_none()
        {
            return false;
        }
        true
    }

    // ---------------------------------------------------------------- combine

    /// Combines all tokens between `begin` and `end` (inclusive) into a single, well formatted
    /// token. e.g. "Violet" "." "Evergarden" -> "Violet Evergarden".
    pub fn combine_title(
        &mut self,
        begin: TokId,
        end: TokId,
        category: MetadataCategory,
    ) -> Option<TokId> {
        let bi = self.index_of(begin);
        let ei = self.index_of(end);
        // getFromToInc
        if bi < 0 || ei < 0 || bi > ei {
            return None;
        }
        let (bi, mut ei) = (bi as usize, ei as usize);

        let includes_opening_paren = self.v[bi..=ei].iter().any(|t| t.value == "(");

        for t in &mut self.v[bi..=ei] {
            if (t.is_opening_bracket() || t.is_closing_bracket())
                && t.value != "("
                && t.value != ")"
            {
                t.value.clear();
            }
        }

        // Check if the next non-delimiter token is a closing parenthesis.
        let mut end_id = end;
        if includes_opening_paren
            && let (Some(next), _) = self.get_token_after_sd(end)
            && self.at(next).is_closing_bracket()
            && self.at(next).value == ")"
        {
            // habari appends the token to a sub-slice of the live list, which overwrites the
            // slot right after `end` with a copy of it (possibly dropping a delimiter).
            let real = self.index_of(next) as usize;
            let slot = ei + 1;
            if real != slot {
                self.v[slot] = self.v[real].clone();
            }
            end_id = next;
            ei = slot;
        }

        // Delimiters: if all delimiters are the same, replace with a space; otherwise only the
        // majority ones.
        let tkns = &mut self.v[bi..=ei];
        let n = tkns.len();
        // Delimiters are single characters (' ', '_', '.', '|', ','), so a tiny table suffices.
        let mut counts: [(char, usize); 5] = [(' ', 0); 5];
        let mut distinct = 0usize;
        for t in tkns.iter().filter(|t| t.is_delimiter()) {
            let c = t.value.chars().next().unwrap_or(' ');
            if let Some(e) = counts[..distinct].iter_mut().find(|e| e.0 == c) {
                e.1 += 1;
            } else if distinct < counts.len() {
                counts[distinct] = (c, 1);
                distinct += 1;
            }
        }
        if distinct == 1 {
            for t in tkns.iter_mut().filter(|t| t.is_delimiter()) {
                t.value = " ".to_string();
            }
        } else {
            for t in tkns.iter_mut().filter(|t| t.is_delimiter()) {
                let c = t.value.chars().next().unwrap_or(' ');
                let count = counts[..distinct]
                    .iter()
                    .find(|e| e.0 == c)
                    .map_or(0, |e| e.1);
                if count > n / 2 {
                    t.value = " ".to_string();
                }
            }
        }
        for t in tkns.iter_mut() {
            if t.value == "_" {
                t.value = " ".to_string();
            }
        }

        let mut all_values = String::new();
        for t in tkns.iter() {
            all_values.push_str(&t.value);
        }

        let begin_tok = &self.v[bi];
        let combined = Token {
            id: begin_tok.id,
            value: all_values,
            kind: TokenKind::Word,
            category: TokenCategory::Known,
            meta: category,
            enclosed: begin_tok.enclosed,
            kw_category: KeywordCategory::None,
            kw_kind: crate::keyword::KeywordKind::CombinedWithNumber,
        };
        self.v[bi] = combined;

        let start = bi + 1;
        let end_idx = self.index_of(end_id);
        if end_idx >= 0 && end_idx as usize >= start {
            self.v.drain(start..=end_idx as usize);
        }
        Some(begin)
    }

    /// Merges "1" "." "5" into "1.5" when `id` is a number followed by a dot and a number.
    pub fn check_number_with_decimal(&mut self, id: TokId) -> Option<TokId> {
        if !self.at(id).is_number_kind() {
            return None;
        }
        let dot = self.get_token_after(id)?;
        if !self.at(dot).is_dot_delimiter() {
            return None;
        }
        let num = self.get_token_after(dot)?;
        if !self.at(num).is_number_kind() {
            return None;
        }
        // Faithful to habari, including its (always true) inner disjunction.
        let del_not_ok = match self.get_token_after(num) {
            None => true,
            Some(d) => {
                let d = self.at(d);
                !(d.is_delimiter()
                    || !d.is_opening_bracket()
                    || !d.is_closing_bracket()
                    || !d.is_separator())
            }
        };
        if del_not_ok && !self.is_last_token(num) {
            return None;
        }
        let num_value = self.at(num).value.clone();
        if let Some(t) = self.at_mut(id) {
            t.value.push('.');
            t.value.push_str(&num_value);
            t.kind = TokenKind::NumberLike;
        }
        self.remove_at(self.index_of(dot));
        self.remove_at(self.index_of(num));
        Some(id)
    }

    // ------------------------------------------------------------- list edits

    pub fn insert_at(&mut self, index: isize, tkn: Token) {
        if index < 0 || index as usize > self.v.len() {
            return;
        }
        self.v.insert(index as usize, tkn);
    }

    pub fn insert_at_end(&mut self, tkn: Token) {
        self.v.push(tkn);
    }

    pub fn insert_at_start(&mut self, tkn: Token) {
        self.v.insert(0, tkn);
    }

    pub fn insert_many_at(&mut self, index: isize, tkns: Vec<Token>) {
        if index < 0 || index as usize > self.v.len() {
            return;
        }
        let i = index as usize;
        self.v.splice(i..i, tkns);
    }

    pub fn insert_after(&mut self, index: isize, tkn: Token) {
        if index < 0 || index as usize > self.v.len() {
            return;
        }
        let i = (index as usize + 1).min(self.v.len());
        self.v.insert(i, tkn);
    }

    pub fn insert_many_after(&mut self, index: isize, tkns: Vec<Token>) {
        if index < 0 || index as usize > self.v.len() {
            return;
        }
        let i = (index as usize + 1).min(self.v.len());
        self.v.splice(i..i, tkns);
    }

    pub fn remove_at(&mut self, index: isize) {
        if index < 0 || index as usize >= self.v.len() {
            return;
        }
        self.v.remove(index as usize);
        self.sync_shadow();
    }

    pub fn overwrite_at(&mut self, index: isize, tkn: Token) {
        if index >= 0 && (index as usize) < self.v.len() {
            self.v[index as usize] = tkn;
        }
    }

    /// Replaces the token at `index` with `tkns`.
    /// e.g. 01 02 03 -> overwrite_and_insert_many_at(1, [04, 05]) -> 01 04 05 03
    pub fn overwrite_and_insert_many_at(&mut self, index: isize, tkns: Vec<Token>) {
        if index < 0 || index as usize >= self.v.len() {
            return;
        }
        let i = index as usize;
        let cur_len = self.v.len();
        let new_len = cur_len - 1 + tkns.len();
        if new_len <= self.cap {
            // Appended in place: the backing array is rewritten.
            self.v.splice(i..=i, tkns);
            self.sync_shadow();
        } else {
            // habari first shifts the tail left in place, then `append` reallocates: a running
            // range loop keeps the (shifted) old array.
            if let Some(s) = self.shadow.as_mut().filter(|s| s.attached) {
                if s.ids.len() < cur_len {
                    s.ids.resize(cur_len, NIL.id);
                }
                s.ids.copy_within(i + 1..cur_len, i);
                s.attached = false;
            }
            self.v.splice(i..=i, tkns);
            self.cap = grow_cap(self.cap, new_len);
        }
    }

    // ----------------------------------------------------------- range access

    pub fn get_from(&self, index: isize) -> &[Token] {
        if index < 0 || index as usize > self.v.len() {
            return &[];
        }
        &self.v[index as usize..]
    }

    pub fn get_to(&self, index: isize) -> &[Token] {
        if index < 0 || index as usize > self.v.len() {
            return &[];
        }
        &self.v[..index as usize]
    }

    pub fn get_to_inc(&self, index: isize) -> &[Token] {
        if index < 0 || index as usize + 1 > self.v.len() {
            return &[];
        }
        &self.v[..=index as usize]
    }

    pub fn get_from_to(&self, start: isize, end: isize) -> Option<&[Token]> {
        let len = self.v.len() as isize;
        if start < 0 || end < 0 || start > end || start > len || end > len {
            return None;
        }
        Some(&self.v[start as usize..end as usize])
    }

    pub fn get_from_to_inc(&self, start: isize, end: isize) -> Option<&[Token]> {
        let len = self.v.len() as isize;
        if start < 0 || end < 0 || start > end || start + 1 > len || end + 1 > len {
            return None;
        }
        Some(&self.v[start as usize..=end as usize])
    }

    // ------------------------------------------------------------- searching

    /// All tokens satisfying `pred`.
    pub fn filter(&self, pred: impl Fn(&Token) -> bool) -> Vec<TokId> {
        self.v.iter().filter(|t| pred(t)).map(|t| t.id).collect()
    }

    pub fn get_first_occurrence_after(
        &self,
        start: isize,
        pred: impl Fn(&Token) -> bool,
    ) -> Option<TokId> {
        let start = start.max(-1);
        if start + 1 > self.v.len() as isize {
            return None;
        }
        self.v[(start + 1) as usize..]
            .iter()
            .find(|t| pred(t))
            .map(|t| t.id)
    }

    pub fn get_first_occurrence_before(
        &self,
        start: isize,
        pred: impl Fn(&Token) -> bool,
    ) -> Option<TokId> {
        if start < 0 {
            return None;
        }
        let end = (start as usize).min(self.v.len());
        self.v[..end].iter().rev().find(|t| pred(t)).map(|t| t.id)
    }

    /// Collects tokens satisfying `pred` from `start` until `stop_if` holds.
    pub fn walk_and_collect_if(
        &self,
        start: isize,
        pred: impl Fn(&Token) -> bool,
        stop_if: impl Fn(&Token) -> bool,
    ) -> Vec<TokId> {
        if start + 1 > self.v.len() as isize - 1 || start < 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for t in &self.v[start as usize..] {
            if stop_if(t) {
                break;
            }
            if pred(t) {
                out.push(t.id);
            }
        }
        out
    }

    /// Like [`Self::walk_and_collect_if`], going backwards from `start` (inclusive).
    pub fn walk_back_and_collect_if(
        &self,
        start: isize,
        pred: impl Fn(&Token) -> bool,
        stop_if: impl Fn(&Token) -> bool,
    ) -> Vec<TokId> {
        if start - 1 < 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let from = (start as usize).min(self.v.len().saturating_sub(1));
        for t in self.v[..=from].iter().rev() {
            if stop_if(t) {
                break;
            }
            if pred(t) {
                out.push(t.id);
            }
        }
        out
    }

    // ---------------------------------------------------- category sequences

    fn sequence_after_core(
        &self,
        start: isize,
        cats: &[TokenCategory],
        skip_delimiters: bool,
        skip_separators: bool,
        out: &mut [TokId],
    ) -> Option<usize> {
        let start = start.max(-1);
        if start + 1 > self.v.len() as isize {
            return None;
        }
        let mut skipped = 0;
        let mut n = 0;
        for t in &self.v[(start + 1) as usize..] {
            if n == cats.len() {
                break;
            }
            if skip_delimiters && t.is_delimiter() {
                skipped += 1;
                continue;
            }
            if skip_separators && t.is_separator() {
                skipped += 1;
                continue;
            }
            if t.is_category(cats[n]) {
                out[n] = t.id;
                n += 1;
            } else {
                break;
            }
        }
        (n == cats.len()).then_some(skipped)
    }

    fn sequence_before_core(
        &self,
        start: isize,
        cats: &[TokenCategory],
        skip_delimiters: bool,
        skip_separators: bool,
        out: &mut [TokId],
    ) -> Option<usize> {
        if start < 0 {
            return None;
        }
        let end = (start as usize).min(self.v.len());
        let mut skipped = 0;
        let mut n = 0;
        for t in self.v[..end].iter().rev() {
            if n == cats.len() {
                break;
            }
            if skip_delimiters && t.is_delimiter() {
                skipped += 1;
                continue;
            }
            if skip_separators && t.is_separator() {
                skipped += 1;
                continue;
            }
            if t.is_category(cats[n]) {
                out[n] = t.id;
                n += 1;
            } else {
                break;
            }
        }
        (n == cats.len()).then_some(skipped)
    }

    /// Tokens of the given categories following `start`; returns them and the number of
    /// skipped delimiters/separators.
    pub fn category_sequence_after<const N: usize>(
        &self,
        start: isize,
        cats: [TokenCategory; N],
        skip_delimiters: bool,
        skip_separators: bool,
    ) -> Option<(Seq<N>, usize)> {
        let mut out = [0; N];
        self.sequence_after_core(start, &cats, skip_delimiters, skip_separators, &mut out)
            .map(|s| (out, s))
    }

    pub fn category_sequence_after_inc<const N: usize>(
        &self,
        start: isize,
        cats: [TokenCategory; N],
        skip_delimiters: bool,
        skip_separators: bool,
    ) -> Option<(Seq<N>, usize)> {
        self.category_sequence_after(start - 1, cats, skip_delimiters, skip_separators)
    }

    /// Tokens of the given categories preceding `start` (nearest first).
    pub fn category_sequence_before<const N: usize>(
        &self,
        start: isize,
        cats: [TokenCategory; N],
        skip_delimiters: bool,
        skip_separators: bool,
    ) -> Option<(Seq<N>, usize)> {
        let mut out = [0; N];
        self.sequence_before_core(start, &cats, skip_delimiters, skip_separators, &mut out)
            .map(|s| (out, s))
    }

    pub fn category_sequence_before_inc<const N: usize>(
        &self,
        start: isize,
        cats: [TokenCategory; N],
        skip_delimiters: bool,
        skip_separators: bool,
    ) -> Option<(Seq<N>, usize)> {
        self.category_sequence_before(start + 1, cats, skip_delimiters, skip_separators)
    }

    /// The tokens right after `start` whose upper-cased values equal `strs` (case-insensitively).
    pub fn peek_values_after(&self, start: isize, strs: &[&str]) -> Option<Vec<TokId>> {
        if start + 1 + strs.len() as isize > self.v.len() as isize || start + 1 < 0 {
            return None;
        }
        let from = (start + 1) as usize;
        let toks = &self.v[from..from + strs.len()];
        if toks.iter().zip(strs).all(|(t, s)| eq_upper(&t.value, s)) {
            Some(toks.iter().map(|t| t.id).collect())
        } else {
            None
        }
    }

    // -------------------------------------------------- find by category

    pub fn find_with_metadata_category(&self, cat: MetadataCategory) -> Vec<TokId> {
        self.v
            .iter()
            .filter(|t| t.meta == cat)
            .map(|t| t.id)
            .collect()
    }

    pub fn find_with_keyword_category(&self, cat: KeywordCategory) -> Vec<TokId> {
        self.v
            .iter()
            .filter(|t| t.kw_category == cat && t.is_keyword())
            .map(|t| t.id)
            .collect()
    }

    /// `["a", "b"]`-style dump of values (debugging).
    pub fn s_print(&self) -> String {
        let vals: Vec<String> = self.v.iter().map(|t| format!("\"{}\"", t.value)).collect();
        format!("[{}]", vals.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn set_up() -> Tokens {
        let mut t = Tokens::new();
        for v in ["A", "B", "C", "D", "E"] {
            t.push_new(v, TokenCategory::Unknown);
        }
        t
    }

    fn values(t: &[Token]) -> Vec<&str> {
        t.iter().map(|t| t.value.as_str()).collect()
    }

    #[test]
    fn token_functions() {
        let tl = set_up();
        assert_eq!(tl.get_at_safe(1).unwrap().value, "B");
        assert!(tl.get_at_safe(5).is_none());

        let mut tl = set_up();
        tl.remove_at(1);
        assert_eq!(tl.get_at_safe(1).unwrap().value, "C");

        let mut tl = set_up();
        let x = tl.new_token("X");
        tl.overwrite_at(1, x);
        assert_eq!(tl.get_at_safe(1).unwrap().value, "X");

        let tl = set_up();
        assert_eq!(values(tl.get_from(1)), ["B", "C", "D", "E"]);
        assert_eq!(values(tl.get_to(3)), ["A", "B", "C"]);
        assert_eq!(values(tl.get_to_inc(3)), ["A", "B", "C", "D"]);
        assert_eq!(values(tl.get_from_to(1, 3).unwrap()), ["B", "C"]);
        assert_eq!(values(tl.get_from_to_inc(0, 2).unwrap()), ["A", "B", "C"]);
        assert!(tl.get_from_to(3, 1).is_none());

        let mut tl = set_up();
        let x = tl.new_token("X");
        tl.insert_at_start(x);
        assert_eq!(tl.get_at_safe(0).unwrap().value, "X");

        let mut tl = set_up();
        let (x, y) = (tl.new_token("X"), tl.new_token("Y"));
        tl.insert_many_at(1, vec![x, y]);
        assert_eq!(values(&tl.v), ["A", "X", "Y", "B", "C", "D", "E"]);

        let mut tl = set_up();
        let (x, y) = (tl.new_token("X"), tl.new_token("Y"));
        tl.overwrite_and_insert_many_at(1, vec![x, y]);
        assert_eq!(values(&tl.v), ["A", "X", "Y", "C", "D", "E"]);
    }

    #[test]
    fn sequence_functions() {
        use TokenCategory as C;
        let tm = tokenize("01 - 05");

        // after
        let (_, skipped) = tm
            .category_sequence_after(
                0,
                [C::Delimiter, C::Separator, C::Delimiter, C::Unknown],
                false,
                false,
            )
            .expect("found");
        assert_eq!(skipped, 0);
        let (_, skipped) = tm
            .category_sequence_after_inc(
                0,
                [
                    C::Unknown,
                    C::Delimiter,
                    C::Separator,
                    C::Delimiter,
                    C::Unknown,
                ],
                false,
                false,
            )
            .expect("found");
        assert_eq!(skipped, 0);
        let (_, skipped) = tm
            .category_sequence_after(0, [C::Separator, C::Unknown], true, false)
            .expect("found");
        assert_eq!(skipped, 2);
        let (_, skipped) = tm
            .category_sequence_after_inc(0, [C::Unknown, C::Separator, C::Unknown], true, false)
            .expect("found");
        assert_eq!(skipped, 2);

        // before
        let (_, skipped) = tm
            .category_sequence_before(
                4,
                [C::Delimiter, C::Separator, C::Delimiter, C::Unknown],
                false,
                false,
            )
            .expect("found");
        assert_eq!(skipped, 0);
        let (_, skipped) = tm
            .category_sequence_before_inc(
                4,
                [
                    C::Unknown,
                    C::Delimiter,
                    C::Separator,
                    C::Delimiter,
                    C::Unknown,
                ],
                false,
                false,
            )
            .expect("found");
        assert_eq!(skipped, 0);
        let (_, skipped) = tm
            .category_sequence_before(4, [C::Separator, C::Unknown], true, false)
            .expect("found");
        assert_eq!(skipped, 2);

        // peek
        assert!(tm.peek_values_after(0, &[" ", "-", " ", "05"]).is_some());
        assert!(
            tm.peek_values_after(0, &[" ", "-", " ", "05", " "])
                .is_none()
        ); // out of range
    }

    #[test]
    fn first_occurrence() {
        let tm = tokenize("01 - 05 - 06");
        assert!(tm.get_at_safe(0).is_some());

        let f = tm
            .get_first_occurrence_after(0, |t| t.is_unknown() && t.is_number_kind())
            .expect("found");
        assert_eq!(tm.at(f).value, "05");

        let f2 = tm
            .get_first_occurrence_after(tm.index_of(f), |t| t.is_unknown() && t.is_number_kind())
            .expect("found");
        assert_eq!(tm.at(f2).value, "06");

        let f3 = tm
            .get_first_occurrence_before(tm.index_of(f), |t| t.is_unknown() && t.is_number_kind())
            .expect("found");
        assert_eq!(tm.at(f3).value, "01");
    }

    #[test]
    fn decimal_merge() {
        let mut tm = tokenize("Evangelion 1.11 Thrice");
        let one = tm.v.iter().find(|t| t.value == "1").unwrap().id;
        assert!(tm.check_number_with_decimal(one).is_some());
        assert_eq!(
            tm.s_print(),
            r#"["Evangelion", " ", "1.11", " ", "Thrice"]"#
        );
        assert!(tm.at(one).is_number_like_kind());
    }

    #[test]
    fn go_append_growth() {
        // Capacities of a slice of pointers grown one element at a time.
        let mut cap = 0;
        let mut caps = Vec::new();
        for len in 1..=70 {
            if len > cap {
                cap = grow_cap(cap, len);
                caps.push(cap);
            }
        }
        assert_eq!(caps, [1, 2, 4, 8, 16, 32, 64, 143]);
    }

    #[test]
    fn combine_title_merges_delimiters() {
        // All delimiters are the same: replaced with spaces.
        let mut tm = tokenize("Violet.Evergarden.The.Movie");
        let (first, last) = (tm.v[0].id, tm.v.last().unwrap().id);
        tm.combine_title(first, last, MetadataCategory::Title);
        assert_eq!(tm.len(), 1);
        assert_eq!(tm.v[0].value, "Violet Evergarden The Movie");
        assert!(tm.v[0].is_metadata_category(MetadataCategory::Title));

        // Mixed delimiters: only the majority becomes a space, "_" is always a space.
        let mut tm = tokenize("Violet.Evergarden.The_Movie");
        let (first, last) = (tm.v[0].id, tm.v.last().unwrap().id);
        tm.combine_title(first, last, MetadataCategory::Title);
        assert_eq!(tm.v[0].value, "Violet.Evergarden.The Movie");
    }
}
