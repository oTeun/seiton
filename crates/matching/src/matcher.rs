// Port of Seanime (https://github.com/5rahim/seanime), Copyright (c) 5rahim, GPL-3.0.
// This file is a derivative work and is licensed under the GNU GPL v3 or later.

//! Media container (token index) and the scoring matcher (port of
//! `scanner/media_container.go` and `scanner/matcher.go`).

use crate::comparison::extract_season_number;
use crate::dice::Bigrams;
use crate::local_file::{FormatHint, LocalFile};
use crate::media::MatchMedia;
use crate::normalize::{
    NormalizedTitle, contains_all_tokens, has_strong_match, normalize_title, significant_tokens,
    weighted_token_match_ratio,
};
use crate::text::is_mostly_latin;
use seiton_core::{AnimeId, MediaFormat};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

// Title scores (highest priority).
const SCORE_TITLE_EXACT: f64 = 15.0;
const SCORE_TITLE_DECAY: f64 = 5.0;
const SCORE_TITLE_NORMALIZED_EQ: f64 = 14.0;
const SCORE_TITLE_TOKEN_PERFECT: f64 = 12.0;
const SCORE_TITLE_TOKEN_COMPLETE: f64 = 10.0;
const SCORE_TITLE_TOKEN_HIGH: f64 = 8.0;
const SCORE_TITLE_TOKEN_MEDIUM: f64 = 5.0;
const SCORE_TITLE_FUZZY_HIGH: f64 = 6.0;
const SCORE_TITLE_FUZZY_MEDIUM: f64 = 3.0;
const SCORE_TITLE_BASE_MATCH: f64 = 4.0;
const SCORE_TITLE_MAIN_BONUS: f64 = 2.0;
// Season/part.
const SCORE_SEASON_EXACT: f64 = 5.0;
const SCORE_SEASON_MISMATCH: f64 = -8.0;
const SCORE_SEASON_IMPLICIT_PENALTY: f64 = -3.0;
const SCORE_PART_EXACT: f64 = 3.0;
const SCORE_PART_MISMATCH: f64 = -5.0;
// Format.
const SCORE_FORMAT_MATCH: f64 = 5.0;
const SCORE_FORMAT_MISMATCH: f64 = -5.0;
// Year.
const SCORE_YEAR_EXACT: f64 = 4.0;
const SCORE_YEAR_CLOSE: f64 = 2.0;
const SCORE_YEAR_MISMATCH: f64 = -10.0;
// Thresholds.
/// Minimum total score for a match.
pub const THRESHOLD_MATCH: f64 = 6.0;
const THRESHOLD_TOKEN_HIGH: f64 = 0.9;
const THRESHOLD_TOKEN_MEDIUM: f64 = 0.7;
const THRESHOLD_FUZZY_HIGH: f64 = 0.90;
const THRESHOLD_FUZZY_MEDIUM: f64 = 0.80;
const THRESHOLD_BASE_TITLE_FUZZY: f64 = 0.85;
/// Full-title similarity from which a contradicting year tag is distrusted (#73).
const THRESHOLD_TITLE_NEAR_EXACT: f64 = 0.90;
const THRESHOLD_NORMAL_TITLE_LENGTH: usize = 4;
/// Candidates whose best title score is below this are skipped.
const MIN_TITLE_SCORE: f64 = 2.0;

/// All candidate media with pre-normalized titles and an inverted token index.
#[derive(Clone, Debug, Default)]
pub struct MediaContainer {
    media: Vec<MatchMedia>,
    titles: Vec<Vec<NormalizedTitle>>,
    /// Season and part of each media (`media_season`, `media_part`), worked out at most once
    /// per container: they depend on the media alone, and the matcher asks for every candidate
    /// of every file (#259). Filled on first use, so a container rebuilt to match a single file
    /// (Now Playing) only pays for the candidates that file reaches.
    season_part: Vec<OnceLock<SeasonPart>>,
    /// What scoring needs from each title, parallel to `titles` (#260). Filled on first use
    /// like `season_part`, so only media some file reaches as a candidate pay for (and hold)
    /// their keys.
    keys: Vec<OnceLock<Box<[TitleKey]>>>,
    by_id: HashMap<AnimeId, usize>,
    /// token -> indices of media having it in a title (insertion order).
    token_index: HashMap<String, Vec<usize>>,
    /// Normalized user synonym -> media index (first media wins).
    user_synonyms: HashMap<String, usize>,
}

impl MediaContainer {
    /// Build the container. Order matters: on equal scores the earlier media wins, so pass the
    /// user's collection first and relation nodes after (see [`crate::candidate_ids`]).
    /// Duplicate ids are dropped (first occurrence kept).
    pub fn new(media: impl IntoIterator<Item = MatchMedia>) -> Self {
        let mut c = MediaContainer::default();
        for m in media {
            if c.by_id.contains_key(&m.id) {
                continue;
            }
            let idx = c.media.len();
            let mut titles = Vec::new();
            let mut seen_tokens = HashSet::new();
            let mut add = |t: &str, is_main: bool| {
                if t.is_empty() {
                    return;
                }
                let mut nt = normalize_title(t);
                nt.is_main = is_main;
                let tokens = significant_tokens(&nt.tokens);
                for tok in &tokens {
                    if seen_tokens.insert(tok.to_string()) {
                        c.token_index.entry(tok.to_string()).or_default().push(idx);
                    }
                }
                // Compound tokens of short neighbours: "re" + "zero" -> "rezero".
                for w in tokens.windows(2) {
                    if w[0].len() <= 5 && w[1].len() <= 5 {
                        let compound = format!("{}{}", w[0], w[1]);
                        if seen_tokens.insert(compound.clone()) {
                            c.token_index.entry(compound).or_default().push(idx);
                        }
                    }
                }
                titles.push(nt);
            };
            add(&m.romaji, true);
            add(&m.english, true);
            add(&m.native, false);
            add(&m.user_preferred, true);
            for s in &m.synonyms {
                if is_mostly_latin(s) {
                    add(s, false);
                }
            }
            for s in &m.user_synonyms {
                add(s, false);
            }
            for s in &m.user_synonyms {
                let n = normalize_title(s).normalized;
                if !n.is_empty() {
                    c.user_synonyms.entry(n).or_insert(idx);
                }
            }
            c.by_id.insert(m.id, idx);
            // Pushed together with `media` and `titles` (after the duplicate check above), so
            // every per-media vector shares one index.
            c.season_part.push(OnceLock::new());
            c.keys.push(OnceLock::new());
            c.titles.push(titles);
            c.media.push(m);
        }
        c
    }

