//! Hover preview of an anime card (SEAS-04, #110): the facts every card shows on hover, as
//! labelled rows. Pure; `now` and the date in Japan are passed in.

use crate::anime::Anime;
use crate::date::FuzzyDate;
use crate::enums::ListStatus;
use crate::format::{
    airing_status_name, format_date_range, format_duration_minutes, format_name,
    format_relative_time, list_status_name,
};
use crate::score::ScoreFormat;

/// The viewer's list entry, as far as the preview shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewEntry {
    pub status: ListStatus,
    pub progress: u32,
    /// 0-100; 0 = not scored.
    pub score: u8,
    pub score_format: ScoreFormat,
    /// The next episode to watch is in the library.
    pub next_on_disk: bool,
    /// A change to the entry waits in the sync queue.
    pub waiting: bool,
}

// `ListStatus` has no default; a fresh entry is planned (what "Add to list" creates).
impl Default for PreviewEntry {
    fn default() -> Self {
        Self {
            status: ListStatus::Planning,
            progress: 0,
            score: 0,
            score_format: ScoreFormat::default(),
            next_on_disk: false,
            waiting: false,
        }
    }
}

/// What a hover preview shows: a title, an alternative title and labelled rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    pub alt: Option<String>,
    pub rows: Vec<(&'static str, String)>,
}

