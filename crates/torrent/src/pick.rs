//! Which release of an episode Seiton takes (#438): the one answer for automatic downloads and
//! for a click on an episode. Pure: the service searches and downloads.

use crate::model::ParsedRelease;
use crate::search::{TorrentPreview, is_episode};
use crate::util::resolution_height;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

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
    /// "1080p"; empty = the highest there is.
    pub quality: String,
    /// Words a release must not have in its name.
    pub never: Vec<String>,
    /// Words it must have.
    pub require: Vec<String>,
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

    /// Whether `t` fits, and how well: the greatest is the best.
    fn rank(&self, t: &TorrentPreview) -> Option<Rank> {
        let single = t.range.is_none_or(|(first, last)| first == last);
        let t = &t.torrent;
        let parsed = ParsedRelease::parse(&t.name);
        let group = if self.groups.is_empty() {
            0
        } else {
            let own = if t.release_group.is_empty() {
                &parsed.release_group
            } else {
                &t.release_group
            };
            self.groups
                .iter()
                .position(|g| g.trim().eq_ignore_ascii_case(own.trim()))?
        };
        let height = resolution_height(if t.resolution.is_empty() {
            &parsed.video_resolution
        } else {
            &t.resolution
        });
        let wanted = resolution_height(&self.quality);
        if (wanted > 0 && height != wanted)
            || self.never.iter().any(|w| has_word(&t.name, w))
            || !self.require.iter().all(|w| has_word(&t.name, w))
            || t.seeders == 0
        {
            return None;
        }
        Some(Rank {
            group: Reverse(group),
            clean: !self.avoid.iter().any(|w| has_word(&t.name, w)),
            height,
            version: parsed.release_version,
            single,
            seeders: t.seeders,
        })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    group: Reverse<usize>,
    clean: bool,
    height: u32,
    version: u32,
    /// Not a double episode.
    single: bool,
    seeders: i64,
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
    let has = |word: &str| {
        !word.is_empty()
            && name.match_indices(word).any(|(at, _)| {
                let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
                edge(name[..at].chars().next_back()) && edge(name[at + word.len()..].chars().next())
            })
    };
    if HEVC.contains(&word.as_str()) {
        HEVC.iter().any(|w| has(w))
    } else {
        has(&word)
    }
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
    let best = found
        .iter()
        .enumerate()
        .filter(|(_, t)| want.is(t))
        .inspect(|_| out = true)
        .filter_map(|(ix, t)| Some((wishes.rank(t)?, Reverse(ix))))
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
    found.sort_by_cached_key(|t| Reverse((want.is(t), wishes.rank(t), t.torrent.seeders)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::ProviderTorrent;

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
        assert_eq!(best(wishes(&[], "", &[])), Pick::Take(4));
        assert_eq!(best(wishes(&[], "1080p", &["Erai-raws"])), Pick::Take(3));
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
