//! Web links: per-anime search links (MEDIA-05) and URL helpers.

use crate::anime::Anime;

/// Percent-encode a query value (RFC 3986 unreserved characters stay; everything else,
/// spaces included, is `%XX` of the UTF-8 bytes).
pub fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One entry of a search-links submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchLink {
    pub name: &'static str,
    pub url: String,
}

/// Taiga's "Search" menu without MAL/Kitsu (MEDIA-05/08): AniDB, Anime News Network, Reddit
/// episode discussions, Wikipedia and YouTube (the trailer when AniList has one, otherwise a
/// search). `title` is the title to search for (Taiga uses the main title).
pub fn search_links(title: &str, anime: &Anime) -> Vec<SearchLink> {
    let q = url_encode(title);
    let youtube = match anime.youtube_trailer_id() {
        Some(id) => format!("https://www.youtube.com/watch?v={}", url_encode(id)),
        None => format!("https://www.youtube.com/results?search_query={q}"),
    };
    let reddit = url_encode(&format!(
        "subreddit:anime title:\"{title}\" episode discussion"
    ));
    vec![
        SearchLink {
            name: "AniDB",
            url: format!(
                "https://anidb.net/perl-bin/animedb.pl?show=animelist&adb.search={q}&noalias=1&do.update=update"
            ),
        },
        SearchLink {
            name: "Anime News Network",
            url: format!("https://www.animenewsnetwork.com/search?q={q}"),
        },
        SearchLink {
            name: "Reddit episode discussion",
            url: format!("https://www.reddit.com/search/?sort=new&q={reddit}"),
        },
        SearchLink {
            name: "Wikipedia",
            url: format!("https://en.wikipedia.org/wiki/Special:Search?search={q}"),
        },
        SearchLink {
            name: if anime.youtube_trailer_id().is_some() {
                "YouTube (trailer)"
            } else {
                "YouTube"
            },
            url: youtube,
        },
    ]
}

/// Only http(s) links are opened (a pasted `file:` or `javascript:` URL is ignored).
pub fn is_web_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")) && url.len() > 8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anime::Trailer;
    use crate::ids::AnimeId;

    #[test]
    fn encoding() {
        assert_eq!(url_encode("a b&c"), "a%20b%26c");
        assert_eq!(url_encode("Re:Zero"), "Re%3AZero");
        assert_eq!(url_encode("進"), "%E9%80%B2");
        assert_eq!(url_encode("A-z_0.~"), "A-z_0.~");
    }

    #[test]
    fn search_urls() {
        let mut a = Anime::new(AnimeId(1));
        let links = search_links("K-On!", &a);
        let names: Vec<_> = links.iter().map(|l| l.name).collect();
        assert_eq!(
            names,
            [
                "AniDB",
                "Anime News Network",
                "Reddit episode discussion",
                "Wikipedia",
                "YouTube"
            ]
        );
        assert!(links[0].url.contains("adb.search=K-On%21&"));
        assert_eq!(
            links[1].url,
            "https://www.animenewsnetwork.com/search?q=K-On%21"
        );
        assert!(
            links[2]
                .url
                .ends_with("q=subreddit%3Aanime%20title%3A%22K-On%21%22%20episode%20discussion")
        );
        assert_eq!(
            links[4].url,
            "https://www.youtube.com/results?search_query=K-On%21"
        );
        a.trailer = Some(Trailer {
            id: "abc123".into(),
            site: "youtube".into(),
        });
        let links = search_links("K-On!", &a);
        assert_eq!(links[4].url, "https://www.youtube.com/watch?v=abc123");
        assert_eq!(links[4].name, "YouTube (trailer)");
    }
}
