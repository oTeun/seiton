//! Seanime's auto-downloader (section 13), pure part: rules, profiles, matching, scoring and the
//! delay state machine. The service fetches torrents and executes the planned actions.

use crate::model::{AnimeLookup, MediaId, ParsedRelease, TorrentItem};
use crate::util::{levenshtein_ci, ordinal, parse_bytes, rule_resolution_int};
use regex::RegexBuilder;
use seiton_core::MediaFormat;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// Seanime `ComparisonThreshold`.
pub const COMPARISON_THRESHOLD: f64 = 0.8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleComparison {
    Contains,
    #[default]
    Likely,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeType {
    #[default]
    Recent,
    Selected,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionAction {
    #[default]
    Score,
    Block,
    Require,
}

/// A rule: "for anime X, download new episodes matching these constraints to D".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoDlRule {
    pub id: i64,
    pub enabled: bool,
    pub media_id: MediaId,
    pub destination: PathBuf,
    pub profile_id: Option<i64>,
    pub release_groups: Vec<String>,
    pub resolutions: Vec<String>,
    pub episode_numbers: Vec<u32>,
    pub episode_type: EpisodeType,
    pub comparison_title: String,
    pub title_comparison: TitleComparison,
    /// Each entry may hold comma-separated alternatives; entries are ANDed.
    pub additional_terms: Vec<String>,
    pub exclude_terms: Vec<String>,
    pub min_seeders: u32,
    /// `""` = unset; `500MB`, `1.5GiB` (binary units).
    pub min_size: String,
    pub max_size: String,
    pub custom_episode_offset: u32,
    /// Source ids; empty = default sources.
    pub providers: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileCondition {
    /// Unique within the profile.
    pub id: String,
    pub term: String,
    pub is_regex: bool,
    pub action: ConditionAction,
    pub score: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoDlProfile {
    pub id: i64,
    pub name: String,
    pub global: bool,
    pub release_groups: Vec<String>,
    /// Ordered by preference.
    pub resolutions: Vec<String>,
    pub conditions: Vec<ProfileCondition>,
    pub minimum_score: i32,
    pub min_seeders: u32,
    pub min_size: String,
    pub max_size: String,
    pub delay_minutes: u32,
    /// 0 = never skip the delay (D-32).
    pub skip_delay_score: i32,
    pub providers: Vec<String>,
}

/// A torrent ready for rule matching.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedTorrent {
    pub item: TorrentItem,
    pub parsed: ParsedRelease,
    pub source_id: String,
}

impl NormalizedTorrent {
    pub fn new(item: TorrentItem) -> Self {
        NormalizedTorrent {
            parsed: ParsedRelease::parse(&item.title),
            source_id: item.source_id.clone(),
            item,
        }
    }
    pub fn hash(&self) -> String {
        self.item
            .info_hash
            .clone()
            .unwrap_or_default()
            .to_ascii_lowercase()
    }
    pub fn seeders(&self) -> i64 {
        self.item.seeders.map_or(-1, i64::from)
    }
}

/// A queue row of the auto-downloader.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoDlItem {
    pub id: i64,
    pub rule_id: i64,
    pub media_id: MediaId,
    pub episode: u32,
    pub link: String,
    pub hash: String,
    pub magnet: String,
    pub torrent_name: String,
    pub downloaded: bool,
    pub is_delayed: bool,
    pub delay_until: Option<i64>,
    pub score: i32,
    /// Serialized [`NormalizedTorrent`].
    pub torrent_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl AutoDlItem {
    pub fn torrent(&self) -> Option<NormalizedTorrent> {
        serde_json::from_str(&self.torrent_json).ok()
    }
    /// UI status text (13.9).
    pub fn status_text(&self) -> &'static str {
        if self.is_delayed {
            "Delayed"
        } else if self.downloaded {
            "File downloaded"
        } else {
            "Manual action required"
        }
    }
}

/// Simulation row (13.10).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulationResult {
    pub rule_id: i64,
    pub media_id: MediaId,
    pub episode: u32,
    pub link: String,
    pub hash: String,
    pub torrent_name: String,
    pub score: i32,
    pub source_id: String,
    pub is_delayed: bool,
}

// ---- helpers ----------------------------------------------------------------------------

/// Global profiles + the rule's own profile, deduplicated by id.
pub fn rule_profiles<'a>(
    rule: &AutoDlRule,
    profiles: &'a [AutoDlProfile],
) -> Vec<&'a AutoDlProfile> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(pid) = rule.profile_id
        && let Some(p) = profiles.iter().find(|p| p.id == pid)
        && seen.insert(p.id)
    {
        out.push(p);
    }
    for p in profiles.iter().filter(|p| p.global) {
        if seen.insert(p.id) {
            out.push(p);
        }
    }
    out
}

fn dedup(v: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    v.into_iter()
        .filter(|s| seen.insert(s.to_lowercase()))
        .collect()
}

/// Effective release groups of a rule.
pub fn effective_groups(rule: &AutoDlRule, profiles: &[&AutoDlProfile]) -> Vec<String> {
    if !rule.release_groups.is_empty() {
        return dedup(rule.release_groups.clone());
    }
    dedup(profiles.iter().flat_map(|p| p.release_groups.clone()))
}

