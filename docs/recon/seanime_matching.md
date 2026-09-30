# Seanime matching algorithms: recon for a Rust port

Sources
- Seanime clone: `/tmp/claude-0/-home-user-seiton/f21d0a57-114d-56b8-8c23-6c07fd686596/scratchpad/ref/seanime` (commit 2da73d9, 2026-09-20). Abbreviated `SEA/` below. Paths are relative to `SEA/internal/` unless they start with `SEA/`.
- Habari (the filename parser) is NOT vendored in the repo. `go.mod` pins `github.com/5rahim/habari v0.1.12`. I cloned it (HEAD == tag v0.1.12, commit 2626d57) to `/tmp/claude-0/-home-user-seiton/f21d0a57-114d-56b8-8c23-6c07fd686596/scratchpad/ref/habari` (abbrev `HAB/`). `internal/vendor_habari/vendor_habari.go` is only a copy of the `Metadata` struct (used for codegen).
- Fixtures: Seanime's Go test cases are inline tables (listed in section 8). The AniList JSON fixtures used by `anilist.NewTestAnilistClient()` are gitignored (`test/testdata/**/*.json`), so they are NOT in the clone. Habari ships `HAB/test/data.json` (218 golden cases) that IS available.

Contents
1. Filename parsing (habari) + Rust crate situation
2. Scanner pipeline (discovery, LocalFile parse, media fetch, MediaContainer, matcher, hydrator, locks/ignores, summary)
3. Season/title helper library (`util/comparison`, `scanner/title_normalization.go`)
4. Playback "now playing" matching
5. Torrent search/result matching, batch detection, autoselect, auto-downloader
6. AniList data structures + GraphQL
7. Metadata provider (Animap) shape the hydrator depends on
8. Test fixtures to port
9. Gotchas / quirks to preserve or consciously drop

---------------------------------------------------------------------------------------------------

## 1. Filename parsing: habari

### 1.1 Rust crate equivalents and how habari differs
- crates.io (checked via API): `anitomy` 0.2.0 (FFI wrapper of C++ Anitomy, `Xtansia/rust-anitomy`), `anitomy-sys` 0.2.0, `anitomy-ng` 1.0.10 (pure Rust port of erengy/anitomy v2, `tylergibbs2/anitomy-ng`), `anitomy-pure` 0.1.0. No habari port exists on crates.io.
- Anitomy (C++, erengy) is a hand-tuned rule tokenizer with a large keyword table and `Options`; habari is a Go re-design by the Seanime author, "tokenization + keyword + contextual parse" with different output fields:
  - Habari extra fields: `FormattedTitle` (title + "(year)" + anime type such as "Movie 11", used for display), `EpisodeNumberAlt` (the `01 (12)` form), `OtherEpisodeNumber` (numbers attached to OP/ED/OVA/SP keywords, and the "of 24" denominator), season/part/volume as arrays (ranges), `ReleaseVersion`, `ReleaseInformation`, `DeviceCompatibility`, `Language`, `Subtitles`, plus `Year`. Season ranges (`S1-3`), episode ranges (`01-13`) are first class; Seanime stores 1 value in `Season`/`Episode` and >1 in `SeasonRange`/`EpisodeRange`.
  - Anitomy differences: has `anime_season`, `episode_prefix`, `anime_type` enum, `file_index`, and cleans some things differently (e.g. release group extraction, episode titles). Output for the same filename will often differ, so anitomy-ng cannot be used to pass habari's golden tests, and Seanime downstream logic (season-in-title stripping, `S02E12-style` handling, `formatted_title`) was tuned to habari's output.
- Recommendation: port habari directly (about 2,600 lines of non-test Go across `tokenizer.go`, `token_manager.go`, `keyword_manager.go`, `parser*.go`), and use `HAB/test/data.json` (218 cases, fields listed in 1.7) as golden tests. Everything below is what is needed to do that.

### 1.2 Public output (`HAB/metadata.go`, mirrored at `SEA/internal/vendor_habari/vendor_habari.go`)
```
Metadata {
  SeasonNumber []string; PartNumber []string; Title string; FormattedTitle string;
  AnimeType []string; Year string; AudioTerm []string; DeviceCompatibility []string;
  EpisodeNumber []string; OtherEpisodeNumber []string; EpisodeNumberAlt []string; EpisodeTitle string;
  FileChecksum string; FileExtension string; FileName string; Language []string;
  ReleaseGroup string; ReleaseInformation []string; ReleaseVersion []string; Source []string;
  Subtitles []string; VideoResolution string; VideoTerm []string; VolumeNumber []string
}
```
All numbers are strings and keep zero padding ("01", "13v2" is cleaned to "13" + ReleaseVersion "2").

### 1.3 Pipeline (`HAB/parser.go: parse()`), order matters
```
tokens = tokenize(trim(filename)); mergeDecimals()
parseFileExtension()
parseKeywords("normal")     # first pass skips animeType keywords and "ambiguous" keywords
parseSeason()               # S01E01, S01, Season 1, 1st Season, 01x02, S04P02, ranges; also finds episodes after season
parseEpisode()
parseEpisodeTitle()
parseTitle()
parseReleaseGroup()
parseKeywords("")           # second pass, everything allowed
writeFormattedTitle()
collectMetadata()           # walk tokens, fill Metadata; if EpisodeNumber empty and OtherEpisodeNumber non-empty, move it
cleanUp()                   # cleanNumbers on episode/season/part/volume => strips v2 / ' / a,b,c suffix into ReleaseVersion
```

### 1.4 Tokenizer (`HAB/tokenizer.go`, `token.go`)
- Normalize full-width chars: rune in U+FF01..U+FF5E -> `r - 0xFEE0` (so `（END）` becomes `(END)`).
- Character classes:
  - opening/closing brackets: `( )`, `[ ]`, `{ }`, `「 」`, `『 』`, `【 】`, `（ ）` (the full-width parens are already normalized to ASCII).
  - separators: `- + ~ &` and U+2010..U+2015 (dashes).
  - delimiters: space `_ . | ,`
  - everything else "unknown"; consecutive unknown runes merge into one token. Every bracket, separator, delimiter rune is its own token (so `.` between words is a token, and so is a space).
- `token{UUID, Value, Category(unknown|delimiter|separator|known|parts|openingBracket|closingBracket), Kind, IdentifiedKeywordCategory, IdentifiedKeywordKind, Enclosed, MetadataCategory}`. Use indices/ids in Rust, not pointers.
- Enclosed flag: iterate tokens, remember first opening bracket; unknown tokens (and parens when the open bracket is not a paren) until the matching closing bracket get `Enclosed = true`.
- Kind classification (`identifyTokenKinds`), checked in this order on token value:
  1. crc32: length 8 and parseable hex (`ParseInt(s,16,64)` ok) -> `crc32`
  2. resolution regex `\d{3,4}([pP]|[×xX]\d{3,4})$` (unanchored at start, so "H264"? no: needs 3-4 digits then p/x-res at end) -> `possibleVideoRes`
  3. `Atoi` ok -> `year` if 1900..=2050 else `number`
  4. number-like `^(?i)\d+((x(\d{1,2}))|(v\d)|[abc])?(')?$` (e.g. `03x04`, `03v2`, `04'`, `12a`) -> `numberLike`
  5. ordinal: first..ninth (case-insens) or `^\d+(st|nd|rd|th)$` -> `ordinalNumber`
  6. rune length > 1 -> `word`, else `character`
- `mergeDecimals()`: for each `number` token followed by `.` (delimiter) then a `number` token, and after that a delimiter/end (the condition is buggy and effectively "not last token check"), merge into `"a.b"` with kind `numberLike` (e.g. `1.11`, `02.5`).

### 1.5 Keyword tables (`HAB/keyword_manager.go`), all matched on `NFC-normalize(value).ToUpper()`
Kinds: `Standalone`, `CombinedWithNumber` (prefix glued to number, "ED1"), `SeparatedWithNumber` ("ED 1"), `OrdinalSuffix` ("2nd Season"). Order in the table matters for prefix matching.

Ambiguous (skipped by pass 1 when kind is standalone): `SP ANDROID ITA ESP FR JP EN RU CH FINAL`.

Season prefix: OrdinalSuffix `SEASON SAISON SEASONS SAISONS`; Combined `S`; Separated `SEASON SAISON SEASONS SAISONS`.
Episode prefix: Combined `E # 第 EP EPS EPISODE EPISODES CAPITULO EPISODIO FOLDE` (`\x7B2C` is 第); Separated `EP EPS EPISODE EPISODES CAPITULO EPISODIO FOLDE`.
Volume prefix: Combined + Separated `VOL VOLUME VOLUMES`.
Part prefix: Combined + Separated `PART PARTS COUR`; OrdinalSuffix `COUR`.
Anime type: Combined `SP`; Combined + Separated `SP MOVIE OAD OAV ONA OVA SPECIAL SPECIALS ED ENDING NCED NCOP OPED OP OPENING 番外編 總集編 映像特典 特典 特典アニメ`; Standalone `MOVIE GEKIJOUBAN ONA OVA OAV OAD SPECIALS TV ED ENDING NCED NCOP OPED OP OPENING PREVIEW PV EVENT TOKUTEN LOGO CM SPOT MENU`.
Release group multi-part: `CENTRAL` + `" "` + `ANIME`.
Audio term standalone: `2CH DTS DTS-ES DTS5.1 TRUEHD5.1 5.1 2.0 7.1 AAC AACX2 AACX3 AACX4 AC3 EAC3 E-AC-3 FLAC FLACX2 FLACX3 FLACX4 LOSSLESS MP3 OGG VORBIS OPUS DD2 DD2.0 DDP DD HDMA DTSHD DUALAUDIO DUAL-AUDIO MULTIAUDIO PCM`.
Audio multi-part (prefix + following raw tokens, case-insens): `AAC+[" ","2",".","0"]`, `AAC2+[".","0"]`, `AAC2+[".","0CH"]`, `2+[".","0CH"]`, `5+[".","1"]`, `5+[".","1","+","2",".","0"]`, `5+[".","1ch"]`, `DTS+["-","ES"]`, `DTS+["-","HD"]`, `DTS+["-","HDMA"]`, `DTS5+[".","1"]`, `TRUEHD5+[".","1"]`, `DUAL+["-"|"."|" ","AUDIO"]`, `MULTI+["-"|"."|" ","AUDIO"]`, `DD2+[".","0"]`, `E+["-","AC","-","3"]`, `E+["-","AC3"]`, `EAC+["-","3"]`.
Video term standalone: `24FPS 30FPS 60FPS 120FPS 8BIT 10BIT 10BITS HI10 HI10P HI444 HI444P HI444PP H264 H265 X264 X265 AVC HEVC HEVC2 DIVX DIVX5 DIVX6 XVID AV1 VP9 HDR DV AVI RMVB WMV WMV3 WMV9 HQ LQ HD SD 4K`.
Video multi-part: `23+[".","976FPS"]`, `29+[".","97FPS"]`, `8+[".","BIT"]`, `8+["-","BIT"]`, `10+[" "|"."|"-", "BIT"|"BITS"]` (all six combos), `H+[".","264"]`, `H+[" ","264"]`, `H+[".","265"]`, `H+[" ","265"]`, `X+[".","264"]`, `DOLBY+[" ","VISION"]`.
Release version standalone: `V0..V5`. Device compat: `IPAD3 IPHONE5 IPOD PS3 XBOX XBOX360 ANDROID`.
File extension (standalone): `3GP AVI DIVX FLV M2TS MKV MOV MP4 MPG OGM RM RMVB TS WEBM WMV`.
Language standalone: `ENG ENGLISH ESPANOL FRENCH JAP JP EN JPN FR PT-BR SPANISH VOSTFR ESP ITA SPA RU CHT CHS CH POR GERMAN GER DEUTSCH RUSSIAN RUS`; parts: `PT+["-"|"."|" ","BR"]`, `POR+[" "|"-","BR"]`, `SPA+["-","LA"]`, `SP+["-","LA"]`.
Release information standalone: `REMASTER REMASTERED UNCENSORED UNCUT TS VFR WIDESCREEN WS BATCH COMPLETE PATCH REMUX FINAL`.
Subtitles standalone: `ASS BIG5 DUB DUBBED HARDSUB HARDSUBS RAW VF SOFTSUB SOFTSUBS SUB SUBBED SUBTITLED MULTISUB MULTIAUDIO MULTISUBS MULTIAUDIOS`; parts: `MULTIPLE+["-"|"."|" ","SUBTITLE"|"SUBTITLES"]`, `MULTI+["_"|" "|"-"|".","SUB"]`, `MULTI+["-"|" "|".","SUBS"]`, `MULTI+["-"|" "|".","AUDIO"]`.
Source standalone: `BD ASF BDRIP BLURAY BLU-RAY DVD DVD5 DVD9 DVD-R2J DVDRIP DVD-RIP R2DVD R2J R2JDVD R2JDVDRIP HDTV HDTVRIP TVRIP TV-RIP WEBCAST WEBRIP NF NHK CR HIDIVE AMZN AT-X MX DSNP`; parts: `BLU+["-"," ","RAY"]`, `DVD+["-","R2J"]`, `DVD+["-"," ","RIP"]`, `TV+["-"," ","RIP"]`, `WEB+[" "|"-","DL"]`, `WEB+[" "|"-","RIP"]`.
Note: a keyword can appear in several categories (`TS`, `AVI`, `MULTIAUDIO`, `SP`, `FINAL`); lookups return the FIRST match in table order (`findStandaloneKeywordByValue`).

