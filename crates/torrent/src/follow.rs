//! Which episodes download by themselves, and when (#438): the ones on the Schedule, at their
//! air time plus the show's own offset. Pure; the service searches and downloads.

use crate::model::{AnimeLookup, AnimeView, MediaId};
use crate::pick::{Want, Wishes};
use seiton_store::AiringRow;
use std::collections::{BTreeMap, HashMap};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// How long an episode is looked for.
pub const GIVE_UP_SECS: i64 = 7 * DAY;
/// How long a film is: it airs in the cinema, and comes out for home months later.
pub const FILM_GIVE_UP_SECS: i64 = 365 * DAY;
/// The last of a film's searches is 2^13 - 1 hours (341 days) after the first.
const FILM_DOUBLINGS: u32 = 13;
/// Until then a missing release is normal; after it, one that does not fit asks for the user.
const PATIENCE_SECS: i64 = 6 * HOUR;
/// The offset slider's ends.
pub const MAX_OFFSET_HOURS: i32 = 128;

/// What one show has of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Show {
    /// On the Schedule with automatic downloads on since then; `None` = not now.
    pub since: Option<i64>,
    /// Empty fields: like every other show.
    pub wishes: Wishes,
    pub downloads: bool,
    pub offset_hours: i32,
}

impl Default for Show {
    fn default() -> Self {
        Show {
            since: None,
            wishes: Wishes::default(),
            downloads: true,
            offset_hours: 0,
        }
    }
}

impl Show {
    fn offset(&self) -> i64 {
        i64::from(self.offset_hours.clamp(-MAX_OFFSET_HOURS, MAX_OFFSET_HOURS)) * HOUR
    }
}

/// How far the search for an episode is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EpisodeState {
    /// Not out yet.
    Searching,
    /// Out, but nothing fits the wishes. Still searched for: the wanted group may be slower.
    Choose,
    /// It went to the queue once; never by itself again, whatever the user did with it.
    Taken,
}