/// Effective resolutions of a rule.
pub fn effective_resolutions(rule: &AutoDlRule, profiles: &[&AutoDlProfile]) -> Vec<String> {
    if !rule.resolutions.is_empty() {
        return dedup(rule.resolutions.clone());
    }
    dedup(profiles.iter().flat_map(|p| p.resolutions.clone()))
}

/// `getReleaseGroupToResolutionsMap`: group -> resolutions (`"-"` = any).
pub fn release_group_to_resolutions(
    rules: &[&AutoDlRule],
    profiles: &[AutoDlProfile],
) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for r in rules {
        let ps = rule_profiles(r, profiles);
        let mut res = effective_resolutions(r, &ps);
        if res.is_empty() {
            res.push("-".into());
        }
        for g in effective_groups(r, &ps) {
            let e = map.entry(g).or_default();
            for x in &res {
                if !e.contains(x) {
                    e.push(x.clone());
                }
            }
        }
    }
    map
}

fn split_alternatives(entry: &str) -> Vec<String> {
    entry
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 13.6.2 (D-31: empty alternatives ignored).
pub fn additional_terms_match(name: &str, terms: &[String]) -> bool {
    let n = name.to_lowercase();
    terms.iter().all(|entry| {
        let alts = split_alternatives(entry);
        alts.is_empty() || alts.iter().any(|a| n.contains(a.as_str()))
    })
}

/// 13.6.3: true when the torrent is NOT excluded.
pub fn excluded_terms_pass(name: &str, terms: &[String]) -> bool {
    let n = name.to_lowercase();
    !terms
        .iter()
        .flat_map(|e| split_alternatives(e))
        .any(|a| n.contains(a.as_str()))
}

/// 13.6.4: seeders and size limits (unknown values pass).
pub fn constraints_pass(
    seeders: i64,
    size: u64,
    min_seeders: u32,
    min_size: &str,
    max_size: &str,
) -> bool {
    if seeders >= 0 && min_seeders > 0 && seeders < i64::from(min_seeders) {
        return false;
    }
    if size > 0 {
        if !min_size.is_empty()
            && let Some(min) = parse_bytes(min_size)
            && (size as i64) < min
        {
            return false;
        }
        if !max_size.is_empty()
            && let Some(max) = parse_bytes(max_size)
            && (size as i64) > max
        {
            return false;
        }
    }
    true
}

/// 13.6 step 3 (resolution) with the D-11 fix.
pub fn resolution_match(parsed: &str, wanted: &[String]) -> bool {
    if wanted.is_empty() {
        return true;
    }
    if parsed.is_empty() {
        return false;
    }
    let r = rule_resolution_int(&seiton_matching::normalize_resolution(parsed));
    wanted
        .iter()
        .any(|w| rule_resolution_int(&seiton_matching::normalize_resolution(w)) == r)
}

/// Profile condition matching: regex on the original name (invalid = no match) or comma
/// alternatives, case-insensitive.
pub fn condition_matches(c: &ProfileCondition, name: &str) -> bool {
    if c.is_regex {
        return RegexBuilder::new(&c.term)
            .size_limit(1 << 20)
            .build()
            .is_ok_and(|re| re.is_match(name));
    }
    let n = name.to_lowercase();
    split_alternatives(&c.term)
        .iter()
        .any(|a| n.contains(a.as_str()))
}

/// 13.6.5.
pub fn profile_valid(p: &AutoDlProfile, t: &NormalizedTorrent) -> bool {
    if !constraints_pass(
        t.seeders(),
        t.item.size,
        p.min_seeders,
        &p.min_size,
        &p.max_size,
    ) {
        return false;
    }
    let mut required: HashSet<&str> = p
        .conditions
        .iter()
        .filter(|c| c.action == ConditionAction::Require)
        .map(|c| c.id.as_str())
        .collect();
    for c in &p.conditions {
        let m = condition_matches(c, &t.item.title);
        match c.action {
            ConditionAction::Block if m => return false,
            ConditionAction::Require if m => {
                required.remove(c.id.as_str());
            }
            _ => {}
        }
    }
    required.is_empty()
}

/// `calculateCandidateScore` -> (score, required minimum).
pub fn candidate_score(t: &NormalizedTorrent, profiles: &[&AutoDlProfile]) -> (i32, i32) {
    let mut score = 0;
    for p in profiles {
        for c in &p.conditions {
            if c.action == ConditionAction::Score && condition_matches(c, &t.item.title) {
                score += c.score;
            }
        }
    }
    let min = profiles.iter().map(|p| p.minimum_score).max().unwrap_or(0);
    (score, min)
}

/// Seanime title comparison (13.6.1).
pub fn title_match(rule: &AutoDlRule, t: &NormalizedTorrent, media_titles: &[String]) -> bool {
    match rule.title_comparison {
        TitleComparison::Contains => {
            let c = rule.comparison_title.to_lowercase();
            t.parsed.title.to_lowercase().contains(&c) || t.item.title.to_lowercase().contains(&c)
        }
        TitleComparison::Likely => {
            let torrent_title = &t.parsed.title;
            let comparison = rule.comparison_title.replace(['[', ']'], "");
            let pc = ParsedRelease::parse(&comparison);
            if !pc.title.is_empty() && !pc.season_numbers.is_empty() {
                let mut ct = pc.title.clone();
                if !pc.release_group.is_empty() {
                    ct = format!("{} {}", pc.release_group, ct).trim().to_string();
                }
                if levenshtein_ci(torrent_title, &ct) < 4 {
                    return true;
                }
            }
            let mut variations = vec![torrent_title.clone()];
            if let Some(&s) = t.parsed.season_numbers.first()
                && s > 1
            {
                variations = vec![
                    format!("{torrent_title} Season {s}"),
                    format!("{torrent_title} S{s}"),
                    format!("{torrent_title} {} Season", ordinal(s)),
                ];
            }
            let best = variations
                .iter()
                .flat_map(|v| {
                    media_titles
                        .iter()
                        .map(move |m| seiton_matching::dice(v, m))
                })
                .fold(None::<f64>, |a, b| Some(a.map_or(b, |a| a.max(b))));
            match best {
                Some(b) => b > COMPARISON_THRESHOLD,
                None => seiton_matching::dice(torrent_title, &comparison) > COMPARISON_THRESHOLD,
            }
        }
    }
}

/// Media data the season/episode check needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuleMedia {
    /// -1 unknown.
    pub current_episode_count: i64,
    pub format: Option<MediaFormat>,
    /// Mapping offset (first episode's absolute number - 1), 0 if unknown.
    pub absolute_offset: u32,
    pub progress: u32,
    /// Titles for the "likely" comparison.
    pub titles: Vec<String>,
}