### 1.6 Stage details

`parseFileExtension`: needs >=2 tokens; last token's standalone keyword must be file-extension or video-term category AND the token before it is `.` -> last token gets MetadataCategory=fileExtension.

`parseKeywords(priority)`: for each still-unknown, non-keyword token (`identifyKeyword`):
- crc32 kind -> fileChecksum; possibleVideoRes kind -> videoRes; `year` kind AND enclosed -> year.
- multi-part groups: if normalized token equals a group prefix, `peekValuesAfter` checks the next N raw tokens match (case-insens) the sequence; on match, merge their values into the token (value = concatenation), set keyword category, kind=word, delete the followers.
- standalone: len(value) > 1, first table hit; in pass `"normal"` skip when keyword category is animeType, or when the keyword is in the ambiguous list.

`parseSeason` (`HAB/parser_season.go`, restarts scan with `goto tokensLoop` after each token replacement):
1. Token starts with `S`, length > 3: regex `(?i)^(s?)(\d+)(e|x|ep|ova|oad|sp)((\d+)('|([vV]\d{1,2}))?)$` (`extractSeasonAndEpisode`). For separator `x`: reject if `season=="0" && episode>500` (avoids `0x539`) or `episode<10` and not zero-padded (avoids `1x3`). Split into tokens `S`(season prefix), season number, separator (episodePrefix keyword, and if it is sp/ova/ona/oad also metadata animeType), episode (metadata episode; decimal merge). Then check a range after the season token (`S1-3`, `S01-03`): kind 0 -> second number is season.
2. Same for `(?i)^(s?)(\d+)(p)((\d+)('|([vV]\d{1,2}))?)$` -> season + part (`S04P02`).
3. Token starts with S/P/V and matches any season/volume/part prefix keyword by `HasPrefix`:
   - CombinedWithNumber: skip if the token comes after file-info metadata found in the second half; remainder (after prefix) must be number/numberLike -> split prefix/number (metadata = season|part|volume by prefix category); zero-pad flag; decimal merge; range handling via `checkNumberRangeAfterToken` (below).
   - SeparatedWithNumber (`Season 01`): next non-delimiter token must be an unknown number/numberLike -> mark prefix keyword, number metadata; range check.
   - OrdinalSuffix (`1st Season`, `First Season`): previous non-delimiter token must be unknown ordinal -> value replaced by digit (`getNumberFromOrdinal`, 1st..10th / first..ninth... incl. "tenth"), metadata season; range check only for episode ("1st Season - 03").
4. `NNxNN` (`01x02`): token contains X, len>3, `extractSeasonAndEpisode` ok and len(season)<=2 -> season + `x` + episode.
`checkNumberRangeAfterToken(tkn, prevPadded)`: looks after the token for `[separator][unknown]` skipping delimiters. Returns (nextNum, found, kind): kind 1 (episode) for `S1 - 03` when there were skipped delimiters and (n>=10 or zero padded) [or not-padded S then padded number without delimiters]; otherwise number-kind only (rejects `1-2v2`), rejects `S01 - 3` (padded then unpadded <10), else kind 0 (season range).

`parseEpisode` tries strategies in this order, returning at the first success:
1. `parseKnownEpisodeAltNumber`: if an episode is already known (from S01E01) look for `(NN)` right after it and tag it `episodeAlt`; else a `01-03` range with no delimiters. Returns true whenever any episode was known (stop).
2. `parseEpisodeBySearchingForAltNumber`: unknown number followed by `( number )` -> episode + alt.
3. `parseKeywordsWithEpisodes(processEnclosed=false)`: for unenclosed unknown tokens that start with a Combined/Separated keyword that is not season/volume/part (Ep, ED, OP, OVA, SP, "OVA 1", "OVAs 1-3"...): split, metadata = episode if prefix category is episodePrefix else `otherEpisodeNumber`; ranges via `checkNumberRangeAfter`. Returns true only if a real episode prefix was found (OVA/ED do not count as "found episode").
4. `parseEpisodeByRangeSeparator("OF")`: `01 of 24` -> episode + otherEpisode; the `of` token set to `known`.
5. `parseEpisodeBySearching(aggressive=false)`, three cases:
   - Case 1: take the first opening bracket or keyword token (not index 0); previous non-delimiter token must be an unknown number/numberLike; first try a range before it (`01-{n}`, no-delimiter, and reasonable number), else require a dash separator before (`- 01`) when not aggressive; aggressive requires (number>=10 or zero padded) AND isolated (not `1.11`).
   - Case 2: unknown number with dash before AND after (`- 01 -`) and no range either side.
   - Case 3: the last unknown number token (skipping years, numbers <10 not zero-padded, keywords): check range before it (with delimiters), require dash before when not aggressive, when aggressive additionally: only one candidate, contextual checks around a trailing dash (`isBetweenUnknownTokensSD(2,2)`), >=10 or padded, isolated, and after the season token if one exists; numberLike must be a "reasonable episode number" (`isReasonableEpisodeNumber`, rejects "3.0", "1.11").
6. `parseKeywordsWithEpisodes(processEnclosed=true)` (same as 3 for enclosed tokens).
7. `parseEpisodeByEnclosedNumber`: `[12]` / `(12)` with brackets immediately adjacent.
8. `parseEpisodeBySearching(aggressive=true)` ("Title 01").

`parseEpisodeTitle`: needs an episode (or otherEpisode) token. `episodeShouldBeEnclosed = allUnknownTokensAreEnclosed()` (ignoring file ext and 1-rune tokens). Walk forward from the token after the LAST episode token collecting unknown, non-keyword, non-separator tokens (skipping enclosed ones unless episodeShouldBeEnclosed), stop at `[` opening bracket or any keyword. Anime-type keywords inside the collected tokens are appended to `AnimeType` directly. Combine them into an EpisodeTitle token with `combineTitle`.

`parseTitle`:
1. `parseTitleIfAllEnclosed` (when every unknown token is enclosed, e.g. `[sub][Title][01][...]`): between the 2nd opening bracket before the episode and the 1st (or, if the episode is itself enclosed, between the two previous opening brackets) collect unknown non-keyword tokens; else fallback "second enclosed group" if there are >=3 non-paren opening brackets (title = group between 2nd and 3rd).
2. Walk backwards from the first episode token, collecting unknown non-keyword non-separator tokens until a `]` closing bracket or start of file; anime-type keywords found are appended to `AnimeType`; reverse, combine as Title.
3. Fallback: the first non-enclosed unknown non-keyword token, collect forward until a `[` or keyword (single-word fallback: just that token); skip if it is after file metadata (a file-info keyword located in the 2nd half of the tokens, `isTokenAfterFileMetadata`).
`combineTitle(begin,end,category)`: take tokens begin..end inclusive; blank out non-paren brackets; if the next token is `)` and the span included `(`, extend to include it; delimiters: if only one distinct delimiter char, replace all with " "; else replace those whose count > len/2 with " "; always replace `_` with " "; concatenate; the result replaces the first token (Kind word, Category known) and the rest are deleted. (So `Violet.Evergarden` -> "Violet Evergarden", `D.C.II_Da_Capo_II` keeps dots that are minority => "D.C.II Da Capo II".)

`parseReleaseGroup` (skipped if already found):
1. If a title was found: unknown non-keyword non-separator ENCLOSED tokens before the title; 1 token -> group, more -> combined.
2. Else scan closing brackets except `)` from the end: take tokens between matching opening bracket and it (non-separators); skip if a single 1-char token, or contains a keyword/CRC; first surviving bracket group is the release group.
3. Else (typically `Title.S01E01.1080p-GROUP`): unknown, non-keyword, non-separator word-kind tokens; if all are enclosed use them else only non-enclosed ones (fall back to all); pick the LAST candidate if >1 else the first; skip if in first half; if the 3 tokens before form `unknown separator unknown` (e.g. `AZ-Group`), combine those; else that single token.

`writeFormattedTitle`: FormattedTitle = Title; if directly after the title there is `(`...`)` containing only year/unknown tokens, append ` (…)`. Then for anime-type keyword tokens that are standalone kind or contain "MOVIE" (and not preceded by a `+` separator), append ` <animeType>` and, by index, ` <otherEpisodeNumber[idx]>`; if the type contains MOVIE and an episode title exists, append the first episode title. Ex: `One Piece Movie 11 - Film Z` -> title "One Piece", formatted "One Piece Movie 11 Film Z", episodes ["11"].

