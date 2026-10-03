# Taiga core (non-GUI) functionality inventory

Source root: `/tmp/claude-0/-home-user-seiton/f21d0a57-114d-56b8-8c23-6c07fd686596/scratchpad/ref/taiga` (abbrev `T/`).
All paths below are relative to `T/src/` unless prefixed otherwise.

Tags: [MAL] MyAnimeList-specific, [KITSU] Kitsu-specific, [ANILIST] AniList-specific, [WIN] Windows-only mechanism (with cross-platform idea), [V1] only in legacy tree, [V2] only in new tree.

---------------------------------------------------------------------------------------------------

## 0. Which tree is the "full-featured app"?

- **`src/v1/` (legacy, Win32 C++, wchar_t) is the full-featured app.** It has: torrent/RSS feed system + filters + archive, Discord RPC, mIRC (DDE), HTTP share, Twitter settings keys (dead - see below), statistics, anime folders per-anime + file monitor, update checker, seasons browser, scripting language for share formats, streaming-provider URL/title patterns, play next/random/last, Kitsu/MAL/AniList services, offline history queue, confirmation queue, XML data files. `T/src/v1/ui/` is the Win32 UI.
- **`src/` top-level (new, Qt6 "v2", `taiga/ track/ media/ sync/ base/ gui/ compat/`) is an in-progress rewrite.** It is smaller (~11.5k lines non-GUI). It implements: media detection (Windows-only polling), recognition (Anitomy v2 + normalized-title cache + relations), update session state machine (countdown/confirm/on-close), library scanning + play next/random, SQLite DB (`media.sqlite`), sync queue with retry/reconcile, AniList/Kitsu/MAL services (AniList is the default), history table, export to MD/XML, JSON settings/accounts/session. It has **no** torrent/RSS feeds (only `base/rss.hpp` data structs remain), no Discord/mIRC/HTTP sharing, no folder watching, no stats page, no update checker, no streaming-provider URL patterns, no Twitter. `compat/` migrates v1 XML (`settings.xml`, `history.xml`, `anime.xml`) into v2 stores.
- `T/src/v1` does NOT contain `ui/dlg` sources fully for reading here beyond what is listed, but all non-GUI logic is present.
- Deps are git submodules, **empty in this clone** (`T/deps/{anisthesia,anitomy,anime-relations,nstd,semaver,utf8proc}`). I fetched `players.anisthesia` and `anime-relations.txt` (master) from GitHub into `scratchpad/deps_fetch/` for reference. `src/resources/deps.qrc` embeds `deps/anisthesia/data/players.anisthesia` as `:/players.anisthesia`.
- Reference API docs shipped: `T/docs/reference/{anilist-api.graphql, kitsu-api.apib, myanimelist-api.json, myanimelist-auth.html}`.
- App identity: org `erengy`, domain `taiga.moe`, app name `taiga`, single-instance via `QSharedMemory` + `QLocalServer` (v2) / named mutex + window class `TaigaMainW` (v1).

---------------------------------------------------------------------------------------------------

## 1. Media player detection

### 1.1 Overall flow (v2) - `track/media.cpp`, `track/media.hpp`, `track/media_player.cpp`
- `Detection` (QObject singleton `track::media::detection()`): polls on a `QTimer` every `track.detection.interval` ms (default 3000; UI range 1-60 s). `#ifdef Q_OS_WINDOWS` only - **on other OSes `poll()` is a no-op and `isPlayerFocused()` returns true** ("no way to tell yet").
- On each poll: `anisthesia::win::GetResults(enabled_players, accept_all_media_proc, results)`. If none/failure -> `reset()` (clears current player/media/episode, emits `currentEpisodeChanged(nullopt)`).
- Window stickiness: prefer the result whose window handle equals the previously tracked `currentWindowHandle_`, else `results.front()`.
- All `Media.information` entries of all media of the result are flattened, then `extractMediaFields`:
  - `File` -> first non-empty wins; `Url` -> last wins; `Title` -> first non-empty wins; `Unknown` (= window title) -> always overrides title ("prefer window title over page title reported via UI Automation"); `Tab` ignored.
- `resolveEpisode`: if a file path exists -> `recognition::parseFileInfo(QFileInfo)` (Anitomy on filename, then parent-dir fallback), and require `isVideoFile` (Anitomy tagged a `FileExtension`, which only happens for known video container extensions) else discard. If no file -> parse the title string with Anitomy. Empty -> discard.
- Then `recognition::identify(episode)` -> anime id (or `kUnknownId`), stored in `Episode::animeId`.
- Episode-change detection: changed if no current, or animeId differs, or the list of `Episode` element values differs. Emits `currentEpisodeChanged(optional<Episode>)`.
- `setCurrentEpisodeAnimeId(id)`: manual "Set as now playing..." override (media menu `matchNowPlaying`); re-emits.
- `isMediaIdentified`, `getCurrentFile/Player/Media/Episode` accessors.
- Enable/disable: `track.detection.enabled` (default true). Disabled -> timer stop + reset.
- Players enabled filter (`getEnabledPlayers`): web-browser type players are excluded unless `recognition.streaming.enabled` (default **false**); any player whose name (case-insensitive) is in `recognition.mediaPlayers.disabled` (JSON array) is excluded.
- Players data loaded once from embedded `:/players.anisthesia`; TODO: user override file in data dir (v1 supported override, see 1.4).
- **[WIN]** Whole mechanism. Cross-platform idea: Linux -> MPRIS over D-Bus (`org.mpris.MediaPlayer2.*`, `xesam:url`, `xesam:title`, `PlaybackStatus`, gives real play/pause), also `/proc/<pid>/fd` scan for open video files (equivalent of anisthesia `open_files`), X11/Wayland window titles are limited; macOS -> AppleScript/`MediaRemote`/Accessibility APIs, `lsof -p` for open files; Windows -> keep anisthesia approach (or `windows` crate). For browsers: MPRIS is exposed by Chromium/Firefox on Linux (title + URL of media playing); on Windows/macOS a browser extension or UI Automation/AppleScript tab title.

### 1.2 Anisthesia (external lib, deps/anisthesia) - behaviour known from data file + API usage
Implementation source is not in this clone (submodule empty); GitHub raw fetch of its sources failed (404s). From `players.anisthesia` + README + usage in `track/media.cpp`, `v1/track/media.cpp`:
- API: `ParsePlayersData(string, vector<Player>)`, `ParsePlayersFile(path, ...)`, `win::GetResults(players, media_proc, results)`; `Result{player, window{handle,...}, media[]}`; `Media{information[]}` where `MediaInfo{type: File|Tab|Title|Url|Unknown, value}`; `PlayerType::{Default, WebBrowser}`.
- Detection strategies per player (data file field `strategies:`): `open_files` (enumerate open file handles of the process, keep media files - **[WIN]** NtQuerySystemInformation/handle enumeration), `window_title` (regex over the window title; first non-empty capture group is the media title, `^`-prefixed alternatives that match with no capture = "player idle"), `ui_automation` (browsers: read address-bar URL + tab titles via Windows UI Automation -> emits `Url`, `Tab`, `Title`). A window matches a player when its window class name (`windows:`) and process executable name (`executables:`) both match (entries beginning with `^` are ECMAScript regexes, else literal, case-insensitive).
- Media filtering callback `media_proc` (Taiga accepts all).

### 1.3 Player data file `players.anisthesia` (43 entries; copy at `scratchpad/deps_fetch/players.anisthesia`)
Format (tab-indented, `#` comments): 
```
Name
\twindows:      (window class names, ^regex allowed)
\t\tClassName
\texecutables:  (process names without .exe, ^regex allowed)
\t\tname
\tstrategies:
\t\topen_files
\t\twindow_title:
\t\t\t<regex with (capture) for media title>
\ttype:
\t\tweb_browser        (omitted for normal players)
```
Players: 5KPlayer, Ace Player HD, ALLPlayer, Baka MPlayer, BESTplayer, bomi, BS.Player, DivX Player, GOM Player, Haruna, Kantaris, KMPlayer, Kodi, Light Alloy, Media Player Classic, MPC Qute Theater, Memento, Miro, MPC-BE, MPC-HC, MPCSTAR, MPDN, mpv, mpv.net, MV2Player, PotPlayer, SMPlayer, Splash, SPlayer, UMPlayer, VLC media player, WebTorrent Desktop, Winamp, Windows Media Player, Zoom Player; browsers (type web_browser, strategy `ui_automation` + `window_title`): Brave, Google Chrome, Internet Explorer, LibreWolf, Microsoft Edge, Mozilla Firefox, Opera, Waterfox.
- Note: no Linux/macOS process names beyond incidental (vlc, mpv, smplayer, haruna, kodi have same exe names on Linux but window class names are Windows/Qt/GTK specific).

### 1.4 Legacy detection flow (v1) - `v1/track/media.cpp`, `v1/taiga/timer.cpp`
- `MediaPlayers::Load()`: players from resource `IDR_PLAYERS` merged with user file `data/players.anisthesia` (same-name entries override, others added). Failure -> error dialog.
- `CheckRunningPlayers()` every `recognition/general/detectioninterval` s (default 3): results; keep previous window first (`std::rotate`) if an anime is currently recognized; first result for which a title can be extracted wins; sets `title_changed_` when title differs.
- Setting gates (`GetEnabledPlayers`): per-player enabled (`recognition/mediaplayers/player[@name,@enabled]`), `recognition/mediaplayers/enabled` (default true) for Default type, `recognition/streaming/enabled` (default false) for web browsers.
- `GetTitleFromDefaultPlayer`: for each media info: `File` -> normalized path; if "update only inside library" (`account/update/outofroot`) and library folders nonempty and file outside -> mark invalid; if valid video ext -> check `IsValidAnimeType` (Anitomy anime type not OP/ED/preview etc) -> title = full path; audio extensions (aac aiff flac m4a mka mp3 ogg wav wma) -> invalid; `Title/Unknown` -> window title accepted only if no invalid file seen.
- `GetTitleFromWebBrowser`: collects Tab/Title/Url; normalizes titles (strip common browser junk: titles equal to URL host, `http(s)://...` titles, "Blank Page", "InPrivate", "New Tab", "Private Browsing", "Private browsing", "Problem loading page", "Speed Dial", "Untitled"; suffixes " - Crashed", " - Network error", " - Audio muted", " - Audio playing"); if an anime is already recognized and the page title (or one of the tabs) equals the previously seen page title, reuse the previous title (so background tab changes do not break tracking); else require `IsValidAnimeType`, then map through the streaming-provider table (1.5); no provider match => not accepted.
- Timers (`v1/taiga/timer.cpp`, 1 s master tick via `SetTimer`): detection (3 s default), media/update timer (`account/update/delay` default 120 s, non-repeating, enabled only while player running && (not `checkplayer` or player is foreground) && episode not yet processed), anime-list refresh 60 s, history/queue check 5 min, library rescan 30 min (disabled when folder watching enabled), memory (image cache free) 10 min, stats 10 s (only while stats dialog visible), torrents check 60 min default (`rss/torrent/options/checkinterval`, only when autocheck enabled).
- Transitions (`ProcessMediaPlayerStatus/Title`): player closed & recognized -> `EndWatching` (announce stop over HTTP, clear Discord), and if "wait for player close" (`account/update/waitplayer`) -> `UpdateList` now; title changed -> same. Not recognized -> `OnRecognitionFail` UI; balloon settings `program/notifications/balloon/{recognized,notrecognized,format}`; `account/update/gotonowplaying` (+`...not`) navigate UI.