impl EpisodeState {
    pub fn as_str(self) -> &'static str {
        match self {
            EpisodeState::Searching => "searching",
            EpisodeState::Choose => "choose",
            EpisodeState::Taken => "taken",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "choose" => EpisodeState::Choose,
            "taken" => EpisodeState::Taken,
            _ => EpisodeState::Searching,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tracked {
    pub state: EpisodeState,
    /// Not searched for before.
    pub next_at: i64,
}

/// An episode (or a whole show, or a film) to search for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub id: MediaId,
    pub want: Want,
    /// What it is tracked by: its first episode.
    pub episode: u32,
    /// When its search starts: the air time plus the offset.
    pub start: i64,
    pub aired_at: i64,
    /// When to search next.
    pub at: i64,
}

impl Wanted {
    /// When to look again after a search at `now` that did not end in a download: often while
    /// releases usually appear, then less and less. `None` = give up.
    pub fn again(&self, now: i64) -> Option<i64> {
        if self.want == Want::Movie {
            // Waits of 1, 2, 4, ... hours, counted from the start: what was missed is not
            // made up for.
            return (0..=FILM_DOUBLINGS)
                .map(|k| self.start + ((1 << k) - 1) * HOUR)
                .find(|at| *at > now)
                .map(|at| at.max(now + 60));
        }
        let past = now - self.start.max(self.aired_at);
        let wait = match past {
            // Before the air time an early release is rare.
            ..0 => HOUR.min(-past),
            0..PATIENCE_SECS => HOUR / 4,
            PATIENCE_SECS..DAY => HOUR,
            DAY..GIVE_UP_SECS => 6 * HOUR,
            _ => return None,
        };
        Some(now + wait.max(60))
    }
}

/// Whether an episode in this state waits for the user to pick a release. A film asks no longer
/// than an episode does.
pub fn needs_choice(state: EpisodeState, start: i64, aired_at: i64, now: i64) -> bool {
    let past = now - start.max(aired_at);
    state == EpisodeState::Choose && (PATIENCE_SECS..GIVE_UP_SECS).contains(&past)
}

/// What a click on `episode` looks for.
pub fn want_of(anime: &AnimeView, episode: u32) -> Want {
    if anime.is_movie_or_single_episode() {
        Want::Movie
    } else {
        Want::Episode(episode)
    }
}

/// The last episode when `episodes`, which air at one moment, are the entire show.
pub fn whole_show(episodes: &[u32], count: Option<u32>) -> Option<u32> {
    let last = count.filter(|c| *c > 1)?;
    (1..=last).all(|e| episodes.contains(&e)).then_some(last)
}

/// Everything to search for, the soonest first. `rows` are the air times, `shows` what is known
/// per show, `covered` the episode ranges a download has.
pub fn wanted(
    rows: &[AiringRow],
    shows: &HashMap<MediaId, Show>,
    lookup: &dyn AnimeLookup,
    tracked: &HashMap<(MediaId, u32), Tracked>,
    covered: &[(MediaId, u32, u32)],
    now: i64,
) -> Vec<Wanted> {
    let mut at_once: BTreeMap<(MediaId, i64), Vec<u32>> = BTreeMap::new();
    for r in rows {
        let episodes = at_once.entry((r.anime_id, r.airing_at)).or_default();
        episodes.push(r.episode.max(1));
    }
    let mut out = Vec::new();
    for ((id, aired_at), episodes) in at_once {
        let (Some(show), Some(anime)) = (shows.get(&id), lookup.anime(id)) else {
            continue;
        };
        if !show.downloads || show.since.is_none_or(|since| aired_at < since) {
            continue;
        }
        let start = aired_at + show.offset();
        let wants = match whole_show(&episodes, anime.episode_count) {
            Some(last) => vec![(Want::Show(last), 1, last)],
            None => episodes
                .iter()
                .map(|&e| (want_of(anime, e), e, e))
                .collect(),
        };
        for (want, first, last) in wants {
            let track = tracked.get(&(id, first));
            let given_up = match want {
                Want::Movie => now - start >= FILM_GIVE_UP_SECS,
                _ => now - start.max(aired_at) >= GIVE_UP_SECS,
            };
            if given_up
                || track.is_some_and(|t| t.state == EpisodeState::Taken)
                || anime.last_watched >= last
                || (first..=last).all(|e| lookup.is_episode_available(id, e))
                || covered
                    .iter()
                    .any(|(m, lo, hi)| *m == id && *lo <= first && *hi >= last)
            {
                continue;
            }
            out.push(Wanted {
                id,
                want,
                episode: first,
                start,
                aired_at,
                at: track.map_or(start, |t| t.next_at.max(start)),
            });
        }
    }
    out.sort_by_key(|w| (w.at, w.id, w.episode));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SnapshotLookup;
    use seiton_core::MediaFormat;

    const A: MediaId = MediaId(1);
    /// The air time.
    const T: i64 = 1_000_000;

    fn lookup(count: u32, watched: u32) -> SnapshotLookup {
        let mut l = SnapshotLookup::default();
        l.insert(AnimeView {
            id: A,
            episode_count: Some(count),
            last_watched: watched,
            ..Default::default()
        });
        l
    }

    fn row(episode: u32, airing_at: i64) -> AiringRow {
        AiringRow {
            anime_id: A,
            episode,
            airing_at,
        }
    }

    fn shows(f: impl FnOnce(&mut Show)) -> HashMap<MediaId, Show> {
        let mut s = Show {
            since: Some(T - DAY),
            ..Default::default()
        };
        f(&mut s);
        HashMap::from([(A, s)])
    }

    #[test]
    fn an_episode_is_due_at_its_air_time_plus_the_offset() {
        let at = |s: &HashMap<MediaId, Show>| -> Vec<(u32, i64)> {
            wanted(&[row(5, T)], s, &lookup(12, 4), &HashMap::new(), &[], T)
                .iter()
                .map(|w| (w.episode, w.at))
                .collect()
        };
        assert_eq!(at(&shows(|_| {})), [(5, T)]);
        assert_eq!(at(&shows(|s| s.offset_hours = 4)), [(5, T + 4 * HOUR)]);
        assert_eq!(at(&shows(|s| s.offset_hours = -4)), [(5, T - 4 * HOUR)]);
        // Off, not followed, or aired before the show came on the Schedule.
        assert_eq!(at(&shows(|s| s.downloads = false)), []);
        assert_eq!(at(&shows(|s| s.since = None)), []);
        assert_eq!(at(&shows(|s| s.since = Some(T + 1))), []);
        assert_eq!(at(&HashMap::new()), []);
    }

    #[test]
    fn what_the_user_has_is_left_alone() {
        let s = shows(|_| {});
        let run = |l: &SnapshotLookup, state: Option<EpisodeState>, covered: &[_]| {
            let tracked = state
                .map(|state| {
                    (
                        (A, 5),
                        Tracked {
                            state,
                            next_at: T + 900,
                        },
                    )
                })
                .into_iter()
                .collect();
            wanted(&[row(5, T)], &s, l, &tracked, covered, T)
        };
        let unwatched = lookup(12, 4);
        assert_eq!(run(&unwatched, None, &[(A, 4, 4)]).len(), 1);
        assert_eq!(run(&unwatched, None, &[(A, 1, 12)]), []);
        assert_eq!(run(&lookup(12, 5), None, &[]), []);
        let mut here = lookup(12, 4);
        here.available.insert(A, [5].into());
        assert_eq!(run(&here, None, &[]), []);
        // Taken once is taken for good; a release that does not fit is looked for again.
        assert_eq!(run(&unwatched, Some(EpisodeState::Taken), &[]), []);
        for state in [EpisodeState::Searching, EpisodeState::Choose] {
            assert_eq!(run(&unwatched, Some(state), &[])[0].at, T + 900);
        }
    }

    #[test]
    fn a_show_that_comes_out_at_once_is_one_search() {
        let s = shows(|_| {});
        let run = |rows: &[AiringRow], count| {
            wanted(rows, &s, &lookup(count, 0), &HashMap::new(), &[], T)
                .iter()
                .map(|w| w.want)
                .collect::<Vec<_>>()
        };
        let three = [row(1, T), row(2, T), row(3, T)];
        assert_eq!(run(&three, 3), [Want::Show(3)]);
        // A double premiere is two episodes.
        assert_eq!(run(&three[..2], 3), [Want::Episode(1), Want::Episode(2)]);
        assert_eq!(run(&three[..1], 1), [Want::Movie]);
        let mut film = lookup(0, 0);
        film.anime.get_mut(&A).unwrap().format = Some(MediaFormat::Movie);
        film.anime.get_mut(&A).unwrap().episode_count = None;
        let w = wanted(&three[..1], &s, &film, &HashMap::new(), &[], T);
        assert_eq!(w[0].want, Want::Movie);
    }

    #[test]
    fn searches_slow_down_and_end() {
        let w = |offset: i64| Wanted {
            id: A,
            want: Want::Episode(1),
            episode: 1,
            start: T + offset,
            aired_at: T,
            at: T,
        };
        let wait = |w: &Wanted, now| w.again(now).map(|at| at - now);
        let plain = w(0);
        assert_eq!(wait(&plain, T), Some(900));
        assert_eq!(wait(&plain, T + 7 * HOUR), Some(HOUR));
        assert_eq!(wait(&plain, T + 2 * DAY), Some(6 * HOUR));
        assert_eq!(wait(&plain, T + GIVE_UP_SECS), None);
        // Early: once an hour, and at the air time itself.
        let early = w(-DAY);
        assert_eq!(wait(&early, T - DAY), Some(HOUR));
        assert_eq!(wait(&early, T - 600), Some(600));
        assert_eq!(wait(&w(DAY), T + DAY), Some(900));
        let old = [row(1, T)];
        let s = shows(|_| {});
        let run = |now| wanted(&old, &s, &lookup(12, 0), &HashMap::new(), &[], now);
        assert_eq!(run(T + GIVE_UP_SECS - 1).len(), 1);
        assert_eq!(run(T + GIVE_UP_SECS), []);
        assert!(!needs_choice(EpisodeState::Choose, T, T, T + HOUR));
        assert!(needs_choice(EpisodeState::Choose, T, T, T + 6 * HOUR));
        assert!(!needs_choice(EpisodeState::Searching, T, T, T + DAY));
    }

    #[test]
    fn a_film_is_looked_for_for_a_year_ever_less_often() {
        let search = |now| {
            // Before the air time, as with a negative offset: nothing extra.
            let s = shows(|s| s.offset_hours = -4);
            wanted(&[row(1, T)], &s, &lookup(1, 0), &HashMap::new(), &[], now)
        };
        let start = T - 4 * HOUR;
        let film = search(start)[0];
        assert_eq!((film.want, film.at), (Want::Movie, start));
        let mut at = vec![start];
        while let Some(next) = film.again(at[at.len() - 1]) {
            at.push(next);
        }
        let hours: Vec<i64> = at.iter().map(|at| (at - start) / HOUR).collect();
        assert_eq!(
            hours,
            [
                0, 1, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191
            ]
        );
        // Closed for a month: one search, then the next point ahead.
        assert_eq!(film.again(start + 720 * HOUR), Some(start + 1023 * HOUR));
        assert_eq!(
            film.again(start + 7 * HOUR - 1),
            Some(start + 7 * HOUR + 59)
        );
        // The last search is still due when it is late.
        assert_eq!(search(start + 8200 * HOUR).len(), 1);
        assert_eq!(search(start + FILM_GIVE_UP_SECS), []);
        // It asks for a choice in the first week only.
        let choose = |now| needs_choice(EpisodeState::Choose, T, T, now);
        assert!(choose(T + GIVE_UP_SECS - 1) && !choose(T + GIVE_UP_SECS));
    }
}
