//! Which release of an episode Seiton takes (#438): the one answer for automatic downloads and
//! for a click on an episode. Pure: the service searches and downloads.

use crate::model::ParsedRelease;
use crate::search::{ProviderTorrent, TorrentPreview, is_episode};
use crate::util::resolution_height;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;

/// What is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    Episode(u32),
    Movie,
    /// A show that comes out all at once, up to this episode: the only time a batch counts.
    Show(u32),
}

impl Want {
    /// The episode number to search with; 0 = none.
    pub fn search_episode(self) -> u32 {
        match self {
            Want::Episode(n) => n,
            Want::Movie | Want::Show(_) => 0,
        }
    }

    /// Whether `t` is certainly what is looked for. Nothing else ever downloads by itself.
    pub fn is(self, t: &TorrentPreview) -> bool {
        let batch = t.torrent.is_batch;
        t.torrent.confirmed
            && match (self, t.range) {
                (Want::Episode(n), Some(range)) => is_episode(range, n),
                (Want::Movie, range) => {
                    !batch
                        && range.is_none_or(|r| r == (1, 1))
                        && !filmed_in_cinema(&t.torrent.name)
                }
                (Want::Show(last), Some((first, end))) => first <= 1 && end >= last,
                (_, None) => false,
            }
    }

    /// Whether `t` could still be `self` although it is not sure enough to take by itself: an
    /// unconfirmed match or no episode number. A release that brings more than is wanted never
    /// is, nor less than a whole show: those are for Find torrents, where files can be chosen.
    pub fn maybe(self, t: &TorrentPreview) -> bool {
        if t.torrent.other {
            return false;
        }
        let batch = t.torrent.is_batch;
        match (self, t.range) {
            (Want::Episode(n), range) => !batch && range.is_none_or(|r| r == (n, n)),
            (Want::Movie, range) => !batch && range.is_none_or(|r| r == (1, 1)),
            (Want::Show(last), Some((first, end))) => first <= 1 && end >= last,
            (Want::Show(_), None) => batch,
        }
    }
}

/// The releases the user wants: Settings > Torrents, or what a show has of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wishes {
    /// Release groups, the first one first; empty = any.
    pub groups: Vec<String>,
    /// "1080p"; empty = the best up to 1080p.
    pub quality: String,
    /// Words a release must not have in its name.
    pub never: Vec<String>,
    /// Words it must have.
    pub require: Vec<String>,
    /// The kind the starred release was: it goes first, but any other is taken without it.
    pub kind: Kind,
    /// Words that only make a release the last choice: see [`Self::or_general`].
    #[serde(skip)]
    pub avoid: Vec<String>,
}

impl Wishes {
    /// What a show with these wishes takes, with `general` for what it does not say. A group
    /// chosen for the show wins from the general words: it may have nothing else.
    pub fn or_general(&self, general: &Wishes) -> Wishes {
        let mut w = self.clone();
        if w.groups.is_empty() {
            w.groups = general.groups.clone();
            w.never.extend(general.never.iter().cloned());
        } else {
            w.avoid = general.never.clone();
        }
        if w.quality.is_empty() {
            w.quality = general.quality.clone();
        }
        w
    }

    /// The star on `t`: its group and quality from now on, and its kind when there is a choice.
    pub fn star(&mut self, t: &ProviderTorrent) {
        self.groups = vec![group_of(t)];
        self.groups.retain(|g| !g.is_empty());
        self.quality = quality_of(t);
        self.kind = kind_of(&t.name);
    }

    /// Whether `t` is what the star is on. A star from before kinds is on all of its group and
    /// quality.
    pub fn starred(&self, t: &ProviderTorrent) -> bool {
        matches!(&self.groups[..], [g] if g.trim().eq_ignore_ascii_case(&group_of(t)))
            && resolution_height(&self.quality) == resolution_height(&quality_of(t))
            && self.kind.fits(&kind_of(&t.name)) == self.kind.parts()
    }