`cleanNumber`: digits only -> unchanged; else strip at first `v` (release version = digits after), else `'` -> version "2", else trailing a/b/c letter -> version letter.

Token helpers worth porting 1:1 (all in `HAB/token_manager.go`): `getTokenAfterSD/BeforeSD` (skip delimiters, return skipped count), `getCategorySequenceAfter/Before(categories, skipDelimiters[, skipSeparators])`, `isIsolated`, `isTokenInFirstHalf` (`index <= len/2`), `isTokenAfterFileMetadata`, `isTokenAfterSeason`, `foundDashSeparatorBefore/After` (dash set `- – — ―`), `checkEpisodeRangeBefore`, `checkNumberRangeBefore/After`, `walkAndCollectIf`, `walkBackAndCollecIf`, `combineTitle`.

### 1.7 Habari test fixtures
- `HAB/test/data.json`: 218 objects; every key is a Metadata field in snake_case (see struct tags). Test harness `HAB/test/habari_test.go` asserts each field equals (uses `assertMetadataEquals`, array contents compared in order).
- `HAB/test/failing.json`: known failures with reason (square brackets inside titles, etc.) - do not port as passing.
- Unit tables inside `HAB/parser_title_test.go`, `parser_episode_test.go`, `parser_season_test.go`, `parser_keywords_test.go`, `tokenizer_test.go`, `token_manager_test.go`, `utils_test.go`. Highlights: "[Trix] Shingeki no Kyojin - S04E29-31 (Part 3) [Multi Subs] (1080p AV1 E-AC3)" -> episodes ["29","31"]; "[Coalgirls]_White_Album_1-13_(1280×720_Blu-Ray_FLAC)" -> ["1","13"]; "Code_Geass_R2_TV_[20_of_25]..." -> episode 20.

---------------------------------------------------------------------------------------------------

## 2. Scanner pipeline (`library/scanner/scan.go`, entry: `SEA/internal/handlers/scan.go`)

### 2.1 Options and hooks
`Scanner{DirPath, OtherDirPaths, Enhanced, EnhanceWithOfflineDatabase, ExistingLocalFiles, SkipLockedFiles, SkipIgnoredFiles, WithShelving, ExistingShelvedFiles, Config(JSON), AnimeCollection (custom sources), UseLegacyMatching, MatchingAlgorithm ("jaccard"|"sorensen-dice"|else levenshtein), MatchingThreshold (legacy only, default 0.5)}`. Hooks (plugin system) fire at start, file-paths retrieved, local files parsed, media fetcher started/completed, matching started/completed, per-file matched, hydration started/hydrated, completed. A Rust port can skip hooks.
Auto-scanner (`library/autoscanner/autoscanner.go`): fsnotify Create/Remove events debounced by `waitTime` (settings; re-waits if another event arrived), then `Scan` with `Enhanced:false, SkipLockedFiles:true, SkipIgnoredFiles:true`.

### 2.2 Stages
```
1. paths = for each library dir (main + others, concurrently) GetMediaFilePathsFromDirS(dir)
     - Abs path; WalkDir; follows symlinks (visited set on EvalSymlinks); skips dirs
     - keep files where ext.lower in VIDEO_EXTS and !filename.starts_with("._")   # macOS resource forks
     VIDEO_EXTS = .mp4 .avi .mkv .mov .flv .wmv .webm .mpeg .mpg .m4v .3gp .3g2 .ogg .ogv .vob .mts .m2ts .ts .f4v .ogm .rm
                  .rmvb .drc .yuv .asf .amv .m2v .mpe .mpv .mp2 .svi .mxf .roq .nsv .f4p .f4a .f4b
     (util/fs.go). Note the check `IsValidMediaFile(path)` tests HasPrefix(FULL path,"._") so it is effectively a no-op except relative paths.
   libraryPaths sorted by length desc (longest-prefix wins when stripping)
2. skipped = {}: for lf in ExistingLocalFiles: if SkipLocked && lf.Locked -> skipped[normPath]=lf; elif SkipIgnored && lf.Ignored -> skipped
   for shelved in ExistingShelvedFiles: if file exists now -> skipped[norm]=shelved   (un-shelve)
3. localFiles = [NewLocalFileS(path, libraryPaths) for path in paths if normPath not in skipped]
4. if localFiles empty: result = existing skipped files that still exist (+ shelve locked ones that vanished when WithShelving) ; return
5. MediaFetcher -> allMedia ; MediaContainer -> token index + normalized titles ; Matcher ; FileHydrator
6. AddMediaToCollection(unknownMediaIds) to AniList as PLANNING iff len(unknown) < 5 (rate-limit guard)
7. merge: result = localFiles + [skipped files that exist]; locked skipped files that vanished are shelved if WithShelving
8. summary logger HydrateData(localFiles, allMedia, animeCollectionWithRelations)
```
Shelving: a locked file whose path disappeared is "shelved" instead of dropped, and kept shelved only if its library root itself does not exist (unmounted drive); if the root exists it is assumed deleted; if it belongs to no known root it is dropped. `NormalizePath` lowercases on Windows only and converts `\` to `/`.

Progress events (WebSocket): 0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100 with status strings ("Retrieving local files...", "Fetching media...", "Matching local files...", "Hydrating metadata...", "Verifying file integrity...", "Scan completed").

### 2.3 Local file parsing (`library/anime/localfile.go`, `filesystem/mediapath.go`)
```
info = SeparateFilePathS(path, libraryPaths):
   strip the longest library prefix (case-insensitive compare on normalized path)
   Filename = basename; Dirnames = non-empty components of dir(path minus prefix)   # only folders BELOW the library root
ParsedData       = habari.Parse(Filename)  -> LocalFileParsedData
ParsedFolderData = [habari.Parse(dirname) for each dirname]     # in order root->leaf
LocalFile{Path, Name, ParsedData, ParsedFolderData, Metadata{Episode 0, AniDBEpisode "", Type ""}, Locked false, Ignored false, MediaId 0}
```
`NewLocalFileParsedData(original, md)`: `Title = md.FormattedTitle` (NOT md.Title!), ReleaseGroup, EpisodeTitle, Year (string), Season = single SeasonNumber else SeasonRange, Episode = single EpisodeNumber else EpisodeRange, Part = single PartNumber else PartRange. Struct fields `Original, Title, ReleaseGroup, Season, SeasonRange, Part, PartRange, Episode, EpisodeRange, EpisodeTitle, Year`.

Helper semantics (`library/anime/localfile_helper.go`):
- `util.StringToInt(s)`: cut at first `.`, `Atoi`.
- `GetFolderTitle()`: filter folders whose (trimmed, lowercased) title is empty, in `IgnoredFilenames` set (below), or whose original folder name matches `IgnoredKeywords` regex; return the LAST remaining (closest to the file).
- `GetAllFolderTitles()`: same filtering, all of them.
- `GetParsedTitle()` = ParsedData.Title, else GetFolderTitle().
- `IgnoredFilenames` = {extra(s) ova(s) ona(s) oad(s) other(s) special(s) movie(s) season(s) batch complete "complete series" nc music mv trailer promo pv commercial ad opening ending op ed ncop nced creditless}.
- `IsProbablyNC()`/`IsProbablySpecial()`: run the NC/Special regexes on `ParsedData.Original` with the episode title and release group replaced (first occurrence) by "PLACEHOLDER" (avoids matching words inside them).
- Progress rules in `LocalFileWrapperEntry` (`localfile_wrapper.go`): `GetProgressNumber(lf)` = `lf.Episode + 1` if any main file of the entry has episode 0, else `lf.Episode`; `GetUnwatchedLocalFiles(progress)` decrements progress by 1 if an episode-0 file exists; `FindNextEpisode(lf)` = main file with `Episode == lf.Episode+1`.

### 2.4 `GetTitleVariations()` (candidate strings the matcher scores; `localfile_helper.go`)
```
folderSeason = first folder (root->leaf) with non-empty Season -> int, else 0
season       = ParsedData.Season -> int, else 0
part         = first folder with non-empty Part -> int, else 0        # NOTE: only folders, not the filename
folderTitle  = GetFolderTitle(); allFolderTitles = GetAllFolderTitles()
if no title anywhere: return []
primary = [ParsedData.Title (if non-empty)] + [folderTitle if non-empty and != file title]
extra   = [t in allFolderTitles if t not in primary]
variations = primary + extra
if part>0:  for t in primary: "t Part N", "t Part <ordinal N>" ("2nd"), "t Cour N", + "t Part <Roman>" (1..10 -> I..X)
seas = season if season>0 else folderSeason
if seas>0:  for t in primary: "t Season N", "t SN", "t S0N" (%02d), "t <ordinal> Season", "t N"
            if part>0: "t Season N Part P", "t SN Part P"