/// Build the preview of `anime` shown as `title`; `now` is unix seconds (for the countdown),
/// `today_jst` the date in Japan (airing status).
///
/// Rows appear only when known, in this order: Format, Aired, Next, Score, Studio, Genres,
/// My list (always).
pub fn preview(
    anime: &Anime,
    title: &str,
    entry: Option<&PreviewEntry>,
    now: i64,
    // Kept for the API (and `summary`); the rows themselves don't need the airing status.
    _today_jst: &FuzzyDate,
) -> Preview {
    let a = anime;
    let mut rows: Vec<(&'static str, String)> = Vec::new();

    let mut format = Vec::new();
    if a.format.is_some() {
        format.push(format_name(a.format).to_owned());
    }
    if a.total_episodes().is_some() {
        format.push(episodes_label(a));
    }
    if let Some(d) = a.duration.filter(|d| *d > 0) {
        format.push(format_duration_minutes(d, ""));
    }
    if !format.is_empty() {
        let label = if a.format.is_some() || a.total_episodes().is_some() {
            "Format"
        } else {
            "Duration"
        };
        rows.push((label, format.join(" · ")));
    }

    if !a.start_date.is_empty() {
        rows.push(("Aired", format_date_range(&a.start_date, &a.end_date, "?")));
    }
    if let Some(next) = next_episode_countdown(a, now) {
        let label = if matches!(a.status, Some(crate::AiringStatus::NotYetReleased)) {
            "Airs"
        } else {
            "Next"
        };
        rows.push((label, next));
    }

    let mut score = Vec::new();
    let average = score_of(a);
    if average > 0 {
        score.push(format!("{average}%"));
    }
    if let Some(p) = a.popularity.filter(|p| *p > 0) {
        score.push(if p == 1 {
            "1 user".to_string()
        } else {
            format!("{} users", compact_count(p))
        });
    }
    if !score.is_empty() {
        let label = if average > 0 { "Score" } else { "Popularity" };
        rows.push((label, score.join(" · ")));
    }

    if !a.studios.is_empty() {
        let label = if a.studios.len() == 1 {
            "Studio"
        } else {
            "Studios"
        };
        rows.push((label, a.studios.join(", ")));
    }
    if !a.genres.is_empty() {
        let label = if a.genres.len() == 1 {
            "Genre"
        } else {
            "Genres"
        };
        rows.push((label, a.genres.join(", ")));
    }
    rows.push(("My list", my_list(a, entry)));

    let t = &a.titles;
    let alt = [&t.romaji, &t.english, &t.user_preferred, &t.native]
        .into_iter()
        .find(|s| !s.is_empty() && s.as_str() != title)
        .cloned();
    Preview {
        title: title.to_owned(),
        alt,
        rows,
    }
}

/// "Watching · 3/12 · ★ 8 · on disk", or "Not in list".
fn my_list(a: &Anime, entry: Option<&PreviewEntry>) -> String {
    let Some(e) = entry else {
        return "Not in list".to_owned();
    };
    let mut parts = vec![list_status_name(e.status).to_owned()];
    if !(e.progress == 0 && e.status == ListStatus::Planning) {
        let total = a.total_episodes().map_or("?".to_owned(), |t| t.to_string());
        parts.push(format!("{}/{total}", e.progress));
    }
    if e.score > 0 {
        let score = e.score_format.format(e.score);
        parts.push(match e.score_format {
            // Drawn as a face, which needs no star.
            ScoreFormat::Point3 => score,
            _ => format!("★ {score}"),
        });
    }
    if e.next_on_disk {
        parts.push("on disk".to_owned());
    }
    if e.waiting {
        parts.push("waiting to sync".to_owned());
    }
    parts.join(" · ")
}

/// "TV · 12 eps · Airing".
pub fn summary(a: &Anime, today_jst: &FuzzyDate) -> String {
    format!(
        "{} · {} · {}",
        format_name(a.format),
        episodes_label(a),
        airing_status_name(Some(a.airing_status(today_jst)))
    )
}

/// "12 eps", "1 ep" or "? eps".
pub fn episodes_label(a: &Anime) -> String {
    match a.total_episodes() {
        Some(1) => "1 ep".to_owned(),
        Some(n) => format!("{n} eps"),
        None => "? eps".to_owned(),
    }
}

/// "412k", "1.2M", or the number below a thousand.
pub fn compact_count(n: u32) -> String {
    match n {
        0..=999 => n.to_string(),
        // Rounds to the nearest thousand; 999 500 and up would read "1000k".
        1_000..=999_499 => format!("{}k", (n + 500) / 1_000),
        _ => format!("{:.1}M", f64::from(n) / 1_000_000.0),
    }
}

/// AniList average, mean as fallback, 0 when unknown.
pub fn score_of(a: &Anime) -> u8 {
    a.average_score
        .filter(|s| *s > 0)
        .or(a.mean_score)
        .unwrap_or(0)
}

/// "Ep 10 · in 2 days" while the next episode is ahead, else `None`.
pub fn next_episode_countdown(a: &Anime, now: i64) -> Option<String> {
    let next = a.next_airing.filter(|n| n.airing_at > now)?;
    Some(format!(
        "Ep {} · {}",
        next.episode,
        format_relative_time(next.airing_at, now, "")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anime::NextAiring;
    use crate::enums::MediaFormat;
    use crate::ids::AnimeId;

    const NOW: i64 = 1_704_067_200; // 1 Jan 2024 00:00 UTC
    const TODAY: FuzzyDate = FuzzyDate::new(2024, 1, 1);

    fn full() -> Anime {
        let mut a = Anime::new(AnimeId(1));
        a.titles.romaji = "Sousou no Frieren".into();
        a.titles.english = "Frieren: Beyond Journey's End".into();
        a.titles.native = "葬送のフリーレン".into();
        a.format = Some(MediaFormat::Tv);
        a.episodes = Some(28);
        a.duration = Some(24);
        a.start_date = FuzzyDate::new(2023, 9, 29);
        a.end_date = FuzzyDate::new(2024, 3, 22);
        a.next_airing = Some(NextAiring {
            episode: 18,
            airing_at: NOW + 2 * 86_400,
        });
        a.average_score = Some(91);
        a.mean_score = Some(90);
        a.popularity = Some(412_300);
        a.studios = vec!["Madhouse".into()];
        a.genres = vec!["Adventure".into(), "Drama".into()];
        a
    }

    fn row<'a>(p: &'a Preview, label: &str) -> Option<&'a str> {
        p.rows
            .iter()
            .find(|(l, _)| *l == label)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn full_preview_rows_in_order() {
        let a = full();
        let p = preview(&a, "Sousou no Frieren", None, NOW, &TODAY);
        assert_eq!(p.title, "Sousou no Frieren");
        assert_eq!(p.alt.as_deref(), Some("Frieren: Beyond Journey's End"));
        let labels: Vec<&str> = p.rows.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            [
                "Format", "Aired", "Next", "Score", "Studio", "Genres", "My list"
            ]
        );
        assert_eq!(row(&p, "Format"), Some("TV · 28 eps · 24 min"));
        assert_eq!(row(&p, "Aired"), Some("29 Sep 2023 to 22 Mar 2024"));
        assert_eq!(row(&p, "Next"), Some("Ep 18 · in 2 days"));
        assert_eq!(row(&p, "Score"), Some("91% · 412k users"));
        assert_eq!(row(&p, "Studio"), Some("Madhouse"));
        assert_eq!(row(&p, "Genres"), Some("Adventure, Drama"));
        assert_eq!(row(&p, "My list"), Some("Not in list"));
    }

    #[test]
    fn unknown_anime_has_only_my_list() {
        let a = Anime::new(AnimeId(2));
        let p = preview(&a, "Untitled", None, NOW, &TODAY);
        assert_eq!(p.rows, vec![("My list", "Not in list".to_owned())]);
        assert_eq!(p.alt, None);
        assert_eq!(p.title, "Untitled");
    }

    #[test]
    fn partial_rows() {
        let mut a = Anime::new(AnimeId(3));
        a.duration = Some(90);
        a.start_date = FuzzyDate::new(2024, 1, 5);
        a.mean_score = Some(70);
        let p = preview(&a, "x", None, NOW, &TODAY);
        assert_eq!(row(&p, "Duration"), Some("1 h 30 min"));
        assert_eq!(row(&p, "Aired"), Some("5 Jan 2024 to ?"));
        assert_eq!(row(&p, "Score"), Some("70%"));
        assert_eq!(row(&p, "Next"), None);

        a.mean_score = None;
        a.popularity = Some(950);
        a.format = Some(MediaFormat::Movie);
        a.episodes = Some(1);
        a.duration = None;
        a.end_date = a.start_date;
        let p = preview(&a, "x", None, NOW, &TODAY);
        assert_eq!(row(&p, "Format"), Some("Movie · 1 ep"));
        assert_eq!(row(&p, "Aired"), Some("5 Jan 2024"));
        assert_eq!(row(&p, "Popularity"), Some("950 users"));
        assert_eq!(row(&p, "Studio"), None);
        assert_eq!(row(&p, "Genres"), None);
    }

    #[test]
    fn next_only_while_ahead() {
        let mut a = full();
        assert_eq!(
            next_episode_countdown(&a, NOW).as_deref(),
            Some("Ep 18 · in 2 days")
        );
        a.next_airing = Some(NextAiring {
            episode: 18,
            airing_at: NOW,
        });
        assert_eq!(next_episode_countdown(&a, NOW), None);
        a.next_airing = None;
        assert_eq!(next_episode_countdown(&a, NOW), None);
        assert_eq!(row(&preview(&a, "t", None, NOW, &TODAY), "Next"), None);
    }

    #[test]
    fn my_list_row() {
        let a = full();
        let mut e = PreviewEntry {
            status: ListStatus::Current,
            progress: 3,
            score: 85,
            score_format: ScoreFormat::Point10Decimal,
            next_on_disk: true,
            waiting: true,
        };
        let my = |e: &PreviewEntry, a: &Anime| {
            row(&preview(a, "t", Some(e), NOW, &TODAY), "My list").map(str::to_owned)
        };
        assert_eq!(
            my(&e, &a).as_deref(),
            Some("Watching · 3/28 · ★ 8.5 · on disk · waiting to sync")
        );
        e.next_on_disk = false;
        e.waiting = false;
        e.score = 0;
        assert_eq!(my(&e, &a).as_deref(), Some("Watching · 3/28"));
        e.status = ListStatus::Planning;
        e.progress = 0;
        assert_eq!(my(&e, &a).as_deref(), Some("Planning"));
        e.status = ListStatus::Dropped;
        let unknown = Anime::new(AnimeId(4));
        assert_eq!(my(&e, &unknown).as_deref(), Some("Dropped · 0/?"));
        e.score = 70;
        e.score_format = ScoreFormat::Point100;
        e.waiting = true;
        assert_eq!(
            my(&e, &unknown).as_deref(),
            Some("Dropped · 0/? · ★ 70 · waiting to sync")
        );
        e.score_format = ScoreFormat::Point3;
        assert_eq!(
            my(&e, &unknown).as_deref(),
            Some("Dropped · 0/? · :) · waiting to sync")
        );
        assert_eq!(PreviewEntry::default().status, ListStatus::Planning);
    }

    #[test]
    fn alt_title_differs_from_shown() {
        let mut a = full();
        let p = preview(&a, "Frieren: Beyond Journey's End", None, NOW, &TODAY);
        assert_eq!(p.alt.as_deref(), Some("Sousou no Frieren"));
        a.titles.romaji.clear();
        a.titles.english = "Shown".into();
        let p = preview(&a, "Shown", None, NOW, &TODAY);
        assert_eq!(p.alt.as_deref(), Some("葬送のフリーレン"));
        // Case-sensitive like the original.
        let p = preview(&a, "shown", None, NOW, &TODAY);
        assert_eq!(p.alt.as_deref(), Some("Shown"));
    }

    #[test]
    fn labels_and_scores() {
        let mut a = Anime::new(AnimeId(1));
        assert_eq!(episodes_label(&a), "? eps");
        a.episodes = Some(1);
        assert_eq!(episodes_label(&a), "1 ep");
        a.episodes = Some(28);
        assert_eq!(episodes_label(&a), "28 eps");

        assert_eq!(compact_count(950), "950");
        assert_eq!(compact_count(412_300), "412k");
        assert_eq!(compact_count(999_700), "1.0M");
        assert_eq!(compact_count(1_250_000), "1.2M");

        assert_eq!(score_of(&a), 0);
        a.mean_score = Some(72);
        assert_eq!(score_of(&a), 72);
        a.average_score = Some(75);
        assert_eq!(score_of(&a), 75);

        a.format = Some(MediaFormat::Tv);
        a.start_date = FuzzyDate::new(2023, 10, 1);
        a.end_date = FuzzyDate::new(2023, 12, 20);
        assert_eq!(summary(&a, &TODAY), "TV · 28 eps · Finished");
        assert_eq!(
            summary(&Anime::new(AnimeId(5)), &TODAY),
            "Unknown · ? eps · Not yet aired"
        );
    }
}