    /// Whether `t` fits, and how well: the greatest is the best. `all` are the others it is
    /// compared with.
    fn rank(&self, t: &TorrentPreview, all: &Fitting) -> Option<Rank> {
        let (group, height) = self.fits(t)?;
        let single = t.range.is_none_or(|(first, last)| first == last);
        let t = &t.torrent;
        let kind = kind_of(&t.name);
        let version = ParsedRelease::parse(&t.name).release_version;
        let posted = t.item.pub_date.unwrap_or(0);
        let recent = posted > 0 && all.newest - posted <= SAME_TIME_SECS;
        let above = resolution_height(&self.quality) == 0 && height > BEST_HEIGHT;
        Some(Rank {
            within: !above,
            group: Reverse(group),
            clean: !self.avoid.iter().any(|w| has_word(&t.name, w)),
            height: i64::from(height) * if above { -1 } else { 1 },
            single,
            kind: self.kind.fits(&kind),
            latest: all.versions.get(&(own_group(t), height, kind)) <= Some(&version),
            seeders: t.seeders,
            recent,
            posted: if recent { -posted } else { posted },
        })
    }

    /// The place of its group and its height, when `t` is a release these wishes allow.
    fn fits(&self, t: &TorrentPreview) -> Option<(usize, u32)> {
        let t = &t.torrent;
        let group = if self.groups.is_empty() {
            0
        } else {
            let own = group_of(t);
            self.groups
                .iter()
                .position(|g| g.trim().eq_ignore_ascii_case(&own))?
        };
        let height = resolution_height(&quality_of(t));
        let wanted = resolution_height(&self.quality);
        let fits = (wanted == 0 || height == wanted)
            && !self.never.iter().any(|w| has_word(&t.name, w))
            && self.require.iter().all(|w| has_word(&t.name, w))
            && t.seeders != 0;
        fits.then_some((group, height))
    }
}

fn group_of(t: &ProviderTorrent) -> String {
    let group = t.release_group.trim();
    if group.is_empty() {
        ParsedRelease::parse(&t.name).release_group.trim().into()
    } else {
        group.into()
    }
}

fn quality_of(t: &ProviderTorrent) -> String {
    let quality = t.resolution.trim();
    if quality.is_empty() {
        ParsedRelease::parse(&t.name).video_resolution.trim().into()
    } else {
        quality.into()
    }
}

/// The group to compare versions within. Releases without one are each their own.
fn own_group(t: &ProviderTorrent) -> String {
    let group = group_of(t).to_lowercase();
    if group.is_empty() {
        format!("\n{}", t.name)
    } else {
        group
    }
}

/// What a release is compared with, from all that fit.
#[derive(Default)]
struct Fitting {
    /// The newest version per group, height and kind.
    versions: HashMap<(String, u32, Kind), u32>,
    newest: i64,
}

impl Fitting {
    fn of<'a>(found: impl Iterator<Item = &'a TorrentPreview>, wishes: &Wishes) -> Self {
        let mut all = Fitting::default();
        for t in found {
            let Some((_, height)) = wishes.fits(t) else {
                continue;
            };
            let t = &t.torrent;
            let version = ParsedRelease::parse(&t.name).release_version;
            let known = all
                .versions
                .entry((own_group(t), height, kind_of(&t.name)))
                .or_default();
            *known = version.max(*known);
            all.newest = all.newest.max(t.item.pub_date.unwrap_or(0));
        }
        all
    }
}

/// Without a chosen quality nothing above this is taken while there is something else: a 2160p of
/// a show is mostly an upscale, at many times the size.
const BEST_HEIGHT: u32 = 1080;

/// Uploads this close together are of the same broadcast or disc.
const SAME_TIME_SECS: i64 = 30 * 86_400;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    /// Not above [`BEST_HEIGHT`] without being asked for: that goes last, whoever made it.
    within: bool,
    group: Reverse<usize>,
    clean: bool,
    /// Negative above [`BEST_HEIGHT`]: the lowest of those goes first.
    height: i64,
    /// Not a double episode.
    single: bool,
    /// How much of the starred kind it has.
    kind: u8,
    /// Its group has no newer version of it.
    latest: bool,
    seeders: i64,
    /// Without seeders (the same number for all): the ones uploaded around the newest go first,
    /// the earliest of those ahead. The groups most people use are the quickest; what follows
    /// days later is a re-encode, and what is years older may be gone.
    recent: bool,
    posted: i64,
}

/// What a release was made from and with, as far as its name says; empty = unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Kind {
    /// "H.264", "HEVC" or "AV1".
    pub codec: String,
    /// "CR", "NF", "BD", ...
    pub source: String,
}

