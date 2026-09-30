//! DEMO DATA ONLY. Fake, hard-coded content so the M0 shell and placeholder
//! pages look real. Nothing here touches the store or AniList; M3 replaces every
//! caller of this module with real data and deletes it.

use crate::nav::ListStatus;

/// One fake list entry.
pub struct Entry {
    pub title: &'static str,
    pub format: &'static str,
    pub progress: u32,
    pub total: u32,
    pub score: Option<u32>,
    pub status: ListStatus,
}

const fn entry(
    title: &'static str,
    format: &'static str,
    progress: u32,
    total: u32,
    score: Option<u32>,
    status: ListStatus,
) -> Entry {
    Entry {
        title,
        format,
        progress,
        total,
        score,
        status,
    }
}

pub const ENTRIES: [Entry; 12] = [
    entry(
        "Frieren: Beyond Journey's End",
        "TV",
        18,
        28,
        Some(10),
        ListStatus::Watching,
    ),
    entry("Dandadan", "TV", 9, 12, Some(9), ListStatus::Watching),
    entry(
        "Bocchi the Rock!",
        "TV",
        12,
        12,
        Some(9),
        ListStatus::Completed,
    ),
    entry(
        "Cyberpunk: Edgerunners",
        "ONA",
        10,
        10,
        Some(9),
        ListStatus::Completed,
    ),
    entry(
        "Mob Psycho 100 III",
        "TV",
        12,
        12,
        Some(8),
        ListStatus::Completed,
    ),
    entry(
        "Vinland Saga Season 2",
        "TV",
        7,
        24,
        None,
        ListStatus::Paused,
    ),
    entry("Kaiju No. 8", "TV", 4, 12, None, ListStatus::Dropped),
    entry(
        "Apothecary Diaries",
        "TV",
        0,
        24,
        None,
        ListStatus::Planning,
    ),
    entry(
        "Sousou no Frieren OVA",
        "OVA",
        0,
        1,
        None,
        ListStatus::Planning,
    ),
    entry("Look Back", "Movie", 1, 1, Some(9), ListStatus::Completed),
    entry(
        "Spy x Family Season 2",
        "TV",
        5,
        12,
        Some(8),
        ListStatus::Watching,
    ),
    entry("Oshi no Ko", "TV", 11, 11, Some(8), ListStatus::Completed),
];

/// Entries for one list status.
pub fn entries(status: ListStatus) -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(move |e| e.status == status)
}

/// Sidebar count badges, indexed by [`ListStatus::index`]. Larger than the
/// sample rows so the badges look like a real list.
pub fn list_counts() -> [usize; 5] {
    [7, 118, 4, 9, 23]
}

/// Pending AniList updates shown on the History badge.
pub fn queue_len() -> usize {
    2
}
