#!/usr/bin/env python3
"""Regenerate the matcher/hydrator test fixtures from AniList and AniZip.

Seanime's own AniList fixtures are gitignored, so the test tables ported in
`tests/matcher.rs` and `tests/hydrator.rs` run against a snapshot of live data:

* `anilist.json`: every media id used by the ported test tables (the "collection"),
  their one-hop relation nodes (titles etc.), and the prequel/sequel trees of the media
  the hydrator tests normalize, in a compact shape (see `tests/common/mod.rs`).
* `anizip.json`: the AniZip episode mapping of every media in those trees, reduced to the
  fields the hydrator reads.

Usage: python fetch.py   (writes both files next to this script; ~10 requests)
"""

import json
import os
import time
import urllib.request

UA = "Seiton-test-fixtures/0.1 (+https://github.com/oTeun/seiton)"
HERE = os.path.dirname(os.path.abspath(__file__))

# Ids of every media referenced by the ported Seanime test tables (matcher_test.go,
# hydrator_test.go, media_tree_analysis_test.go).
COLLECTION = [
    116589, 177634, 105749,  # TestMatcher1
    21202, 21699, 145139, 108465,  # TestMatcher2
    154587, 140439, 145064, 113415, 153518, 21827, 21284, 6746, 135778, 2251, 6045, 159831,
    9656, 20652, 163151, 131586, 2759, 3784, 3786, 21335, 143653, 105143, 101291, 146065,
    127720, 166873, 21311, 21679, 163263, 110355, 102977, 137822, 163146, 109190, 160205,
    20727, 182896, 104157, 155211, 15335, 177191, 21416, 113024, 163134, 5081, 11597, 15689,
    17074, 20593, 20918, 21262, 21746, 100815, 21520, 9260, 21399, 21400, 21745,
    173533,  # TestMatcher3
    199112, 166240,  # TestFileHydrator_HydrateMetadata
    150672, 21355,  # TestMediaTreeAnalysis
]
# Roots whose prequel/sequel trees the hydrator/tree tests walk.
TREE_ROOTS = [116589, 131586, 155211, 199112, 113024, 166240, 150672, 21355]

MEDIA_FIELDS = """
  id format status episodes seasonYear synonyms
  title { romaji english native userPreferred }
  startDate { year month day }
  nextAiringEpisode { episode airingAt }
"""

QUERY = """
query ($ids: [Int], $page: Int) {
  Page(page: $page, perPage: 50) {
    pageInfo { hasNextPage }
    media(id_in: $ids, type: ANIME) {
      %s
      relations { edges { relationType(version: 2) node { type %s } } }
    }
  }
}
""" % (MEDIA_FIELDS, MEDIA_FIELDS)


def post(query, variables):
    body = json.dumps({"query": query, "variables": variables}).encode()
    req = urllib.request.Request(
        "https://graphql.anilist.co",
        data=body,
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json",
            "User-Agent": UA,
        },
    )
    for attempt in range(5):
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            if e.code == 429:
                time.sleep(int(e.headers.get("Retry-After", "30")) + 1)
                continue
            raise
    raise RuntimeError("AniList rate limited")


def compact(m):
    t = m.get("title") or {}
    sd = m.get("startDate") or {}
    na = m.get("nextAiringEpisode")
    return {
        "id": m["id"],
        "romaji": t.get("romaji"),
        "english": t.get("english"),
        "native": t.get("native"),
        "userPreferred": t.get("userPreferred"),
        "synonyms": m.get("synonyms") or [],
        "format": m.get("format"),
        "status": m.get("status"),
        "episodes": m.get("episodes"),
        "seasonYear": m.get("seasonYear"),
        "startDate": [sd.get("year"), sd.get("month"), sd.get("day")],
        "nextEpisode": na["episode"] if na else None,
    }


def fetch_full(ids):
    """Fetch media with relations; returns {id: compact media with 'relations'} and nodes."""
    full, nodes = {}, {}
    ids = sorted(set(ids))
    for i in range(0, len(ids), 50):
        chunk = ids[i : i + 50]
        page = 1
        while True:
            data = post(QUERY, {"ids": chunk, "page": page})["data"]["Page"]
            for m in data["media"]:
                c = compact(m)
                c["relations"] = []
                for e in (m.get("relations") or {}).get("edges") or []:
                    n = e["node"]
                    if n.get("type") != "ANIME":
                        continue
                    c["relations"].append(
                        [e["relationType"], n["id"], n.get("format"), n.get("status")]
                    )
                    nodes.setdefault(n["id"], compact(n))
                full[m["id"]] = c
            if not data["pageInfo"]["hasNextPage"]:
                break
            page += 1
        time.sleep(2.5)
    return full, nodes


BROAD = {"TV", "TV_SHORT", "ONA", "OVA", "MOVIE", "SPECIAL"}


def main():
    full, nodes = fetch_full(COLLECTION)
    # Walk prequel/sequel trees (Seanime FetchMediaTree filter) so tree nodes have relations.
    frontier = set(TREE_ROOTS)
    seen = set()
    while frontier:
        missing = [i for i in frontier if i not in full]
        if missing:
            f, n = fetch_full(missing)
            full.update(f)
            for k, v in n.items():
                nodes.setdefault(k, v)
        seen |= frontier
        nxt = set()
        for i in frontier:
            for rel, nid, fmt, status in full.get(i, {}).get("relations", []):
                if rel in ("SEQUEL", "PREQUEL") and status != "NOT_YET_RELEASED" and fmt in BROAD:
                    if nid not in seen:
                        nxt.add(nid)
        frontier = nxt
    tree_ids = sorted(seen)

    media = dict(nodes)
    media.update(full)
    out = {
        "collection": COLLECTION,
        "media": [media[k] for k in sorted(media)],
    }
    with open(os.path.join(HERE, "anilist.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=0, sort_keys=True)
        f.write("\n")

    anizip = {}
    for i in tree_ids:
        try:
            with urllib.request.urlopen(
                urllib.request.Request(
                    f"https://api.ani.zip/v1/episodes?anilist_id={i}",
                    headers={"User-Agent": UA},
                ),
                timeout=30,
            ) as r:
                doc = json.load(r)
        except urllib.error.HTTPError:
            continue
        eps = {}
        for key, e in (doc.get("episodes") or {}).items():
            eps[key] = {
                k: e.get(k)
                for k in ("episodeNumber", "absoluteEpisodeNumber", "seasonNumber", "airdate")
                if e.get(k) is not None
            }
        anizip[str(i)] = {
            "episodeCount": doc.get("episodeCount"),
            "specialCount": doc.get("specialCount"),
            "episodes": eps,
        }
        time.sleep(0.3)
    with open(os.path.join(HERE, "anizip.json"), "w", encoding="utf-8") as f:
        json.dump(anizip, f, ensure_ascii=False, indent=0, sort_keys=True)
        f.write("\n")
    print(f"{len(out['media'])} media, {len(tree_ids)} tree nodes, {len(anizip)} mappings")


if __name__ == "__main__":
    main()