    /// Season and part of the media at `idx`, worked out on first use.
    fn season_part(&self, idx: usize) -> SeasonPart {
        *self.season_part[idx].get_or_init(|| SeasonPart::of(&self.media[idx], &self.titles[idx]))
    }

    /// Scoring keys of the titles of the media at `idx`, worked out on first use.
    fn keys(&self, idx: usize) -> &[TitleKey] {
        self.keys[idx].get_or_init(|| self.titles[idx].iter().map(TitleKey::new).collect())
    }

    pub fn media(&self) -> &[MatchMedia] {
        &self.media
    }

    pub fn get(&self, id: AnimeId) -> Option<&MatchMedia> {
        self.by_id.get(&id).map(|&i| &self.media[i])
    }

    pub fn is_empty(&self) -> bool {
        self.media.is_empty()
    }

    pub fn len(&self) -> usize {
        self.media.len()
    }
}

/// Why a file did (not) match.
#[derive(Clone, Debug, PartialEq)]
pub enum MatchReason {
    /// Best candidate scored at least [`THRESHOLD_MATCH`].
    Scored,
    /// A title variation equals one of the user's synonyms for the media.
    UserSynonym,
    /// The file was already matched (or locked) and was left alone.
    AlreadyMatched,
    NoParsedTitle,
    NoTitleVariations,
    /// Best score below the threshold (the best candidate, if any, is still reported).
    ScoreTooLow,
    NoMedia,
}

/// Result of matching one file.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchOutcome {
    /// Matched media (only set when accepted).
    pub media_id: Option<AnimeId>,
    /// Best candidate even when rejected (for "did you mean" UIs and logs).
    pub best: Option<AnimeId>,
    pub score: f64,
    pub reason: MatchReason,
}

impl MatchOutcome {
    fn rejected(reason: MatchReason) -> Self {
        MatchOutcome {
            media_id: None,
            best: None,
            score: 0.0,
            reason,
        }
    }
}

/// Scoring matcher (Seanime's default, non-legacy algorithm).
#[derive(Clone, Copy, Debug)]
pub struct Matcher<'a> {
    container: &'a MediaContainer,
}

impl<'a> Matcher<'a> {
    pub fn new(container: &'a MediaContainer) -> Self {
        Matcher { container }
    }

    /// Match every file whose `media_id` is unset, writing the result into it.
    pub fn match_files(&self, files: &mut [LocalFile]) -> Vec<MatchOutcome> {
        files
            .iter_mut()
            .map(|f| {
                if f.media_id.is_some() {
                    return MatchOutcome {
                        media_id: f.media_id,
                        best: f.media_id,
                        score: 0.0,
                        reason: MatchReason::AlreadyMatched,
                    };
                }
                let o = self.match_file(f);
                f.media_id = o.media_id;
                o
            })
            .collect()
    }

    /// Best-scoring candidates for a file, highest first (NP-12 candidate picker). A user
    /// synonym match is returned alone with an infinite score; unscorable files give none.
    pub fn candidates(&self, lf: &LocalFile, limit: usize) -> Vec<(AnimeId, f64)> {
        match self.score_all(lf, &[]) {
            Ok(mut scored) => {
                // Stable: equal scores keep container order.
                scored.sort_by(|a, b| b.1.total_cmp(&a.1));
                scored
                    .into_iter()
                    .take(limit)
                    .map(|(i, s)| (self.container.media[i].id, s))
                    .collect()
            }
            Err(o) => o.media_id.map(|id| (id, o.score)).into_iter().collect(),
        }
    }