if both file title and folder title and !contains(folderTitle, fileTitle): + "folderTitle fileTitle"
dedupe (order-preserving); fallback to raw folder/file titles if empty
```
Extra (parent) folder titles are NOT expanded with season/part but are scored with a -2.0 penalty.

### 2.5 MediaFetcher (`scanner/media_fetcher.go`)
- Not enhanced: `AllMedia` = every media in the user's AniList collection WITH relations (`GetAnimeCollectionWithRelations`, GraphQL in section 6), plus custom-source media, flattened by `NormalizedMediaFromAnilistComplete`.
- Relation flattening (`NormalizedMediaFromAnilistComplete`): for each collection media add it; for each relation edge add the node if `node.format in {MOVIE, OVA, SPECIAL, TV}` and `relationType in {PREQUEL, SEQUEL, SPIN_OFF, ALTERNATIVE, PARENT}` and node id not already present. (ONA/TV_SHORT/MUSIC/etc. and SIDE_STORY/SUMMARY/CHARACTER/OTHER relations are dropped.) This means candidates are the user's list plus one hop of relations; related nodes carry BaseAnime data only (`fetched=true` because `NewNormalizedMedia` sets it, but nodes have no episodes/next airing detail beyond baseAnime fields).
- `UnknownMediaIds` = ids in AllMedia not in the collection's ids.
- Enhanced (legacy, `Enhanced && !EnhanceWithOfflineDatabase`): for each unique parsed title (`GetUniqueAnimeTitlesFromLocalFiles`, excluding SPECIALS/SPECIAL/EXTRA/NC/OP/MOVIE/MOVIES), MAL advanced search (rate limit 20/s) -> MAL ids -> Animap mapping (MAL->AniList id) -> fetch media with relations (fallback to base media) -> `FetchMediaTree` on each -> union of cache. Enhanced with offline DB: downloads `anime-offline-database.jsonl` (manami-project) and converts entries with AniList source URLs into `NormalizedMedia` (fetched=false), skipping ids already present. `SEA/internal/api/animeofflinedb/`.

### 2.6 NormalizedMedia (`library/anime/normalized_media.go`)
Fields: `ID, IdMal, Title{Romaji,English,Native,UserPreferred}, Synonyms []*string, Format, Status, Season, Year(seasonYear), StartDate{Year,Month,Day}, Episodes, BannerImage, CoverImage, NextAiringEpisode{AiringAt,TimeUntilAiring,Episode}, fetched`.
- `GetTitleSafe()`: userPreferred > english > romaji > native.
- `GetAllTitles()`: romaji, english, native, userPreferred, then all synonyms (order).
- `GetCurrentEpisodeCount()`: `Episodes` else -1, and if `NextAiringEpisode.Episode > 0` then `Episode - 1` (overrides even when total episodes known). `GetTotalEpisodeCount()`: `Episodes` or -1.
- `GetPossibleSeasonNumber()`: nil/-1 if no synonyms; titles = synonyms that satisfy `ValueContainsSeason` + English + Romaji; returns the MAX of `ExtractSeasonNumber` over them (-1 if none).
- `FetchNormalizedMedia` (used by hydrator): if not `fetched`, calls `CompleteAnimeByID` and replaces the struct.

### 2.7 MediaContainer (`scanner/media_container.go`)
```
for each media m:
  titles = []
  add(m.romaji,  isMain=true); add(m.english, true); add(m.native, false); add(m.userPreferred, true)
  for syn in m.synonyms: if IsMostlyLatinString(syn): add(syn, false)      # non-Latin synonyms are ignored entirely
  add(t,isMain): nt = NormalizeTitle(t); nt.IsMain = isMain; push; index it:
      tokens = significant tokens (non-noise, len > 1)
      for each token: TokenIndex[token] += m   (once per media)
      for i in 0..len-1: if len(tok[i]) <= 5 && len(tok[i+1]) <= 5: TokenIndex[tok[i]+tok[i+1]] += m   # "re"+"zero" -> "rezero"
NormalizedTitlesCache[m.ID] = titles
```
`IsMostlyLatinString`: count of runes in Unicode Latin script > count not in Latin (digits/punctuation count as non-Latin).

### 2.8 Title normalization (`scanner/title_normalization.go`) - exact
`NormalizeTitle(title) -> {Original, Normalized, CleanBaseTitle, DenoisedTitle, Tokens, Season, Part, Year, IsMain, IsExtra}`; empty input -> zero struct.
```
Season = ExtractSeasonNumber(title) (comparison pkg, section 3); if -1: word-ordinal season ("Second Season" etc.)
Part   = ExtractPartNumber(title); Year = ExtractYear(title)
Normalized = normalizeString(title)
CleanBaseTitle, DenoisedTitle = computeCleanBaseTitle(Normalized)
Tokens = split on whitespace(Normalized)

normalizeString(s):
  lowercase
  "ō"->"ou", "ū"->"uu", "@"->"a", "×"->" x ", "꞉"->":", "＊"->" * "
  replaceWord(s,"the animation",""), ("the",""), ("episode",""), ("oad","ova"), ("oav","ova"), ("specials","sp"), ("special","sp")
     # replaceWord = replace only at word boundaries (neighbor is not [A-Za-z0-9])
  "(tv)" -> ""; replaceWord("&","and")
  "'s" / "’s" / "`s" -> " "   ; then delete ' ’ ` " “ ”
  for each rune: if in {_ . - : ; , |} or not in [a-z0-9 ]   -> " " (collapse consecutive)      # NOTE: non-ASCII letters (kanji, accents) also become spaces
  regex removals (replace with " "), applied in this order:
     (?i)\b(?:season|s|series)\s*0*(\d+)\b      "Season 2", "S2", "S02"
     (?i)\b(\d+)(?:st|nd|rd|th)\s*(?:part|season|series)\b
     (?i)\b(first|second|...|tenth)\s+(?:season)\b
     (?i)\b(\d+)\s*(?:期|シーズン)\b   (unreachable after the ASCII filter but harmless)
     (?i)\b(?:part|cour)\s*0*(\d+)\b
     (?i)\b(\d+)(?:st|nd|rd|th)\s*(?:part|cour)\b
     (?i)\b(?:part|cour)\s+(i{1,3}|iv|vi?i?i?|ix|x)\b
  collapse whitespace + trim.  Roman numerals are deliberately KEPT ("overlord iii").

computeCleanBaseTitle(norm):
  s = replace trailing standalone number  \b\d+\b$  with " "
  for tok in fields(s): skip if in formatWords or romanToNumber keys ; push to base; if tok not in noiseWords push to denoised
  -> (join(base), join(denoised))
formatWords = ova ona oad oav sp special specials movie film tv nc nced ncop extras opening ending preview finale
romanToNumber (title_normalization) = ii 2, iii 3, iv 4, v 5, vi 6, vii 7, viii 8, ix 9, xi 11, xii 12, xiii 13   (i and x omitted: ambiguous)
noiseWords = the a an of to in for on with at by from as is it that this be are was were  no wa wo ga ni de ka mo ya e he
             anime ova ona oad tv movie nc nced ncop extras ending opening preview special specials sp finale season uncensored censored bluray
ExtractPartNumber: explicit `part|cour \s*0*(\d+)`, then `(\d+)(st|nd|rd|th) (part|cour)`, then `part|cour I|II|..` roman (i and x -> -1; others via romanToNumber)
ExtractYear: `\((\d{4})\)` in 1900..2100, else first `\b(19\d{2}|20\d{2})\b`
GetSignificantTokens: tokens not in noise set and len > 1 (byte length)
```
Token helpers: `TokenMatchRatio` (unused by matcher), `WeightedTokenMatchRatio(a,b)`: weight 1.0; noise word 0.3; 4-digit 19xx/20xx year 0.5; = matchedWeight/totalWeight of tokens of A found in set(B). `HasStrongMatch(a,b)`: any token of A that is not noise and not a year token is in B. `ContainsAllTokens(subset, superset)`.

`getFileFormatType(lf)` (uses ONLY filename `lf.Name`, plus the path for the Extras-folder rule):
1. `ValueContainsNC(name)` -> NC
2. `(?i)(?:\b|_|\d)(?:OVA|OAD|OAV)\s*\d*(?:\b|_)` -> OVA
3. `(?i)(?:\b|_)(?:SP|Specials?)\s*\d*(?:\b|_)` -> Special
4. `(?i)(?:\b|_)(?:Movie|Film|Gekijouban|Gekijō|Gekijyou)(?:\b|_)` -> Movie
5. path matches `(?i)(?:^|[/\\])(Extras?|Specials?)(?:[/\\]|$)` -> Special
6. else Unknown

### 2.9 Matcher (`scanner/matcher.go`) - the core
Per local file, run in parallel (worker per CPU). Skips files with `MediaId != 0`.

Order of attempts:
1. Matching rules from config (`Config.Matching.Rules`, regex over the FULL PATH with `.Longest()` leftmost-longest semantics; first match in map iteration order (non-deterministic) sets MediaId). Config JSON: `{"matching":{"rules":[{"pattern":"(?i)(.*)/(Mob Psycho)/(Season 1)","mediaId":12345}]},"hydration":{"rules":[...]},"logs":{"verbose":false}}`.
2. `GetParsedTitle()==""` -> unmatched "No parsed title found". `GetTitleVariations()` empty -> unmatched.
3. Build extra-title set: primary = {ParsedData.Title, folderTitle}; extra = every folder title (`GetAllFolderTitles`) not in primary. Normalize every variation; `IsExtra = variation in extra set`.
4. File signals: `fileSeason = getFileSeason(lf)`, `filePart = getFilePart(lf)`, `fileYear = getFileYear(lf)`, `fileFormat = getFileFormatType(lf)`; then for each variation, fill still-missing season/part/year from `nv.Season/Part/Year > 0`.
   - `getFileSeason`: ParsedData.Season int -> any folder's Season int -> `ExtractSeasonNumber(ParsedData.Title)` if >0 -> first folder title with season>0 -> -1.
   - `getFilePart`: same order using Part and `ExtractPartNumber`.
   - `getFileYear`: ParsedData.Year only (folder years are not used).
5. Candidate selection (perf optimization that also changes semantics): union of `TokenIndex[token]` for every significant token of every variation; if the union is empty use ALL media.
6. Score every candidate (serially), keep max:
```
titles = NormalizedTitlesCache[media.ID]; skip if none
titleScore = calculateTitleScore(variations, titles)     # best over all pairs
if titleScore < 2.0: continue
score = titleScore
(mediaSeason, seasonExplicit, seasonConf) = getMediaSeason(media, titles)
(mediaPart, partExplicit)                  = getMediaPart(titles)
seasonPartScore = calculateSeasonPartScore(...)
score += seasonPartScore
score += calculateYearScore(fileYear, media, titleScore)
baseTitleScore = calculateBaseTitleScore(variations, titles)
if baseTitleScore > 0 && seasonPartScore >= 0: score += baseTitleScore
score += calculateFormatScore(fileFormat, media)
if score > best (strictly): best = media      # tie-break: FIRST candidate encountered wins; candidate order = token-index insertion order
```
7. Accept if `bestScore >= 6.0` (`thresholdMatch`) else unmatched ("Score too low"). No ambiguity/margin check beyond this.

Constants (exact):
```
scoreTitleExact 15.0, scoreTitleDecay 5.0, scoreTitleNormalizedEq 14.0, scoreTitleTokenPerfect 12.0, scoreTitleTokenComplete 10.0,
scoreTitleTokenHigh 8.0, scoreTitleTokenMedium 5.0, scoreTitleFuzzyHigh 6.0, scoreTitleFuzzyMedium 3.0, scoreTitleBaseMatch 4.0, scoreTitleMainBonus 2.0
scoreSeasonExactMatch 5.0, scoreSeasonMismatch -8.0, scoreSeasonImplicitPenalty -3.0, scorePartExactMatch 3.0, scorePartMismatch -5.0
scoreFormatMatch 5.0, scoreFormatMismatch -5.0
scoreYearExactMatch 4.0, scoreYearCloseMatch 2.0, scoreYearMismatch -10.0
thresholdMatch 6.0, thresholdTokenHigh 0.9, thresholdTokenMedium 0.7, thresholdFuzzyHigh 0.90, thresholdFuzzyMedium 0.80,
thresholdBaseTitleFuzzy 0.85, thresholdNormalTitleLength 4
```

`calculateTitleScore`: max over (fileVariation fv, mediaTitle mt) of `compareTitles(fv,mt)`, minus 2.0 when `fv.IsExtra`; starts from bestScore 0.0.

`compareTitles(file, media)`:
```
1. EqualFold(file.Original, media.Original):
     s = 15.0; if len(file.Original) < 4 { s -= 5 } else { s += complexityBonus(file.Tokens) }; if media.IsMain { s += 2 }; return s
