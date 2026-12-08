# tuitone

[![CI](https://github.com/lciszewski27/tuitone/actions/workflows/ci.yml/badge.svg)](https://github.com/lciszewski27/tuitone/actions/workflows/ci.yml)
[![Release](https://github.com/lciszewski27/tuitone/actions/workflows/release.yml/badge.svg)](https://github.com/lciszewski27/tuitone/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.87%2B-orange.svg)](https://www.rust-lang.org)

A modern, fast music TUI in Rust — multi-platform, keyboard-driven, vim-like.

**tuitone** plays YouTube Music in the terminal (no login required), supports
ArchiveTune-style `.arch` provider modules, streams through a headless mpv
daemon (never opens a window), and shows real cover art, synchronized lyrics
and a live spectrum visualizer where the terminal supports it.

## Features

- **YouTube Music by default** (no login): ArchiveTune/meiro-style InnerTube resolution — anonymous direct-URL clients first (`VISIONOS`, `ANDROID_VR`, `ANDROID_MUSIC`, in ArchiveTune's fallback order), each candidate URL probe-validated with a 1-byte range request before it reaches mpv; then `WEB_REMIX`, whose ciphered formats are deciphered **in-process** (signature + `n` functions extracted from the player JS and evaluated with QuickJS, NewPipe-style) instead of shelling out. `yt-dlp` is only the last-resort fallback. Which path produced the audio is shown in the footer/status (`ytmusic:VISIONOS`, `ytmusic:WEB_REMIX+decipher`, `ytmusic:yt-dlp`).
- **Optional Google login, ArchiveTune-style**: paste a YouTube Music cookie (`LOGIN_INFO` + `SAPISID`, `SAPISIDHASH` authorization) or a Google OAuth token. Signed in, the empty search box shows your personalized *For you* feed, typing gets autocomplete plus recommended tracks, and listens sync to your YouTube Music history after 30 s (configurable). `tuitone login` / `account` / `logout` / `history --remote` manage it.
- **`.arch` modules (QuickJS)** in the [ArchiveTune](https://github.com/rukamori/ArchiveTune) style: native `searchTracks` + `getTrackStreamUrl` modules and ArchiveTune **extension** modules using `registerExtension(...)`/`download`, with `fetch`/`http`/`Headers`/`URL`/`TextEncoder`/`atob`/`storage`/`utils`/`setTimeout`/`AbortController` host APIs and a 15 s per-call limit. `file.download`/`file.downloadSegments` hand progressive, HLS and DASH transfers to mpv; segment manifests are matched against manifests observed during resolution (ArchiveTune `downloadSegments@1` behavior), and inline DASH/HLS manifests are materialized as local `.mpd`/`.m3u8` files. Drop in community modules (e.g. Tidal/Qobuz/Semitone-style providers) — see [MODULES.md](MODULES.md). `tuitone module-resolve "Title - Artist"` shows exactly why a module was skipped.
- **Headless mpv daemon** via JSON IPC — never opens a window (`--vo=null --audio-display=no --force-window=no --no-terminal`, terminal output muted), handles progressive, **HLS and DASH** (demuxer forced from the module's `mimeType`/`streamType`, so extensionless manifests work), FLAC, Opus. Killed on exit. Playback start is verified (no silent stalls, max ~5 s) and mpv errors + log tail surface in the status line; diagnostics in `mpv.log` under the tuitone cache directory. Nothing blocks the UI: yt-dlp is capped at 25 s, lyrics at 12 s, cover art loads in the background.
- **Cover art in the terminal** (spotatui-style): `ratatui-image` probe at startup (Kitty / Sixel / iTerm2, halfblocks fallback), YTM thumbnails upgraded to ~500px, cached in memory. The Now Playing art is centered and **scaled up to fill the pane** (important on high-DPI terminals where a 500 px thumbnail is only a few cells); the footer uses its own small protocol so resizing it does not shrink the big cover. Real pixels where supported; on text-only terminals the cover pane hides and the spectrum takes its space.
- **Modern TUI**: rounded cards, Catppuccin-inspired theme, search with result pills and a **single Details card (cover art on top, metadata below)** next to results, **Enter on an album/artist/playlist opens its tracklist** — artists get a full page (logo, Top 5, Albums/EPs on the left; highlighting a release previews its artwork + tracklist on the right, Tab to focus it, Enter to play), **Now Playing screen (key `1`) with big cover, synced lyrics highlight + auto-scroll and a real-time spectrum visualizer** — lyrics live only there; the **Queue screen (`3`)** is the list itself (full width, animated now-playing equalizer, right-aligned durations) with a Now Playing rail (cover/meta/progress) and queue stats (runtime, position, autoplay switches) beside it, favorites + history in **Library (`4`)**, module manager in **Settings** (`5` or `,`), plus help and a single-line footer player bar (square 1:1 cover, progress, volume, status with hints — no empty boxes).
- **Infinite search results**: scrolling down a result list loads the next page from YouTube Music in the background (per tab — songs, albums, artists, playlists), deduped and appended, with the active row kept in view.
- **Synced lyrics with karaoke word highlighting**: module `getLyrics` first, then open providers in your configured order (default **unison** → **lrc.red** → **lrclib**): word-timed TTML with merged syllables and separated backing vocals, line-timed LRC, plain lyrics as fallback. Now Playing **pins the current line to the vertical middle** (the rest scrolls around it), highlights the sung word and dims past lines. Edit priority in `config.toml` under `[lyrics]` (`providers = [...]`, `timeout_secs`).
- **Discord Rich Presence** (optional): shows as *Listening to* with the track, artist, album art (streamed straight from the thumbnail URL — no portal uploads needed), live progress bar and an "Open in YouTube Music" button. Needs a free Client ID from the [Discord Developer Portal](https://discord.com/developers) (`[discord]` in `config.toml`), plus the Discord desktop client running. Off by default; never blocks the TUI. `tuitone discord` diagnoses the setup end-to-end (IPC endpoint, process, handshake, test activity) and spots config typos like `[Discord]`/`clientID`.
- **Desktop media controls (MPRIS, Linux)**: publishes `org.mpris.MediaPlayer2.tuitone` on the D-Bus session bus — GNOME/KDE media widgets, hardware media keys and `playerctl` can play/pause, skip, seek, set volume and quit, with live title/artist/album/artwork metadata (`xesam:title/artist/album/artUrl`, `mpris:length/trackid`). Standard `PropertiesChanged` signalling (position extrapolates client-side, as the spec intends), `OpenUri` for handing a stream URL to the running player, a PID-suffixed fallback name when a second instance is already running, and a Settings toggle (**Media keys (MPRIS)**). On by default (`[mpris] enabled`); `tuitone mpris` diagnoses the session bus. Install [`packaging/tuitone.desktop`](packaging/tuitone.desktop) + [`packaging/tuitone.svg`](packaging/tuitone.svg) into `~/.local/share/applications/` and `~/.local/share/icons/hicolor/scalable/apps/` so shells show the right name/icon in media controls.
- **Real-time spectrum** (no mpv involvement): a background thread re-downloads the playing stream and decodes it with Symphonia (+ pure-Rust Opus), runs an FFT over ~43 ms windows into 24 log-spaced bands (60 Hz–16 kHz). **FLAC works on every path**: HTTP streams, `file://` media, module streams materialized as local manifests, and extensionless CDN URLs (each FFT bin is split between the two neighbouring bands, so bars read as a continuous equalizer rather than stepping). DASH/HLS manifests are decoded with `ffmpeg` when available. The card label states what is actually drawn — `live FFT`, `decoding…`, `paused`, `off`, or `idle` — and a paused/stopped player shows flat silence instead of a fake animated spectrum. The UI redraws at ~20 fps only while playing (an idle/paused screen repaints on change, not on a timer) and extrapolates the playback position between the 200 ms mpv polls — which now batch all four property queries over a single IPC connection. Toggle with `[spectrum] enabled`; override the decoder with `[spectrum] ffmpeg_binary`. `tuitone spectrum <url>` debugs a URL.

## Installation

### Prebuilt binaries

Grab the latest executable from [Releases](https://github.com/lciszewski27/tuitone/releases) — there are no archives:

| Platform | File | Runtime requirements |
|---|---|---|
| Linux x86_64 | `tuitone-linux-x86_64` | `mpv` (and optionally `yt-dlp`) |
| Windows x86_64 | `tuitone-windows-x86_64.exe` | none — **mpv is bundled** (optional `yt-dlp`) |

On Linux, `chmod +x tuitone-linux-x86_64` and put it somewhere in `PATH`.
On Windows just run the `.exe`: the bundled mpv is extracted to the tuitone
cache directory (`%LOCALAPPDATA%\tuitone\tuitone\cache\bundled`) on first
launch. If you already have
your own `mpv.exe` next to `tuitone.exe`, that one is used instead. A custom
`[player] mpv_binary` always wins.

The bundled Windows mpv is built by
[mpv-winbuild](https://github.com/zhongfly/mpv-winbuild) (mpv is GPLv2+;
source at [mpv-player/mpv](https://github.com/mpv-player/mpv)). It runs as a
separate process, never opens a window, and is only used for audio. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for licensing details.

### From source

```sh
git clone https://github.com/lciszewski27/tuitone.git
cd tuitone
cargo build --release
./target/release/tuitone
```

### With cargo

```sh
cargo install --git https://github.com/lciszewski27/tuitone
```

## Quick start

Requirements: Rust 1.87+ (only for building from source; the MPRIS `zbus` dependency needs it), `mpv`, `yt-dlp`
(for the stream fallback), and optionally `ffmpeg` (real spectrum bars for
DASH/HLS module streams; override with `[spectrum] ffmpeg_binary`). On Windows the release build embeds mpv; local
builds use `mpv.exe` from `PATH` unless you set `TUITONE_BUNDLED_MPV` to an
`mpv.exe` while building.

```sh
cargo build --release
./target/release/tuitone                 # TUI (needs mpv)
./target/release/tuitone --no-player     # demo mode, no audio
./target/release/tuitone search "metallica" -n 50
./target/release/tuitone search "metallica" -n 50 --pages 3   # pagination debug
./target/release/tuitone browse MPREb_EvUaRykfAC1   # album/playlist/artist tracks
./target/release/tuitone lyrics "Metallica" "Master of Puppets" --duration 515
./target/release/tuitone spectrum "https://example/audio.m4a" --format m4a
./target/release/tuitone modules
./target/release/tuitone mpris        # diagnose desktop media controls (Linux)
./target/release/tuitone discord      # diagnose Discord Rich Presence
./target/release/tuitone module-config <id>              # show settings (secrets stay hidden)
./target/release/tuitone module-config <id> apiToken '…' # save a secret
./target/release/tuitone module-resolve "Master of Puppets - Metallica"   # why YTM instead of the module?
./target/release/tuitone package modules/example /tmp/example.arch
./target/release/tuitone check /tmp/example.arch
./target/release/tuitone module-test /tmp/example.arch "demo"
```

### YouTube Music account (login)

tuitone uses the same login model as ArchiveTune: a **cookie** with `LOGIN_INFO` and `SAPISID` (or `__Secure-3PAPISID`), signed per request with `SAPISIDHASH`. No password is ever stored.

```sh
tuitone login                 # guided: paste a cookie or token
tuitone login --cookie '…'    # non-interactive (CI/scripts)
tuitone account               # verify the session live
tuitone history --remote      # account listening history (YouTube Music)
tuitone history               # local history recorded by tuitone
tuitone suggest "metall"      # debug search-box suggestions
tuitone logout                # forget the session
```

How to copy the cookie:

1. Open <https://music.youtube.com> in a browser and sign in.
2. DevTools → **Network** → any `youtubei/v1/...` request → **Request Headers**.
3. Copy the whole `cookie:` header (it contains `LOGIN_INFO=…` and `SAPISID=…`).

Paste it at the `tuitone login` prompt (it is written to `config.toml` with owner-only permissions on Unix). The cookie is a full account session — never share it or commit it. OAuth tokens (`ya29.…`) also work via `--token` but expire in about an hour.

What login unlocks:

- **For you** picks when the search box is empty (personalized; anonymous tuitone shows trending picks instead). `↑/↓` selects, `Enter` plays.
- **Search suggestions**: query completions plus recommended tracks under the search box while typing.
- **History sync**: after 30 s of playback the listen is registered with YouTube Music (`[ytmusic] save_history = true`, `history_threshold_secs = 30`). Local history is always kept. This also works when the stream comes from an `.arch` module / another provider: tuitone looks the track up on YouTube Music (title + artist + duration match) and reports that listen, so Tidal/Qobuz-style playback still shows up in your YT Music history. Reporting follows ArchiveTune's `YouTube.registerPlayback`: the `playbackTracking.videostatsPlaybackUrl` is taken from whichever player response answered (which needs the player-JS `signatureTimestamp` on web clients, resolved automatically) and is kept even when the audio itself is fetched through `yt-dlp`. Check history any time with `tuitone history` (local), `tuitone history --remote` (your YT Music account), or Library (`4`) → `r` to sync. If the saved session has expired, sync says so once (`session expired … run tuitone login`) instead of silently retrying a dead credential.

### Why is it playing via YTM instead of my module?

The status line now tells you, e.g. `Playing via YTM (module moe.rukamori.provider.tidal: stream failed: 401 …)`.
For the full per-module breakdown run:

```sh
tuitone module-resolve "Title - Artist" [--module <id>]
```

Usual causes: expired login token (`stream failed: 401` → paste a fresh token via
`module-config`), missing required settings, the module switched off (`m` in the TUI),
or no confident match (`no match among N candidates`) — the matcher rejects weak
title/artist agreement and live/remix/cover mismatches on purpose.

### TUI keys

| Key | Action |
|---|---|
| `/` then `Enter` | Search mode (type query, Enter searches; `↑/↓` picks a suggestion). `Backspace` outside typing clears the whole query and starts typing immediately |
| `Enter` | Play highlighted entry — **works on every tab**: track plays directly, album/playlist loads its tracks into the queue, artist loads top songs. On **Queue** it plays the selected row; with an empty search box it plays the highlighted **For you** pick |
| `j/k` or `↑/↓`, `Tab` | Navigate / switch result tab (tabs show counts). Reaching the end of a list loads the next page of results. On the empty-search **Discover** screen `Tab` switches between *Recent searches* and *For you*, `↑/↓` selects and `Enter` searches/plays |
| `1-7`, `,` | Screens: **Now Playing** / Search / Queue / Library / Modules / Help / **Settings** |
| `Space` | Play/pause (**resumes** the restored session after a restart) |
| `n` / `p` (`N`) | Next / previous |
| `←/→` or `b/f` | Seek ∓10s |
| `+` / `-` | Volume (step configurable in Settings) |
| `←/→` | Seek (step configurable in Settings) |
| `a` | Add highlighted entry to queue (whole album/playlist/artist on those tabs; Search/Library/Browse only — elsewhere it does nothing) |
| `A` / `B` | Quick jump: artist page / album page of the current track (resolved in the background when the track carries no ids) |
| `x` | Queue: remove the selected track (stops playback if it was the current one) |
| `l` | Like current track (favorites) |
| `m` | Toggle modules on/off |
| `s` / `q` | Stop / quit |
| `,` in Settings | Enter toggles, ←/→ adjusts, saved to `config.toml` |

### Files

- Config: `~/.config/tuitone/config.toml` (created on first run; volume is saved back on exit)
- Modules: `~/.local/share/tuitone/modules/*.arch` (+ `<id>.settings.json` for credentials)
- Favorites: `~/.local/share/tuitone/liked.json`
- Session: `~/.local/share/tuitone/session.json` (current track, queue + position, volume, modules on/off — restored on launch, opens on Now Playing)
- Search history: `~/.local/share/tuitone/search_history.json` (recent searches on the empty search screen)
- Settings live in `config.toml` (`[player] autoplay_next`, `autoplay_similar`, `seek_step_secs`, `volume_step`; `[ui] show_lyrics_pane`; `[spectrum] enabled`; `[mpris] enabled`; `[ytmusic] save_history`, `history_threshold_secs`) and are editable from the Settings screen
- Listening history: `~/.local/share/tuitone/history.json` (local "Recently played"; synced to YouTube Music when signed in)

## Modules (`.arch`, QuickJS)

Compatible with the ArchiveTune module spec v1: ZIP with `manifest.json` + `provider.js` (+ optional `icon.png`), `sha256` verified, `module.exports = { searchTracks, getTrackStreamUrl, ... }`. **ArchiveTune extension packages** (`"runtime": "extension"`, `registerExtension({ searchTracks, download, ... })`) are supported too: `download` is adapted to stream resolution, `file.download`/`file.downloadSegments` transfers are captured, and `downloadSegments@1`/`preparedContext@1` runtime features are accepted.

- Install: `tuitone package <dir> out.arch`, then copy to the modules dir (or `Add module URL` equivalent: download the `.arch` yourself).
- Settings: each module's `settings` render as typed values; required credentials block playback until set in `<id>.settings.json`. Secrets are never logged.
- Resolution order: enabled modules by `priority`, then YouTube Music. Module failures fall through to the next provider.
- Per-module enable/disable: Settings (`5` or `,`) → **Tab** to the module pane → ↑↓ select → Enter toggles. The choice is persisted as `<id>.disabled` next to the `.arch` and applies to the next playback/lyrics lookup.
- Unsupported: `appAttestation@1` (no Android Keystore on desktop) — attested modules are rejected with a clear error.

See [MODULES.md](MODULES.md) for the full authoring guide and [modules/example/](modules/example/) for a working demo (search + stream + lyrics, offline-capable).

## Architecture

```
src/
  main.rs        CLI (tui / login / account / history / suggest / search / package / check /
                 inspect / modules / module-test)
  app.rs         App state, queue, key handling, search→resolve→play flow, cover fetch
  config.rs      TOML config + XDG (Linux) / AppData (Windows) paths
  core.rs        Track/Album/Artist/Playlist/StreamInfo/Lyrics + MusicProvider trait
  cover.rs       Cover art: ratatui-image probe (Kitty/Sixel/iTerm2/halfblocks) + thumb cache
  providers/     ytmusic.rs (ArchiveTune-core-style multi-client + auth, suggestions,
                 home feed, history sync, yt-dlp fallback), local stub
  modules/       manifest.rs (spec validation) / package.rs (.arch ZIP+sha256)
                 runtime.rs (QuickJS + host APIs + Promise draining)
                 manager.rs (install/order/resolve/matcher)
  player.rs      Headless mpv daemon (never opens a window; Unix socket / Windows named pipe) + demo mode
  mpris.rs       MPRIS desktop integration over the D-Bus session bus (Linux; no-op elsewhere)
  bundled.rs     Windows-only: extract the embedded mpv.exe on first launch
  spectrum.rs    Background decode (Symphonia + Opus, local file:// included) + FFT into 24 bands
  ui/            Repaint layer, one module per concern:
    mod.rs         `draw` + the screen dispatch, responsive root layout
    theme.rs       palette, card blocks, width-aware title fitting, text truncation
    header.rs      brand, screen tabs, transient status chip
    search.rs      prompt, autocomplete, result tabs, discover page, detail pane
    queue.rs       queue list + now-playing rail + stats (no lyrics pane)
    browse.rs      opened album/artist/playlist tracklist + artist page preview
    library.rs     liked tracks + listening history
    settings.rs    options list, module panel, help screen
    now.rs         Now Playing: cover art, lyrics, visualizer
    visualizer.rs  spectrum bars/labels/colors + synced-lyrics rendering
    player.rs      now-playing footer: thumbnail, progress/volume bar, status
```

UI conventions: every screen is a set of rounded cards; a card title never
truncates a key hint mid-word (`theme::fit_title` drops the hint first); panes
wider than ~96 cells sit side by side, narrower ones stack vertically. Each
screen is snapshot-tested with ratatui's `TestBackend` at 110 and 70 columns.

## Playback flow (ArchiveTune core model)

1. User picks a track → `App::play_track` (also fetches thumbnail → cover art). Stream resolution and lyrics fetching run in background tasks, so the TUI keeps responding while a module/provider is queried.
2. If modules are enabled: each enabled module runs `searchTracks(query, 10, ctx)` → best match (title/artist agreement, live/remix/cover markers) → `getTrackStreamUrl(id, quality, ctx)` → headless `mpv loadfile`. Module lyrics via `getLyrics`.
3. Otherwise (or on module failure): `YtMusic::player_stream` tries the anonymous direct-URL clients (`VISIONOS` → `ANDROID_VR` → `ANDROID_MUSIC`, ArchiveTune's fallback order; each best-bitrate direct URL is probe-validated with `Range: bytes=0-0` first), then `WEB_REMIX` — requests include the player-JS `signatureTimestamp` (ArchiveTune `useSignatureTimestamp`), without which YouTube answers `UNPLAYABLE` and returns no `playbackTracking`. WEB_REMIX's ciphered formats are deciphered in-process (player-JS signature/`n` functions evaluated in QuickJS, NewPipe-style); only if every InnerTube path fails does resolution fall through to `yt-dlp -g`. The `playbackTracking` URL from whichever player response answered is carried over so history sync still works.
4. When a track ends, **Autoplay next** starts the next queue item (Settings → toggle). With **Autoplay similar** enabled the queue is extended from the *For you* feed instead of stopping at the end.
5. Searching runs five parallel InnerTube queries; each tab keeps its continuation token, so scrolling near the end of a list fetches and appends the next page (`SearchResults::continuations` + `MusicProvider::search_more`). When signed in, `WEB_REMIX` returns `playbackTracking.videostatsPlaybackUrl`; after the threshold the listen is reported (GET with `ver=2`, `c=WEB_REMIX`, random `cpn`, auth headers), exactly like ArchiveTune's history registration.

## Multi-platform

Pure Rust + mpv + yt-dlp: **Linux and Windows** (tested; mpv and Discord use Unix sockets on Unix and named pipes on Windows). On Linux the player also appears in desktop media controls via MPRIS/D-Bus (`zbus`). macOS should still build from source but has no prebuilt release for now.

## Status & known gaps

- **Basic fetchers are implemented**: YTM search + pagination, browse
  (album/playlist/artist), stream resolution (InnerTube → yt-dlp), suggestions,
  account/history sync, lyrics (module → unison → lrc.red → lrclib), cover art,
  module `fetch` host API and the spectrum downloader.
- **Local files**: the `LocalProvider` is still a stub — tuitone currently
  plays YouTube Music and `.arch` providers only.
- **Windows**: supported natively (named-pipe mpv IPC and Discord RPC). The
  Windows release is a single `.exe` with mpv embedded; `yt-dlp` remains
  optional for streams that need signature deciphering.
- YouTube Music uses private InnerTube endpoints; Google can change or break
  them at any time. Login is optional and only needed for suggestions/history.
- Release binaries are built by CI for Linux x86_64 and Windows x86_64.
  They are published as bare executables (no zip/tar archives), with
  `SHA256SUMS`. macOS builds are disabled for now.

## Contributing

Issues and pull requests are welcome. Before sending a PR:

```sh
cargo fmt --all -- --check
cargo test --locked
cargo build --release
```

Release flow: bump `version` in `Cargo.toml`, commit, then push a matching tag
(`git tag v0.1.0 && git push origin v0.1.0`). The **Release** workflow checks
that the tag matches the crate version, builds the Linux binary and the
single-file Windows executable (with bundled mpv), and publishes them with
generated release notes.

Never paste a YouTube/Google cookie into an issue — it is a full account
session. `tuitone login` stores it in `config.toml` with owner-only
permissions on Unix.

## License

MIT — see [LICENSE](LICENSE). Not affiliated with Google/YouTube. Modules are
third-party code: review `.arch` files (they are ZIPs with readable
`provider.js`) before installing, same as ArchiveTune.