    /// Scores of every candidate media (container index, score), or the final outcome when
    /// the file cannot be scored or matches a user synonym. Media in `exclude` are skipped.
    fn score_all(
        &self,
        lf: &LocalFile,
        exclude: &[AnimeId],
    ) -> Result<Vec<(usize, f64)>, MatchOutcome> {
        if self.container.is_empty() {
            return Err(MatchOutcome::rejected(MatchReason::NoMedia));
        }
        if lf.parsed_title().is_empty() {
            return Err(MatchOutcome::rejected(MatchReason::NoParsedTitle));
        }
        let variations = lf.title_variations();
        if variations.is_empty() {
            return Err(MatchOutcome::rejected(MatchReason::NoTitleVariations));
        }

        // Parent-folder titles (not the file's or the closest folder's) are penalized so a
        // generic root such as "Monogatari Series" cannot outscore the specific title.
        let mut primary: HashSet<&str> = HashSet::new();
        if !lf.parsed.title.is_empty() {
            primary.insert(&lf.parsed.title);
        }
        let ft = lf.folder_title();
        if !ft.is_empty() && ft != lf.parsed.title {
            primary.insert(ft);
        }
        let extra: HashSet<&str> = lf
            .all_folder_titles()
            .into_iter()
            .filter(|t| !primary.contains(t))
            .collect();

        let file_titles: Vec<NormalizedTitle> = variations
            .iter()
            .filter(|t| !t.is_empty())
            .map(|t| {
                let mut nt = normalize_title(t);
                nt.is_extra = extra.contains(t.as_str());
                nt
            })
            .collect();

        // User synonyms take priority over scoring (MATCH-11).
        for ft in &file_titles {
            if let Some(&idx) = self.container.user_synonyms.get(&ft.normalized)
                && !exclude.contains(&self.container.media[idx].id)
            {
                let id = self.container.media[idx].id;
                return Err(MatchOutcome {
                    media_id: Some(id),
                    best: Some(id),
                    score: f64::INFINITY,
                    reason: MatchReason::UserSynonym,
                });
            }
        }

        let mut file_season = lf.season_signal();
        let mut file_part = lf.part_signal();
        let mut file_year = lf.year_signal();
        let file_format = lf.format_hint();
        for nv in &file_titles {
            if file_season == -1 && nv.season > 0 {
                file_season = nv.season;
            }
            if file_part == -1 && nv.part > 0 {
                file_part = nv.part;
            }
            if file_year == -1 && nv.year > 0 {
                file_year = nv.year;
            }
        }

        // Candidates sharing a significant token with any variation; all media if none.
        let mut seen = HashSet::new();
        let mut candidates: Vec<usize> = Vec::new();
        for nv in &file_titles {
            for tok in significant_tokens(&nv.tokens) {
                if let Some(ids) = self.container.token_index.get(tok) {
                    for &i in ids {
                        if seen.insert(i) {
                            candidates.push(i);
                        }
                    }
                }
            }
        }
        if candidates.is_empty() {
            candidates = (0..self.container.media.len()).collect();
        }
        // Deterministic tie-break: equal scores go to the media listed first in the container.
        candidates.sort_unstable();

        let file_keys: Vec<TitleKey> = file_titles.iter().map(TitleKey::new).collect();

        // Excluded media are scored too (and dropped at the end) so the year verdict below does
        // not change when a retry excludes the media that agreed with the tag.
        let mut parts = Vec::with_capacity(candidates.len());
        for idx in candidates {
            let media = &self.container.media[idx];
            let titles = &self.container.titles[idx];
            if titles.is_empty() {
                continue;
            }
            // Dice of each (file title, media title) pair is worked out at most once, for the
            // title score and the base score together (#260).
            let mut pairs = PairDice::new(&file_keys, self.container.keys(idx));
            let title_score = title_score(&file_titles, titles, &mut pairs);
            if title_score < MIN_TITLE_SCORE {
                continue;
            }
            let SeasonPart {
                season: m_season,
                season_explicit: m_season_explicit,
                season_conf: m_season_conf,
                part: m_part,
                part_explicit: m_part_explicit,
            } = self.container.season_part(idx);
            let season_part = season_part_score(
                file_season,
                file_part,
                m_season,
                m_season_explicit,
                m_season_conf,
                m_part,
                m_part_explicit,
            );
            parts.push(ScoreParts {
                idx,
                title: title_score,
                season_part,
                later_season: file_season > 1 && m_season == file_season,
                base: base_title_score(&file_titles, titles, &mut pairs),
                format: format_score(file_format, media.format),
                excluded: exclude.contains(&media.id),
            });
        }

        // The year is scored once every candidate is known: a tag that contradicts every
        // near-exact full-title match, but fits a weaker one, is ignored (#73).
        if year_tag_contradicted(file_year, &parts, &self.container.media) {
            file_year = -1;
        }
        Ok(parts
            .iter()
            .filter(|p| !p.excluded)
            .map(|p| {
                let media = &self.container.media[p.idx];
                let mut score = p.title + p.season_part;
                // "Title (2017) S02E04" names the series' first year, not this season's.
                let series_year = p.later_season && i32::from(media.start_year) > file_year;
                if !series_year {
                    score += year_score(file_year, media, p.title);
                }
                if p.base > 0.0 && p.season_part >= 0.0 {
                    score += p.base;
                }
                score += p.format;
                (p.idx, score)
            })
            .collect())
    }

    /// Score one file against every candidate and return the best match.
    pub fn match_file(&self, lf: &LocalFile) -> MatchOutcome {
        self.match_file_excluding(lf, &[])
    }

    /// [`match_file`](Self::match_file) ignoring the media in `exclude` (the torrent examine
    /// step retries with the next-best candidate when validation rejects the best one).
    pub fn match_file_excluding(&self, lf: &LocalFile, exclude: &[AnimeId]) -> MatchOutcome {
        let scored = match self.score_all(lf, exclude) {
            Ok(s) => s,
            Err(outcome) => return outcome,
        };
        let mut best: Option<(usize, f64)> = None;
        for (idx, score) in scored {
            if best.is_none_or(|(_, b)| score > b) {
                best = Some((idx, score));
            }
        }
        match best {
            Some((idx, score)) => {
                let id = self.container.media[idx].id;
                let accepted = score >= THRESHOLD_MATCH;
                MatchOutcome {
                    media_id: accepted.then_some(id),
                    best: Some(id),
                    score,
                    reason: if accepted {
                        MatchReason::Scored
                    } else {
                        MatchReason::ScoreTooLow
                    },
                }
            }
            None => MatchOutcome::rejected(MatchReason::ScoreTooLow),
        }
    }
}

fn format_score(hint: FormatHint, format: Option<MediaFormat>) -> f64 {
    use MediaFormat::*;
    let Some(f) = format else { return 0.0 };
    let tv = matches!(f, Tv | TvShort);
    match hint {
        FormatHint::Ova | FormatHint::Special if matches!(f, Ova | Special) => SCORE_FORMAT_MATCH,
        FormatHint::Ova | FormatHint::Special if tv => SCORE_FORMAT_MISMATCH,
        FormatHint::Movie if f == Movie => SCORE_FORMAT_MATCH,
        FormatHint::Movie if tv => SCORE_FORMAT_MISMATCH,
        _ => 0.0,
    }
}

/// What a media's titles say about its season and part, as `season_part_score` takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SeasonPart {
    season: i32,
    season_explicit: bool,
    season_conf: f64,
    part: i32,
    part_explicit: bool,
}