/// 13.6.6. Returns the season-relative episode.
pub fn season_and_episode_match(
    t: &NormalizedTorrent,
    rule: &AutoDlRule,
    m: &RuleMedia,
    strict_season: bool,
) -> Option<u32> {
    let nums = &t.parsed.episode_numbers;
    if nums.len() > 1 {
        return None;
    }
    let Some(&n) = nums.first() else {
        if m.current_episode_count == 1 || m.format == Some(MediaFormat::Movie) {
            return Some(1);
        }
        return None;
    };
    let mut episode = i64::from(n);
    let mut has_absolute = false;
    if rule.custom_episode_offset > 0 {
        episode -= i64::from(rule.custom_episode_offset);
        has_absolute = true;
        if episode < 1 {
            return None; // D-28
        }
    } else if m.current_episode_count != -1
        && episode > m.current_episode_count
        && m.absolute_offset > 0
    {
        has_absolute = true;
        episode -= i64::from(m.absolute_offset);
    }
    if !has_absolute && m.current_episode_count != -1 && episode > m.current_episode_count {
        return None;
    }
    if episode < 1 {
        return None;
    }
    if strict_season
        && !has_absolute
        && rule.title_comparison == TitleComparison::Likely
        && let Some(&season) = t.parsed.season_numbers.first()
        && season > 1
    {
        let pc = ParsedRelease::parse(&rule.comparison_title);
        if pc.season_numbers.first() != Some(&season) {
            return None;
        }
    }
    let episode = episode as u32;
    match rule.episode_type {
        EpisodeType::Recent if m.progress > episode => None,
        EpisodeType::Recent => Some(episode),
        EpisodeType::Selected => rule.episode_numbers.contains(&episode).then_some(episode),
    }
}

/// `torrentFollowsRule` (13.6): checks in order, the first failure rejects.
pub fn torrent_follows_rule(
    t: &NormalizedTorrent,
    rule: &AutoDlRule,
    profiles: &[&AutoDlProfile],
    m: &RuleMedia,
    strict_season: bool,
) -> Option<u32> {
    if !rule.providers.is_empty() && !rule.providers.contains(&t.source_id) {
        return None;
    }
    let groups = effective_groups(rule, profiles);
    if !groups.is_empty()
        && !groups
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&t.parsed.release_group))
    {
        return None;
    }
    if !resolution_match(
        &t.parsed.video_resolution,
        &effective_resolutions(rule, profiles),
    ) {
        return None;
    }
    if !title_match(rule, t, &m.titles) {
        return None;
    }
    if !additional_terms_match(&t.item.title, &rule.additional_terms)
        || !excluded_terms_pass(&t.item.title, &rule.exclude_terms)
        || !constraints_pass(
            t.seeders(),
            t.item.size,
            rule.min_seeders,
            &rule.min_size,
            &rule.max_size,
        )
    {
        return None;
    }
    if !profiles.iter().all(|p| profile_valid(p, t)) {
        return None;
    }
    season_and_episode_match(t, rule, m, strict_season)
}

/// `isEpisodeAlreadyHandled` (13.6.6), per anime rather than per rule (#37): an item of any
/// rule for the episode counts, except this rule's own delayed item, which stays open for
/// upgrades.
pub fn episode_already_handled(
    episode: u32,
    offset: u32,
    rule_id: i64,
    media: MediaId,
    library: &dyn Fn(MediaId, u32) -> bool,
    progress: u32,
    queued: &[AutoDlItem],
) -> bool {
    let alt = (offset != 0).then(|| episode.saturating_sub(offset));
    if library(media, episode) || alt.is_some_and(|a| a > 0 && library(media, a)) {
        return true;
    }
    if progress >= episode {
        return true;
    }
    queued.iter().any(|i| {
        i.media_id == media
            && !(i.rule_id == rule_id && i.is_delayed)
            && (i.episode == episode || alt == Some(i.episode))
    })
}