### 1.5 Streaming-site detection (v1 only) - `v1/track/media_stream.cpp`, `v1/track/media_stream.h`
Applies to web-browser players only. URL (scheme stripped) is regex-searched against provider `url_pattern`; the provider must be enabled (`recognition/streaming/providers/<name>`, all default true; master switch `recognition/streaming/enabled` default false). Title is then regex-*matched* (full) with `title_pattern`; first non-empty capture group = title; if pattern matches with only empty captures -> title cleared (player idle). Per-provider cleanup applied after.
Providers (name | URL regex | title regex | cleanup):
- AnimeLab | `animelab\.com/player/` | `AnimeLab - (.+)`
- Anime Digital Network | `animedigitalnetwork.fr/video/[^/]+/[0-9]+` | `(.+) - streaming -.* ADN` | replace " : " -> " - "
- Anime News Network | `animenewsnetwork\.(?:com|cc)/video/[0-9]+` | `(.+) - Anime News Network` | remove ` \((?:s|d)(?:, uncut)?\)`
- Bilibili | `bilibili.tv/[^/]+/play/[0-9]+` | `(.+) - Bilibili`
- Jellyfin Web App | `^.+/web/(?:index\.html)?#!/video` | `Jellyfin|(.+)`
- Plex Web App | `^app\.plex\.tv/desktop|^[^/]*?plex\.tv/web/|^localhost:32400/web/|^\d{1,3}(\.\d{1,3}){3}:32400/web/|^plex\.[a-z0-9-]+\.[a-z0-9-]+|^[^/]*[a-z0-9-]+\.[a-z0-9-]+/plex` | `Plex|(?:▶ )?(.+)` | remove " · "
- Roku Channel | `therokuchannel\.roku\.com/watch/.+` | `Watch (.+) Online for Free \| The Roku Channel \| Roku` | ` S(\d+):E(\d+) ` -> ` S$1E$2 `
- Tubi | `tubitv\.com/tv-shows/.+` | `Watch (.+) - Free TV Shows \| Tubi` | same S/E fix
- Veoh | `veoh\.com/watch/` | `Watch Videos Online \| (.+) \| Veoh\.com`
- VIZ | `viz\.com/watch/streaming/[^/]+-(?:episode-[0-9]+|movie)/` | `(.+) // VIZ`
- VRV | `vrv\.co/watch/` | `(.+) - Watch on VRV` | ": EP " -> " - EP "
- Wakanim | `wakanim\.tv/[^/]+/v2/catalogue/episode/[^/]+/` | `(.+) (?:auf|on|sur) Wakanim\.TV.*` | `(?:Episode (\d+)|Film|Movie) - (?:ENGDUB - )?(.+)` -> `title - Episode N`
- Yahoo View | `view.yahoo.com/show/[^/]+/episode/[^/]+/` | `Watch .+ Free Online - (.+) \| Yahoo View`
- YouTube | `youtube\.com/watch` | `YouTube|(?:▶ )?(.+) - YouTube`
- Settings keys also exist for Crunchyroll, Funimation, Hidive (`recognition/streaming/providers/...`) but no pattern in code (services removed/dead). Most listed services are defunct - port should treat the table as a configurable data file and add current ones (Crunchyroll, HIDIVE, Netflix, etc.).
- When streaming: Anitomy `allowed_delimiters = " "` only (so hyphens in titles are not split), no path parsing, and episode matching skips merged-title lookups (see 2.3).
- **v2 gap:** v2 `track/media.cpp` does NOT apply any provider table for browsers - it just parses whatever anisthesia yields as title (this is a regression/incomplete; page titles like "Foo Ep 3 - YouTube" would fail or mis-parse).
- Cross-platform: same regex table works for any source of (URL,title) pairs (MPRIS `xesam:url`, browser extension, etc.).

### 1.6 Update decision / "update when X% watched" - IMPORTANT: **Taiga has no percentage-watched logic**
Taiga never reads playback position. It uses **elapsed time** since detection ("delay", default 120 s, clamp 10-3600 s in v2) and optionally "on player close".

#### v2 (`track/update_session.cpp/.hpp`, `track/update_decision.cpp/.hpp`, `track/update_state.hpp`, `track/update_trigger.hpp`)
- `UpdateSession` (QObject, `track::updateSession()`): 1 s `QTimer` (`Qt::PreciseTimer`) counts ticks (`elapsed_ += 1s`; skipping a tick = pause).
- Per-media session reset when the new episode is not "same media" (`isSameMedia`: anime id unchanged unless previous was unidentified, and same Episode element list): resets elapsed, snapshots settings `delay_`, `trigger_`, `pauseWhenUnfocused_`, clears paused/dismissed/committed/notified flags.
- `paused_ = pauseWhenUnfocused_ && !detection.isPlayerFocused()` (setting `track.update.pauseWhenUnfocused`, default false) - "out of focus ~ not playing".
- `outsideLibrary_` = `track.update.libraryOnly` (default false) && library folders non-empty && current file not under any library folder.
- `decideUpdate(episode, item, entry, outsideLibrary)` -> `{Action, Reason}`:
  - outsideLibrary -> Deny/OutsideLibrary
  - watched number = highest of episode range if >0, else 1 if `episode_count == 1`, else none; none or `> episode_count` (when count known) -> Deny/InvalidEpisode
  - completed (status Completed && !rewatching) OR number < watched OR (number == watched && episode_count != 1) -> Deny/AlreadyWatched
  - lowest number in range > watched+1 -> **Confirm/SkipsAhead** (user must confirm updates that skip episodes)
  - else Allow.
- Phases (`UpdateState::Phase`): Idle, Denied, Countdown (remaining seconds, `paused` flag), WaitingForClose, Confirming, Committed, Cancelled.
  - Allow: dismissed -> Cancelled; `remaining = delay - elapsed > 0` -> Countdown; else if trigger == OnPlayerClose -> WaitingForClose (commit on media close); else commit.
  - Confirm: dismissed ? Cancelled : Confirming; once `elapsed >= delay` and not yet notified -> emit `confirmationRequested` (main window shows tray balloon "Confirm list update" if window not active).
  - Deny -> Denied.
- `accept()` (user clicks accept, e.g. to skip countdown / confirm) commits unless decision Deny; `cancel()` sets dismissed.
- `onMediaClosed`: stop timer; if WaitingForClose -> commit; if Confirming and `elapsed >= delay` -> keep asking (state stays); else reset.
- `commit(item)`: `anime::list::save(entryWithEpisodeWatched(item, entry, number))`; state Committed stays until next media.
- Settings: `track.update.delay` (120), `track.update.trigger` (`afterDelay`|`onPlayerClose`), `track.update.libraryOnly`, `track.update.pauseWhenUnfocused`.
- Entry mutation on watch (`media/anime_list_utils.cpp: entryWithEpisodeWatched`): `watched_episodes = n`; n==1 && no start date -> start = today; n == episode_count (known) -> completed date = today if unset; if rewatching && final -> `rewatching=false; rewatched_times++`; final -> status Completed; else if not rewatching -> status Watching.

#### v1 (`v1/media/anime_util.cpp`, `v1/media/library/queue.cpp`)
- `StartWatching` (on recognition): add to list if absent; set play status Playing; set anime folder from episode folder if under library root; fetch metadata if score/synopsis missing; if `delay == 0 && !waitplayer` update immediately.
- Otherwise the media timer (delay seconds, `account/update/delay`) fires -> announce (Discord/HTTP/mIRC) then `UpdateList` unless `waitplayer` (then updates when player closes/title changes).
- `IsUpdateAllowed`: not already processed; timer not still ticking (unless forced); not Completed unless rewatching; `account/update/outofrange` option: deny if lowest ep > watched+1 or highest < watched+1; `IsValidEpisodeNumber(number,total,watched)`: number in [0,total], `number >= watched`, and `number != watched` unless total==1.
- `UpdateList`: marks episode processed; if `account/update/asktoconfirm` (default true) -> **ConfirmationQueue** (modal via `ui::OnHistoryProcessConfirmationQueue`: IDYES=update keeping status, IDCANCEL=update+change status, IDNO=skip) else `AddToQueue`.
- `AddToQueue(item, episode, change_status)`: builds `QueueItem`: episode = highest of range; start date = today if ep==1 && no start date; finish date = today if ep==total && none; mode Add if not in list (forces status change) else Update; rewatching final ep -> `enable_rewatching=false`, `rewatched_times+1`; status -> Completed if ep==total>0; else Watching if not currently Watching or ep==1 and not rewatching.
- Other v1 options: `account/update/checkplayer` (only count time while player is the foreground window), `account/update/outofroot` (library-only).
- `LinkEpisodeToAnime` (manual identify): sets episode anime id, adds to list, adds the failed title as **user synonym** and persists (`Meow.UpdateTitles`, settings save).

---------------------------------------------------------------------------------------------------

## 2. Anime recognition / title parsing

### 2.1 Anitomy usage (`deps/anitomy` - submodule empty)
- v2 uses `anitomy.hpp` (Anitomy 2 rewrite): `anitomy::parse(string, Options) -> vector<Element{kind,value}>`; `ElementKind` values used: `Title, Season, Episode, Type, FileExtension`, etc. Options used: `parse_episode`, `parse_episode_title`, `parse_file_checksum`, `parse_file_extension` (bools). Multiple `Episode` elements = range. Anitomy tags `FileExtension` only for known video container extensions (used as `isVideoFile`). `Type` covers OP/OPENING/NCOP/ED/ENDING/NCED/PREVIEW/PV (EpisodeType keywords) plus other anime types (TV, OVA, ...).
- v1 uses Anitomy 1: `Anitomy::options()` `allowed_delimiters`, `ignored_strings` (user setting `recognition/anitomy/ignored_strings`, `|`-separated), `parse_episode_number`, `parse_episode_title`, `parse_file_extension`, `parse_release_group`; `keyword_manager` for validating type/extension/keywords. Elements: AnimeTitle, AnimeSeason, AnimeType, AnimeYear, AudioTerm, EpisodeNumber (multi), EpisodeTitle, FileChecksum, FileExtension, FileName, ReleaseGroup, ReleaseVersion, ReleaseInformation, VideoResolution, VideoTerm, VolumeNumber.
- For the Rust port: `anitomy` crates exist (`anitomy` for v2-like, `anitomy-rs`); Seanime uses its own `go-anitomy`-derived `seanime-parser`/`filename parser` - port uses Seanime matcher per brief.