impl Kind {
    /// How many of the parts this one names `other` has too.
    fn fits(&self, other: &Kind) -> u8 {
        let same = |a: &str, b: &str| u8::from(!a.is_empty() && a == b);
        same(&self.codec, &other.codec) + same(&self.source, &other.source)
    }
    fn parts(&self) -> u8 {
        u8::from(!self.codec.is_empty()) + u8::from(!self.source.is_empty())
    }
}

/// Names per source: the short ones only as capitals ("CR", not "cr" in a title).
const SOURCES: &[(&str, &[&str], &[&str])] = &[
    (
        "BD",
        &["BD", "BDMV", "BDRIP", "BDRip", "BDrip"],
        &["bluray", "blu-ray", "bdremux"],
    ),
    ("DVD", &["DVD"], &["dvdrip", "dvd-rip"]),
    ("CR", &["CR"], &["crunchyroll"]),
    ("NF", &["NF"], &["netflix"]),
    ("AMZN", &["AMZN"], &["amazon"]),
    ("HIDIVE", &["HIDI"], &["hidive"]),
    ("DSNP", &["DSNP"], &["disney+", "disney plus"]),
    ("HULU", &["HULU"], &[]),
    ("BILI", &["BILI"], &["bilibili", "b-global"]),
    ("IQ", &["IQ"], &["iqiyi"]),
    ("ADN", &["ADN"], &[]),
    ("ABEMA", &["ABEMA"], &[]),
    ("U-NEXT", &["UNXT"], &["u-next", "unext"]),
];

/// The kind of a release, from its name.
pub fn kind_of(name: &str) -> Kind {
    let codec = if has_word(name, "HEVC") {
        "HEVC"
    } else if has_word(name, "AV1") {
        "AV1"
    } else if ["x264", "h264", "h.264", "h 264", "avc"]
        .iter()
        .any(|w| has_word(name, w))
    {
        "H.264"
    } else {
        ""
    };
    let source = SOURCES.iter().find(|(_, short, long)| {
        short.iter().any(|w| stands_in(name, w)) || long.iter().any(|w| has_word(name, w))
    });
    Kind {
        codec: codec.into(),
        source: source.map_or("", |s| s.0).into(),
    }
}

/// What tells each release of `all` from the others of its group and quality: "HEVC", "NF",
/// "v2", or nothing when it is the only one.
pub fn labels(all: &[TorrentPreview]) -> Vec<String> {
    struct Facts {
        group: String,
        height: u32,
        kind: Kind,
        version: u32,
    }
    let facts: Vec<Facts> = all
        .iter()
        .map(|TorrentPreview { torrent: t, .. }| Facts {
            group: group_of(t).to_lowercase(),
            height: resolution_height(&quality_of(t)),
            kind: kind_of(&t.name),
            version: ParsedRelease::parse(&t.name).release_version,
        })
        .collect();
    let label = |own: &Facts| {
        let differs = |f: fn(&Facts, &Facts) -> bool| {
            facts
                .iter()
                .filter(|o| (&o.group, o.height) == (&own.group, own.height))
                .any(|o| f(own, o))
        };
        let mut parts = Vec::new();
        if differs(|a, b| a.kind.codec != b.kind.codec) {
            parts.push(own.kind.codec.clone());
        }
        if differs(|a, b| a.kind.source != b.kind.source) {
            parts.push(own.kind.source.clone());
        }
        if own.version > 1 && differs(|a, b| a.version != b.version) {
            parts.push(format!("v{}", own.version));
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" \u{b7} ")
    };
    facts.iter().map(label).collect()
}

/// A film is searched for from its cinema date: what is out then was filmed there.
fn filmed_in_cinema(name: &str) -> bool {
    const MARKS: [&str; 8] = [
        "cam", "hdcam", "camrip", "hdts", "telesync", "hdtc", "telecine", "tsrip",
    ];
    MARKS.iter().any(|w| has_word(name, w))
}

/// `word` stands in `name` by itself: "SD" is not in "SDK". A phrase counts as one word, and
/// the names of the HEVC codec as the same one.
pub fn has_word(name: &str, word: &str) -> bool {
    const HEVC: [&str; 5] = ["hevc", "x265", "h265", "h.265", "h 265"];
    let (name, word) = (name.to_lowercase(), word.trim().to_lowercase());
    if HEVC.contains(&word.as_str()) {
        HEVC.iter().any(|w| stands_in(&name, w))
    } else {
        stands_in(&name, &word)
    }
}