/// A candidate torrent for `(rule, episode)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub torrent: NormalizedTorrent,
    pub score: i32,
}

/// Highest score, then most seeders (stable).
pub fn select_best_candidate(mut cands: Vec<Candidate>) -> Option<Candidate> {
    cands.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(b.torrent.seeders().cmp(&a.torrent.seeders()))
    });
    cands.into_iter().next()
}

/// What the service should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// New episode waiting for a better release.
    Delay {
        rule_id: i64,
        media_id: MediaId,
        episode: u32,
        torrent: NormalizedTorrent,
        score: i32,
        delay_until: i64,
    },
    /// A delayed item got a better candidate (delay unchanged).
    Upgrade {
        item_id: i64,
        torrent: NormalizedTorrent,
        score: i32,
    },
    /// Download now (or queue for manual action when `download_automatically` is off).
    Download {
        rule_id: i64,
        media_id: MediaId,
        episode: u32,
        torrent: NormalizedTorrent,
        score: i32,
        /// Existing (delayed) item being promoted.
        item_id: Option<i64>,
    },
}

/// Inputs of one run.
pub struct RunInput<'a> {
    pub rules: &'a [AutoDlRule],
    pub profiles: &'a [AutoDlProfile],
    pub torrents: &'a [NormalizedTorrent],
    /// Lowercase hashes already handled (client, archive, downloads, items).
    pub existing_hashes: &'a HashSet<String>,
    pub lookup: &'a dyn AnimeLookup,
    /// Mapping offsets by media.
    pub offsets: &'a HashMap<MediaId, u32>,
    pub items: &'a [AutoDlItem],
    /// Episode ranges `(media, first, last)` of downloads that are queued, being added or
    /// already in the client, manual ones included (#37). A batch covers its whole range.
    pub downloading: &'a [(MediaId, u32, u32)],
    pub strict_season_check: bool,
    pub now: i64,
}

/// Whether a download in `downloading` already covers `episode` of `media` (or its
/// offset-adjusted number).
fn episode_downloading(
    downloading: &[(MediaId, u32, u32)],
    media: MediaId,
    episode: u32,
    offset: u32,
) -> bool {
    let alt = (offset != 0).then(|| episode.saturating_sub(offset));
    downloading.iter().any(|&(m, lo, hi)| {
        m == media
            && ((lo..=hi).contains(&episode)
                || alt.is_some_and(|a| a > 0 && (lo..=hi).contains(&a)))
    })
}

/// Rule media data from the lookup; `None` when the anime is not in the list.
pub fn rule_media(lookup: &dyn AnimeLookup, id: MediaId, offset: u32) -> Option<RuleMedia> {
    let a = lookup.anime(id).filter(|a| a.in_list())?;
    let mut titles = vec![a.romaji_title.clone(), a.english_title.clone()];
    if a.synonyms.len() > 1 {
        titles.extend(
            a.synonyms
                .iter()
                .filter(|s| seiton_matching::value_contains_season(s))
                .cloned(),
        );
    }
    titles.retain(|t| !t.is_empty());
    Some(RuleMedia {
        current_episode_count: a.current_episode_count().map_or(-1, i64::from),
        format: a.format,
        absolute_offset: offset,
        progress: a.last_watched,
        titles,
    })
}

/// 13.5-13.8: group candidates and decide per (rule, episode).
pub fn plan_run(input: &RunInput<'_>) -> Vec<Action> {
    let mut actions = Vec::new();
    // Episodes picked earlier in this run, so two rules for one anime pick it once (#37).
    let mut planned: HashSet<(MediaId, u32)> = HashSet::new();
    let library = |m: MediaId, e: u32| input.lookup.is_episode_available(m, e);
    for rule in input
        .rules
        .iter()
        .filter(|r| r.enabled && r.media_id.0 != 0)
    {
        let profiles = rule_profiles(rule, input.profiles);
        let offset = input.offsets.get(&rule.media_id).copied().unwrap_or(0);
        let Some(media) = rule_media(input.lookup, rule.media_id, offset) else {
            continue;
        };
        let queued: Vec<AutoDlItem> = input
            .items
            .iter()
            .filter(|i| i.media_id == rule.media_id)
            .cloned()
            .collect();
        let mut by_episode: BTreeMap<u32, Vec<Candidate>> = BTreeMap::new();
        for t in input.torrents {
            if input.existing_hashes.contains(&t.hash()) {
                continue;
            }
            let Some(ep) =
                torrent_follows_rule(t, rule, &profiles, &media, input.strict_season_check)
            else {
                continue;
            };
            if ep == 0
                || planned.contains(&(rule.media_id, ep))
                || episode_downloading(
                    input.downloading,
                    rule.media_id,
                    ep,
                    rule.custom_episode_offset,
                )
                || episode_already_handled(
                    ep,
                    rule.custom_episode_offset,
                    rule.id,
                    rule.media_id,
                    &library,
                    media.progress,
                    &queued,
                )
            {
                continue;
            }
            let (score, min) = candidate_score(t, &profiles);
            if score < min {
                continue;
            }
            by_episode.entry(ep).or_default().push(Candidate {
                torrent: t.clone(),
                score,
            });
        }
        let has_delay = profiles.iter().any(|p| p.delay_minutes > 0);
        let delay = profiles.iter().map(|p| p.delay_minutes).max().unwrap_or(0);
        let skip = profiles
            .iter()
            .map(|p| p.skip_delay_score)
            .max()
            .unwrap_or(0);
        for (ep, cands) in by_episode {
            let Some(best) = select_best_candidate(cands) else {
                continue;
            };
            planned.insert((rule.media_id, ep));
            let stored = queued
                .iter()
                .find(|i| i.episode == ep && i.rule_id == rule.id);
            match stored {
                Some(s) if !s.is_delayed => {}
                Some(s) => {
                    let mut score = s.score;
                    let mut torrent = s.torrent();
                    if best.score > s.score {
                        actions.push(Action::Upgrade {
                            item_id: s.id,
                            torrent: best.torrent.clone(),
                            score: best.score,
                        });
                        score = best.score;
                        torrent = Some(best.torrent.clone());
                    }
                    let expired = s.delay_until.is_none_or(|d| input.now > d);
                    if (skip > 0 && score >= skip) || expired {
                        actions.push(Action::Download {
                            rule_id: rule.id,
                            media_id: rule.media_id,
                            episode: ep,
                            torrent: torrent.unwrap_or(best.torrent),
                            score,
                            item_id: Some(s.id),
                        });
                    }
                }
                None => {
                    if has_delay && !(skip > 0 && best.score >= skip) {
                        actions.push(Action::Delay {
                            rule_id: rule.id,
                            media_id: rule.media_id,
                            episode: ep,
                            torrent: best.torrent,
                            score: best.score,
                            delay_until: input.now + i64::from(delay) * 60,
                        });
                    } else {
                        actions.push(Action::Download {
                            rule_id: rule.id,
                            media_id: rule.media_id,
                            episode: ep,
                            torrent: best.torrent,
                            score: best.score,
                            item_id: None,
                        });
                    }
                }
            }
        }
    }
    actions
}