2. file.Normalized == media.Normalized:
     s = 14.0; same short/complexity logic using len(file.Normalized); + main bonus; return
3. tokenScore = compareTokens(file.Tokens, media.Tokens)
     if tokenScore >= 12.0 { return tokenScore + (media.IsMain ? 2 : 0) }
4. fuzzy = EfficientDice(file.Normalized, media.Normalized)     # bigram Sorensen-Dice
     if fuzzy >= 0.90 { return 6.0 + (fuzzy-0.90)*5 + main bonus }
     if fuzzy >= 0.80 { return 3.0 + (fuzzy-0.80)*5 + main bonus }
5. scaled = fuzzy*5
     if tokenScore > scaled { return tokenScore + main bonus }
     if media.IsMain && (scaled > 2.5 || HasStrongMatch(file.Tokens, media.Tokens)) { return scaled + 2 }
     return scaled
```
Note `len()` is BYTE length in Go; use `.len()` (bytes) in Rust for parity.

`compareTokens(fileTokens, mediaTokens)`: `fileSig/mediaSig` = significant tokens (fallback to all tokens if none).
```
if set(fileSig) == set(mediaSig) (mutual containment):
     s = 12.0; if len(fileSig)==1 && len(fileSig[0]) < 4 { s -= 5 } else { s += complexityBonus(fileSig) }; return s
if min(len(fileSig), len(mediaSig)) >= 2 and one contains all of the other: return 10.0
ratio = WeightedTokenMatchRatio(fileSig, mediaSig)
if ratio > 0 && !HasStrongMatch(fileSig, mediaSig): return 0
if ratio >= 0.9 return 8.0; if ratio >= 0.7 return 5.0; return ratio*5.0
```
`complexityBonus(sig)`: >=3 tokens -> 3.0; ==2 -> 1.0; else 0. (The exact-match path computes it from `GetSignificantTokens(tokens)`.)

`getMediaSeason(media, titles) -> (season, explicit, confidence)`:
1. `media.GetPossibleSeasonNumber()` (max over season-bearing synonyms + english + romaji, using `ExtractSeasonNumber`) > 0 -> (season, true, 1.0).
2. first title with `IsMain && Season > 0` -> (season, true, 1.0).
3. non-main titles: `withSeason/total` = confidence, season = first non-main title's season -> (season, false, confidence) if any.
4. over all media titles (raw strings incl. non-Latin): count of `ExtractSeasonNumber>0`, first such season -> (season, false, count/len).
5. (-1, false, 0).
`getMediaPart(titles)`: first main title with Part>0 -> (part,true); else first non-main -> (part,false); else (-1,false).

`calculateSeasonPartScore(fileSeason, filePart, mediaSeason, mediaSeasonExplicit, conf, mediaPart, mediaPartExplicit)`:
```
if fileSeason>0 && mediaSeason>0:
    equal: +5 ; else explicit: -8 ; else -8*conf
elif fileSeason>1 && mediaSeason<=0: -3
elif fileSeason==1 && mediaSeason<=0: +1
elif fileSeason<=0 && mediaSeason>1 && mediaSeasonExplicit: -3          # (non-explicit: 0)
if filePart>0 && mediaPart>0: equal +3 ; else explicit -5 ; else -2.5
elif filePart>0 && mediaPart<=0: -1
elif filePart<=0 && mediaPart>0: explicit -2 ; else -1
```
`calculateYearScore(fileYear, media, titleScore)`: 0 if no fileYear or no media StartDate.Year; equal -> `4*min(1, titleScore/6)`; |diff|<=1 -> `2*min(1,titleScore/6)`; else `-10`.
`calculateBaseTitleScore`: over pairs with non-empty `Normalized`: identical Normalized -> return 4.0 immediately; else Dice >= 0.85 -> max(4.0*dice). (It compares `Normalized`, not `CleanBaseTitle`, despite the doc.)
`calculateFormatScore(fileFormat, media.Format)`: Unknown or no media format -> 0; OVA file: media in {OVA, SPECIAL} +5, media in {TV, TV_SHORT} -5; Special file: same sets; Movie file: media MOVIE +5, TV/TV_SHORT -5; NC -> 0.
Ignored-synonym filtering (`getIgnoredSynonyms`) exists but is disabled (map always empty).

EfficientDice (`efficient_dice.go`): lowercase; bigrams over runes; empty+empty=1.0; one empty=0.0; if a string has 1 rune, its single "gram" is that rune; multiset intersection (min counts); `2*intersection/(len(A)+len(B))` where lens are multiset sizes. (adrg/strutil's version used elsewhere differs slightly; see gotchas.)

### 2.10 Legacy matcher (`useLegacyMatching`, off by default)
Per title variation: best match vs all English titles, all Romaji titles, and season-containing synonyms using Levenshtein (min distance), Sorensen-Dice or Jaccard (unigram) per `Algorithm`; take best of the three, then best over variations; Levenshtein path then computes a final SD rating; accept if rating >= `Threshold` (default 0.5). Not worth porting.

### 2.11 Hydrator (`scanner/hydrator.go`, `media_tree_analysis.go`)
Groups matched files by MediaId (unmatched group 0 removed), max 100 groups concurrently; inside a group files are processed with a parallel-for but the media-tree part is mutex-guarded. Rate limiter for Animap: 20 per 5s. For each `lf` (media `M`, `episode = -1`):
```
0. hydration rules (config): first rule whose file/regex matches: set Metadata.Episode (supports "$1" substitution and "calc(a+b)" via simple integer expression evaluator, "{calc(..)}" in aniDbEpisode), AniDBEpisode, Type; done.
1. Type = main; episode = parsed ParsedData.Episode via StringToInt (decimals truncated), else -1
2. if lf.IsProbablyNC():                       # NC regexes on original with episode title/release group masked
       Episode=0, AniDB="", Type=nc
       if episode>-1: Episode=episode; if ExtractNCType(name) finds OP/ED: AniDB = "OP"+n / "ED"+n
       done
3. if lf.IsProbablySpecial():                  # SP|OAV|OVA|OAD|ONA + optional number, "OVA"/"ONA" delimited, S00E, OVA/ONA/OAV/OAD glued
       Type=special
       if M.format==MOVIE: Episode=1, AniDB="1", Type=main
       elif episode>-1:
            if episode > M.currentEpisodeCount: Episode = episode - current ; AniDB = "S"+that      # "ep14 of a 13 ep show" -> S1
            else: Episode = episode ; AniDB = "S"+episode
       else: Episode=1, AniDB="S1"
       done
4. if M.format==MOVIE: Episode=1, AniDB="1"; done
5. if episode > -1 && (episode <= M.currentEpisodeCount || M.totalEpisodeCount == -1):
       if episode==0: Episode=0, AniDB="S1"  (Anilist counts ep 0; AniDB does not); done
       else Episode=episode, AniDB=episode; done
6. if episode > current && M.total == 1: Episode=1, AniDB="1"; done                # movie split into files
7. if episode == -1 && current == 1: Episode=1, AniDB="1"; done
8. if episode == -1: Type=special, Episode=1, AniDB="S1"; done                     # unnumbered file of a multi-episode show
9. episode > current (absolute numbering) and ForceMediaId==0:
     9a. tryPartRelativeNormalization(lf, episode, mId)     # animap metadata for M
         firstEp = metadata.episodes["1"]; require firstEp.episodeNumber > 1 && firstEp.absoluteEpisodeNumber - firstEp.episodeNumber > 1
         minPart = firstEp.episodeNumber; maxPart = minPart + metadata.mainEpisodeCount - 1
         if minPart <= episode <= maxPart: relative = episode - (minPart-1) -> Episode/AniDB = relative; done
     9b. fetch media tree (prequels/sequels graph) once per group; MediaTreeAnalysis; getRelativeEpisodeNumber(episode)
         success: Episode = relative, AniDB = relative, lf.MediaId = the branch's media id  (file is REASSIGNED to the right season entry)
         failure/no tree: diff = episode - M.currentEpisodeCount; Episode=diff; AniDB="S"+diff; Type=special
10. episode > current with ForceMediaId != 0 (torrent analyzer): metadata of forced media; same formulas using firstEp.absoluteEpisodeNumber / part range; relative<1 -> keep episode; MediaId = ForceMediaId
```
Also note `*media.Format` is dereferenced unconditionally in Go (panics -> file unmatched); treat missing format as non-movie in Rust.

MediaTreeAnalysis (`media_tree_analysis.go`):
```
tree = FetchMediaTree(all)                 # AniList relations walk (section 6.3)
for each media in tree (parallel, rate limited): md = Animap.GetAnimeMetadata(anilist, id); require md.episodes["1"]
    mainCount = md.mainEpisodeCount; if mainCount == 1 && media.currentEpisodeCount > 1: mainCount = media.currentEpisodeCount   # anidb lists movie-like single ep
    firstEp = md.episodes["1"]
    usePart = firstEp.episodeNumber > 1 && firstEp.absoluteEpisodeNumber - firstEp.episodeNumber > 1
    branch{ minPartAbs = usePart ? firstEp.episodeNumber : 0 ; maxPartAbs = usePart ? minPartAbs+mainCount-1 : 0
            minAbs = firstEp.absoluteEpisodeNumber ; maxAbs = minAbs + mainCount - 1 ; total = mainCount ; noAbsFound = (firstEp.abs == 0) }
getRelativeEpisodeNumber(abs):
   branch = first branch where (minPartAbs>0 && maxPartAbs>0 && minPartAbs<=abs<=maxPartAbs [isPart=true]) or (minAbs<=abs<=maxAbs)
   if none: fallback - sort branches by air date of episode "1" (parse YYYY-MM-DD, drop unparsable); assign sequential absolute ranges starting at 1
            (min = prev.max+1 ; max = min+total-1); find the branch containing abs; relative = abs - (min-1)
   isPart ? relative = abs - (minPartAbs-1) : relative = abs - (minAbs-1) ; return (relative, branch.media.ID)
