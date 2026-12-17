//! Cached anime metadata and per-anime user settings.

use crate::cache::CacheTtls;
use crate::db::{Store, opt};
use crate::error::Result;
use rusqlite::{Connection, params};
use seiton_core::{Anime, AnimeId, AnimeUserSettings};
use serde::Serialize;
use std::collections::HashMap;

fn enum_str<T: Serialize>(v: &Option<T>) -> Option<String> {
    v.as_ref()
        .and_then(|v| serde_json::to_value(v).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
}

fn parse(data: String, fetched_at: i64) -> Result<Anime> {
    let mut a: Anime = serde_json::from_str(&data)?;
    a.fetched_at = fetched_at;
    Ok(a)
}

fn get_one(conn: &Connection, id: AnimeId) -> Result<Option<Anime>> {
    let row = opt(conn.query_row(
        "SELECT data, fetched_at FROM anime WHERE id = ?1",
        [id.0],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    ))?;
    row.map(|(d, f)| parse(d, f)).transpose()
}

impl Store {
    /// Insert/replace metadata, stamping `fetched_at = now`.
    pub fn upsert_anime(&self, anime: &Anime, now: i64) -> Result<()> {
        self.upsert_animes(std::slice::from_ref(anime), now)
    }

    pub fn upsert_animes(&self, animes: &[Anime], now: i64) -> Result<()> {
        self.write_animes(animes, now, "INSERT OR REPLACE")
    }

    /// Store partial media (the card-sized block of the "show all" airing query, AIR-02) only
    /// for ids that are not cached yet; cached rows keep their full data and `fetched_at`
    /// (#242). New rows get `fetched_at = 0` ("never fetched"), so they read as stale until a
    /// full fetch fills in the synopsis, tags, relations and the rest.
    pub fn insert_missing_animes(&self, animes: &[Anime]) -> Result<()> {
        self.write_animes(animes, 0, "INSERT OR IGNORE")
    }

    fn write_animes(&self, animes: &[Anime], fetched_at: i64, insert: &str) -> Result<()> {
        let sql = format!(
            "{insert} INTO anime(id, title_romaji, title_english, title_native,
                format, status, episodes, season, season_year, start_year, mean_score,
                popularity, is_adult, data, fetched_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)"
        );
        self.write_metadata(|tx| {
            let mut st = tx.prepare_cached(&sql)?;
            for a in animes {
                let mut a = a.clone();
                a.fetched_at = fetched_at;
                st.execute(params![
                    a.id.0,
                    a.titles.romaji,
                    a.titles.english,
                    a.titles.native,
                    enum_str(&a.format),
                    enum_str(&a.status),
                    a.episodes,
                    enum_str(&a.season),
                    a.season_year,
                    (a.start_date.year != 0).then_some(a.start_date.year),
                    a.mean_score,
                    a.popularity,
                    a.is_adult,
                    serde_json::to_string(&a)?,
                    fetched_at,
                ])?;
            }
            Ok(())
        })
    }

    pub fn get_anime(&self, id: AnimeId) -> Result<Option<Anime>> {
        self.read(|c| get_one(c, id))
    }

    /// Cached anime for `ids` in the order requested; missing and repeated ids are skipped.
    pub fn get_animes(&self, ids: &[AnimeId]) -> Result<Vec<Anime>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // One JSON array, not a variable per id: SQLite limits how many a query can have.
        let list = serde_json::to_string(&ids.iter().map(|id| id.0).collect::<Vec<_>>())?;
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT id, data, fetched_at FROM anime
                 WHERE id IN (SELECT value FROM json_each(?1))",
            )?;
            let mut rows = st.query([list])?;
            let mut found = HashMap::with_capacity(ids.len());
            while let Some(r) = rows.next()? {
                let anime = parse(r.get(1)?, r.get(2)?)?;
                found.insert(r.get::<_, u32>(0)?, anime);
            }
            Ok(ids.iter().filter_map(|id| found.remove(&id.0)).collect())
        })
    }

    pub fn all_anime(&self) -> Result<Vec<Anime>> {
        self.read(|c| {
            let mut st = c.prepare("SELECT data, fetched_at FROM anime ORDER BY id")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (d, f) = row?;
                out.push(parse(d, f)?);
            }
            Ok(out)
        })
    }

    /// Cached anime that started, or have their AniList season, in one of `years` (the
    /// Seasons page adds these to a season's results, SEAS-05).
    pub fn anime_in_years(&self, years: &[u16]) -> Result<Vec<Anime>> {
        if years.is_empty() {
            return Ok(Vec::new());
        }
        let list = years
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT data, fetched_at FROM anime
             WHERE start_year IN ({list}) OR season_year IN ({list}) ORDER BY id"
        );
        self.read(|c| {
            let mut st = c.prepare(&sql)?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (d, f) = row?;
                out.push(parse(d, f)?);
            }
            Ok(out)
        })
    }

    /// Ids whose metadata is past its TTL (DATA-10: airing 1 h, finished 7 d). Callers must
    /// not refetch while offline.
    pub fn stale_anime_ids(&self, now: i64, ttls: &CacheTtls) -> Result<Vec<AnimeId>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT id FROM anime WHERE fetched_at <= ?1 - CASE
                     WHEN status IN ('FINISHED','CANCELLED') THEN ?2 ELSE ?3 END
                 ORDER BY fetched_at, id",
            )?;
            let rows = st.query_map(
                params![now, ttls.metadata_finished_secs, ttls.metadata_airing_secs],
                |r| Ok(AnimeId(r.get(0)?)),
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    // ---- per-anime user settings --------------------------------------------------------

    pub fn get_anime_user(&self, id: AnimeId) -> Result<Option<AnimeUserSettings>> {
        self.read(|c| {
            let row = opt(c.query_row(
                "SELECT display_title, synonyms, folder FROM anime_user WHERE anime_id = ?1",
                [id.0],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            ))?;
            row.map(|(display_title, syn, folder)| {
                Ok(AnimeUserSettings {
                    display_title,
                    synonyms: serde_json::from_str(&syn)?,
                    folder,
                })
            })
            .transpose()
        })
    }

    /// Save settings; an all-default value removes the row.
    pub fn set_anime_user(&self, id: AnimeId, s: &AnimeUserSettings) -> Result<()> {
        self.write(|tx| {
            if *s == AnimeUserSettings::default() {
                tx.execute("DELETE FROM anime_user WHERE anime_id = ?1", [id.0])?;
            } else {
                tx.execute(
                    "INSERT OR REPLACE INTO anime_user(anime_id, display_title, synonyms, folder)
                     VALUES (?1,?2,?3,?4)",
                    params![
                        id.0,
                        s.display_title,
                        serde_json::to_string(&s.synonyms)?,
                        s.folder
                    ],
                )?;
            }
            Ok(())
        })
    }

    pub fn all_anime_user(&self) -> Result<Vec<(AnimeId, AnimeUserSettings)>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT anime_id, display_title, synonyms, folder FROM anime_user ORDER BY anime_id",
            )?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (id, display_title, syn, folder) = row?;
                out.push((
                    AnimeId(id),
                    AnimeUserSettings {
                        display_title,
                        synonyms: serde_json::from_str(&syn)?,
                        folder,
                    },
                ));
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod year_tests {
    use crate::Store;
    use seiton_core::{Anime, AnimeId, FuzzyDate, SeasonName};

    #[test]
    fn anime_in_years_matches_start_or_season_year() {
        let s = Store::open_in_memory().unwrap();
        let mut a = Anime::new(AnimeId(1));
        a.start_date = FuzzyDate::new(2023, 12, 1);
        let mut b = Anime::new(AnimeId(2));
        b.season = Some(SeasonName::Winter);
        b.season_year = Some(2024);
        let mut c = Anime::new(AnimeId(3));
        c.start_date = FuzzyDate::new(2020, 4, 1);
        s.upsert_animes(&[a, b, c], 5).unwrap();
        let ids = |years: &[u16]| -> Vec<u32> {
            s.anime_in_years(years)
                .unwrap()
                .iter()
                .map(|a| a.id.0)
                .collect()
        };
        assert_eq!(ids(&[2023, 2024]), vec![1, 2]);
        assert_eq!(ids(&[2020]), vec![3]);
        assert!(ids(&[]).is_empty());
    }
}