/// `downloadDelayedItems`: expired delayed items of enabled rules (D-34).
pub fn plan_delayed(
    items: &[AutoDlItem],
    rules: &[AutoDlRule],
    now: i64,
    already: &[Action],
) -> Vec<Action> {
    let promoted: HashSet<i64> = already
        .iter()
        .filter_map(|a| match a {
            Action::Download {
                item_id: Some(id), ..
            } => Some(*id),
            _ => None,
        })
        .collect();
    items
        .iter()
        .filter(|i| {
            i.is_delayed && i.delay_until.is_none_or(|d| now > d) && !promoted.contains(&i.id)
        })
        .filter_map(|i| {
            let rule = rules.iter().find(|r| r.id == i.rule_id && r.enabled)?;
            Some(Action::Download {
                rule_id: rule.id,
                media_id: i.media_id,
                episode: i.episode,
                torrent: i.torrent()?,
                score: i.score,
                item_id: Some(i.id),
            })
        })
        .collect()
}

/// Earliest delay expiry (scheduler wake-up).
pub fn next_delay_due(items: &[AutoDlItem]) -> Option<i64> {
    items
        .iter()
        .filter(|i| i.is_delayed)
        .filter_map(|i| i.delay_until)
        .min()
}

/// Rule validation messages (13.9).
pub fn validate_rule(rule: &AutoDlRule) -> Result<(), String> {
    if rule.destination.as_os_str().is_empty() {
        return Err("destination is required".into());
    }
    if !rule.destination.is_absolute() {
        return Err("destination must be an absolute path".into());
    }
    if rule.episode_type == EpisodeType::Selected && rule.episode_numbers.is_empty() {
        return Err("You must specify at least one episode number".into());
    }
    if rule.media_id.0 == 0 {
        return Err("anime is required".into());
    }
    Ok(())
}