impl SeasonPart {
    fn of(media: &MatchMedia, titles: &[NormalizedTitle]) -> Self {
        let (season, season_explicit, season_conf) = media_season(media, titles);
        let (part, part_explicit) = media_part(titles);
        SeasonPart {
            season,
            season_explicit,
            season_conf,
            part,
            part_explicit,
        }
    }
}

/// `(season, explicit, confidence)` of a media (Seanime `getMediaSeason`).
fn media_season(media: &MatchMedia, titles: &[NormalizedTitle]) -> (i32, bool, f64) {
    let s = media.possible_season_number();
    if s > 0 {
        return (s, true, 1.0);
    }
    if let Some(t) = titles.iter().find(|t| t.is_main && t.season > 0) {
        return (t.season, true, 1.0);
    }
    // Non-main synonyms: confidence = share of synonyms naming a season (e.g. FMA Brotherhood
    // has "FMA 2" among 35+ synonyms, so a mismatch barely counts).
    let non_main: Vec<&NormalizedTitle> = titles.iter().filter(|t| !t.is_main).collect();
    let with_season: Vec<&&NormalizedTitle> = non_main.iter().filter(|t| t.season > 0).collect();
    if let Some(first) = with_season.first() {
        return (
            first.season,
            false,
            with_season.len() as f64 / non_main.len() as f64,
        );
    }
    let all: Vec<&str> = media.all_titles().collect();
    let seasons: Vec<i32> = all
        .iter()
        .map(|t| extract_season_number(t))
        .filter(|&s| s > 0)
        .collect();
    if let Some(&first) = seasons.first() {
        return (first, false, seasons.len() as f64 / all.len() as f64);
    }
    (-1, false, 0.0)
}

fn media_part(titles: &[NormalizedTitle]) -> (i32, bool) {
    if let Some(t) = titles.iter().find(|t| t.is_main && t.part > 0) {
        return (t.part, true);
    }
    if let Some(t) = titles.iter().find(|t| !t.is_main && t.part > 0) {
        return (t.part, false);
    }
    (-1, false)
}

/// What scoring needs from a title beyond [`NormalizedTitle`], worked out once per title
/// instead of once per compared pair (#260): a media title meets every file, a file title
/// every candidate.
#[derive(Clone, Debug, Default)]
struct TitleKey {
    /// Bigrams of `normalized`, for Dice.
    grams: Bigrams,
    /// How many tokens are significant (the complexity bonus).
    significant: usize,
    /// The tokens `compare_tokens` compares: the significant ones, or all when none is.
    tokens: Vec<String>,
}

impl TitleKey {
    fn new(t: &NormalizedTitle) -> Self {
        let significant = significant_tokens(&t.tokens);
        let count = significant.len();
        let tokens: Vec<String> = if significant.is_empty() {
            t.tokens.clone()
        } else {
            significant.into_iter().map(str::to_owned).collect()
        };
        TitleKey {
            // `normalized` is lowercase already.
            grams: Bigrams::new(&t.normalized),
            significant: count,
            tokens,
        }
    }
}

/// Dice of (file title, media title) pairs for one candidate, each worked out on first use.
struct PairDice<'a> {
    file: &'a [TitleKey],
    media: &'a [TitleKey],
    /// Row per file title; NaN = not worked out yet (Dice itself is never NaN).
    memo: Vec<f64>,
}

impl<'a> PairDice<'a> {
    fn new(file: &'a [TitleKey], media: &'a [TitleKey]) -> Self {
        PairDice {
            file,
            media,
            memo: vec![f64::NAN; file.len() * media.len()],
        }
    }

    fn get(&mut self, file: usize, media: usize) -> f64 {
        let at = file * self.media.len() + media;
        if self.memo[at].is_nan() {
            self.memo[at] = self.file[file].grams.dice(&self.media[media].grams);
        }
        self.memo[at]
    }
}

/// `file` and `media` are the titles `pairs` was built for, in the same order.
fn title_score(file: &[NormalizedTitle], media: &[NormalizedTitle], pairs: &mut PairDice) -> f64 {
    let mut best = 0.0;
    for (i, fv) in file.iter().enumerate() {
        for (j, mt) in media.iter().enumerate() {
            let mut s = compare_titles(fv, mt, i, j, pairs);
            if fv.is_extra {
                s -= 2.0;
            }
            if s > best {
                best = s;
            }
        }
    }
    best
}

fn eq_fold(a: &str, b: &str) -> bool {
    // Go strings.EqualFold: Unicode simple case folding.
    a.len() == b.len() && a.eq_ignore_ascii_case(b)
        || a.chars().count() == b.chars().count()
            && a.chars().zip(b.chars()).all(|(x, y)| {
                x == y
                    || x.to_lowercase().eq(y.to_lowercase())
                    || x.to_uppercase().eq(y.to_uppercase())
            })
}