### 2.2 File/title parse entry (v2) - `track/recognition.cpp`, `track/recognition_path.cpp`
- `parse(string)` -> `Episode` (element list). `parseFileInfo(QFileInfo)`: parse file *name*; if no Title element, fallback to parent directories (`parseParentDirectories`): walk up at most 2 levels; stop at a library root or a path segment containing ':' (drive); skip invalid directory names (empty, `anime`, `download`, `downloads`, `extra`, `extras` (case-insens), or names for which Anitomy finds no Title i.e. keyword-only such as "Season 2"/"1080p"); the first skipped season-only folder's Season is recorded; the first valid directory name is parsed with Anitomy (episode/checksum/extension parsing off) to strip "[Group] Title [Info]" wrappers; adds Title (+Season if the file had none).
- v1 (`v1/track/recognition.cpp`): `Parse(filename, {parse_path, streaming_media})` splits folder from filename, sets Anitomy delimiter " " for streaming; `ExtendAnimeTitle` post-process: append " Season N" if season>1; if season>1 and episode title starts with "Part "/"Cour " append it to the title; append anime type when season>1; append " (YEAR)" when a year element exists; fractional episode numbers (contain '.') -> appended to title as " Episode X.Y" and episode number removed (so specials like 7.5 don't collide with integer episodes). `GetTitleFromPath` (parent-dir title: same rules, depth 2, strips leading library root, `[Group] Title [x]` unwrap, "01.mkv"-style bare-number filename -> episode number).

### 2.3 Matching algorithm (v2) - `track/recognition.cpp: identify`, `recognition_cache.cpp`, `recognition_normalize.cpp`, `recognition_validate.cpp`, `recognition_relations.cpp`
1. **Title cache** (`recognition::Cache`, lazily built from `anime::db.items()`, updated on `itemUpdated` signal): map `normalize(title) -> {animeId -> weight}`. Sources & weights: user synonyms (`anime_settings.synonyms`) 2.0; romaji/english/japanese titles 1.0; "romaji (YEAR)" (year of `date_started`, only if year not already in title) 0.5; service synonyms 0.5. Empty normalized titles skipped; same id keeps max weight.
2. `identify(episode)`: normalize episode Title -> lookup exact key -> candidate matches sorted by weight desc. For each candidate: skip if item missing; skip if `!isValidEpisodeType` (Anitomy Type contains op/opening/ncop/ed/ending/nced/preview/pv); if `!isValidEpisodeNumber(episode,item)`: try relation redirect (2.5) -> if redirect found, rewrite episode range and return destination id; else continue to next candidate. Else return candidate id. No candidate -> unknown (0).
3. `isValidEpisodeNumber`: episode_count < 1 (unknown) -> true; no episode number: single-episode anime true, no file extension (batch release) true, else false; number == 0 -> false (falls to redirection, lets episode 0 map via relations); else `number <= episode_count` (uses highest of range).
4. **Normalization** (`normalize()`): Roman numerals II..IX, XI..XIII -> digits (whole word, before lowercasing; skips I and X); transliterate (`@`->a, `×`->x, `꞉`->`:`, Ō/ō -> "ou", ū -> "uu", then whole-word Hepburn->Wapuro: `wa`->`ha`, `e`->`he`, `o`->`wo`); Unicode NFKC + strip ignorables/control/marks + LUMP (dash variants) + CASEFOLD via utf8proc; ordinals `first`..`ninth` -> `1st`..`9th`; season phrases (`1st season`, `season 1`, `series 1`, `s1` ... up to 6) -> digit; whole-word replacements: `&`->`and`, `the animation`->``, `the`->``, `episode`->``, `oad`/`oav`->`ova`, `specials`/`special`->`sp`, `(tv)`->``; collapse whitespace; erase punctuation (all chars <=0xFF that are not alphanumeric, and Unicode 0x2000-0x2767 symbols/stars/hearts/notes).
5. Note: v2 = exact normalized-title lookup only; there is **no fuzzy scoring** in v2.

### 2.4 Matching algorithm (v1, fuller) - `v1/track/recognition.cpp`, `recognition_score.cpp`, `recognition_validate.cpp`, `recognition_normalize.cpp`
- Data: per-anime `db_[id].normal_titles` and `trigrams`; three title maps (user / main / alternative) x two normalization levels (lookup, full) -> anime id sets.
- `Identify(episode, give_score, MatchOptions{allow_sequels, check_airing_date, check_anime_type, check_episode_number, streaming_media})`:
  1. (non-streaming) if file has episode number + episode title -> try lookup of "title + ep number + ep title" merged; if file has episode number and (no extension || has anime type) -> try "title + ep number" merged (for titles that end in numbers).
  2. Look up plain title -> candidate id set; `valide_ids` prunes candidates via `ValidateOptions(..., redirect=true)` (airing date must have started if start date known; valid anime type; episode number within range or redirectable via relations if `allow_sequels`; unknown episode count passes).
  3. If empty and folder known and `recognition/general/lookup_parent_directories` (default true) and no anime type: try parent-directory title.
  4. Resolve: redirect already set -> use if destination exists in DB (else unknown); single candidate -> it; multiple -> `ScoreTitle`; none and `give_score` -> `ScoreTitle` only to populate score list (used for "search" suggestions).
  5. Post-process: if matched but no episode number: file has extension -> ep 1; no volume -> range 1..last (finished: episode_count; airing: `GetLastEpisodeNumber`) i.e. batch treated as range.
- **`ScoreTitle`** (fuzzy): trigram (n=3, sorted, `|intersection|/max(size)`; candidate threshold >0.1) then for each title: Jaro-Winkler, normalized Levenshtein, custom score; combined `score = ((1.0*JW + 0.5*custom^0.66 + 0.3*lev^0.8 + 0.2*trigram^0.8) / 2) + bonus`; bonus +0.1 if episode year == start year, +0.1 if type matches. Keep >=0.3, top 20; **auto-accept only if best >= 1.0 and best != second**. Custom score: prefix ratio, else substring*0.9, else LCS/max_len*0.8 or common-prefix-length/min_len*0.7.
- `Search(title)`: fuzzy search used by search boxes / manual identification.
- `Normalize` levels: minimal / for-trigrams / for-lookup / full; tail-handling to keep trailing `)`/`]` for some levels.
- Directory titles: `Scanner::OnDirectory` identifies folders with **no** episode/date/type checks (`allow_sequels=false`).
- File-name validity: `IsValidFileExtension` (ext non-empty, <=4 chars, in Anitomy's valid-extension keyword list), `IsBatchRelease` (volume number present or ReleaseInformation "Batch").

### 2.5 Relations / episode redirection (anime-relations.txt) - `track/recognition_relations.cpp` (v2), `v1/track/recognition_relations.cpp`
- Data file: `data/anime-relations.txt` (v2: `<data>/anime-relations.txt`; v1: `data/db/anime-relations.txt`), from github.com/erengy/anime-relations. Copy at `scratchpad/deps_fetch/anime-relations.txt` (v1.3.0, last_modified 2026-08-03, ~543 rule lines).
- Format: sections `::meta` (`- version: x.y.z`, `- last_modified: YYYY-MM-DD`) and `::rules`; `#` comments; rule `- MALid|KitsuId|AniListId:range -> MALid|KitsuId|AniListId:range[!]`; range `N` or `N-M` or `N-?` (open = INT_MAX); id `?` unknown, `~` = repeat source id; `!` suffix = also add rule dest -> dest (same ranges) so "S2 - 14" style numbering also maps.
- Parse per active service: pick column 0=MAL, 1=Kitsu, 2=AniList; missing/`?` source id -> rule skipped; missing dest id -> source id.
- Lookup `find(id, ep)`: first rule where `ep in [src.first, src.last]`; dest ep = `dst.first + (ep - src.first)` if dest is a range, else `dst.first`; must be <= dst.last. Range input: both ends must map to the same destination id; result range {first_dest, second_dest}.
- Used from `identify` when episode number > episode_count (or 0). Loaded once per service column and cached. Update path (v1): update checker (`taiga.moe/update.php`) tells if newer relations exist (`taiga:animeRelationsLocation`, `taiga:animeRelationsModified`); download, save, `recognition/general/relations_last_modified` setting. v2: file must be present in data dir (no updater).
- Because rules key on service ids, **the port must map to AniList ids (column 3) or Seanime's ID space**; the relation data also contains MAL/Kitsu ids.

### 2.6 Synonyms/aliases
- Service synonyms (AniList `synonyms`; MAL `alternative_titles.synonyms`; Kitsu `abbreviatedTitles`) stored per anime (`anime.synonym` JSON array in v2).
- User synonyms: v2 `anime_settings.synonyms` (JSON array) ; v1 `settings.xml` `<anime><items><item id titles="a; b"/>`; added by "match now playing manually" (`LinkEpisodeToAnime`) and via UI editing. User synonyms have highest weight/priority.
- Display title override: v2 `anime_settings.display_title`; v1 `use_alternative` flag.
- AniList native title handling: if `countryOfOrigin == JP` -> `japanese` title, else native title becomes a synonym.

### 2.7 Misc parsing helpers
- Video resolution height parse (`v1/track/episode_util.cpp`): `WxH`, `###p`, bare 1080/720/480 -> height; used by feed filters.
- Torrent title pre-processing (AnimeBytes, see 7.4).

---------------------------------------------------------------------------------------------------

## 3. Library folders, scanning, play-next/random, availability

### 3.1 Root/library folders
- v2 `library.folders` (JSON array in `settings.json`), v1 `settings.xml` `<anime><folders><root folder=""/>`. UI: add/remove via `QFileDialog` (`gui/settings/settings_page_library.cpp`). Paths compared case-insensitively.
- `isInsideLibraryFolders(path)` (v2, `track/scanner.cpp`): `QDir::cleanPath`, root gets trailing `/`, `startsWith` case-insens. v1 uses `GetNormalizedPath(GetFinalPath(root))` prefix compare.
- Per-anime folder: v2 `anime_settings.folder`; v1 `<item folder=>`. v1 auto-assigns: when a scanned directory is identified as anime X and X has no folder -> folder set; when playing a file under a library root -> folder set; `ValidateFolder` clears missing folders (and their availability).
- `library/file size threshold` v1 `anime/folders/scan/minfilesize` default 10 MiB (files smaller than this are ignored while scanning).
- Media player launch path `recognition/mediaplayers/launchpath` (v1): if set, `PlayEpisode` runs `player "file"`, else OS default open (`Execute`).

### 3.2 Scanner - v2 `track/scanner.cpp`
- `findEpisode(rootPath, animeId, episodeNumber)`: `QDirIterator` recursive over files; `parseFileInfo` each; must be video (Anitomy FileExtension); episode number range must contain target; `identify(episode) == animeId`; first match returned (no cache; O(n) per call).
- `findFolder(path, animeId)`: recursive dirs, first whose parsed name identifies the anime (used by "open folder"/"set folder", `gui/media/media_menu.cpp`).
- No persistent "available episodes" cache in v2 (UI probes on demand).

### 3.3 Scanner - v1 `v1/track/scanner.cpp` (full)
- `base::FileSearch` (`v1/base/file_search.cpp`): recursive `FindFirstFile` skipping hidden/system, `min_file_size`, options `skip_directories/files/subdirectories`, callbacks. **[WIN]** -> use `walkdir`/`std::fs` cross-platform.
- `OnDirectory`: parse dir name, `Identify` with all checks off; if anime has no folder set folder; if searching a target anime and matched -> `path_found`.
- `OnFile`: parse full path (parse_path), Identify with sequels/airing/type/episode checks, valid type + extension; validate episode bounds; for each episode in file's range `SetEpisodeAvailability(i,true,path)`; if searching a specific episode and it matches -> stop, remember `path_found`; if episode_number==0 stop when all episodes available.
- `ScanAvailableEpisodes(silent, anime_id, episode)`: validate all folders; search per-anime folder first (files only, subdirs on), then cached `next_episode_path` folder, then every library folder (skips missing = disconnected drives; if the anime has a folder skip directory matching). Progress UI: taskbar progress + status text.
- `ScanAvailableEpisodesQuick(anime_id)`: for each anime with an existing folder, scan just that folder (files only). Run: startup optional (`program/startup/checkeps` default false), every 30 min (`kTimerLibrary`; disabled if watching folders), after list update of an episode.
- Item local info: `available_episodes` bitmap (vector<bool>) + `next_episode_path`; `IsNextEpisodeAvailable()` = ep watched+1 available; used for highlighting, "random anime" candidates and download filters (`local_episode_available`).

### 3.4 Folder watching (v1 only, [WIN]) - `v1/base/file_monitor.cpp`, `v1/track/monitor.cpp`
- `DirectoryMonitor`: `ReadDirectoryChangesW` + I/O completion port on a worker thread, per library folder, watching subtree, filters `FILE_NOTIFY_CHANGE_FILE_NAME | DIR_NAME` (create/delete/rename), 64 KB buffer; posts window messages to the UI thread.
- `Monitor::Enable(bool)` from `anime/folders/watch/enabled` (default true): adds all library folders.
- Handling: directory renamed/removed/added -> if it was an anime's folder, update/clear folder path and rescan; new dir identified as anime -> assign folder. File added/removed -> parse+identify (all checks on), must be valid type+extension; set folder if unset; mark each episode in range (un)available with path.
- Port: `notify` crate (inotify/FSEvents/ReadDirectoryChangesW) - direct equivalent. Debounce recommended.

### 3.5 Play episode/next/last/random
- v2 `track/play.cpp`: `playEpisode(animeId, n)`: for each library folder `findEpisode` and `QDesktopServices::openUrl(file)` (default player). `nextEpisodeNumber(id)` = watched+1, wraps to 1 when > episode_count (replay completed). `randomEpisodeNumber(id)`: max = episode_count if entry Completed else watched+1 (no spoilers), clamped to episode_count if known; uniform in [1, max]; none if max<1. UI: media menu actions (Next/Last/Random/episode submenu/start new rewatch); double-click list uses next episode.
- v1 `v1/track/play.cpp` (more): `PlayEpisode` validates number; number 0 -> 1; tries cached next-episode path if it is the next episode and still exists (else marks unavailable); else scan; error status text if not found. `PlayLastEpisode`, `PlayNextEpisode`, `PlayNextEpisodeOfLastWatchedAnime` (walks queue then history newest-first for the last not-Completed anime with an episode), `PlayRandomAnime` (rescan quick if >2 min since last; candidates: in list, next episode available, status not Completed/Dropped (& not NotInList); shuffle, first playable), `PlayRandomEpisode(id)`: total = episode_count if Completed else watched+1; try up to 3 (10 if anime folder known) shuffled episodes from 1..total. `StartNewRewatch`: queue status Watching + rewatching enabled + episode 0, then play ep 1.

---------------------------------------------------------------------------------------------------

## 4. Anime database / cache

### 4.1 v2 storage - `media/anime_db.cpp/.hpp`, `resources/sql/*.sql`
- Path `<data>/media.sqlite` (QSQLITE, opened/closed around each operation, all rows loaded to memory maps at start). `meta(name,value)` table stores `version`. Created on first start, then one-time `migrateItemsFromV1/ListEntriesFromV1/SettingsFromV1`.
- Table `anime` (cache of service metadata): `id PK, title(romaji), english, japanese, synonym(JSON array), type INT, status INT, episode_count, episode_length(min), date_start TEXT, date_end TEXT ("YYYY-MM-DD" with 00 for unknown parts), image(url), trailer_id (YouTube id), age_rating INT, genres/tags/producers/studios (JSON arrays), score TEXT (0-10 float), popularity INT, synopsis, last_aired_episode INT, next_episode_time TEXT (epoch), modified TEXT (epoch of last fetch)`. INSERT OR REPLACE.
- Table `anime_list`: `id (service list-entry id) PK, media_id, progress, date_start, date_end, score INT (0-100 internal), status INT, private, rewatched_times, rewatching, rewatching_ep, notes, last_updated (epoch), pending_delete`.
- Table `anime_settings`: `id, display_title, folder, synonyms`.
- Table `history(id auto, anime_id, episode, time epoch)`.
- Table `queue(anime_id PK, dirty bitfield, time, retry_count, last_error)`.
- DB id space = active service's anime id (v2 keeps only the active service's ids; no cross-service id map - v1 had `id` per service + `source`).
- Signals: `itemUpdated/itemDeleted/entryUpdated/entryDeleted`; recognition cache and UI subscribe.
- Enums: `Status{Unknown,FinishedAiring,Airing,NotYetAired}`, `Type{Unknown,Tv,Ova,Movie,Special,Ona,Music}`, `AgeRating{Unknown,G,PG,PG13,R17,R18}`, list `Status{NotInList,Watching,Completed,OnHold,Dropped,PlanToWatch}`; constants `kMaxEpisodeCount=1900`, unknown episode count -1.
- Stored anime fields (`media/anime.hpp Details`): id, last_modified, episode_count, episode_length, age_rating, status, type, date_started, date_finished (FuzzyDate y/m/d partial), score(0-10), popularity_rank, image_url, slug, synopsis, trailer_id, titles{romaji,english,japanese,synonyms}, genres, producers, studios, tags, last_aired_episode, next_episode_time.
- List entry fields: id, anime_id, watched_episodes, score (0-100), status, is_private, rewatched_times, rewatching, rewatching_ep, date_started/completed (FuzzyDate), last_updated, notes, pending_delete.
- **Staleness** (`anime::isStale`): refetch metadata if never modified, synopsis empty, genres empty, score unknown && already aired, or age >= 1 week (finished airing) / >= 1 hour (others). `airingStatus()`: trust service FinishedAiring; unknown dates -> NotYetAired; else derive from dates vs "today in Japan" (`Asia/Tokyo`): finished if end < today, airing if start <= today. `isAiredYet`. `estimateEpisodeCount(last_known)` (<12 -> 12, <24 -> 26, <50 -> 52, else 0/unknown), `estimateEpisodeLength` (TV 24, OVA 24, movie 90, special 12, ONA 24, music 5), `estimateLastAiredEpisodeNumber` (TV only: weeks since start in JST minus 1 day; only <13 weeks; capped at episode_count), `isNsfw` (R18 or, when unknown rating, genre "Hentai"), `preferredTitle` (settings display_title, else `library.titleLanguage` romaji|english|native with fallbacks).
- Progress ratio for UI (`getProgressRatio`): unknown total -> 0.8.
- **Pruning:** `sync::invalidateAnime(id)` (404 from service): delete item+entry unless queued. `pruneMissingEntries(fetchedIds)` after full list fetch removes local entries no longer on server unless queued.

### 4.2 v1 storage (XML, all under `data/`) - `v1/media/anime_db.cpp`, `library/list.cpp`, `taiga/path.cpp`
- `data/db/anime.xml`: `<database>` of `<anime>` with `<id name="myanimelist|kitsu|anilist">`, `<source>`, slug, title, english, japanese, `<synonym>` (CDATA), type, status, episode_count, episode_length, date_start/date_end, image, trailer_id, age_rating, genres/tags/producers/studios (", "-joined), score, popularity, synopsis, last_aired_episode, next_episode_time, modified; meta version node.
- `data/user/<username>@<service>/anime.xml`: `<library><anime>` per-user list fields (id, library_id, progress, date_start, date_end, score, status, private, rewatched_times, rewatching, rewatching_ep, notes, last_updated).
- `data/user/<username>@<service>/history.xml`: `<history><items>` (watched log) + `<queue>` pending sync items.
- `data/db/image/<id>.jpg` cover images; `data/db/anime-relations.txt`; `data/feed/<base64(host)>/feed.xml` + `data/feed/history.xml` (torrent archive); `data/players.anisthesia` (override); `data/theme/`; `data/settings.xml`(`.new` write-then-rename, `.old`).
- Path base: `%APPDATA%/Taiga/data/` or `<exe dir>/data/` in portable build (`TAIGA_PORTABLE`); v2: `QStandardPaths::AppDataLocation/data` (Linux `~/.local/share/erengy/taiga/data`-style) or `<exe>/data` portable.
- Switching active service in v1 requires empty queue, confirms, then clears DB, image cache, season DB (`SetSyncActiveService`).

### 4.3 Image cache
- v2 `gui/utils/image_provider.cpp`: `<data>/cache/<service-slug>/media/<id>.<ext>` (ext from URL, default jpg); in-memory `QPixmapCache` 200 MB; load from disk async; on miss/decode failure fetch from `image_url` (retry cooldown 60 s per id); revalidate with `If-Modified-Since` when stale (non-finished-airing anime and file >= 7 days old); on HTTP 404 clear `image_url` in DB.
- v1: `data/db/image/<id>.jpg`, `ui::image_db` memory freed every 10 min, `sync::DownloadImage`.
- AniList image = `coverImage.extraLarge`; MAL = `main_picture` (large); Kitsu poster.

### 4.4 Seasons data
- No separate season DB in v2 (season browsing = a service **search** with `season+year(+type/status filter+sort)` auto-paginated; results (ids) filtered/sorted in `AnimeListProxyModel` from `session.json` filters). Default filter: current year, current season, TV.
- v1 `SeasonDatabase` (`v1/media/anime_season_db.cpp`): per-season id list in memory; `Review()` removes missing, duplicates, NSFW, and items whose `date_start` is not within the season's date interval; adds any DB item in range (so it also picks up list items); `IsRefreshRequired` if >20 items lack start date/synopsis. UI options: group by (type...), sort by, view as (tiles/list) `program/seasons/*`.
- `anime::Season` (`media/anime_season.cpp`): Winter/Spring/Summer/Fall; **AniList/Kitsu-style shifted seasons (Winter = Dec-Feb, Dec counted in next year)** (v1: MAL uses Jan-Mar/Apr-Jun/Jul-Sep/Oct-Dec) [MAL]; v2 always uses shifted seasons. `to_date_range`, `++/--`, comparison (unknown season/year sorts as future), from FuzzyDate.
- `GetUpcomingTitles` (v1): items with start date within next 7 days (used by UI "upcoming").

### 4.5 Export / import (v2 `media/anime_list_export.cpp`)
- Markdown: per status heading `# <Status>`, lines `- Title (watched/total)` sorted case-insensitive.
- XML: MAL-compatible export (`<myanimelist><myinfo>...<anime>` with `series_animedb_id`, `my_score` via `fromListScore` (0-10), `my_status` strings "Watching|Completed|On-Hold|Dropped|Plan to Watch", dates, `update_on_import` = queued). [MAL] format. (v1 `library/export.cpp` same idea.) No import.

### 4.6 Statistics (v1 only) - `v1/taiga/stats.cpp`
Anime count in list; episodes watched (progress + rewatches x episode_count); life spent watching (estimated duration x eps watched); life planned to watch (remaining eps of non-completed/dropped via `EstimateEpisodeCount` x duration); mean score; std deviation; score distribution histogram (11 buckets, /10); local data (image count/size, torrent file count/size). Recomputed every 10 s only while dialog visible.

### 4.7 History
- v2 `media/anime_history.cpp`: `history` table row added on every saved episode change (`entry.watched_episodes>0`); `add/remove/clear`, `changed` signal; UI list + clear.
- v1 `library/history.cpp`: `History::items` (anime_id, episode, time string) capped by `history.limit`; queue items moved to history when synced (`Queue::Remove(to_history=true)`).

### 4.8 List search syntax (v1 `media/anime_filter.cpp`) - used by list search box
Space-separated terms, all must match (AND): plain word matches any title/synonym/genre/tag/note (case-insens substring); `field:[op]value` with ops `= >= > <= <`: `id`, `eps`, `title`, `genre`, `producer` (studios+producers), `tag`, `note`, `type`, `season` (substring of "Winter 2020"-style), `year`, `rewatch`, `duration`, `score`, `debug:watched` (finds inconsistent entries). v2 has simpler filter combos (year/season/type/status/list status) + text.

---------------------------------------------------------------------------------------------------

## 5. Sync / service layer

### 5.1 Service abstraction
- v2 `sync/service.hpp/.cpp`: `ServiceId {Unknown, MyAnimeList, Kitsu, AniList}`, slugs `myanimelist|kitsu|anilist`; abstract `sync::Service : QObject` with `QNetworkRequestFactory api_`, `QRestAccessManager`, signals `authenticationCompleted(bool)`, `searchCompleted(params, ids)`, `listEntriesFetched()`, `transferProgress`, `errorOccurred(msg)`. Free-function facade dispatching on `currentServiceId()` (setting `sync.service`, default `anilist`): `authenticateUser, fetchAnime(id), fetchListEntries(), search(params), synchronize(), addListEntry/updateListEntry(id,dirty), deleteListEntry(id), isUserAuthenticated, willAuthenticate, animePageUrl(id), invalidateAnime, pruneMissingEntries`.
- `synchronize()` logic: if a token exists and not yet authenticated -> authenticate (then `onAuthenticationCompleted(true)` re-calls synchronize); if unauthenticated and username set -> just `fetchListEntries()` (public list read); if authenticated: if queue non-empty -> `queue.process()` **push before pull**, else `fetchListEntries()`. So local pending edits are pushed first; the full list is only pulled when the queue is empty.
- v1 `sync/service.h`, `sync/sync.cpp`: same facade + `RequestType` progress/error routing; `OnResponse` saves DB + list after fetch.
- Common HTTP (`taiga/network.cpp`): User-Agent `Taiga/<major>.<minor>`, 10 s transfer timeout (v2; v1 30 s connect timeout, max 5 redirects, gzip, cert-revocation toggle `program/general/sslnorevoke`, connection reuse), proxy (`network.proxy.{type http|socks5, host, port, username, password}`; v1 `program/proxy/*`), DDoS-protection detection: 403 + `Server: ddos-guard*`, or 429/503 + `Server: cloudflare*` -> special error message "Cannot connect to server because of DDoS protection (Server: X)".
- **No client-side rate limiting/backoff anywhere.** Only: coalescing (10 s settle timer), serial queue (one request at a time), 5-min periodic retry. Port should add its own (AniList: 90 req/min nominal, often 30 degraded; MAL/Kitsu unpublished).

### 5.2 Update queue / offline history queue (v2) - `sync/queue.cpp/.hpp`, `media/anime_list_utils.cpp`, `resources/sql/createQueue.sql`
- Local-first model: `anime::list::save(entry)` computes a **dirty-field bitmask** vs the previous entry (`Episode, Score, Status, Rewatching, RewatchedTimes, DateStarted, DateCompleted, Notes`), writes the entry to DB immediately (sets `last_updated=now`, clears `pending_delete`), appends to `history` if the episode changed, then `queue.push(animeId, dirty)`.
- Queue = one row per anime (`anime_id PK`, `dirty` OR-ed bitmask, `time` = last modification, `retry_count`, `last_error`). Pushing again merges dirty bits and refreshes time. Delete: entry gets `pending_delete=true`; `pushDelete` replaces queue row with empty-dirty marker.
- Scheduling: `push()` (re)starts a **10 s single-shot** timer ("wait for changes to settle so edits made in a row are sent together"); a **5-min periodic** timer retries failures/leftovers; `processAutomatically` requires `sync.enabled` (default true) and (authenticated or token available). Signal `queuedWhileUnauthenticated`.
- `process()`: one item at a time, **oldest `time` first**; if entry missing -> drop row; if not authenticated -> authenticate; choose op: pending_delete -> DELETE; `entry.id == 0` (no server id) -> ADD; else UPDATE (only dirty fields sent).
- Completion: `complete(success,error)` or `complete(remoteEntry)`. Failure: `retry_count++`, `last_error` saved, row kept (no exponential backoff; retried on next 5-min tick or next push). Success: `reconcile`: delete case removes local entry (unless it was re-saved while in flight -> becomes an add with id reset); update case replaces local entry with the server's returned entry **unless the entry was modified while the request was in flight (`modifiedWhileProcessing_`) - then keep local values but adopt server id**; row popped, or kept (retry reset) if modified while processing; then process next.
- **Conflict handling: none/last-write-wins by field.** Local dirty fields overwrite server; sending only dirty fields limits clobbering. On full list fetch (`fetchListEntries`) server entries overwrite local entries for anime that are **not** queued? -> NO: `updateEntries` overwrites everything fetched; but full fetch only happens when queue is empty, so no conflict. Stale local entries absent from the server are pruned (not queued).
- v1 queue (`v1/media/library/queue.cpp`, `history.xml <queue>`): items with optional fields (episode, score, status, enable_rewatching, rewatched_times, notes, date_start, date_finish) and `mode` add|update|delete, `enabled` flag; `Add()` validates (drops fields equal to current values), **merges into the previous queued item for the same anime** unless it is an add/delete (special rule: keep separate item when new item carries an episode and the previous already has one - so each watched episode stays its own history event), saves history.xml immediately, announces (HTTP), rescans availability. `Check(automatic)` processes front item: disabled/unknown removed; automatic obeys `program/general/enablesync`; not authenticated -> authenticate first; on response applies queue item to local anime (`db.UpdateItem(queue_item)`), saves list, removes item to history, continues. `Merge()` applies whole queue locally without syncing. Checked every 5 min + on changes.
- v1 also: when a queue item is applied and sync is disabled, items stay local-only.
- v1->v2 migration: `compat/history.cpp` reads `v1/user/<user>@<service>/history.xml` (`<history><items>` and `<queue>`), replays queue items into entries.

### 5.3 Auth flows
- **AniList [ANILIST]** (`sync/anilist/anilist_utils.cpp requestTokenUrl`, `anilist_auth.cpp`): OAuth **implicit grant**: open `https://anilist.co/api/v2/oauth/authorize?client_id=161&response_type=token` in the browser; user copies the access token from the redirect page into Settings > Accounts (`accounts.json anilist.token`) plus username field. `authenticateUser()` posts `Viewer` query with `Authorization: Bearer <token>`; stores `Viewer.name` and `mediaListOptions.scoreFormat` (`anilist.ratingSystem`); marks `anilist.authenticated=true`. "Invalid token" API error rewritten to "Access token has expired. Please re-authorize your account via Settings." Tokens are long-lived (1 year), no refresh. Client id 161 is Taiga's; port needs its own client.
- **MAL [MAL]** (`sync/myanimelist/myanimelist_auth.cpp`, `_utils.cpp`): OAuth2 authorization code + **PKCE with method `plain`** (64-char verifier from `A-Za-z0-9-._~`); client id `f6e398095cf7525360276786ec4407bc` (Taiga's), redirect `https://taiga.moe/api/myanimelist/auth` (server relays the code back to the app; v1 has no custom-URL-scheme handler in the tree, so the mechanism is unclear - likely the page shows the code to paste); token URL `https://myanimelist.net/v1/oauth2/token` form-encoded (`grant_type=authorization_code|refresh_token`); store access + refresh tokens; on any 401 with `WWW-Authenticate: ... error="invalid_token"` -> refresh token then **retry the original request** (`retryOnTokenExpiry`); user via `GET /users/@me` -> `name`. v2 UI only accepts manually pasted tokens (authorizationCodeUrl function exists but is not wired to UI here). Note MAL requires a client id registered by the app owner.
- **Kitsu [KITSU]** (`sync/kitsu/kitsu_auth.cpp`): OAuth2 **password grant** (`grant_type=password`, username=email or slug, password) to `https://kitsu.app/api/oauth/token` with Taiga's public client id/secret (`dd031b32...`/`54d73079...` in `sync/kitsu/kitsu.hpp`); refresh via refresh_token; then `resolveUser()` -> `GET /users?filter[self]=true` (id, name, slug, email, ratingSystem) or by `filter[slug]=<username>` for read-only public list access. Password stored in plaintext in `accounts.json` (v1: settings.xml `account/kitsu/password`). Library fetch requires numeric user id.
- Accounts store v2 `<data>/accounts.json`: `anilist.{authenticated,ratingSystem,username,token}`, `kitsu.{authenticated,accessToken,displayName,email,ratingSystem,refreshToken,userId,username,password}`, `myanimelist.{authenticated,username,accessToken,refreshToken}` (`taiga/accounts.cpp`). v1 stored these inside settings.xml under `account/...` incl. `account/kitsu/partiallibrary` and `account/kitsu/ratingsystem`.

### 5.4 AniList API specifics [ANILIST] - `sync/anilist/*`, `resources/gql/anilist/*.gql` (v1 copies in `v1/sync/anilist/*.gql` with `{mediaFields}` templating + extra `MediaSeason.gql`)
- Endpoint `POST https://graphql.anilist.co`, JSON `{query, variables}`, Bearer token header when known. HTTP 404 on `Media` -> anime removed.
- `Viewer` `{ Viewer { id name mediaListOptions { scoreFormat } } }`.
- `Media(id, type: ANIME)` -> `MediaFragment`: id, title{romaji(stylised:true), english(stylised:true), native(stylised:true)}, format, status, description, startDate/endDate{year,month,day}, episodes, duration, countryOfOrigin, trailer{id,site}, updatedAt, coverImage{extraLarge}, genres, synonyms, averageScore, popularity, tags{name,isMediaSpoiler}, studios{edges{isMain,node{name}}}, nextAiringEpisode{airingAt,episode}.
- `MediaListCollection(userName, type: ANIME) { lists { entries { ...MediaListFragment media{...MediaFragment} } } }` - one request returns the entire list (all statuses). `MediaListFragment`: id, status, `score(format: POINT_100)`, progress, repeat, private, notes, startedAt/completedAt{y,m,d}, updatedAt. No pagination in Taiga's query (relies on lists API returning all; **note: AniList caps at 500 entries per list chunk? Taiga does not chunk**).
- `MediaSearch`: `Page(page){ media(search, season, seasonYear, format, status, type: ANIME, sort: [MediaSort]) {...} pageInfo{... hasNextPage}}`; sort: text search -> `SEARCH_MATCH`; else user column (`TITLE_ROMAJI[_DESC]`, `DURATION`, `SCORE`, `FORMAT`, `START_DATE`), default `START_DATE`. Season browsing auto-paginates while `hasNextPage`.
- `SaveMediaListEntry(id?, mediaId, status?, scoreRaw?, progress?, repeat?, notes?, startedAt?, completedAt?)` - **sends only dirty fields**; `id` included when the entry already has a server id, else created (add == update). `status` derived: `REPEATING` if rewatching else mapped status (CURRENT, PLANNING, COMPLETED, PAUSED, DROPPED); score sent as `scoreRaw` 0-100 (`POINT_100`); fuzzy dates as `{year,month,day}` (zeros clear). Response returns entry+media, fed back to queue reconcile.
- `DeleteMediaListEntry(id)` (404 treated as success).
- Mapping: status CURRENT/REPEATING -> Watching (+`rewatching` flag when REPEATING), PLANNING -> PlanToWatch, PAUSED -> OnHold; media status FINISHED/RELEASING/NOT_YET_RELEASED/CANCELLED(->NotYetAired); formats TV,TV_SHORT->Tv, MOVIE, SPECIAL, OVA, ONA, MUSIC; averageScore/10 -> score; description is HTML (strip tags / `<br>`); trailer id only when site == youtube; non-JP native title -> synonym; tags exclude spoilers; studios `isMain` -> studios else producers; `nextAiringEpisode.episode-1` = last aired episode & `airingAt` next-episode epoch.
- Score formats (`anilist_ratings.cpp`): POINT_100, POINT_10_DECIMAL, POINT_10, POINT_5, POINT_3 (smileys); user's format stored; display/edit uses rating list of that system (internal always 0-100).
- Rate limit: not handled (429 -> DDoS/rate message only for Cloudflare-served responses). Errors: `errors[].message`, `validation` rewrite ("Validation error: <first>").
- Score internal scale: 0-100 everywhere (`kScoreMax=100`); conversions in each service util (`fromListScore`/`parseListScore`).
- Anime page URL `https://anilist.co/anime/<id>`.

### 5.5 MyAnimeList API specifics [MAL] - `sync/myanimelist/*`
- Base `https://api.myanimelist.net/v2`. `GET /anime/{id}?fields=...`, `GET /anime?q=&limit=100&offset=&nsfw=true&fields=` (search; v1 had 100 limit too), season `GET /anime/season/{year}/{winter|spring|summer|fall}?limit=500&offset&nsfw=true` (auto-paginates via `paging.next` offset), list `GET /users/{name}/animelist?limit=1000&offset&nsfw=true&fields=<anime fields>,list_status{comments,finish_date,is_rewatching,num_times_rewatched,num_watched_episodes,score,start_date,status,updated_at}`, update `PATCH /anime/{id}/my_list_status` (form-urlencoded; fields `num_watched_episodes`, `status` + `is_rewatching`, `score` (0-10), `num_times_rewatched`, `start_date`, `finish_date` (YYYY-MM-DD), `comments`), delete `DELETE /anime/{id}/my_list_status`. Anime fields requested: alternative_titles, average_episode_duration (seconds -> minutes), end_date, genres, id, main_picture, mean, media_type, num_episodes, popularity, rating, start_date, status, synopsis, studios, title (`animeFields()` in `myanimelist_utils.cpp`).
- Mappings: status watching/completed/on_hold/dropped/plan_to_watch; anime status currently_airing/finished_airing/not_yet_aired; media_type unknown/tv/ova/movie/special/ona/music/cm/pv/tv_special(->Special); rating g/pg/pg_13/r/r+/rx; scores x10 internal; partial dates "YYYY" / "YYYY-MM" padded with 00; `updated_at` ISO.
- Errors: `WWW-Authenticate` `error_description`; JSON `message`/`hint`; `forbidden` -> "Please set up your account via Settings."; 404 on update -> "Anime list entry does not exist."
- Rating names 0-10 ("Appalling"..."Masterpiece").
- MAL list `id` = anime id (no separate list-entry id).
- MAL has **no username-less anonymous list read** (requires auth).

### 5.6 Kitsu API specifics [KITSU] - `sync/kitsu/*`
- Base `https://kitsu.app/api/edge`, JSON:API (`Accept/Content-Type: application/vnd.api+json`). List: `GET /library-entries?filter[user_id]&filter[kind]=anime&include=anime&page[offset]&page[limit]=500&fields[anime]=...&fields[libraryEntries]=...` follows `links.next` offset; search `GET /anime?filter[text]|season|season_year|subtype|status&sort&page[limit]=20&fields[anime]` (max page 20 on server); anime `GET /anime/{id}?include=categories,animeProductions,animeProductions.producer&...`; add `POST /library-entries` (relationships anime+user; HTTP 422 "has already been taken" treated as idempotent success); update `PATCH /library-entries/{entryId}`; delete `DELETE /library-entries/{entryId}` (needs entry id). Fields: progress, ratingTwenty (0-20; `null` to clear), status (current, completed, on_hold, dropped, planned), reconsuming, reconsumeCount, startedAt, finishedAt (ISO datetime), notes, private.
- Kitsu status map for anime: current/finished/tba/unreleased/upcoming; subtypes TV/special/OVA/ONA/movie/music; age ratings G/PG/R/R18; averageRating (0-100 string) /10; rating systems `simple` (awful/meh/good/great), `regular` (0.5 stars), `advanced` (0.5-star with 20-step) [KITSU].
- v1 partial library: `filter[since]=<last_synchronized - 1day>` incremental fetch (`account/kitsu/partiallibrary` default true) [KITSU].
- Score sort default `-user_count` for season browsing.
- Kitsu user page/profile URL used for username ("profile URL" in v1 UI); `slug` is the username.

### 5.7 Sync UI events (non-GUI logic, v2 main window)
- Status bar messages per queue processing; toast "X is queued for update." when queued while unauthenticated; "Anime removed from database: title" on 404 invalidation; tray balloon for confirmation request; tray badge Success/Error by recognized/unrecognized.
- v2 `Queue::changed` etc.

---------------------------------------------------------------------------------------------------

## 6. History, search, seasons, share/announce

### 6.1 Search
- Service-backed text search (`sync::search(SearchParams{text, year, season, type, status, sort, sortOrder})`) results inserted into DB and returned as ids (`searchCompleted`). Local list search box filters (title/synonyms/genre etc.). v1 fuzzy `Meow.Search(title)` for "search similar" and manual match dialogs.
- Session persistence `<data>/session.json`: list sort/column/view mode, search filters (base64 JSON), window geometry/splitters (Qt-specific; port should keep its own).

### 6.2 Share/announce (v1 only) - `v1/taiga/announce.cpp`, `v1/link/{http,discord,mirc}.cpp`, `v1/taiga/script.cpp`, `v1/base/atf.cpp`
Global toggles `program/general/enablesharing` (default true). Private anime (`GetMyPrivate`) never announced unless forced. Trigger points: media timer fires (after `update delay`) -> Discord+HTTP+mIRC; stop watching -> HTTP (`playstatus=stopped`) + Discord clear; queue add with episode -> HTTP (`playstatus=updated`); app exit -> HTTP stop + Discord clear.
- **HTTP** (`announce/http/{enabled,url,format}`): POST `application/x-www-form-urlencoded` to URL with format string (values url-encoded). Default format `user=%user%&name=%title%&ep=%episode%&eptotal=$if(%total%,%total%,?)&score=%score%&picurl=%image%&playstatus=%playstatus%`. Empty data (stop) sends POST with empty URL data? (Clear: `Send(url, {})` returns false with empty data - stop uses the format with playstatus). Fire-and-forget.
- **Discord Rich Presence** (`announce/discord/{enabled,groupenabled,timeenabled,usernameenabled,applicationid}`; application id `379871385176244224`; library `discord-rpc`): details = anime title (<=64 chars); state = `$if(%episode%,Episode %episode%$if(%total%,/%total%) )` + optional `$if(%group%,by %group%)` (<=64); large image = anime image URL (or key "default"), large text = title; small image key = service slug (`anilist|kitsu|myanimelist` assets), small text = "<user> at <Service>" or just service; `startTimestamp = now - update delay` if time enabled (so the elapsed clock counts from start of watching); button "View Anime" -> service anime page URL. Cleared on stop/exit. Update only when episode recognized. Port: `discord-rich-presence` crate (needs its own Discord application id + asset keys) [cross-platform IPC pipe/socket].
- **mIRC** (`announce/mirc/{enabled,service,mode,channels,format,useaction,multiserver}`) [WIN] via **DDE** (`FindWindow("mIRC")`, DDE service default "mIRC", topics `CHANNELS`/`COMMAND`): builds `/msg #chan text` or `/describe #chan text` (`useaction` default true), `/scon -a` prefix if multi-server; channel modes: active (channel marked `*` in mIRC's channel list), all, custom (`#kitsu, #myanimelist, #taiga` split on ` ,;`, `#` auto-added). Default format uses mIRC color codes (`\003 04`...). Port idea: IRC not worth it; skip or use generic webhook/Discord webhook/Slack.
- **Twitter**: settings keys exist (`announce/twitter/{enabled,format,oauth_token,oauth_secret,reply_to,user}`), default format `$ifequal(%episode%,%total%,Just completed: %title%$if(%score%, (Score: %score%)) %animeurl%,$ifequal(%episode%,1,Started watching: %title% %animeurl%))`, OAuth 1.0a helper `v1/base/oauth.cpp` exists but **no announce-to-Twitter code path** is present in `announce.cpp` (dead/removed). Skip.
- Balloon/tray notification format `program/notifications/balloon/format` default `$if(%title%,%title%)\n$if(%episode%,Episode %episode%$if(%total%,/%total%) )$if(%group%,by %group%)\n$if(%name%,%name%)`.

### 6.3 Share-format scripting language (ATF; `v1/base/atf.cpp`, `v1/taiga/script.cpp`)
- Variables `%name%`: animeurl, audio, checksum, episode (no leading zeros, highest of range), file, folder, group, id (active-service id), image, manual, name (episode title), notes, playstatus (stopped|playing|updated), resolution, rewatching, score, season, status (int), title (preferred title or parsed title), total, user, version (release version), video, watched.
- Functions `$name(args)` (escape comma with `\,`): `and, or, not, if(cond[,then[,else]]), if2(a,else), ifequal(n1,n2,then[,else]), equal, gequal, greater, lequal, less, len, lower, upper, num(n,len), pad(s,len,chars), replace(a,b,c), substr(s,pos,n), cut(s,len), triml(s[,c]), trimr(s[,c])`. "True" = non-empty string. Variables url-encoded when `url_encode`. Same syntax used for torrent filter values (`%watched%`, etc.) - filter values go through `ReplaceVariables` too.
- Port: implement as small template engine or use Rust `handlebars`/custom parser; keep compat for user formats.

### 6.4 Update checker (v1 only) - `v1/taiga/update.cpp`
- GET `https://taiga.moe/update.php?channel=<stable|prerelease id>&check=<manual|auto>&version=<x.y.z>&service=<slug>&username=<name>` -> RSS (`<item>` with guid=version, link=installer, `taiga:animeRelationsLocation`, `taiga:animeRelationsModified`). semver compare (`semaver`); if newer: download installer to app dir and run with `/NOCLOSE /RUN /S /D=<dir>` [WIN NSIS]; else check anime-relations update (see 2.5). Startup option `program/startup/checkversion` (default true). Port: check GitHub releases API instead; keep relations updater (download `anime-relations.txt` from GitHub raw when `last_modified` newer). **Beware: update.php sends username to taiga.moe - privacy; do not port.**
- v2 has none.

### 6.5 Logging / CLI / instance handling
- v2 logging (`base/log.cpp`): Qt message handler writes `<data>/logs/taiga_YYYY-MM-DD.log`, format `%{time yyyy-MM-dd HH:mm:ss} [%{type}] %{file}:%{line} %{function} | %{message}`; threshold Warning by default, Debug with `--debug`.
- CLI (v2 `taiga/application.cpp` QCommandLineParser): `--debug`, `--verbose` (also `-h`). v1 (`base/command_line.cpp`): `allowmultipleinstances`, `debug`, `verbose` (leading `-` trimmed; unknown -> warning).
- v1 log file `taiga.log` next to exe (monolog); `program/general/*`.
- Single instance: second launch connects to local socket (`QLocalServer` named `TAIGA_APP_NAME`) which raises the main window (`displayWindow`). Port: `single-instance`/`interprocess` crate or file lock + socket.
- "Orange": easter egg that plays a melody through `Beep()` [WIN] (`taiga/orange.cpp`; v1 `orange.cpp`). Skip.
- Version: `taiga::version()` semaver `TAIGA_VERSION_{MAJOR,MINOR,PATCH,PRE,BUILD}`; settings meta version written on start.

---------------------------------------------------------------------------------------------------

## 7. Torrent / RSS feed system (**v1 only**; absent in v2 except `base/rss.hpp`)

Files: `v1/track/{feed,feed_source,feed_aggregator,feed_filter,feed_filter_manager,feed_filter_util}.{h,cpp}`, `v1/base/rss.{h,cpp}`, `v1/taiga/settings_keys.cpp`, `v1/taiga/timer.cpp`.

### 7.1 Feed sources & fetching
- Settings: `rss/torrent/source/address` default `https://www.tokyotosho.info/rss.php?filter=1,11&zwnj=0`; `rss/torrent/search/address` default `https://nyaa.si/?page=rss&c=1_2&f=0&q=%title%` (per-anime torrent search, `%title%` variable); auto-check `rss/torrent/options/autocheck` (true), interval minutes `checkinterval` (60); `newaction` on new selected items: notify (default) | download.
- `Aggregator::CheckFeed(url, automatic)`: HTTP GET with `Accept: application/rss+xml, */*`, `Accept-Encoding: gzip`; error / DDoS / 4xx-5xx handling; success -> save raw XML to `data/feed/<base64(host)>/feed.xml`, `Feed::Load` (RSS 2.0 via `rss::ParseDocument`: channel title/link/description, item title/link/description/author/category(domain,value)/comments/enclosure(url,length,type)/guid(isPermaLink)/pubDate/source + namespace elements e.g. `nyaa:size`), tidy description (`</p>,<br>` -> `\n`, strip tags, collapse to " | ").
- Feed-source detection by channel-link host substring: acgnx, anidex, animebytes, animetosho, minglong, nyaa.net/nyaa.pantsu/nyaa.pt (Pantsu), nyaa.si, subsplease, tokyotosho. Per-source extraction (`feed_source.cpp`): file size (`ParseSizeString` of "Size: x" in description or namespace `nyaa:size`/`subsplease:size`, enclosure length for Pantsu), seeders/leechers/downloads (`nyaa:seeders|leechers|downloads`), `info_link` = guid, magnet link (enclosure if `magnet:`, else `<a href="magnet:?...">` inside description), AnimeTosho link swap `/view/` -> enclosure url, TokyoToshokan description = text after "Comment: ", AniDex " Batch " => Batch category.
- Item equality (`FeedItem::operator==`): permalink guid equal, else link equal, else title equal.
- Item states: Blank, DiscardedNormal, DiscardedInactive, DiscardedHidden, Selected. Sort priority: Selected(0) first, then Blank, DiscardedNormal, DiscardedInactive, DiscardedHidden.
- Categories (`GetTorrentCategory`): Batch if feed category contains "Batch", or Anitomy batch (volume/"Batch"), or episode range (ep low<high); Other if invalid anime type (OP/ED etc.) or file extension present but not a valid video ext; else Anime.

### 7.2 Examine pipeline (`Aggregator::ExamineData`)
1. For each item: (AnimeBytes: regex `(.+) - .+ \[\d{4}\] :: (.+)` -> `title [REMASTER] rest` hack for Anitomy). 2. Parse title with Anitomy, identify with all checks on (sequels, airing date, type, episode number). 3. If matched and episode valid -> set anime "last aired episode number". 4. Categorize. Then `MarkNewEpisodes` (matched && episode > watched -> `new_episode`), run **non-preference filters**, then **preference filters**, then `FilterArchived` (discard items whose title is in the archive), then stable sort by state priority.

### 7.3 Filters (data model & semantics) - `v1/track/feed_filter*.{h,cpp}`
Filter = `{name, enabled, action, match(all|any), option, anime_ids[] (scope), conditions[]}`; condition = `{element, operator, value}`. Stored in `settings.xml` under `rss/torrent/filter/item[@action,@match,@option,@enabled,@name]/{anime[@id], condition[@element,@operator,@value]}` using **shortcodes**.
- **Elements** (shortcode -> value evaluated): `meta_id` (matched anime id or 0), `meta_status` (airing status int: Unknown 0, FinishedAiring 1, Airing 2, NotYetAired 3), `meta_type` (SeriesType int), `meta_episodes` (episode count), `meta_date_start`, `meta_date_end` (YYYY-MM-DD strings), `user_tags` (= user notes), `user_status` (MyStatus int: NotInList 0, Watching 1, Completed 2, OnHold 3, Dropped 4, PlanToWatch 5), `local_episode_available` (bool 0/1 for highest ep), `episode_title` (parsed anime title!), `episode_number` (highest episode; if none -> episode_count), `episode_version` (release version, default 1), `episode_group` (release group), `episode_video_resolution`, `episode_video_type` (Anitomy video terms joined by space), `file_title` (item title), `file_category` (Anime|Batch|Other), `file_description`, `file_link`, `file_size` (bytes).
- **Operators**: `equals`, `notequals`, `gt`, `ge`, `lt`, `le`, `beginswith`, `endswith`, `contains`, `notcontains`. Comparisons: `file_size` compares bytes vs `ParseSizeString(value)` ("1.5 GB"/MiB etc.); `episode_video_resolution` compares heights (`GetVideoResolutionHeight`, so 1080p/1920x1080/1080 equivalent); numeric elements (size, id, episodes, status, type, user status, episode number/version, availability) compare as ints unless either side is empty (then string compare, issue #639); `equals "True"` special for availability; string equality/ordering case-insensitive; contains/begins/ends case-insensitive; `notcontains` etc.
- Condition **values are script-expanded** with the item's episode (`ReplaceVariables`), e.g. `%watched%`, `%title%`.
- **Actions**: `discard` (matched -> discard regardless of prior state), `select` (matched and not discarded -> Selected), `prefer` (see below). **Options** for discard: `default` (DiscardedNormal - shown greyed, can be manually selected), `deactivate` (DiscardedInactive - checkbox disabled), `hide` (DiscardedHidden - not shown). **Match**: `all` / `any`.
- `anime_ids` scope: filter applies only to items whose identified anime is in the list; empty = all.
- Skipped if disabled or item already discarded (`ApplyFilter` returns false).
- **Prefer** action semantics: if filter is scoped (anime_ids non-empty) it is **strong**: matched -> Selected; unmatched -> discarded. If unscoped (**weak**): only applied if the item matches; then `ApplyPreferenceFilter` scans all other non-discarded feed items that are "the same thing" (same anime id - or same parsed title if neither identified - same episode number range, same release group; each identity check is skipped when the filter itself has a condition on that element: meta_id / episode_title / episode_number / episode_group) and re-applies the filter non-recursively: **mismatching siblings get discarded**; matching item remains. Returns whether it had any effect.
- Two passes: first all non-prefer filters (in list order) per item, then all prefer filters (lower priority to avoid discarding wanted items).
- Global enable `rss/torrent/filter/enabled` (true), archive size `archive_maxcount` 1000.
- **Presets** (`feed_filter_manager.cpp InitializePresets`; `is_default` ones are auto-added to an empty filter list on first run):
  - (Custom) - discard/all, empty.
  - [Fansub] Anime - prefer/all, condition `episode_group equals "TaigaSubs (change this)"` (user picks group + anime scope).
  - Discard bad video keywords - discard/any: `episode_video_type contains` AVI, DIVX, LQ, RMVB, SD, WMV, XVID.
  - Prefer new versions - prefer/any: `episode_version gt 1`.
  - DEFAULTS: Select currently watching - select/any: `user_status equals Watching(1)`; Select airing anime in plan to watch - select/all: `meta_status equals Airing` AND `user_status equals PlanToWatch`; Discard dropped - discard/all: `user_status equals Dropped`; Discard and deactivate not-in-list anime - discard/any option deactivate: `user_status equals NotInList(0)`; Discard watched and available episodes - discard/any: `episode_number le %watched%` OR `local_episode_available equals True`; Prefer high-resolution files - prefer/any: `episode_video_resolution equals 1080p`.
- Helper API: `SetFansubFilter(anime_id, group, resolution)` (per-anime prefer filter "[Fansub] <title>", editing existing/scoped multi-anime filters), `GetFansubFilter`, `AddDiscardFilter(anime_id)` ("Discard \"<title>\"": `meta_id equals <id>`), XML import/export of filters (`Import/Export`, shareable strings), `TranslateConditions` human strings used in debug mode descriptions ("[✓/❌] File name is "x" & ...").

### 7.4 Discarding / archive
- Downloaded items are added to the **archive** (`data/feed/history.xml`, `<archive><item title=""/>`, capped to last `archive_maxcount` titles, 0 = don't keep) and set to DiscardedNormal; `FilterArchived` re-discards on later checks. `TorrentArchive::{Contains, Add, Clear, Size}` keyed by feed item **title**.

### 7.5 Downloading
- `Download(item)` / `Download(nullptr)` (all Selected items, sorted by anime id then `rss/torrent/options/downloadsortby` = `episode_number|release_date` and `downloadsortorder` = `ascending|descending`) builds a queue of links processed one at a time.
- Magnet: if (`downloadusemagnet` (false) && item.magnet_link) or link starts with `magnet` -> no HTTP download, open magnet.
- Else HTTP GET link (`Accept: application/x-bittorrent, */*`); `ValidateFeedDownload`: 404/>=400 -> error; body starting `<!DOCTYPE html>` -> invalid; content-type must be one of application/x-bittorrent, force-download, octet-stream, torrent, x-torrent (or missing) unless a Content-Disposition header exists. Save `.torrent` to `rss/torrent/options/filedownloadpath` (or feed data dir), filename = sanitized title.
- After download: mark archived, then `HandleFeedDownloadOpen`.
- **Torrent client launching** (`rss/torrent/application/{mode,open,path}`; mode default = OS default handler for `.torrent`, or custom path; default custom path `C:\Program Files\qBittorrent\qbittorrent.exe` [WIN]): if `open` false -> nothing; empty app path -> shell-open the file/magnet. If `autosetfolder` (`downloadUseAnimeFolder`, default true) and a download folder is known (`GetTorrentDownloadPath`: the anime's own folder if exists; else if `autousefolder` (fallback, default false) the general `downloadpath` optionally + `autocreatefolder` subfolder named after the anime title, and that folder is assigned to the anime), then client-specific CLI args by exe name: **aria2c** `--dir="<path>" "<file>"`; **deluge-console** `add -p "<path>" "<file>"` (hidden window); **PicoTorrent** `--save-path="<path>" --silent "<file>"`; **qBittorrent** `--save-path="<path>" --skip-dialog=true "<file>"`; **transmission-remote** `-a "<file>" -w "<path>"` (hidden); **uTorrent** `/directory "<path>" "<file>"`; unknown -> just `"<file>"`.
- Port: cross-platform via `std::process::Command`, `xdg-open`/`open`/`start`; add libtorrent-free approach (Seanime has built-in qBittorrent/Transmission API clients - prefer using them).
- Torrent UI dialog state (v1) shows timer countdown to next auto-check; notification for new selected items (`OnFeedNotify`).
- v2: none of this implemented (media menu `torrents()` is a stub for future).

---------------------------------------------------------------------------------------------------

## 8. Config / settings storage

### 8.1 v2 (Qt) - `base/settings.cpp`, `taiga/settings.cpp`, `taiga/accounts.cpp`, `taiga/session.cpp`, `taiga/path.cpp`
- Three JSON files under data dir (`<AppData>/erengy/taiga/data/` or `<exe>/data/` portable): `settings.json` (dotted keys via `QSettings` custom JSON format -> nested objects), `accounts.json` (credentials/tokens), `session.json` (UI state).
- Keys (default): `app.colorScheme` (Unknown), `app.style` (`fusion` on Windows else `system`), `track.detection.enabled` (true), `track.detection.interval` (3000 ms), `recognition.mediaPlayers.disabled` ([]), `recognition.streaming.enabled` (false), `sync.service` ("anilist"), `sync.enabled` (true), `library.folders` ([]), `library.titleLanguage` (romaji|english|native), `network.proxy.{type(http),host,port(-1),username,password}`, `track.update.{delay(120),libraryOnly(false),pauseWhenUnfocused(false),trigger(afterDelay)}`, `meta.version`.
- v1 -> v2 one-time migration of `settings.xml` (`compat/settings.cpp`: account, anime folders/items, program/proxy, recognition/media players; announce & rss not migrated).
- Plaintext secrets in accounts.json (port: use OS keyring via `keyring` crate).

### 8.2 v1 (`v1/taiga/settings_keys.cpp`, `settings.cpp`) - `settings.xml`, attribute-per-key XML `<settings><program general="..."/>...` addressed by slash paths
- Types: bool/int/wstring with defaults (see 6.2, 1.4, 3.1, 5, 7 for many). Additional keys: `program/general/{autostart,close(to tray),minimize(to tray),hidesidebar,enablerecognition,enablesharing,enablesync,externallinks,theme,sslnorevoke,reuseconnections}`, `program/startup/{minimize,checkversion,checkeps}`, `program/list/*` (double/middle click action defaults info / play next, title language `program/list/action/titlelang`, highlight new episodes, progress display aired/available, sort columns, column widths), `program/position/*`, `program/seasons/*`, `account/update/*` (see 1.6), `anime/folders/*`, `recognition/*`, `announce/*`, `rss/torrent/*`.
- Default external links: MALgraph, AniChart, Monthly.moe, Senpai Anime Charts, trace.moe, because.moe.
- Save = write `settings.xml.new` then rename; on load prefer valid `.new`; saved on change (`SetModified`) and exit.
- Per-anime settings inside settings.xml: folder, user synonyms, use_alternative title.
- Media player enable flags stored per-player name.
- `Settings::HandleCompatibility` migrates older keys.

---------------------------------------------------------------------------------------------------

## 9. Miscellaneous / small items
- `taiga::Path` enum (v1) & data layout (see 4.2).
- Rating/score presentation by service: AniList (100/10-decimal/10/5/3 smiley), Kitsu (simple/regular/advanced), MAL (0-10 words).
- FuzzyDate (`base/chrono.cpp`): y/m/d each optionally unknown (0), `to_string` "YYYY-MM-DD" with `00`, comparisons with unknown parts, subtraction in days, used for start/end/completed dates.
- Duration helper (seconds -> mins/hours/days/weeks/months/years).
- String helpers (`base/string.cpp`): normalization ops, `ParseSizeString`, Jaro-Winkler, Levenshtein, LCS, trigrams, `ReplaceString` whole-word option, URL encode, base64 (feed dir names), gzip (HTTP), HTML entity decode + tag strip (`NormalizeSynopsis`: `<br>` -> newline, collapse blank lines, decode entities, strip tags).
- Anime IDs: `ID_UNKNOWN=0`, `ID_NOTINLIST=-1` (v1 sentinel for recognized-but-unmatched).
- Dummy anime for script preview (`v1/taiga/dummy.cpp`).
- NSIS installer (`T/setup/Taiga.nsi`) [WIN].
- Translations: `src/resources/translations/taiga_en.ts` (Qt .ts), v1 `ui/translate` (English strings for enum -> text).
- Anime list actions on double/middle click, tray, taskbar progress, theme system: GUI scope, not covered.

---------------------------------------------------------------------------------------------------

## 10. Port-relevant notes / gaps summary (for GPUI Rust port)
1. Detection: the only real Win32 mechanism. Design a `PlayerDetector` trait; impls: Windows (window enum + handles/UIA), Linux (MPRIS via `zbus`, `/proc` fds), macOS (AppleScript/Accessibility), generic browser via MPRIS or extension. Reuse `players.anisthesia` regex data for window-title strategy only on Windows.
2. **No "percentage watched"**: Taiga's rule is elapsed-time delay (10 s - 1 h, default 2 min) or on-player-close; MPRIS gives position/length so a percent trigger would be a new feature.
3. Recognition: Taiga v2 = exact normalized title match + relations redirection + episode validation; v1 additionally has fuzzy scoring (Section 2.4). Port will use Seanime's matcher but should keep: normalization edge cases (Roman numerals, ordinals, "the animation", Wapuro), user synonyms priority, episode-number range validation, batch handling, parent-directory title inference, anime-relations redirection, streaming-title cleanup.
4. Sync queue design (dirty-mask per anime, 10 s coalesce, 5 min retry, reconcile with in-flight modification) is worth copying; AniList-only for port (MAL/Kitsu tagged for optional).
5. RSS/torrent system exists only in v1; filter model/presets in Section 7 are the reference (Seanime has its own auto-downloader - map conditions to it).
6. Discord RPC content/format in 6.2; HTTP share and mIRC are niche; Twitter dead.