/// Profile validation: name required, condition ids unique.
pub fn validate_profile(p: &AutoDlProfile) -> Result<(), String> {
    if p.name.trim().is_empty() {
        return Err("name is required".into());
    }
    let mut ids = HashSet::new();
    if !p.conditions.iter().all(|c| ids.insert(c.id.as_str())) {
        return Err("condition ids must be unique".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AnimeView, MyStatus, SnapshotLookup};

    fn nt(name: &str) -> NormalizedTorrent {
        NormalizedTorrent::new(TorrentItem {
            title: name.into(),
            source_id: "nyaa".into(),
            info_hash: Some(format!("{:0>40}", name.len())),
            ..Default::default()
        })
    }

    fn oshi_rule() -> AutoDlRule {
        AutoDlRule {
            id: 1,
            enabled: true,
            media_id: MediaId(166531),
            release_groups: vec!["SubsPlease".into(), "Erai-raws".into()],
            resolutions: vec!["1080p".into()],
            comparison_title: "[Oshi no Ko] 2nd Season".into(),
            ..Default::default()
        }
    }

    fn oshi_media() -> RuleMedia {
        RuleMedia {
            current_episode_count: 13,
            format: Some(MediaFormat::Tv),
            absolute_offset: 13,
            progress: 0,
            titles: vec![
                "[Oshi no Ko] 2nd Season".into(),
                "Oshi no Ko Season 2".into(),
            ],
        }
    }

    #[test]
    fn comparison() {
        let rule = oshi_rule();
        let m = oshi_media();
        let rows = [
            (
                "[Erai-raws] Oshi no Ko 2nd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]",
                true,
                true,
                true,
            ),
            ("[SubsPlease] Oshi no Ko - 16 (1080p)", true, true, true),
            (
                "[Erai-raws] Oshi no Ko 3rd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]",
                true,
                false,
                true,
            ),
            (
                "[Erai-raws] Oshi no Ko 2nd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]",
                true,
                true,
                false,
            ),
            ("[SubsPlease] Oshi no Ko - 16 (1080p)", true, true, false),
            (
                "[Erai-raws] Oshi no Ko 3rd Season - 03 [720p][Multiple Subtitle] [ENG][FRE]",
                true,
                true,
                false,
            ),
        ];
        for (name, title_ok, se_ok, strict) in rows {
            let t = nt(name);
            assert_eq!(title_match(&rule, &t, &m.titles), title_ok, "title {name}");
            assert_eq!(
                season_and_episode_match(&t, &rule, &m, strict).is_some(),
                se_ok,
                "season {name} {strict}"
            );
        }
        assert_eq!(
            season_and_episode_match(&nt("[SubsPlease] Oshi no Ko - 16 (1080p)"), &rule, &m, true),
            Some(3)
        );
        let contains = AutoDlRule {
            title_comparison: TitleComparison::Contains,
            comparison_title: "Oshi no Ko 2nd Season".into(),
            ..rule
        };
        assert!(!title_match(
            &contains,
            &nt("[Erai-raws] Oshi no Ko - 03"),
            &m.titles
        ));
    }

    #[test]
    fn comparison_2_3() {
        let rule = AutoDlRule {
            comparison_title: "Dandadan".into(),
            ..Default::default()
        };
        let titles = vec!["DANDADAN".to_string(), "Dandadan".to_string()];
        let a = "[Anime Time] Dandadan - 04 [Dual Audio][1080p][HEVC 10bit x265][AAC][Multi Sub] [Weekly]";
        let b = "[Raze] Dandadan - 04 x265 10bit 1080p 143.8561fps.mkv";
        assert!(title_match(&rule, &nt(a), &titles));
        assert!(title_match(&rule, &nt(b), &titles));
        let terms = vec![
            "H265,H.265, H 265,x265".to_string(),
            "10bit,10-bit,10 bit".to_string(),
        ];
        assert!(additional_terms_match(a, &[]));
        assert!(additional_terms_match(a, &terms));
        assert!(additional_terms_match(b, &terms));
        let mut t3 = terms.clone();
        t3.push("AAC".into());
        assert!(!additional_terms_match(b, &t3));
        let zom = "[Salieri] Zom 100 Bucket List of the Dead - S1 - BD (1080p) (HDR) [Dual Audio]";
        let titles3 = vec!["Dandadan".to_string(), "DAN DA DAN".to_string()];
        assert!(!title_match(&rule, &nt(zom), &titles3));
    }

    #[test]
    fn constraints_terms_resolution() {
        assert!(constraints_pass(10, 0, 5, "", ""));
        assert!(constraints_pass(-1, 0, 5, "", ""));
        assert!(!constraints_pass(2, 0, 5, "", ""));
        assert!(constraints_pass(-1, 2048, 0, "1KB", ""));
        assert!(constraints_pass(-1, 0, 0, "1KB", ""));
        assert!(!constraints_pass(-1, 512, 0, "1KB", ""));
        assert!(constraints_pass(-1, 1024, 0, "", "2KB"));
        assert!(!constraints_pass(-1, 3072, 0, "", "2KB"));
        assert!(excluded_terms_pass("x", &[]));
        assert!(!excluded_terms_pass(
            "One Piece - 1000 - French",
            &["French".into()]
        ));
        assert!(excluded_terms_pass(
            "One Piece - 1000 - English",
            &["French".into()]
        ));
        assert!(!excluded_terms_pass(
            "One Piece - 1000 - french",
            &["French".into()]
        ));
        let r = |p: &str, w: &[&str]| {
            resolution_match(p, &w.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert!(r("1080p", &["1080p"]));
        assert!(r("720p", &["1080p", "720p"]));
        assert!(!r("480p", &["1080p", "720p"]));
        assert!(r("480p", &[]));
        assert!(r("1080P", &["1080p"]));
        assert!(!r("", &["1080p"]));
        assert!(!r("576p", &["360p"]));
        assert!(r("360p", &["360p"]));
    }

    fn prof(id: i64, global: bool) -> AutoDlProfile {
        AutoDlProfile {
            id,
            global,
            name: format!("p{id}"),
            ..Default::default()
        }
    }

    #[test]
    fn profiles_and_scores() {
        let ps = vec![prof(1, false), prof(2, true), prof(3, true)];
        let ids = |r: &AutoDlRule| {
            rule_profiles(r, &ps)
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&AutoDlRule {
                profile_id: Some(1),
                ..Default::default()
            }),
            [1, 2, 3]
        );
        assert_eq!(ids(&AutoDlRule::default()), [2, 3]);
        assert_eq!(
            ids(&AutoDlRule {
                profile_id: Some(2),
                ..Default::default()
            }),
            [2, 3]
        );

        let cond = |id: &str, term: &str, regex: bool, action, score| ProfileCondition {
            id: id.into(),
            term: term.into(),
            is_regex: regex,
            action,
            score,
        };
        let p = AutoDlProfile {
            conditions: vec![cond("a", "1080p", false, ConditionAction::Score, 15)],
            minimum_score: 10,
            ..prof(9, false)
        };
        assert_eq!(
            candidate_score(
                &nt("[SubsPlease] One Piece - 1000 (1080p) [ABCD].mkv"),
                &[&p]
            ),
            (15, 10)
        );
        let p2 = AutoDlProfile {
            conditions: vec![
                cond(
                    "a",
                    "(BD|Blu-?ray|BDRip)",
                    true,
                    ConditionAction::Score,
                    100,
                ),
                cond("b", "HEVC, x265", false, ConditionAction::Score, 20),
            ],
            minimum_score: 110,
            ..prof(9, false)
        };
        assert_eq!(
            candidate_score(&nt("[G] Show - 01 (BDRip 1080p HEVC)"), &[&p2]).0,
            120
        );
        let block = AutoDlProfile {
            conditions: vec![cond("x", "SubsPlease", false, ConditionAction::Block, 0)],
            ..prof(9, false)
        };
        assert!(!profile_valid(&block, &nt("[SubsPlease] A - 01")));
        let req = AutoDlProfile {
            conditions: vec![cond("x", "AV1", false, ConditionAction::Require, 0)],
            ..prof(9, false)
        };
        assert!(!profile_valid(&req, &nt("[G] A - 01 (1080p)")));
        assert!(profile_valid(&req, &nt("[G] A - 01 (1080p AV1)")));
        let best = select_best_candidate(vec![
            Candidate {
                torrent: nt("a"),
                score: 10,
            },
            Candidate {
                torrent: nt("bb"),
                score: 25,
            },
            Candidate {
                torrent: nt("ccc"),
                score: 15,
            },
        ])
        .unwrap();
        assert_eq!(best.score, 25);
    }

    #[test]
    fn release_group_map() {
        let rules = [
            AutoDlRule {
                release_groups: vec!["SubsPlease".into()],
                resolutions: vec!["1080p".into(), "4k".into()],
                ..Default::default()
            },
            AutoDlRule {
                release_groups: vec!["Erai-Raws".into()],
                resolutions: vec!["720p".into(), "4k".into()],
                ..Default::default()
            },
            AutoDlRule {
                release_groups: vec!["NoRes".into()],
                ..Default::default()
            },
        ];
        let refs: Vec<&AutoDlRule> = rules.iter().collect();
        let m = release_group_to_resolutions(&refs, &[]);
        assert_eq!(m["SubsPlease"], ["1080p", "4k"]);
        assert_eq!(m["Erai-Raws"], ["720p", "4k"]);
        assert_eq!(m["NoRes"], ["-"]);
    }

    #[test]
    fn already_handled() {
        let lib: HashMap<u32, Vec<u32>> =
            HashMap::from([(1, vec![5, 6]), (2, vec![1]), (21, vec![1])]);
        let library = |m: MediaId, e: u32| lib.get(&m.0).is_some_and(|v| v.contains(&e));
        let q = |rule: i64, media: u32, ep: u32, delayed: bool| AutoDlItem {
            rule_id: rule,
            media_id: MediaId(media),
            episode: ep,
            is_delayed: delayed,
            ..Default::default()
        };
        let queued = [
            q(1, 1, 7, false),
            q(1, 1, 8, false),
            q(2, 1, 8, false),
            q(1, 10, 42, true),
            q(3, 20, 13, false),
            q(5, 20, 1, false),
        ];
        let h = |ep, off, rule, media: u32| {
            let qs: Vec<AutoDlItem> = queued
                .iter()
                .filter(|i| i.media_id.0 == media)
                .cloned()
                .collect();
            episode_already_handled(ep, off, rule, MediaId(media), &library, 0, &qs)
        };
        assert!(h(5, 0, 1, 1));
        assert!(h(7, 0, 1, 1));
        // Queued by other rules for the same anime (#37).
        assert!(h(8, 0, 3, 1));
        assert!(h(7, 0, 3, 1));
        assert!(!h(10, 0, 1, 1));
        assert!(!h(5, 0, 1, 99));
        // The rule's own delayed item stays open for upgrades; another rule's blocks.
        assert!(!h(42, 0, 1, 10));
        assert!(h(42, 0, 2, 10));
        assert!(h(13, 12, 1, 2));
        assert!(h(13, 12, 3, 20));
        assert!(!h(14, 12, 3, 20));
        assert!(h(13, 12, 4, 21));
        assert!(h(13, 12, 5, 20));
    }

    fn lookup() -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        l.insert(AnimeView {
            id: MediaId(7),
            romaji_title: "One Piece".into(),
            my_status: MyStatus::Watching,
            last_watched: 999,
            ..Default::default()
        });
        l
    }

    #[test]
    fn delays() {
        let l = lookup();
        let rule = AutoDlRule {
            id: 1,
            enabled: true,
            media_id: MediaId(7),
            comparison_title: "One Piece".into(),
            profile_id: Some(1),
            ..Default::default()
        };
        let cond = ProfileCondition {
            id: "a".into(),
            term: "1080p".into(),
            action: ConditionAction::Score,
            score: 10,
            ..Default::default()
        };
        let t = nt("[SubsPlease] One Piece - 1000 (1080p).mkv");
        let run = |profile: AutoDlProfile, items: &[AutoDlItem], now: i64| {
            let profiles = [profile];
            plan_run(&RunInput {
                rules: std::slice::from_ref(&rule),
                profiles: &profiles,
                torrents: std::slice::from_ref(&t),
                existing_hashes: &HashSet::new(),
                lookup: &l,
                offsets: &HashMap::new(),
                items,
                downloading: &[],
                strict_season_check: true,
                now,
            })
        };
        let base = AutoDlProfile {
            id: 1,
            conditions: vec![cond.clone()],
            ..Default::default()
        };
        assert!(matches!(
            run(base.clone(), &[], 0)[..],
            [Action::Download { item_id: None, .. }]
        ));
        let delayed = AutoDlProfile {
            delay_minutes: 10,
            skip_delay_score: 50,
            ..base.clone()
        };
        assert!(matches!(
            run(delayed.clone(), &[], 0)[..],
            [Action::Delay {
                delay_until: 600,
                ..
            }]
        ));
        let no_skip = AutoDlProfile {
            delay_minutes: 10,
            skip_delay_score: 0,
            ..base.clone()
        };
        assert!(matches!(run(no_skip, &[], 0)[..], [Action::Delay { .. }]));
        let skip5 = AutoDlProfile {
            delay_minutes: 10,
            skip_delay_score: 5,
            ..base.clone()
        };
        assert!(matches!(run(skip5, &[], 0)[..], [Action::Download { .. }]));
        let high = AutoDlProfile {
            conditions: vec![ProfileCondition {
                score: 100,
                ..cond.clone()
            }],
            ..delayed.clone()
        };
        assert!(matches!(
            run(high.clone(), &[], 0)[..],
            [Action::Download { .. }]
        ));
        // Stored delayed item: expired -> promoted; better candidate -> upgraded, still delayed.
        let item = AutoDlItem {
            id: 5,
            rule_id: 1,
            media_id: MediaId(7),
            episode: 1000,
            is_delayed: true,
            delay_until: Some(600),
            score: 1,
            torrent_json: serde_json::to_string(&t).unwrap(),
            ..Default::default()
        };
        let a = run(delayed.clone(), std::slice::from_ref(&item), 700);
        assert!(a.iter().any(|x| matches!(
            x,
            Action::Download {
                item_id: Some(5),
                ..
            }
        )));
        let a = run(delayed, std::slice::from_ref(&item), 100);
        assert_eq!(a.len(), 1);
        assert!(matches!(
            a[0],
            Action::Upgrade {
                item_id: 5,
                score: 10,
                ..
            }
        ));
        assert_eq!(
            plan_delayed(
                std::slice::from_ref(&item),
                std::slice::from_ref(&rule),
                700,
                &[]
            )
            .len(),
            1
        );
        assert!(
            plan_delayed(
                std::slice::from_ref(&item),
                std::slice::from_ref(&rule),
                100,
                &[]
            )
            .is_empty()
        );
        assert_eq!(next_delay_due(&[item]), Some(600));
    }

    /// #37: one anime, several rules or releases: each episode is picked once.
    #[test]
    fn episode_picked_once() {
        let l = lookup();
        let rule = |id: i64| AutoDlRule {
            id,
            enabled: true,
            media_id: MediaId(7),
            comparison_title: "One Piece".into(),
            ..Default::default()
        };
        let rules = [rule(1), rule(2)];
        let torrents = [
            nt("[SubsPlease] One Piece - 1000 (1080p).mkv"),
            nt("[Erai-raws] One Piece - 1000 [1080p].mkv"),
            nt("[SubsPlease] One Piece - 1000v2 (1080p).mkv"),
            nt("[SubsPlease] One Piece - 1001 (1080p).mkv"),
        ];
        let run = |items: &[AutoDlItem], downloading: &[(MediaId, u32, u32)]| {
            let mut eps: Vec<(i64, u32)> = plan_run(&RunInput {
                rules: &rules,
                profiles: &[],
                torrents: &torrents,
                existing_hashes: &HashSet::new(),
                lookup: &l,
                offsets: &HashMap::new(),
                items,
                downloading,
                strict_season_check: true,
                now: 0,
            })
            .into_iter()
            .map(|a| match a {
                Action::Download {
                    rule_id, episode, ..
                } => (rule_id, episode),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
            eps.sort_unstable();
            eps
        };
        // Two rules, three releases of 1000: one download per episode, by the first rule.
        assert_eq!(run(&[], &[]), [(1, 1000), (1, 1001)]);
        // Queued by rule 2 only: rule 1 does not pick it again.
        let queued = AutoDlItem {
            rule_id: 2,
            media_id: MediaId(7),
            episode: 1000,
            ..Default::default()
        };
        assert_eq!(run(&[queued], &[]), [(1, 1001)]);
        // Downloading (manual or rule download, not in the library yet).
        assert_eq!(run(&[], &[(MediaId(7), 1000, 1000)]), [(1, 1001)]);
        // A batch download covers its whole range; other anime do not count.
        assert!(run(&[], &[(MediaId(7), 990, 1010)]).is_empty());
        assert_eq!(run(&[], &[(MediaId(8), 990, 1010)]).len(), 2);
    }
}
