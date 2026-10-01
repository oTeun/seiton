//! Episode and anime choices for the play commands (LIBR-06): last episode, random episode
//! without spoilers, random anime, and starting a rewatch. Pure; randomness comes from a
//! seeded [`Rng`].

use seiton_core::{AnimeId, ListEntry, ListStatus};

/// SplitMix64: tiny, seedable, good enough for "pick something at random".
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn seeded(seed: u64) -> Self {
        Rng(seed)
    }

    /// Seeded from the clock.
    pub fn from_time() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        Rng(nanos ^ 0x5DEE_CE66_D1CE_4E5B)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform index below `n` (`n > 0`).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        (!items.is_empty()).then(|| &items[self.below(items.len())])
    }
}

/// Taiga "Play last episode": the last watched episode, if it is in the library.
pub fn last_episode(entry: Option<&ListEntry>, available: &[u32]) -> Option<u32> {
    let n = entry?.progress;
    (n > 0 && available.contains(&n)).then_some(n)
}

/// Episodes a random pick may choose without spoilers: up to the next one (watched + 1),
/// any episode once the anime is completed.
pub fn spoiler_free(entry: Option<&ListEntry>, available: &[u32]) -> Vec<u32> {
    let completed = entry.is_some_and(|e| e.status == ListStatus::Completed);
    let limit = entry.map_or(0, |e| e.progress) + 1;
    available
        .iter()
        .copied()
        .filter(|&n| completed || n <= limit)
        .collect()
}

/// "Play random episode" (LIBR-06).
pub fn random_episode(entry: Option<&ListEntry>, available: &[u32], rng: &mut Rng) -> Option<u32> {
    rng.choose(&spoiler_free(entry, available)).copied()
}

/// An anime "Play random anime" may pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RandomCandidate {
    pub id: AnimeId,
    pub status: ListStatus,
    /// Its next episode is in the library.
    pub next_available: bool,
}

/// "Play random anime" (LIBR-06, Ctrl+R): a list anime that is not completed or dropped and
/// whose next episode is available.
pub fn random_anime(candidates: &[RandomCandidate], rng: &mut Rng) -> Option<AnimeId> {
    let eligible: Vec<AnimeId> = candidates
        .iter()
        .filter(|c| {
            c.next_available && !matches!(c.status, ListStatus::Completed | ListStatus::Dropped)
        })
        .map(|c| c.id)
        .collect();
    rng.choose(&eligible).copied()
}

/// "Start new rewatch": a completed entry becomes Repeating at episode 0 (`None` when the
/// entry is not completed).
pub fn start_rewatch(entry: &ListEntry) -> Option<ListEntry> {
    (entry.status == ListStatus::Completed).then(|| {
        let mut e = entry.clone();
        e.status = ListStatus::Repeating;
        e.progress = 0;
        e
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(progress: u32, status: ListStatus) -> ListEntry {
        let mut e = ListEntry::new(AnimeId(1));
        e.progress = progress;
        e.status = status;
        e
    }

    #[test]
    fn rng_is_deterministic_and_bounded() {
        let mut a = Rng::seeded(7);
        let mut b = Rng::seeded(7);
        for _ in 0..100 {
            let x = a.below(5);
            assert_eq!(x, b.below(5));
            assert!(x < 5);
        }
        assert!(Rng::seeded(1).choose::<u32>(&[]).is_none());
    }

    #[test]
    fn last_and_random_episode() {
        let avail = [1, 2, 3, 4, 5, 6];
        let w = entry(3, ListStatus::Current);
        assert_eq!(last_episode(Some(&w), &avail), Some(3));
        assert_eq!(
            last_episode(Some(&entry(0, ListStatus::Current)), &avail),
            None
        );
        assert_eq!(
            last_episode(Some(&entry(9, ListStatus::Current)), &avail),
            None
        );
        assert_eq!(spoiler_free(Some(&w), &avail), [1, 2, 3, 4]);
        assert_eq!(spoiler_free(None, &avail), [1]);
        assert_eq!(
            spoiler_free(Some(&entry(6, ListStatus::Completed)), &avail),
            avail
        );
        let mut rng = Rng::seeded(42);
        for _ in 0..50 {
            assert!(random_episode(Some(&w), &avail, &mut rng).unwrap() <= 4);
        }
        assert_eq!(random_episode(Some(&w), &[9], &mut rng), None);
    }

    #[test]
    fn random_anime_filters() {
        let c = |id, status, next_available| RandomCandidate {
            id: AnimeId(id),
            status,
            next_available,
        };
        let cands = [
            c(1, ListStatus::Completed, true),
            c(2, ListStatus::Dropped, true),
            c(3, ListStatus::Current, false),
            c(4, ListStatus::Current, true),
        ];
        let mut rng = Rng::seeded(3);
        for _ in 0..20 {
            assert_eq!(random_anime(&cands, &mut rng), Some(AnimeId(4)));
        }
        assert_eq!(random_anime(&cands[..3], &mut rng), None);
    }

    #[test]
    fn rewatch() {
        let done = entry(12, ListStatus::Completed);
        let r = start_rewatch(&done).unwrap();
        assert_eq!((r.status, r.progress), (ListStatus::Repeating, 0));
        assert!(start_rewatch(&entry(3, ListStatus::Current)).is_none());
    }
}