```
Discrepancy handling used later when building entries (`library/anime/entry.go: FindDiscrepancy`): `diff = anilist.currentEpisodeCount - animap.mainEpisodeCount`; 0 -> none; <0 -> AniDBHasMore; ==1 && animap has "S1" -> AniListCountsEpisodeZero (progressOffset +1 when an episode-0 file exists); >1 && has S1 and S2 -> AniListCountsSpecials; else none.

### 2.12 Locked / ignored / unmatched
- `Locked`: user pinned the match; with `SkipLockedFiles` the scanner does not re-parse/re-match the file, it merges the stored LocalFile (path must still exist). Bulk lock only locks files with `MediaId != 0` ("else refreshing the library will ignore them").
- `Ignored`: file is hidden from library/unmatched; with `SkipIgnoredFiles` also retained as is. `collection.go` splits `UnmatchedLocalFiles = MediaId==0 && !Ignored` and `IgnoredLocalFiles`.
- Actions (`handlers/localfiles.go: HandleUpdateLocalFiles`): `lock` -> Locked=true; `unlock`; `ignore` -> MediaId=0, Ignored=true, Locked=false; `unignore` -> Ignored=false, Locked=false; `unmatch` -> MediaId=0, Locked=false, Ignored=false; `match` -> MediaId=id, Locked=true, Ignored=false.
- Unmatched: `MediaId == 0`, listed in summary with per-file logs.
- Scan summary (`library/summary/scan_summary.go`): log-per-file events (comparison, matched, failed, metadata normalized/zero/NC/special/main, tree fetched/failed, panic, debug). `GenerateSummary` => `{id, groups:[{id, mediaId, mediaTitle, mediaImage(cover large), mediaIsInCollection, files:[{id, localFile, logs}]}], unmatchedFiles:[...]}` persisted after each scan.

---------------------------------------------------------------------------------------------------

## 3. Season and keyword helpers (`util/comparison/filtering.go`, `matching.go`)

### 3.1 `ExtractSeasonNumber(val)` (lowercases first; first hit wins, in this order)
1. `season\s*(\d+)`
2. `\bs0?(\d{1,2})(?:e\d|$|\s|\.)` and 0 < n < 20
3. `(\d+)(?:st|nd|rd|th)\s+season`
4. Roman numerals: first `ignoredRomanNumRegex = \b((?:act|arc|chapter|saga|hen|part|cour))[\s._:-]+(i{1,3}|iv|vi?i?i?|ix|x)\b` is replaced by `$1` (removing the numeral), then patterns `[\s.](i{1,3}|iv|vi?i?i?|ix|x)(?:\s|$|[:,.]|['\'])` and `[\s.](...)[.\s]*(?:s\d|e\d|part)`; map ii..ix -> 2..9 (i and x ignored)
5. trailing number `(?:^|\s)(\d{1,2})\s*$` with 2 <= n <= 10 and NOT preceded by `(?:part|cour|specials?|sp|movie|ova|ona|oad)\s*\d{1,2}\s*$`
6. `(?:第)?(\d+)\s*期`
7. `\b(first|second|...|tenth)\s+season\b` -> 1..10
8. -1
Go `regexp` has no lookaround, so these are RE2-compatible; the Rust `regex` crate accepts them as-is (`(?i)` and named groups `(?P<x>)` fine).

### 3.2 Other predicates
- `ValueContainsSeason(v)`: lowercased; false if contains 第; false if `ValueContainsSpecial`; true if contains "season" or matches `\d(st|nd|rd|th) [Ss].*`.
- `ValueContainsSpecial(v)`: any of `(?i)(^|(?P<show>.*?)[ _.\-(]+)(SP|OAV|OVA|OAD|ONA) ?(?P<ep>\d{1,2})(-(?P<ep2>[0-9]{1,3}))? ?(?P<title>.*)$`, `(?i)[-._( ](OVA|ONA)[-._) ]`, `(?i)[-._ ](S|SP)(?P<season>(0|00))([Ee]\d)`, `[-._({[ ]?(OVA|ONA|OAV|OAD)[])}\-._ ]?` (this last one is case-sensitive).
- `ValueContainsIgnoredKeywords(v)`: `(?i)^\s?[({\[]?\s?(EXTRAS?|OVAS?|OTHERS?|SPECIALS|MOVIES|SEASONS|NC)\s?[])}]?\s?$`.
- `ValueContainsBatchKeywords(v)`: `(?i)[({\[]?\s?(EXTRAS|OVAS|OTHERS|SPECIALS|MOVIES|SEASONS|BATCH|COMPLETE|COMPLETE SERIES)\s?[])}]?\s?` (unanchored).
- `ValueContainsNC(v)`: any of 7 regexes (`ncRegex1..7`): `OP|NCOP|OPED`, `ED|NCED`, `TRAILER|PROMO|PV` + number, `OTHER(S)` + number, `CM|COMMERCIAL|AD` + number, `CREDITLESS|NCOP|NCED|OP|ED`, `- ?(Opening|Ending)`; each of shape `(?i)(^|(?P<show>.*?)[ _.\-(]+)\b(KEYWORDS)\b ?(?P<ep>\d{1,2}[a-z]?)? ?([ _.\-)]+(?P<title>.*))?` (see file for exact text).
- `ExtractNCType(name)` -> ("OP"|"ED"): tries ncRegex1 then ncRegex6 (keyword group index 3: OP/NCOP/OPED -> "OP"; ED/NCED -> "ED"; CREDITLESS skipped), then ncRegex2 -> "ED", then ncRegex7 (`opening` -> OP, `ending` -> ED).

### 3.3 String metrics (`util/comparison/matching.go`, via `github.com/adrg/strutil/metrics`)
- Levenshtein: case-insensitive, all costs 1. Used for torrent title distance (`TorrentMetadata.Distance`) and the auto-downloader `res < 4` check.
- Sorensen-Dice: adrg default (n-gram size 2, case-insensitive) in autodownloader (`FindBestMatchWithSorensenDice`, threshold `ComparisonThreshold = 0.8`) and legacy matcher; scanner uses its own `EfficientDice`.
- Jaccard: NgramSize=1, case-insens (legacy matcher only). Jaro-Winkler exists but unused.
- `EliminateLeastSimilarValue(arr)`: if len>=3, drop the element whose summed SD to all others is smallest (unused in matching).
- Rust: `strsim` (levenshtein, sorensen_dice, jaro_winkler) or `textdistance`; port EfficientDice by hand for parity (multiset bigrams).

---------------------------------------------------------------------------------------------------

## 4. Media player "now playing" matching

Files: `mediaplayers/mediaplayer/repository.go` (polling, completion), `library/playbackmanager/{playback_manager,progress_tracking,utils,manual_tracking}.go`, `library/anime/localfile_wrapper.go`.

1. Player backends (VLC HTTP, MPC-HC HTTP, MPV IPC socket, IINA via mpv) are polled by `Repository.StartTracking()`: initial delay 3 s (`StartRefreshDelay`), then 1 s (`RefreshDelay`), up to 5 retries (`MaxRetries`) on errors ("player closed" if the video was completed or watch-continuity is on and 2nd failure). Status is normalized to `PlaybackStatus{CompletionPercentage(0..1, clamped), Playing, Filename, Path, Filepath, Duration(ms), CurrentTimeInSeconds, DurationInSeconds}`. VLC gives only `meta.filename` (filename, no directory) for both Filename and Filepath; MPC-HC gives `File` and `FilePath`; MPV gives `Filename` + `Filepath` from IPC properties. MPC-HC returns Duration==0 -> "not ready"; MPV requires IsRunning and Duration != 0.
2. State machine: `filename == "" || filename != status.Filename` -> emit `TrackingStarted` (skip completion check on that iteration), reset `completed=false`; `CompletionPercentage > 0.8` (`completionThreshold`, strict) and not yet completed -> emit `VideoCompleted` once; every tick emit `PlaybackStatus`.
3. Linking a file to an entry (`getLocalFilePlaybackDetails(path)`):
   ```
   path = NormalizePath(status.Filepath)                      # lowercase on Windows only, backslashes -> /
   lf = first stored local file with lf.NormalizedPath == path
   if none: lf = first with NormalizePath(lf.Name) == path      # VLC only supplies a filename
   if none: error "local file not found"; if lf.MediaId == 0: error "not been matched"
   listEntry = AniList collection entry for lf.MediaId (else error)
   wrapperEntry = LocalFileWrapper(all lfs).entry(lf.MediaId)
   ```
   No fuzzy/title matching at playback time: it is a lookup against the ALREADY-scanned local files (so episode/media were resolved by the scanner). On failure the player is cancelled and an error toast is sent.
4. Progress number: `epProgressNum = wrapperEntry.GetProgressNumber(lf)` (`Episode+1` if the entry has a file with episode 0 else `Episode`). On `VideoCompleted`, if auto-update is enabled: skip if `listEntry.progress >= epProgressNum`; else `UpdateEntryProgress(mediaId, epProgressNum, totalEpisodes)`. Platform side (`platforms/anilist_platform`): total = `media.GetTotalEpisodeCount()` or -1 -> treated as 0; if progress >= total (total>0) status = COMPLETED; progress clamped to total; if the media is currently in the REPEATING list keep status REPEATING; then GraphQL `SaveMediaListEntry(mediaId, progress, status)`.
5. Next episode: `FindNextEpisode(lf)` = main file with `Episode == lf.Episode + 1` (appended to player queue if `AutoPlayNextEpisode` and no playlist).
6. Stream playback (`handleStreamingTrackingStarted`): media id + episode number come from the stream request rather than a file; manual tracking (`manual_tracking.go`) lets the user assert (mediaId, episodeNumber), emitting state every 3 s and updating progress when confirmed.
7. Filler/Discord: out of scope.

---------------------------------------------------------------------------------------------------

## 5. Torrent search-result matching, batch detection, resolution/group parsing

### 5.1 Where the "smart search" logic lives
Seanime core does NOT implement torrent query building or result filtering itself: it hands provider extensions (JS plugins run in goja, e.g. Nyaa/AnimeTosho) a `Media` + options and the extension does the smart search: `SEA/internal/extension/hibike/torrent/types.go` (`AnimeSmartSearchOptions{Media, Query, Batch, EpisodeNumber, Resolution, AnidbAID, AnidbEID, BestReleases}`; `Media{ID, IDMal, Status, Format, EnglishTitle, RomajiTitle, EpisodeCount, AbsoluteSeasonOffset, Synonyms(only those satisfying ValueContainsSeason), IsAdult, StartDate}`). Core-provided helpers exposed to extensions via `$scannerUtils` (`SEA/internal/goja/goja_bindings/scanner_utils.go`) are the reusable pieces (below). Extension repo: not included in the clone (`internal/extension_repo/builtin.go` only registers built-ins).
- `$scannerUtils.buildSearchQuery(title)`: `NormalizeTitle` -> denoised title, else clean base, else normalized; `sanitizeForSearch` = replace `[()[\]{}|"'~*?\\^!]` with space and collapse spaces.
- `buildSeasonQuery(title, season)`: base as above; season<=1 -> base; else `(base S02 | base S2 | base Season 2 | base 2nd Season)`.
- `buildPartQuery(title, part)`: part<=1 -> base; else `(base Part N | base Part <Roman 2-9> | base <ordinal> Cour)`.
- `buildSmartSearchTitles(titles[])`: per title: season (first `ExtractSeasonNumber>0`), part (first `ExtractPartNumber>0`), add denoised, clean-base, and prefix before `:` or ` - ` when prefix length >= 5 (each sanitized, deduped case-insensitively) -> `{titles, season, part}`.
- Simple search (no smart support): query = `util.CleanMediaTitle(romaji)` = remove ` - `->space, `: ! ' ; * ( ) [ ]`, trim.

### 5.2 Core search flow (`torrents/torrent/search.go`)
```
providers = "id1,id2" list (first = main). Smart search requires main provider CanSmartSearch; secondary providers fall back to simple search.
animeMetadata = Animap(media) (cached). queryMedia.AbsoluteSeasonOffset = metadata.GetOffset() = firstEp.absoluteEpisodeNumber - 1 (0 if none)
anidbAID = mappings.anidbId ; anidbEID = metadata.episodes[str(episodeNumber)].anidbEid
run providers concurrently; error only if the MAIN provider errors
torrents = bestReleases first, then others; empty InfoHash := Name; dedupe by InfoHash
for each torrent: md = habari.Parse(name) (cache 100 entries by name); Distance = min Levenshtein(md.Title, media.GetAllTitles()) else 1000
sort: IsBestRelease first, then Seeders desc
previews (smart only): one per torrent (below)
cache: key "m{mediaId}-{query}-{episode}-{resolution}-{bestReleases}-{batch}" (smart) or "s{mediaId}-{query}" (simple); TTL 1 min on miss, 5 min if media RELEASING, else global GcTime
```
`GetAllTitles()` on BaseAnime (`api/anilist/media_helper.go`) = romaji, english, and (only if >1 synonyms) synonyms satisfying `ValueContainsSeason`.

### 5.3 Preview / batch detection (`createAnimeTorrentPreview`)
```
parsed = habari.Parse(torrent.Name)
isBatch = torrent.IsBestRelease || torrent.IsBatch
          || (!media.IsMovieOrSingleEpisode() && (len(parsed.EpisodeNumber) > 1 || len(parsed.EpisodeNumber) == 0))
     # IsMovieOrSingleEpisode: total episodes == 1.  ValueContainsBatchKeywords is deliberately commented out.
torrent.IsBatch |= isBatch ; fill ReleaseGroup <- parsed.ReleaseGroup, Resolution <- parsed.VideoResolution if empty
if isBatch: Preview{Episode:nil}
if torrent.EpisodeNumber == -1 && len(parsed.EpisodeNumber)==1: torrent.EpisodeNumber = int(parsed.EpisodeNumber[0])
if torrent.Confirmed: torrent.EpisodeNumber = searchOpts.EpisodeNumber       # provider guaranteed it (may be absolute)
if EpisodeNumber == -1 && movie/single-episode: 1
if animeMetadata present:
    if 0 <= torrent.EpisodeNumber && torrent.EpisodeNumber > media.currentEpisodeCount: torrent.EpisodeNumber -= metadata.GetOffset()   # absolute -> relative
    isProbablySameEpisode(parsed.EpisodeNumber, searchEpisode, offset) = exactly one parsed number and (n == searchEpisode || n == searchEpisode + offset)
    if same: build Episode from Animap (`anime.NewEpisode`), display title fallback parsed title; else Preview{Episode:nil}
```
Resolution filter values offered to users: `hibiketorrent.Resolutions = ["1080","720","540","480"]`. `util/parsing.go: NormalizeResolution` maps text containing 4k/2160 -> 2160p, 2k/1440 -> 1440p, 1080, 720, 540, 480, 360, 240, 144 (`ExtractResolutionInt` similarly); tests in `util/comparison/filtering_test.go` (`TestExtractResolutionInt`, `TestNormalizeResolution`).

### 5.4 Torrent file -> episode (`torrents/analyzer/analyzer.go`)
A mini scanner over files inside a torrent: files -> `NewLocalFile(path, "")`; MediaTree of the target media -> `MediaContainer` -> `Matcher` (no logger) -> if `ForceMatch` set every MediaId to the target -> `FileHydrator{ForceMediaId}` (section 2.11 step 10). Selection: `GetCorrespondingMainFiles()` = files whose MediaId == media.ID and Type main; `GetMainFileByEpisode(n)` by `Metadata.Episode`.

### 5.5 Auto-select (`torrents/autoselect/*`)
- `shouldSearchBatch(media)`: FINISHED and not movie and end date (if fully known) > 14 days ago.
- Per provider (max 3): loop profile resolutions in order until results; smart search for batch first (if allowed), `validateBatchResults`: `maxSeeders >= 15 || count > 2`, else retry non-batch; when a valid batch is found also add single-episode results. Dedupe by info hash.
- Filtering (`comparison.go: filterCandidates`): exclude terms (substring on lowercased name), best-release only/never, required language/codec/source via parsed fields or `containsBoundedTerm` (alnum-boundary match), min seeders, min/max size (only if size>0), multi-audio/multi-subs (`containsMultiOrDual`: audio terms/subtitles containing "multi","dual","dub"), batch preference (only/never).
- Scoring (`calculateScoreBreakdown`): `priority` = resolution rank `100 - 10*i`, provider `5 - i`, release group `50 - 5*i`, codec (video or audio term or name) `40 - 5*i`, source `30 - 5*i`, language `20 - 2*i` (`i` = index in the profile list, first match only); `bonus` = multi audio +/-15, multi subs +/-10, batch +/-20, best release +/-20 (best release counts only if seeders == -1 or > 2). Sort: priority desc, bonus desc, score desc, seeders desc (stable). Cached-torrent boost: cached torrents with `score >= 0.7 * topScore` first, then uncached, then low-quality cached. Files: try top 3 torrents, analyze up to 3.
- Seeder count semantics: -1 = unknown.

### 5.6 Auto-downloader torrent-to-rule matching (`library/autodownloader/autodownloader.go`)
`torrentFollowsRule`: provider match -> release group (case-insens equality, profile inheritance) -> resolution (`ExtractResolutionInt(Normalize(..))` equality; empty parsed resolution fails when a filter is set) -> title match -> additional terms (comma = OR inside one term, all terms AND) -> excluded terms -> constraints -> profile checks -> season/episode match.
- Title "contains": lowercase `parsed.Title` or torrent name contains the rule's comparison title.
- Title "likely": (1) parse the comparison title (brackets removed) with habari; if it has a title AND a season number, and Levenshtein(torrentTitle, comparisonTitleWithoutSeason) `< 4` -> match. (2) Else compare torrent title (variations `"T Season N"`, `"T SN"`, `"T Nth Season"` when torrent season > 1) with the media's titles by Sorensen-Dice; match if best rating `> 0.8`.
- `isSeasonAndEpisodeMatch`: more than one parsed episode number -> reject; no episode number -> accept as episode 1 only if the media has 1 current episode or is a movie; custom absolute offset or Animap offset (`> 0`) subtracts when episode > media current count; reject episode > current count when not absolute; with `EnableSeasonCheck` and a "likely" title, a torrent season > 1 must equal the comparison title's season; `recent` episode type rejects episodes <= watched progress; `selected` type requires membership.
- Test tables: `library/autodownloader/comparison_test.go` (`TestComparison`, `TestComparison2`, `TestComparison3`) contain many (torrent name, expected title/season/episode match) rows.

---------------------------------------------------------------------------------------------------

## 6. AniList data structures and GraphQL

### 6.1 Endpoint / rate limits
`constants.AnilistApiUrl = https://graphql.anilist.co`. The scanner limiter is `limiter.NewAnilistLimiter()` = 5 requests / 10 s (`util/limiter`, other tries commented). Media-fetch enhanced path uses 20/s limiters for MAL/Animap. Queries live in `api/anilist/queries/anime.graphql` and `entry.graphql`; generated Go client at `api/anilist/client_gen.go`, models `models_gen.go`.

### 6.2 Queries the matching depends on (exact text in `SEA/internal/api/anilist/queries/anime.graphql`)
- `AnimeCollectionWithRelations($userName)`: `MediaListCollection(userName, forceSingleCompletedList: true, type: ANIME){ lists{ status name isCustomList entries{ id score(format: POINT_100) progress status notes repeat private startedAt{year month day} completedAt{year month day} media{ ...completeAnime } } } }`. `AnimeCollection` is the same with `...baseAnime` and also `createdAt updatedAt`.
- `CompleteAnimeById($id)`: `Media(id:$id, type: ANIME){ ...completeAnime }`. `BaseAnimeById`, `BaseAnimeByMalId($id)`: `Media(idMal:$id, type: ANIME)`.
- Fragments:
```graphql
fragment baseAnime on Media {
  id idMal siteUrl status(version: 2) season type format seasonYear bannerImage episodes synonyms isAdult countryOfOrigin meanScore description genres duration
  trailer { id site thumbnail }
  title { userPreferred romaji english native }
  coverImage { extraLarge large medium color }
  startDate { year month day } endDate { year month day }
  nextAiringEpisode { airingAt timeUntilAiring episode }
}
fragment completeAnime on Media {   # same fields (order differs) PLUS:
  relations { edges { relationType(version: 2) node { ...baseAnime } } }
}
```
- Airing/schedule: `AnimeAiringSchedule($ids,$season,$seasonYear,$previousSeason,...)` and `AnimeAiringScheduleRaw($ids)` use `fragment animeSchedule on Media { id idMal previous: airingSchedule(notYetAired:false, perPage:30){nodes{airingAt timeUntilAiring episode}} upcoming: airingSchedule(notYetAired:true, perPage:30){nodes{...}} }` with `onList: true`. `ListRecentAnime` queries `Page.airingSchedules(notYetAired, sort: TIME_DESC, airingAt_greater/lesser)`.
- Progress write: `mutation UpdateMediaListEntryProgress($mediaId:Int,$progress:Int,$status:MediaListStatus){ SaveMediaListEntry(mediaId:, progress:, status:){ id } }` (`entry.graphql`); planning-list add uses `UpdateMediaListEntry(status: PLANNING, progress 0, score 0)`.
- Search: `ListAnime`/`ListAnimeAll` (`Page.media(type: ANIME, search, sort, status_in, season, seasonYear, format, genre_in, tag_in, averageScore_greater, format_not: MUSIC)`).

### 6.3 Enums and relation semantics
- `MediaFormat`: TV, TV_SHORT, MOVIE, SPECIAL, OVA, ONA, MUSIC. `MediaStatus`: FINISHED, RELEASING, NOT_YET_RELEASED, CANCELLED, HIATUS. `MediaRelation` used: PREQUEL, SEQUEL, SPIN_OFF, ALTERNATIVE, PARENT (flattening) and PREQUEL/SEQUEL (tree walk).
- `FetchMediaTree` (`api/anilist/media_tree.go`): recursive walk starting from a `CompleteAnime`; adds itself to `tree` and cache; keeps edges with `relationType in {SEQUEL, PREQUEL}` AND `node.status != NOT_YET_RELEASED` AND `node.format in {TV, TV_SHORT, ONA, OVA, MOVIE, SPECIAL}` AND not already in tree; fetches each edge node via `CompleteAnimeByID` (cache first, rate limited) in parallel and recurses. The `rel` argument (`all|sequels|prequels`) is passed down (prequel edge -> only prequels next, sequel -> only sequels) but NOT actually used in the edge filter (both directions are always followed). Result: the whole franchise chain of prequels/sequels regardless of start point (cycles broken by `tree.Has`).
- `CompleteAnime.GetCurrentEpisodeCount()`: episodes else -1; if nextAiringEpisode.episode > 0 => that episode - 1.
- Collection helpers: `GetListEntryFromAnimeId(id)`, `GetAllAnime()` (dedupe by media id) in `api/anilist/collection_helper.go`.

---------------------------------------------------------------------------------------------------

## 7. Metadata provider (Animap / AniDB) the hydrator needs (`api/animap/animap.go`, `api/metadata/types.go`, `api/metadata_provider/provider.go`)
- Endpoint: `GET {InternalMetadataURL}/entry?anilist_id=<id>` (or `mal_id=`), where `constants.InternalMetadataURL` is base64 of `https://anime.clap.ing` (`constants/constants.go`). Falls back to AniZip in `provider.go` for some paths. Cached ~30 min.
- `AnimeMetadata{Titles{en,ro,...}, Episodes map[string]EpisodeMetadata, EpisodeCount, SpecialCount, Mappings{anidbId, anilistId, malId, thetvdbId, ...}}`. Episode map keys: AniDB episode strings "1".."N" for main episodes, "S1".. for specials, also "C1", "T1", "O1" etc. `EpisodeMetadata{AnidbId, TvdbId, Title, Image, AirDate(YYYY-MM-DD), Length, Summary, Overview, EpisodeNumber, Episode(string key), SeasonNumber, AbsoluteEpisodeNumber, AnidbEid, HasImage}`.
- `GetOffset()` = `episodes["1"].absoluteEpisodeNumber - 1` (0 if missing or abs==0). `GetMainEpisodeCount()` = `EpisodeCount`.
- Without this service the hydrator degrades to: relative = absolute - previous seasons' totals is impossible; the code marks such files as special `S{diff}`. A Rust port that has no Animap must compute offsets from the AniList prequel chain itself (sum of prior TV entries' episode counts) or use another mapping DB (AniDB/TVDB via anime-lists / Fribb).

---------------------------------------------------------------------------------------------------

## 8. Test fixtures / cases to port as Rust unit tests

Habari (offline, best golden data)
- `HAB/test/data.json` (218 golden Metadata objects), harness `HAB/test/habari_test.go`. `HAB/test/failing.json` (skip).
- `HAB/parser_title_test.go` (24 cases), `parser_episode_test.go`, `parser_season_test.go` (S01E02, 01x02, ranges, ordinals), `parser_keywords_test.go`, `tokenizer_test.go`, `token_manager_test.go`, `utils_test.go` (number-like, resolution, ordinal helpers).

Seanime pure-logic tests (no network)
- `SEA/internal/library/scanner/title_normalization_test.go` (`TestNormalizeTitle`: 14 cases with Normalized/CleanBase/Denoised/season/part, e.g. "Mushoku Tensei II Part 2" -> "mushoku tensei ii", base "mushoku tensei", season 2, part 2; "Persona 4 The Animation" -> "persona 4" base "persona"; "One Piece Episode 1000" -> "one piece 1000" base "one piece").
- `SEA/internal/library/scanner/title_normalization_bench_test.go`.
- `SEA/internal/library/scanner/matcher_test.go`: `TestSeasonSignalsIgnoreQualifiedRomanNumerals` (Diamond no Ace Act II), `TestIgnoredSynonyms`, `TestGetFileFormatType` (~20 path cases for OVA/Special/Movie/NC/Extras folder), `TestMatcher_applyMatchingRule`. `TestMatcher1/2/3` iterate many (paths -> expected AniList id) rows (86 Eighty Six, Frieren 154587, Mob Psycho 100 III 140439, JJK 2nd Season 145064 vs 113415, Dungeon Meshi 153518, Violet Evergarden 21827, Flying Witch 21284, Durarara 6746, HIGH CARD 135778, ...): these need AniList fixtures (gitignored), so rebuild the minimal media objects (titles, synonyms, format, startDate) by hand.
- `SEA/internal/library/scanner/hydrator_test.go`: `TestFileHydrator_applyHydrationRule`, `TestFileHydrator_evaluateCalcExpressions`, `..._WithCalcExpressions` (pure), plus `TestFileHydrator_HydrateMetadata` rows (86 Part 2 abs ep 20-23 -> 131586; Danmachi S04P02 E12/E22 -> 155211; Muri ja Nakatta S01E13/14 -> 199112 with anidb 1 vs anilist 5; Revue Starlight S00E05 movie -> 113024; Kimetsu Hashira Geiko-hen S05E01v2 -> 166240).
- `SEA/internal/library/scanner/media_tree_analysis_test.go`: (mediaId, absolute -> expected relative): 86 Part 2 (131586) 23 -> 12; Oshi no Ko S2 (150672) 12 -> 1; Re:Zero (21355) 51 -> 1. Needs Animap data; port `getRelativeEpisodeNumber` with hand-built branches.
- `SEA/internal/library/scanner/scan_shelving_test.go`, `scan_test.go`, `media_fetcher_test.go`.
- `SEA/internal/util/comparison/filtering_test.go` (`TestValueContainsSeason`, `TestExtractSeasonNumber` (JJK season 2, "Spy x Family 2nd Season", "Overlord III"=3, "Diamond no Ace Act II"=-1, "Attack on Titan Part II"=-1...), `TestValueContainsSpecial`, `...IgnoredKeywords`, `...BatchKeywords`, `TestValueContainsNC` (NCOP, "One Piece - 1000 - NCOP", "Himouto.Umaru.chan.S01E02.1080p.BluRay.Opus2.0.x265-smol" false), `TestExtractResolutionInt`, `TestNormalizeResolution`) and `matching_test.go` (Levenshtein/Dice best match, `EliminateLeastSimilarValue`).
- `SEA/internal/library/anime/localfile_helper_test.go`: `TestLocalFile_GetTitleVariations` (exact expected variation lists, e.g. "Bungou Stray Dogs 5th Season/Bungou Stray Dogs/[SubsPlease] Bungou Stray Dogs - 61 ..." -> [title, "... 5th Season", "... Season 5", "... S5", "... S05", "... 5"]), `_Includes` (Boku no Hero Academia FINAL SEASON), `GetFolderTitle`, `GetParsedTitle`, `IsInDir`, `IsAtRootOf`, `Equals`; `localfile_test.go` (`NewLocalFile` parsed data); `localfile_wrapper_test.go` (`TestLocalFileWrapperEntryProgressNumber` episode-0 offset).
- `SEA/internal/library/anime/entry_test.go`, `entry_download_info_test.go` (discrepancy handling: episode 0 / specials).
- Torrents: `SEA/internal/torrents/autoselect/autoselect_test.go` (filter, sort, cached prioritization, bounded-term source token), `search_test.go` (`TestShouldSearchBatch`, resolution fallback, batch fallback), `SEA/internal/torrents/torrent/repository_test.go` (search cache TTL, provider selection, previews), `SEA/internal/library/autodownloader/comparison_test.go` + `autodownloader_test.go` (title/season/episode matching from torrent names).
- Playback: `SEA/internal/library/playbackmanager/playback_manager_test.go` (needs mocks), `SEA/internal/mediaplayers/*/..._test.go`.
- Fixture wrapper for reference: `SEA/internal/library/scanner/test_wrapper_test.go`, `SEA/internal/testutil/`, `SEA/internal/testmocks/media_builders.go` (builders for BaseAnime/CompleteAnime in tests: good template for Rust test builders).

---------------------------------------------------------------------------------------------------

## 9. Gotchas and quirks worth knowing

1. `ParsedData.Title` is habari's `FormattedTitle` (may include "(2012)" or "Movie 11") not `Title`. The `(year)` inside gets picked up again by `ExtractYear` on the title variations (paren year first).
2. All string lengths in scoring (`len(x) < 4`, token length `<= 5`, `len(token) > 1`, `len(fileSig[0]) < 4`) are BYTE lengths in Go. `normalizeString` removes every non [a-z0-9 ] char, so after normalization strings are ASCII-only; the only non-ASCII lengths are in `Original` (exact-match short check) and `IsMostlyLatinString`.
3. Candidate order affects ties (strict `>`), and Go map iteration order affects nothing here except matching-rule selection and `NormalizedMediaFromAnilistComplete` (map -> slice, so candidate order is random per run; the token index preserves that random order). For deterministic Rust tests use a stable order (e.g. collection order) and sort ties by media id.
4. `comparison.Compare*` helpers build `make([]*T, len(vals))` then `append`, leaving `len(vals)` leading nil entries; `FindBest*` only works because nils sort first. Do not port that; implement a plain max/min scan.
5. `FindBestMatchWithLevenshtein(&m.Title, ...)` in torrent search uses the un-normalized title (only lowercase compare).
6. `GetPossibleSeasonNumber` takes MAX over season-ish titles; `getMediaSeason` calls it first and marks it explicit (confidence 1.0) even when it came from a synonym.
7. `FetchMediaTree` ignores its `rel` filter; relation flattening for matching (`NormalizedMediaFromAnilistComplete`) uses a different (wider relation, narrower format) filter from the tree walk (only SEQUEL/PREQUEL but wider formats incl. ONA/TV_SHORT).
8. The hydrator can REASSIGN `lf.MediaId` (absolute numbering resolved to a sibling season), and can flip a matched file to `special` with `AniDBEpisode = "S{diff}"` when the tree/Animap is unavailable.
9. `Episode 0` semantics: hydrator stores Episode 0, AniDB "S1"; progress number is `Episode+1` everywhere when any file in the entry is episode 0 (`GetProgressNumber`, `GetUnwatchedLocalFiles`).
10. Sorensen-Dice: scanner uses multiset-bigram `EfficientDice` (single-rune strings get one 1-gram); auto-downloader/legacy use adrg/strutil `metrics.SorensenDice` (n=2, case-insens). Verify adrg's edge cases (strings shorter than n) against the Rust crate you choose if you need identical autodownloader thresholds.
11. Media-player `CompletionPercentage` threshold is strict `> 0.8`; first status tick after a filename change never emits `VideoCompleted`.
12. `IsValidMediaFile` prefix check is effectively a no-op on full paths; filter `._*` by filename in Rust.
13. The Go regexes use RE2 features only, so the Rust `regex` crate works; watch for `(?i)` scoped flags in `ignoredKeywordsRegex` etc., and `\b` semantics on Unicode (Rust `\b` is Unicode-aware by default; Go's is ASCII: use `(?-u:\b)` or ASCII classes for parity in `seasonPattern*`, `partPattern*`, `yearStandaloneRegex`).
14. Rust habari port: avoid the `goto tokensLoop` restarts by re-running the pass until a fixpoint; all token lookups by UUID are O(n) in Go; use index-based arena with stable ids.