/// `i` and `j` are the positions of `file` and `media` in `pairs`.
fn compare_titles(
    file: &NormalizedTitle,
    media: &NormalizedTitle,
    i: usize,
    j: usize,
    pairs: &mut PairDice,
) -> f64 {
    let (fk, mk) = (&pairs.file[i], &pairs.media[j]);
    let main = if media.is_main {
        SCORE_TITLE_MAIN_BONUS
    } else {
        0.0
    };
    if eq_fold(&file.original, &media.original) {
        let mut s = SCORE_TITLE_EXACT;
        if file.original.len() < THRESHOLD_NORMAL_TITLE_LENGTH {
            s -= SCORE_TITLE_DECAY;
        } else {
            s += complexity_bonus(fk.significant);
        }
        return s + main;
    }
    // Non-Latin titles normalize to "", and "" would otherwise equal every other empty title.
    if file.normalized.is_empty() || media.normalized.is_empty() {
        return 0.0;
    }
    if file.normalized == media.normalized {
        let mut s = SCORE_TITLE_NORMALIZED_EQ;
        if file.normalized.len() < THRESHOLD_NORMAL_TITLE_LENGTH {
            s -= SCORE_TITLE_DECAY;
        } else {
            s += complexity_bonus(fk.significant);
        }
        return s + main;
    }
    let token = compare_tokens(fk, mk);
    if token >= SCORE_TITLE_TOKEN_PERFECT {
        return token + main;
    }
    let fuzzy = pairs.get(i, j);
    if fuzzy >= THRESHOLD_FUZZY_HIGH {
        return SCORE_TITLE_FUZZY_HIGH + (fuzzy - THRESHOLD_FUZZY_HIGH) * 5.0 + main;
    }
    if fuzzy >= THRESHOLD_FUZZY_MEDIUM {
        return SCORE_TITLE_FUZZY_MEDIUM + (fuzzy - THRESHOLD_FUZZY_MEDIUM) * 5.0 + main;
    }
    let scaled = fuzzy * 5.0;
    if token > scaled {
        return token + main;
    }
    // Main-title bonus only for a decent fuzzy score or a strong token hit, so random words
    // plus the bonus cannot look like a match.
    if media.is_main {
        // Every token counts here, not only the significant ones of the keys.
        if scaled > 2.5 || has_strong_match(&file.tokens, &media.tokens) {
            return scaled + SCORE_TITLE_MAIN_BONUS;
        }
    }
    scaled
}

fn compare_tokens(file: &TitleKey, media: &TitleKey) -> f64 {
    let (fs, ms) = (&file.tokens, &media.tokens);
    if fs.is_empty() || ms.is_empty() {
        return 0.0;
    }

    if contains_all_tokens(fs, ms) && contains_all_tokens(ms, fs) {
        let mut s = SCORE_TITLE_TOKEN_PERFECT;
        if fs.len() == 1 && fs[0].len() < 4 {
            s -= SCORE_TITLE_DECAY;
        } else {
            s += complexity_bonus(fs.len());
        }
        return s;
    }
    if fs.len().min(ms.len()) >= 2 && (contains_all_tokens(fs, ms) || contains_all_tokens(ms, fs)) {
        return SCORE_TITLE_TOKEN_COMPLETE;
    }
    let ratio = weighted_token_match_ratio(fs, ms);
    // A match made only of years/noise words is no match.
    if ratio > 0.0 && !has_strong_match(fs, ms) {
        return 0.0;
    }
    if ratio >= THRESHOLD_TOKEN_HIGH {
        SCORE_TITLE_TOKEN_HIGH
    } else if ratio >= THRESHOLD_TOKEN_MEDIUM {
        SCORE_TITLE_TOKEN_MEDIUM
    } else {
        ratio * SCORE_TITLE_TOKEN_MEDIUM
    }
}

fn complexity_bonus(significant: usize) -> f64 {
    match significant {
        0 | 1 => 0.0,
        2 => 1.0,
        _ => 3.0,
    }
}

fn season_part_score(
    file_season: i32,
    file_part: i32,
    media_season: i32,
    media_season_explicit: bool,
    media_season_conf: f64,
    media_part: i32,
    media_part_explicit: bool,
) -> f64 {
    let mut s = 0.0;
    if file_season > 0 && media_season > 0 {
        if file_season == media_season {
            s += SCORE_SEASON_EXACT;
        } else if media_season_explicit {
            s += SCORE_SEASON_MISMATCH;
        } else {
            s += SCORE_SEASON_MISMATCH * media_season_conf;
        }
    } else if file_season > 1 && media_season <= 0 {
        s += SCORE_SEASON_IMPLICIT_PENALTY;
    } else if file_season == 1 && media_season <= 0 {
        s += 1.0;
    } else if file_season <= 0 && media_season > 1 && media_season_explicit {
        s += SCORE_SEASON_IMPLICIT_PENALTY;
    }

    if file_part > 0 && media_part > 0 {
        if file_part == media_part {
            s += SCORE_PART_EXACT;
        } else if media_part_explicit {
            s += SCORE_PART_MISMATCH;
        } else {
            s += SCORE_PART_MISMATCH / 2.0;
        }
    } else if file_part > 0 && media_part <= 0 {
        s -= 1.0;
    } else if file_part <= 0 && media_part > 0 {
        // Prefer the media without an explicit part when the file names none, so "Title S2"
        // does not match "Title II Part 2" over "Title II".
        s -= if media_part_explicit { 2.0 } else { 1.0 };
    }
    s
}

/// Score components of one candidate (container index), summed once the year is settled.
struct ScoreParts {
    idx: usize,
    title: f64,
    season_part: f64,
    /// The file names a season above 1 and this media is that season.
    later_season: bool,
    base: f64,
    format: f64,
    /// In the caller's exclude list: counts for the year verdict, never returned.
    excluded: bool,
}

impl ScoreParts {
    /// Full title equal or nearly equal to a file title, without a season/part conflict.
    fn near_exact(&self) -> bool {
        self.season_part >= 0.0 && self.base >= SCORE_TITLE_BASE_MATCH * THRESHOLD_TITLE_NEAR_EXACT
    }
}

/// The file's year disagrees with every candidate whose full title is a near-exact match, and a
/// weaker title match explains the tag by sharing its year.
///
/// [`SCORE_YEAR_MISMATCH`] outweighs any title score, so a wrong tag (release groups sometimes
/// tag a film with the franchise's original year) would hand the file to a weaker title match
/// that happens to share the year (#73). Remakes and sequels sharing a title still separate by
/// year: one of them is then a near-exact match that agrees. When no candidate has the tagged
/// year, the tagged media is probably missing from the container (a remake not on the list), so
/// the tag still counts. Weak title matches never override the tag.
fn year_tag_contradicted(file_year: i32, parts: &[ScoreParts], media: &[MatchMedia]) -> bool {
    if file_year <= 0 {
        return false;
    }
    let (mut contradicted, mut explained) = (false, false);
    for p in parts {
        let year = i32::from(media[p.idx].start_year);
        if year == 0 {
            continue;
        }
        let agrees = (file_year - year).abs() <= 1;
        if !p.near_exact() {
            explained |= agrees;
        } else if agrees {
            return false;
        } else {
            contradicted = true;
        }
    }
    contradicted && explained
}