/// `word`, written just so, with nothing against it.
fn stands_in(name: &str, word: &str) -> bool {
    !word.is_empty()
        && name.match_indices(word).any(|(at, _)| {
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            edge(name[..at].chars().next_back()) && edge(name[at + word.len()..].chars().next())
        })
}

/// What a search for an episode came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Index of the release to take.
    Take(usize),
    /// It is out, but nothing fits the wishes: the user has to choose.
    Choose,
    /// Not out yet.
    NotOut,
}

/// The best of `found` for `want`.
pub fn pick(found: &[TorrentPreview], want: Want, wishes: &Wishes) -> Pick {
    let mut out = false;
    let all = Fitting::of(found.iter().filter(|t| want.is(t)), wishes);
    let best = found
        .iter()
        .enumerate()
        .filter(|(_, t)| want.is(t))
        .inspect(|_| out = true)
        .filter_map(|(ix, t)| Some((wishes.rank(t, &all)?, Reverse(ix))))
        .max();
    match best {
        Some((_, Reverse(ix))) => Pick::Take(ix),
        None if out => Pick::Choose,
        None => Pick::NotOut,
    }
}

/// Releases for `want`: certain matches first (those that fit the wishes best to worst, then
/// the rest by seeders), followed by the [`Want::maybe`] ones, so the user can still pick when
/// nothing was sure enough.
pub fn best_first(found: Vec<TorrentPreview>, want: Want, wishes: &Wishes) -> Vec<TorrentPreview> {
    let mut found: Vec<_> = found
        .into_iter()
        .filter(|t| want.is(t) || want.maybe(t))
        .collect();
    let all = Fitting::of(found.iter().filter(|t| want.is(t)), wishes);
    found.sort_by_cached_key(|t| Reverse((want.is(t), wishes.rank(t, &all), t.torrent.seeders)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release certainly of the anime, with the episodes inside.
    fn release(name: &str, range: Option<(u32, u32)>, seeders: i64) -> TorrentPreview {
        TorrentPreview {
            torrent: ProviderTorrent {
                name: name.into(),
                confirmed: true,
                seeders,
                ..Default::default()
            },
            episode: None,
            range,
            episodes: Vec::new(),
        }
    }

    fn wishes(groups: &[&str], quality: &str, never: &[&str]) -> Wishes {
        let all = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
        Wishes {
            groups: all(groups),
            quality: quality.into(),
            never: all(never),
            ..Default::default()
        }
    }

    #[test]
    fn groups_go_first_then_quality_version_and_seeders() {
        let one = Some((5, 5));
        let found = [
            release("[Erai-raws] Show - 05 [1080p]", one, 900),
            release("[SubsPlease] Show - 05 (720p)", one, 800),
            release("[SubsPlease] Show - 05 (1080p)", one, 100),
            release("[SubsPlease] Show - 05v2 (1080p)", one, 50),
            release("[Other] Show - 05 [2160p]", one, 9000),
        ];
        let best = |w: Wishes| pick(&found, Want::Episode(5), &w);
        assert_eq!(
            best(wishes(&["subsplease", "Erai-raws"], "", &[])),
            Pick::Take(3)
        );
        assert_eq!(
            best(wishes(&["Erai-raws", "SubsPlease"], "", &[])),
            Pick::Take(0)
        );
        assert_eq!(best(wishes(&["SubsPlease"], "720p", &[])), Pick::Take(1));
        assert_eq!(best(wishes(&[], "", &[])), Pick::Take(0));
        assert_eq!(best(wishes(&[], "2160p", &[])), Pick::Take(4));
        assert_eq!(best(wishes(&[], "1080p", &["Erai-raws"])), Pick::Take(3));
    }

    /// Names of the releases best to worst.
    fn order(found: Vec<TorrentPreview>, w: &Wishes) -> Vec<String> {
        let list = best_first(found, Want::Episode(5), w);
        list.into_iter().map(|t| t.torrent.name).collect()
    }

    #[test]
    fn no_quality_is_the_best_up_to_1080p() {
        let one = Some((5, 5));
        let list = || {
            vec![
                release("[A] Show - 05 [4320p]", one, 9000),
                release("[A] Show - 05 [2160p]", one, 8000),
                release("[B] Show - 05 [480p]", one, 700),
                release("[B] Show - 05 [720p]", one, 60),
                release("[B] Show - 05", one, 99),
                release("[B] Show - 05 [1080p]", one, 5),
            ]
        };
        let heights = |w: &Wishes| -> Vec<u32> {
            let names = order(list(), w);
            let height = |n: String| resolution_height(&ParsedRelease::parse(&n).video_resolution);
            names.into_iter().map(height).collect()
        };
        assert_eq!(heights(&Wishes::default()), [1080, 720, 480, 0, 2160, 4320]);
        // Nor from a group that is wanted more, until it is all there is.
        let w = wishes(&["A", "B"], "", &[]);
        assert_eq!(heights(&w), [1080, 720, 480, 0, 2160, 4320]);
        assert_eq!(pick(&list(), Want::Episode(5), &w), Pick::Take(5));
        assert_eq!(pick(&list()[..2], Want::Episode(5), &w), Pick::Take(1));
        // A chosen quality is taken as it is.
        let w = wishes(&[], "2160p", &[]);
        assert_eq!(pick(&list(), Want::Episode(5), &w), Pick::Take(1));
        assert_eq!(pick(&list()[..1], Want::Episode(5), &w), Pick::Choose);
    }

    /// A newer version is better than the older one of its own group, and says nothing about
    /// another's.
    #[test]
    fn a_new_version_replaces_only_its_own() {
        let one = Some((5, 5));
        let v1 = "[Big] Show - 05 [1080p][HEVC]";
        let v2 = "[Big] Show - 05v2 [1080p][HEVC]";
        let avc = "[Big] Show - 05 [1080p][AVC]";
        let other = "[Nobody] Show - 05v3 [1080p][HEVC]";
        let found = vec![
            release(v1, one, 900),
            release(other, one, 1),
            release(v2, one, 20),
            release(avc, one, 300),
        ];
        assert_eq!(order(found, &Wishes::default()), [avc, v2, other, v1]);
        // A v2 that nobody has does not make the first one old.
        let found = vec![
            release(v2, one, 0),
            release(v1, one, 9),
            release(other, one, 8),
        ];
        assert_eq!(order(found, &Wishes::default())[0], v1);
        // Two without a group are not versions of each other.
        let found = vec![
            release("Show - 05v2 1080p", one, 1),
            release("Show - 05 1080p", one, 9),
        ];
        assert_eq!(order(found, &Wishes::default())[0], "Show - 05 1080p");
    }

    #[test]
    fn without_seeders_the_quick_ones_go_first() {
        const DAY: i64 = 86_400;
        let at = |name: &str, day: i64, seeders| {
            let mut t = release(name, Some((5, 5)), seeders);
            t.torrent.item.pub_date = (day > 0).then_some(day * DAY);
            t
        };
        let found = vec![
            at("[Judas] Show - 05 [1080p]", 1003, -1),
            at("[Unknown] Show - 05 [1080p]", 0, -1),
            at("[SubsPlease] Show - 05 (1080p)", 1000, -1),
            at("[Erai-raws] Show - 05 [1080p]", 1001, -1),
            at("[Old] Show - 05 [1080p]", 10, -1),
            at("[Older] Show - 05 [1080p]", 5, -1),
        ];
        let first = |found: Vec<TorrentPreview>| -> Vec<String> {
            let names = order(found, &Wishes::default());
            let group = |n: String| n[1..].split(']').next().unwrap_or_default().to_string();
            names.into_iter().map(group).collect()
        };
        assert_eq!(
            first(found.clone()),
            [
                "SubsPlease",
                "Erai-raws",
                "Judas",
                "Old",
                "Older",
                "Unknown"
            ]
        );
        // A known number of seeders is better than any of that.
        let mut found = found;
        found.push(at("[Seeded] Show - 05 [1080p]", 1002, 1));
        assert_eq!(first(found)[0], "Seeded");
    }

    #[test]
    fn a_star_remembers_the_kind() {
        let one = Some((5, 5));
        let hevc = "[Erai-raws] Show - 05 [1080p CR WEBRip HEVC AAC]";
        let avc = "[Erai-raws] Show - 05 [1080p CR WEB-DL AVC AAC]";
        let avc_v2 = "[Erai-raws] Show - 05v2 [1080p CR WEB-DL AVC AAC]";
        let nf = "[Erai-raws] Show - 05 [1080p NF WEB-DL AVC AAC]";
        let all = || {
            vec![
                release(avc, one, 900),
                release(hevc, one, 9),
                release(nf, one, 50),
            ]
        };
        let mut w = Wishes::default();
        w.star(&release("[Erai-raws] Show - 04 [1080p CR WEBRip HEVC AAC]", one, 1).torrent);
        assert_eq!(
            (w.groups[0].as_str(), w.quality.as_str()),
            ("Erai-raws", "1080p")
        );
        assert_eq!(order(all(), &w), [hevc, avc, nf]);
        // Not there: the same group and quality is still taken, and nothing else.
        let found = vec![
            release(nf, one, 5),
            release("[A] Show - 05 [1080p HEVC]", one, 99),
        ];
        assert_eq!(pick(&found, Want::Episode(5), &w), Pick::Take(0));
        assert!(w.starred(&release(hevc, one, 0).torrent));
        assert!(!w.starred(&release(avc, one, 0).torrent));
        // The kind goes before the version, the version before the seeders.
        w.star(&release(avc, one, 1).torrent);
        let found = vec![
            release(avc, one, 900),
            release(
                "[Erai-raws] Show - 05v3 [1080p CR WEBRip HEVC AAC]",
                one,
                999,
            ),
            release(avc_v2, one, 2),
        ];
        assert_eq!(order(found, &w)[..2], [avc_v2, avc]);

        // A star from before is on every kind, and asks for none.
        let old: Wishes =
            serde_json::from_str(r#"{"groups": ["Erai-raws"], "quality": "1080p"}"#).unwrap();
        assert_eq!(old.kind, Kind::default());
        assert!(
            [avc, hevc, nf]
                .iter()
                .all(|n| old.starred(&release(n, one, 0).torrent))
        );
        assert!(!old.starred(&release("[A] Show - 05 [1080p]", one, 0).torrent));
        assert_eq!(order(all(), &old), [avc, nf, hevc]);
        // The words of the settings leave out a starred kind as well.
        w.star(&release(hevc, one, 1).torrent);
        w.never = vec!["HEVC".into()];
        assert_eq!(pick(&all(), Want::Episode(5), &w), Pick::Take(0));
    }

    #[test]
    fn kinds() {
        let kind = |name: &str| {
            let k = kind_of(name);
            format!("{}/{}", k.codec, k.source)
        };
        for (name, is) in [
            (
                "[Erai-raws] Show - 05 [1080p CR WEB-DL AVC AAC]",
                "H.264/CR",
            ),
            ("[ASW] Show - 05 [1080p HEVC x265 10Bit][AAC]", "HEVC/"),
            ("Show S01E05 1080p NF WEB-DL AAC2.0 H 264-VARYG", "H.264/NF"),
            ("Show.S01E05.1080p.AMZN.WEB-DL.DDP2.0.H.265-X", "HEVC/AMZN"),
            ("[Ironclad] Show - S02E05 [WEB.1080p.AV1]", "AV1/"),
            ("[A] Show [BD 1080p x264]", "H.264/BD"),
            ("[A] Show [BluRay 1080p] (Crunchyroll subs)", "/BD"),
            (
                "[ToonsHub] Show S01E05 1080p B-Global WEB-DL H.264",
                "H.264/BILI",
            ),
            ("[Doomdos] - Show - 05 [1080p IQ WEB-DL]", "/IQ"),
            ("[A] Show - 05 (1080p) [HIDIVE]", "/HIDIVE"),
            // Words in a title.
            ("[A] The IQ of cr nf - 05", "/IQ"),
            ("[A] Hulu dance - 05", "/"),
        ] {
            assert_eq!(kind(name), is, "{name}");
        }
    }

    #[test]
    fn a_label_says_what_differs() {
        let one = Some((5, 5));
        let list: Vec<TorrentPreview> = [
            "[Erai-raws] Show - 05 [1080p CR WEB-DL AVC AAC]",
            "[Erai-raws] Show - 05 [1080p CR WEBRip HEVC AAC]",
            "[Erai-raws] Show - 05 [720p CR WEB-DL AVC AAC]",
            "[ToonsHub] Show S01E05 1080p CR WEB-DL H.264",
            "[ToonsHub] Show S01E05 1080p NF WEB-DL H.264",
            "[SubsPlease] Show - 05 (1080p)",
            "[SubsPlease] Show - 05v2 (1080p)",
            "[Judas] Show - 05v2 [1080p][HEVC x265 10bit]",
            "[Mix] Show - 05 [1080p NF HEVC]",
            "[Mix] Show - 05v2 [1080p CR AVC]",
        ]
        .iter()
        .map(|n| release(n, one, 1))
        .collect();
        assert_eq!(
            labels(&list),
            [
                "H.264",
                "HEVC",
                "",
                "CR",
                "NF",
                "",
                "v2",
                "",
                "HEVC \u{b7} NF",
                "H.264 \u{b7} CR \u{b7} v2"
            ]
        );
    }

    #[test]
    fn the_list_starts_with_the_one_that_is_taken() {
        let one = Some((5, 5));
        let found = vec![
            release("[Big] Show - 05 [1080p]", one, 900),
            release("[SubsPlease] Show - 05 (720p)", one, 5),
            release("[SubsPlease] Show - 05 (1080p)", one, 3),
            release("[SubsPlease] Show - 06 (1080p)", Some((6, 6)), 3000),
            release("[Small] Show - 05 [1080p]", one, 90),
        ];
        let wishes = wishes(&["SubsPlease"], "", &[]);
        let list = best_first(found, Want::Episode(5), &wishes);
        let seeders: Vec<i64> = list.iter().map(|t| t.torrent.seeders).collect();
        assert_eq!(seeders, [3, 5, 900, 90]);
    }

    #[test]
    fn unsure_results_appear_below_sure_ones_while_wrong_episodes_stay_out() {
        let sure = release("[SubsPlease] Show - 05 (1080p)", Some((5, 5)), 10);
        let double = release("[SubsPlease] Show - 05-06 (1080p)", Some((5, 6)), 5);
        let mut unconfirmed = release("[Other] Show - 05 (1080p)", Some((5, 5)), 900);
        unconfirmed.torrent.confirmed = false;
        let unnumbered = release("[Group] Show Special (1080p)", None, 200);
        let wrong = release("[SubsPlease] Show - 06 (1080p)", Some((6, 6)), 9999);
        let mut batch = release("[Group] Show 01-12 (1080p)", Some((1, 12)), 8000);
        batch.torrent.is_batch = true;
        let mut unnumbered_batch = release("[Group] Show [Batch] (1080p)", None, 7000);
        unnumbered_batch.torrent.is_batch = true;
        let wider = release("[Group] Show 04-08 (1080p)", Some((4, 8)), 6000);

        let list = best_first(
            vec![
                unconfirmed,
                wrong,
                unnumbered,
                batch,
                unnumbered_batch,
                wider,
                double,
                sure,
            ],
            Want::Episode(5),
            &Wishes::default(),
        );
        let seeders: Vec<i64> = list.iter().map(|t| t.torrent.seeders).collect();
        // The sure ones (10, the double episode 5) come first despite fewer seeders. Nothing
        // that brings more than episode 5 is offered, nor episode 6.
        assert_eq!(seeders, [10, 5, 900, 200]);
    }

    #[test]
    fn a_whole_show_is_not_offered_in_parts() {
        let mut all = release("[Group] Show 01-10 [Batch]", Some((1, 10)), 40);
        all.torrent.is_batch = true;
        let mut unnumbered = release("[Group] Show [Batch]", None, 30);
        unnumbered.torrent.is_batch = true;
        unnumbered.torrent.confirmed = false;
        let one = release("[Group] Show - 03", Some((3, 3)), 9000);
        let half = release("[Group] Show 01-05", Some((1, 5)), 8000);

        let list = best_first(
            vec![one, unnumbered, half, all],
            Want::Show(10),
            &Wishes::default(),
        );
        let seeders: Vec<i64> = list.iter().map(|t| t.torrent.seeders).collect();
        assert_eq!(seeders, [40, 30]);
    }

    #[test]
    fn a_release_that_does_not_fit_is_left_to_the_user() {
        let found = [release(
            "[Erai-raws] Show - 05 [1080p][HEVC]",
            Some((5, 5)),
            9,
        )];
        let best = |w: Wishes| pick(&found, Want::Episode(5), &w);
        assert_eq!(best(wishes(&["SubsPlease"], "", &[])), Pick::Choose);
        assert_eq!(best(wishes(&[], "720p", &[])), Pick::Choose);
        assert_eq!(best(wishes(&[], "", &["x265"])), Pick::Choose);
        assert_eq!(
            pick(&[], Want::Episode(5), &Wishes::default()),
            Pick::NotOut
        );
        // Nobody has it any more; an unknown number of seeders is no reason to skip.
        let dead = [release("[A] Show - 05", Some((5, 5)), 0)];
        assert_eq!(
            pick(&dead, Want::Episode(5), &Wishes::default()),
            Pick::Choose
        );
        let unknown = [release("[A] Show - 05", Some((5, 5)), -1)];
        assert_eq!(
            pick(&unknown, Want::Episode(5), &Wishes::default()),
            Pick::Take(0)
        );
    }

    #[test]
    fn only_certain_episodes_count() {
        let any = Wishes::default();
        let mut unsure = release("[A] Show - 05", Some((5, 5)), 9);
        unsure.torrent.confirmed = false;
        // "Confirmed" for episode 12 too: it is the last one inside.
        let mut batch = release("[A] Show - 01-12 [Batch]", Some((1, 12)), 9);
        batch.torrent.is_batch = true;
        let found = [
            unsure,
            batch,
            release("[A] Show - 06", Some((6, 6)), 9),
            release("[A] Show", None, 9),
        ];
        assert_eq!(pick(&found, Want::Episode(5), &any), Pick::NotOut);
        assert_eq!(pick(&found, Want::Episode(12), &any), Pick::NotOut);
        // A double episode is both, and goes after the single one (#432).
        let mut double = release("[A] Show - 04-05", Some((4, 5)), 99);
        double.torrent.is_batch = true;
        let two = [double, release("[A] Show - 05", Some((5, 5)), 9)];
        assert_eq!(pick(&two, Want::Episode(4), &any), Pick::Take(0));
        assert_eq!(pick(&two, Want::Episode(5), &any), Pick::Take(1));
        assert_eq!(pick(&two[..1], Want::Episode(5), &any), Pick::Take(0));
        assert_eq!(pick(&two[..1], Want::Episode(6), &any), Pick::NotOut);
        // A show that came out at once: all of it, or nothing.
        assert_eq!(pick(&found, Want::Show(12), &any), Pick::Take(1));
        assert_eq!(pick(&found, Want::Show(13), &any), Pick::NotOut);
        // A film has no number, or 1.
        assert_eq!(pick(&found, Want::Movie, &any), Pick::Take(3));
        let numbered = [release("[A] Film - 01", Some((1, 1)), 9)];
        assert_eq!(pick(&numbered, Want::Movie, &any), Pick::Take(0));
        for name in [
            "[A] Film [HDCAM][1080p]",
            "Film.2026.CAM.x264",
            "[Camellia] Film",
        ] {
            let taken = pick(&[release(name, None, 9)], Want::Movie, &any);
            assert_eq!(taken == Pick::Take(0), name.contains("Camellia"), "{name}");
        }
    }

    #[test]
    fn a_shows_own_wishes_go_before_the_general_ones() {
        let general = wishes(&["SubsPlease"], "1080p", &["HEVC"]);
        assert_eq!(Wishes::default().or_general(&general), general);
        let own = wishes(&["Judas"], "", &[]).or_general(&general);
        assert_eq!(
            (own.groups[0].as_str(), own.quality.as_str()),
            ("Judas", "1080p")
        );
        let one = Some((5, 5));
        let hevc = release("[Judas] Show - 05 [1080p][HEVC]", one, 99);
        let plain = release("[Judas] Show - 05 [1080p]", one, 1);
        // Everything Judas has is HEVC: take it, but not when there is another one.
        assert_eq!(
            pick(std::slice::from_ref(&hevc), Want::Episode(5), &own),
            Pick::Take(0)
        );
        assert_eq!(pick(&[hevc, plain], Want::Episode(5), &own), Pick::Take(1));
    }

    #[test]
    fn words_stand_by_themselves() {
        assert!(has_word("[A] Show - 01 [WEB-DL SD]", "sd"));
        assert!(!has_word("[A] SDK Show - 01", "sd"));
        assert!(has_word("[A] Show - 01 (Dual Audio)", "dual audio"));
        assert!(has_word("[A] Show - 01 [x265]", "HEVC") && has_word("Show H.265 01", "hevc"));
        assert!(!has_word("anything", " "));
    }
}