fn year_score(file_year: i32, media: &MatchMedia, title_score: f64) -> f64 {
    if file_year <= 0 || media.start_year == 0 {
        return 0.0;
    }
    let my = i32::from(media.start_year);
    let scale = (title_score / THRESHOLD_MATCH).min(1.0);
    if file_year == my {
        SCORE_YEAR_EXACT * scale
    } else if (file_year - my).abs() <= 1 {
        SCORE_YEAR_CLOSE * scale
    } else {
        SCORE_YEAR_MISMATCH
    }
}

/// Seanime compares the full normalized titles here (despite the "base title" name).
fn base_title_score(
    file: &[NormalizedTitle],
    media: &[NormalizedTitle],
    pairs: &mut PairDice,
) -> f64 {
    let mut best = 0.0;
    for (i, fv) in file.iter().enumerate() {
        if fv.normalized.is_empty() {
            continue;
        }
        for (j, mt) in media.iter().enumerate() {
            if mt.normalized.is_empty() {
                continue;
            }
            if fv.normalized == mt.normalized {
                return SCORE_TITLE_BASE_MATCH;
            }
            let d = pairs.get(i, j);
            if d >= THRESHOLD_BASE_TITLE_FUZZY {
                let s = SCORE_TITLE_BASE_MATCH * d;
                if s > best {
                    best = s;
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(id: u32, romaji: &str) -> MatchMedia {
        MatchMedia {
            id: AnimeId(id),
            romaji: romaji.into(),
            ..Default::default()
        }
    }

    // matcher_test.go TestSeasonSignalsIgnoreQualifiedRomanNumerals
    #[test]
    fn qualified_roman_numerals_are_not_seasons() {
        let f = LocalFile::new(
            "E:/Anime/Diamond no Ace/[SomeSubs] Diamond no Ace - Act II Second Season - 03 [1080p].mkv",
            &["E:/Anime"],
        );
        assert_eq!(f.season_signal(), 2);

        let act = media(1, "Diamond no Ace act II");
        let mut act_t = normalize_title(&act.romaji);
        act_t.is_main = true;
        assert_eq!(media_season(&act, &[act_t]).0, -1);

        let second = media(2, "Diamond no Ace act II Second Season");
        let mut second_t = normalize_title(&second.romaji);
        second_t.is_main = true;
        let (s, explicit, _) = media_season(&second, &[second_t]);
        assert_eq!((s, explicit), (2, true));
    }

    // #259: the container keeps each media's season and part, equal to what the matcher
    // used to work out per candidate, also for a duplicate id (dropped) and synonyms.
    #[test]
    fn container_precomputes_season_and_part() {
        let c = MediaContainer::new([
            media(1, "Show"),
            MatchMedia {
                synonyms: vec!["Show 2".into(), "Show Second Season".into()],
                ..media(2, "Show 2nd Season")
            },
            media(1, "Show Season 5"),
            media(3, "Show Season 3 Part 2"),
            MatchMedia {
                synonyms: vec!["Other S2".into(), "Other Story".into()],
                ..media(4, "Other")
            },
        ]);
        assert_eq!(c.season_part.len(), c.media.len());
        // Nothing is worked out until the matcher asks.
        assert!(c.season_part.iter().all(|s| s.get().is_none()));
        for (i, m) in c.media.iter().enumerate() {
            assert_eq!(
                c.season_part(i),
                SeasonPart::of(m, &c.titles[i]),
                "{}",
                m.romaji
            );
            assert_eq!(c.season_part[i].get(), Some(&c.season_part(i)));
        }
        let at = |id: u32| c.season_part(c.by_id[&AnimeId(id)]);
        assert_eq!((at(1).season, at(1).part), (-1, -1));
        assert_eq!((at(2).season, at(2).season_explicit), (2, true));
        assert_eq!(
            (at(3).season, at(3).part, at(3).part_explicit),
            (3, 2, true)
        );
        // Named by a synonym only: not explicit, weighted by the share of synonyms.
        let other = at(4);
        assert_eq!((other.season, other.season_explicit), (2, false));
        assert!(other.season_conf > 0.0 && other.season_conf <= 1.0);
    }

    // #259: matching a file only works out the season of the candidates it reaches.
    #[test]
    fn season_and_part_are_worked_out_for_reached_candidates_only() {
        let c = MediaContainer::new([
            media(1, "Sousou no Frieren"),
            media(2, "Completely Unrelated Season 2"),
        ]);
        let f = LocalFile::new("E:/A/Sousou no Frieren - 01.mkv", &["E:/A"]);
        assert_eq!(Matcher::new(&c).match_file(&f).media_id, Some(AnimeId(1)));
        assert!(c.season_part[0].get().is_some());
        assert!(c.season_part[1].get().is_none());
        // Title keys likewise (#260).
        assert!(c.keys[0].get().is_some());
        assert!(c.keys[1].get().is_none());
    }

    // #260: the prepared keys sit next to the titles they were built from, and every pair
    // remembered for a candidate is the plain Dice of the two normalized titles.
    #[test]
    fn pair_dice_matches_plain_dice() {
        let c = MediaContainer::new([
            MatchMedia {
                english: "Frieren: Beyond Journey's End".into(),
                native: "葬送のフリーレン".into(),
                synonyms: vec!["Frieren".into()],
                ..media(1, "Sousou no Frieren")
            },
            // Dropped as a duplicate id: must not shift the keys of the media after it.
            media(1, "Completely Unrelated"),
            media(2, "Re:Zero kara Hajimeru Isekai Seikatsu"),
        ]);
        assert_eq!(c.keys.len(), c.media.len());
        assert_eq!(c.media[1].id, AnimeId(2));
        assert!(c.keys.iter().all(|k| k.get().is_none()));
        let file: Vec<NormalizedTitle> = ["Sousou no Frieren", "Frieren", "frieren 2023", ""]
            .into_iter()
            .map(normalize_title)
            .collect();
        let file_keys: Vec<TitleKey> = file.iter().map(TitleKey::new).collect();
        for (idx, titles) in c.titles.iter().enumerate() {
            let keys = c.keys(idx);
            assert_eq!(titles.len(), keys.len());
            let mut pairs = PairDice::new(&file_keys, keys);
            for _ in 0..2 {
                for (i, f) in file.iter().enumerate() {
                    for (j, m) in titles.iter().enumerate() {
                        let want = crate::dice::dice(&f.normalized, &m.normalized);
                        assert_eq!(
                            pairs.get(i, j),
                            want,
                            "{:?} vs {:?}",
                            f.original,
                            m.original
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn ties_go_to_the_first_media() {
        let c = MediaContainer::new([media(20, "Same Title"), media(10, "Same Title")]);
        let f = LocalFile::new("E:/A/Same Title - 01.mkv", &["E:/A"]);
        assert_eq!(Matcher::new(&c).match_file(&f).media_id, Some(AnimeId(20)));
    }

    #[test]
    fn candidates_are_ranked() {
        let c = MediaContainer::new([
            media(1, "Sousou no Frieren"),
            media(2, "Sousou no Frieren Movie Special Edition"),
            media(3, "Completely Unrelated"),
        ]);
        let f = LocalFile::new("E:/A/Sousou no Frieren - 01.mkv", &["E:/A"]);
        let m = Matcher::new(&c);
        let cands = m.candidates(&f, 5);
        assert_eq!(cands[0].0, AnimeId(1));
        assert!(cands.windows(2).all(|w| w[0].1 >= w[1].1));
        assert!(m.candidates(&f, 1).len() == 1);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(1)));
    }

    #[test]
    fn user_synonyms_win() {
        let mut a = media(
            1,
            "Seishun Buta Yarou wa Bunny Girl Senpai no Yume wo Minai",
        );
        a.user_synonyms = vec!["Rascal".into()];
        let b = media(2, "Rascal Does Not Dream");
        let c = MediaContainer::new([b, a]);
        let f = LocalFile::new("E:/A/Rascal - 03.mkv", &["E:/A"]);
        let o = Matcher::new(&c).match_file(&f);
        assert_eq!(o.media_id, Some(AnimeId(1)));
        assert_eq!(o.reason, MatchReason::UserSynonym);
    }

    #[test]
    fn low_scores_are_rejected() {
        let c = MediaContainer::new([media(1, "Completely Different")]);
        let f = LocalFile::new("E:/A/Some Show - 01.mkv", &["E:/A"]);
        let o = Matcher::new(&c).match_file(&f);
        assert_eq!(o.media_id, None);
        assert_eq!(o.reason, MatchReason::ScoreTooLow);
    }

    fn native(id: u32, romaji: &str, native: &str) -> MatchMedia {
        MatchMedia {
            native: native.into(),
            ..media(id, romaji)
        }
    }

    #[test]
    fn japanese_only_titles_do_not_match_the_first_media() {
        let c = MediaContainer::new([
            native(1, "Shingeki no Kyojin", "進撃の巨人"),
            native(2, "Jujutsu Kaisen", "呪術廻戦"),
        ]);
        let m = Matcher::new(&c);

        let f = LocalFile::new("E:/A/[Group] 呪術廻戦 - 01.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(2)));

        let f = LocalFile::new("E:/A/[Group] 鬼滅の刃 - 01.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, None);
    }

    fn dated(id: u32, romaji: &str, format: MediaFormat, start_year: u16) -> MatchMedia {
        MatchMedia {
            format: Some(format),
            start_year,
            ..media(id, romaji)
        }
    }

    // #73: the file is tagged with the TV series' year, its folder and title say the film.
    #[test]
    fn wrong_year_tag_does_not_veto_a_near_exact_title() {
        let series = MatchMedia {
            english: "Neon Genesis Evangelion".into(),
            native: "新世紀エヴァンゲリオン".into(),
            user_preferred: "Shin Seiki Evangelion".into(),
            ..dated(30, "Shin Seiki Evangelion", MediaFormat::Tv, 1995)
        };
        let movie = MatchMedia {
            english: "Neon Genesis Evangelion: The End of Evangelion".into(),
            native: "新世紀エヴァンゲリオン劇場版 Air/まごころを、君に".into(),
            user_preferred: "Shin Seiki Evangelion Movie: Air / Magokoro wo, Kimi ni".into(),
            ..dated(
                32,
                "Shin Seiki Evangelion Movie: Air / Magokoro wo, Kimi ni",
                MediaFormat::Movie,
                1997,
            )
        };
        let c = MediaContainer::new([series, movie]);
        let m = Matcher::new(&c);
        let root = "D:/Documents/media/anime";
        let dir = "Neon Genesis Evangelion - The End of Evangelion (1997)";
        for year in ["(1995)", "(1997)", ""] {
            let path = format!(
                "{root}/{dir}/Neon Genesis Evangelion - The End of Evangelion {year} \
                 [1080p x265 HEVC 10bit BluRay Dual Audio AAC 5.1] [Prof].mkv"
            );
            let f = LocalFile::new(&path, &[root]);
            let o = m.match_file(&f);
            assert_eq!(o.media_id, Some(AnimeId(32)), "{year}: {o:?}");
            assert_eq!(m.candidates(&f, 1)[0].0, AnimeId(32), "{year}");
        }
    }

    // #73: remakes sharing a title are still told apart by the year.
    #[test]
    fn year_tag_still_separates_remakes() {
        let c = MediaContainer::new([
            dated(1, "Long Remade Classic Title", MediaFormat::Tv, 1998),
            dated(2, "Long Remade Classic Title", MediaFormat::Tv, 2018),
        ]);
        let m = Matcher::new(&c);
        let f = LocalFile::new("E:/A/Long Remade Classic Title (2018) - 01.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(2)));
        let f = LocalFile::new("E:/A/Long Remade Classic Title (1998) - 01.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(1)));
    }

    // "Title (2017) S02E04": the year is the series' first year, so it must not pull a later
    // season back to season 1 (seen with Black Clover's 2nd Season).
    #[test]
    fn series_year_with_a_later_season_matches_that_season() {
        let first = MatchMedia {
            english: "Black Clover".into(),
            episodes: Some(170),
            ..dated(1, "Black Clover", MediaFormat::Tv, 2017)
        };
        let second = MatchMedia {
            english: "Black Clover Season 2".into(),
            ..dated(2, "Black Clover 2nd Season", MediaFormat::Tv, 2026)
        };
        let c = MediaContainer::new([first, second]);
        let m = Matcher::new(&c);
        let t = "[Buzz-Subs] Black Clover (2017) S02E04 (1080p CR WEB-DL AAC H.264) [Eng-Subs].mkv";
        let f = LocalFile::from_parts(t, t, &[] as &[&str]);
        let o = m.match_file(&f);
        assert_eq!(o.media_id, Some(AnimeId(2)), "{o:?}");
        let t = "[Buzz-Subs] Black Clover (2017) S01E04 (1080p CR WEB-DL AAC H.264) [Eng-Subs].mkv";
        let f = LocalFile::from_parts(t, t, &[] as &[&str]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(1)));
        let f = LocalFile::new("E:/A/Black Clover (2017) - 04.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(1)));
    }

    // #73: with only one remake in the container (the library's list-based container), a file
    // tagged with the other remake's year is not handed to it.
    #[test]
    fn year_tag_still_rejects_a_remake_missing_from_the_container() {
        let c = MediaContainer::new([dated(1, "Long Remade Classic Title", MediaFormat::Tv, 1998)]);
        let m = Matcher::new(&c);
        let f = LocalFile::new(
            "E:/A/[Group] Long Remade Classic Title (2018) - 01 [1080p].mkv",
            &["E:/A"],
        );
        let o = m.match_file(&f);
        assert_eq!(o.media_id, None, "{o:?}");
        assert_eq!(o.reason, MatchReason::ScoreTooLow);
    }

    // #73: excluding the remake that agrees with the tag (torrent examine retries) must not
    // make the tag look wrong and hand the file to the other remake.
    #[test]
    fn excluded_media_still_count_for_the_year_verdict() {
        let c = MediaContainer::new([
            dated(1, "Long Remade Classic Title", MediaFormat::Tv, 1995),
            dated(2, "Long Remade Classic Title", MediaFormat::Tv, 1997),
        ]);
        let m = Matcher::new(&c);
        let f = LocalFile::new("E:/A/Long Remade Classic Title (1997) - 01.mkv", &["E:/A"]);
        let o = m.match_file_excluding(&f, &[AnimeId(2)]);
        assert_eq!(o.media_id, None, "{o:?}");
        assert_eq!(o.best, Some(AnimeId(1)));
        assert_eq!(o.reason, MatchReason::ScoreTooLow);
    }

    #[test]
    fn unknown_years_neither_contradict_nor_confirm_the_tag() {
        let media = [
            dated(1, "Unknown", MediaFormat::Tv, 0),
            dated(2, "Older", MediaFormat::Tv, 2010),
            dated(3, "Agrees", MediaFormat::Tv, 2015),
        ];
        let near_exact = |idx| ScoreParts {
            idx,
            title: 15.0,
            season_part: 0.0,
            later_season: false,
            base: SCORE_TITLE_BASE_MATCH,
            format: 0.0,
            excluded: false,
        };
        let weak = |idx| ScoreParts {
            base: 0.0,
            ..near_exact(idx)
        };
        assert!(!year_tag_contradicted(
            2015,
            &[near_exact(0), weak(2)],
            &media
        ));
        assert!(year_tag_contradicted(
            2015,
            &[near_exact(0), near_exact(1), weak(2)],
            &media
        ));
        assert!(!year_tag_contradicted(
            2015,
            &[near_exact(0), near_exact(1), near_exact(2)],
            &media
        ));
        assert!(!year_tag_contradicted(
            -1,
            &[near_exact(1), weak(2)],
            &media
        ));
        // Nothing has the tagged year: the tagged media is missing, so the tag still counts.
        assert!(!year_tag_contradicted(2015, &[near_exact(1)], &media));
        assert!(!year_tag_contradicted(
            2015,
            &[near_exact(1), weak(0)],
            &media
        ));
    }

    // #73 limitation: the parser keeps a year written right after the title in the title
    // ("Flying Witch (2014)"), which leaves a short title too far from "Flying Witch" to count
    // as a near-exact match, so the tag still decides. With the year elsewhere it works.
    #[test]
    fn short_titles_with_the_year_right_after_still_follow_the_tag() {
        let c = MediaContainer::new([
            dated(1, "Flying Witch", MediaFormat::Tv, 2016),
            dated(2, "Flying Witch Petit", MediaFormat::Ona, 2014),
        ]);
        let m = Matcher::new(&c);
        let f = LocalFile::new("E:/A/Flying Witch (2014) - 01.mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(2)));
        let f = LocalFile::new("E:/A/Flying Witch - 01 (2014).mkv", &["E:/A"]);
        assert_eq!(m.match_file(&f).media_id, Some(AnimeId(1)));
    }

    #[test]
    fn eq_fold_is_unicode() {
        assert!(eq_fold("Élan", "élan"));
        assert!(eq_fold("ABC", "abc"));
        assert!(!eq_fold("abc", "abd"));
    }
}
