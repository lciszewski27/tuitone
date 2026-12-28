# 🎵 tuitone

[![CI](https://github.com/lciszewski27/tuitone/actions/workflows/ci.yml/badge.svg)](https://github.com/lciszewski27/tuitone/actions/workflows/ci.yml)
[![Release](https://github.com/lciszewski27/tuitone/actions/workflows/release.yml/badge.svg)](https://github.com/lciszewski27/tuitone/actions/workflows/release.yml)
![Rust](https://img.shields.io/badge/rust-1.95%2B-orange.svg?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/github/license/lciszewski27/tuitone?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-lightgrey.svg?style=flat-square)

**A fast, modern music player that lives entirely in your terminal.**

tuitone plays YouTube Music out of the box — no account needed, no window ever opens — with real cover art, karaoke-style synced lyrics, a live FFT spectrum, full artist pages, `.arch` provider modules a la ArchiveTune, and desktop media controls on Linux. Keyboard-driven, vim-like, and built to stay out of your way.

## 📸 Screenshots

| | |
| :---: | :---: |
| <a href="docs/screenshots/search.png"><img src="docs/screenshots/search.png" width="100%" alt="Search results with details preview"/></a><br/><sub><b>Search</b> — result tabs, live Details preview with cover art, durations right-aligned. <code>/</code> to search, <code>Enter</code> plays, <code>a</code> queues.</sub> | <a href="docs/screenshots/now-playing.png"><img src="docs/screenshots/now-playing.png" width="100%" alt="Now Playing with spectrum and synced lyrics"/></a><br/><sub><b>Now Playing</b> — real cover art (graphics terminals), live FFT spectrum strip and word-by-word synced lyrics pinned to the middle line.</sub> |
| <a href="docs/screenshots/artist.png"><img src="docs/screenshots/artist.png" width="100%" alt="Artist page with top tracks, albums and preview"/></a><br/><sub><b>Artist page</b> — logo, Top 5, Albums/EPs on the left; highlighting a track previews its artwork + details on the right.</sub> | <a href="docs/screenshots/album.png"><img src="docs/screenshots/album.png" width="100%" alt="Release preview with artwork and tracklist"/></a><br/><sub><b>Release preview</b> — highlighting a release shows its artwork + full tracklist on the right; <code>Tab</code> focuses the preview, <code>Enter</code> plays from there. <code>A</code>/<code>B</code> jump to the current track's artist/album from anywhere.</sub> |

---

## ✨ Features

*   🎧 **YouTube Music, no login required:** ArchiveTune/meiro-style InnerTube resolution — anonymous direct-URL clients first (`VISIONOS` → `ANDROID_VR` → `ANDROID_MUSIC`, ArchiveTune's fallback order, with visitorData priming and per-URL probe validation), then `WEB_REMIX` with **in-process deciphering** (player-JS signature/`n` functions evaluated in QuickJS, NewPipe-style). `yt-dlp` is only the last resort, and the footer always tells you which path produced the audio.
*   🧩 **`.arch` modules (QuickJS):** ArchiveTune-style providers — native `searchTracks`/`getTrackStreamUrl` modules and extension packages (`registerExtension`, `download`, HLS/DASH segment capture) with a sandboxed host API (`fetch`, storage, crypto, …) and a 15 s per-call limit. See [MODULES.md](MODULES.md).
*   🖼️ **Real cover art in the terminal:** Kitty/Sixel/iTerm2 pixels where supported, halfblocks fallback elsewhere; thumbnails upgraded to ~500px and cached. Text-only terminals give the cover pane to the spectrum instead.
*   🎤 **Karaoke lyrics:** module lyrics first, then unison (Better Lyrics) → lrc.red → lrclib → SimpMusic → KuGou, all queried in parallel in your configured order (the first hit shows by default; press `L` when it looks wrong and a popup shows every source with a 4-line preview to pick from). Word-timed TTML with backing vocals, line-timed LRC, plain fallback. The current word lights up; past lines dim. Unison lyrics end with the required credit line (“Lyrics from Unison · submitted by …”) including the submitter’s curator link.
*   📊 **Live FFT spectrum:** a background thread re-decodes the playing stream (Symphonia + pure-Rust Opus, ffmpeg for manifests) into 24 log-spaced bands. FLAC works on every path, and the label always says what is actually drawn — `live FFT`, `decoding…`, `paused` — never fake bars over silence.
*   🗂️ **Artist pages & browsing:** logo, Top 5, Albums/EPs/Singles parsed from the artist page; selecting a release previews its artwork and tracklist instantly (cached). `A`/`B` jump to the current track's artist/album from anywhere.
*   🎛️ **Desktop media controls (all platforms, via [playwire](https://github.com/SFG5453/playwire)):** MPRIS on Linux (`org.mpris.MediaPlayer2.tuitone` — GNOME/KDE widgets, media keys, `playerctl`), SMTC on Windows (media overlay + hardware keys), Now Playing on macOS. Play/pause/skip/seek (and volume on Linux) with full metadata. Diagnose with `tuitone media`.
*   💬 **Discord Rich Presence (optional):** *Listening to* with track, artist, album art, live progress and an “Open in YouTube Music” button — needs a free client ID from the Discord Developer Portal. `tuitone discord` diagnoses the whole setup.
*   🔒 **Optional Google login (ArchiveTune-style):** paste a YTM cookie (`LOGIN_INFO` + `SAPISID`, SAPISIDHASH-signed) or OAuth token to unlock a personalized *For you* feed, search suggestions/recommendations, and **history sync** — listens land in your YouTube Music history after 30 s, even for module streams. Expired sessions are detected and reported instead of silently retrying.
*   ⚡ **Nothing blocks the UI:** search, browse, stream resolution, lyrics, covers and the spectrum all run in the background behind channels; playback runs on a dedicated libmpv thread that pushes state over a channel (property-observer events, no IPC polling); the backend is headless by construction (`config=no`, no window, no OSD — your interactive mpv.conf cannot leak in and loop your tracks).
*   ♾️ **Infinite results:** scrolling to the end of any search tab loads the next page in the background, deduped, per tab.

## 🔒 Privacy & accounts

* tuitone itself has **no telemetry or analytics**. Playback talks to YouTube Music; cover and lyrics fetches go to their respective CDNs; OS media controls and Discord are local IPC. Optional features (`ffmpeg`, `yt-dlp`, modules) only run when you use them.
* The login cookie is a **full account session**: it is stored in `config.toml` with owner-only permissions (0600 on Unix), never printed or logged, and secrets always display as `(set, hidden)`. Never share it or commit it.
* `.arch` modules are **untrusted JavaScript** by design (that is the ArchiveTune model): package validation (ZIP/size/sha256) is strict, credentials live in `<id>.settings.json` — review `provider.js` before installing a module.
* The `libmpv-2.dll` shipped with the Windows release is built by [mpv-winbuild](https://github.com/zhongfly/mpv-winbuild) (source: [mpv-player/mpv](https://github.com/mpv-player/mpv)); see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

### Signing in (optional)

Same model as ArchiveTune: a cookie with `LOGIN_INFO` and `SAPISID` (or `__Secure-3PAPISID`), signed per request with `SAPISIDHASH`. No password is ever stored.

```sh
tuitone login                 # guided: paste a cookie or token
tuitone login --cookie '…'    # non-interactive (CI/scripts)
tuitone account               # verify the session live
tuitone history --remote      # account listening history (YouTube Music)
tuitone history               # local history recorded by tuitone
tuitone logout                # forget the session
```

How to copy the cookie:

1. Open <https://music.youtube.com> in a browser and sign in.
2. DevTools → **Network** → any `youtubei/v1/...` request → **Request Headers**.
3. Copy the whole `cookie:` header (it contains `LOGIN_INFO=…` and `SAPISID=…`).

OAuth tokens (`ya29.…`) also work via `--token`, but expire in about an hour.

What login unlocks:

- **For you** picks on the empty search box (personalized; anonymous shows trending instead).
- **Search suggestions** while typing (query completions + recommended tracks).
- **History sync**: after 30 s of playback (`[ytmusic] save_history`, `history_threshold_secs`) the listen is registered via ArchiveTune's `registerPlayback` (the `playbackTracking` URL from whichever player response answered, kept across fallbacks — including module streams matched by title/artist/duration, so Tidal/Qobuz-style plays still land in your YT Music history). Check it anytime: `tuitone history`, `tuitone history --remote`, or Library (`4`) → `r`. If the session died, sync says so once (`session expired … run tuitone login`) instead of retrying a dead credential forever.

**Why is it playing via YTM instead of my module?** The status line tells you (e.g. `module …: stream failed: 401`), and `tuitone module-resolve "Title - Artist"` prints the per-module breakdown. Usual causes: expired token (re-paste via `module-config`), missing required settings, module switched off, or no confident title/artist match — the matcher rejects weak matches on purpose.

## 🚀 Installation & Quick start

### Prerequisites

* **Rust 1.95+** — only for building from source (`playwire` 2.2's MSRV)
* **libmpv** — embedded playback backend (the `mpv` package provides it on Linux; on Windows `libmpv-2.dll` ships beside the exe). Building from source also needs the libmpv linker symlink (`libmpv-dev` on Debian/Ubuntu, the `mpv` package on Arch); on Windows/MSVC point `TUITONE_LIBMPV_DIR` at an mpv-dev tree (see `build.rs`)
* optionally **yt-dlp** (last-resort stream fallback), **ffmpeg** (spectrum for DASH/HLS module streams), a **Discord desktop client** (Rich Presence), and a **D-Bus session bus on Linux** (for MPRIS)

### Prebuilt binaries

Grab the latest release from [Releases](https://github.com/lciszewski27/tuitone/releases):

| Platform | File | Runtime requirements |
|---|---|---|
| Linux x86_64 | `tuitone-linux-x86_64.tar.gz` | `libmpv` (the `mpv` package) and optionally `yt-dlp` |
| Windows x86_64 | `tuitone-windows-x86_64.zip` | none — **libmpv is bundled** (optional `yt-dlp`) |

Every release also ships `SHA256SUMS`; verify a download with
`grep tuitone-linux <(curl -fsSL https://github.com/lciszewski27/tuitone/releases/latest/download/SHA256SUMS) | sha256sum -c -`
(run it in the directory holding the file).

#### Linux: manual tarball install

The tarball has a plain FHS layout — `bin/tuitone` plus the desktop file,
icon and docs under `share/` — so it drops straight into `~/.local`:

```sh
tar -xzf tuitone-linux-x86_64.tar.gz -C ~/.local --strip-components=1
tuitone            # ~/.local/bin/tuitone (needs ~/.local/bin in PATH)
```

That also installs the media-widget entry/icon
(`~/.local/share/applications/tuitone.desktop`,
`~/.local/share/icons/hicolor/scalable/apps/tuitone.svg`). To run it
without installing, extract anywhere and call `./tuitone-vX.Y.Z-linux-x86_64/bin/tuitone`.
The binary links the system `libmpv.so.2` dynamically — on Debian/Ubuntu
install `libmpv2` (or the `mpv` package), on Arch/Fedora the `mpv` package.

#### Linux: [mise](https://mise.jdx.dev)

mise's GitHub backend installs straight from the release tarball — it
auto-detects the `tuitone-linux-x86_64.tar.gz` asset by OS/arch, strips
the top-level directory and puts `bin/` on `PATH`; checksums are verified
against the published `SHA256SUMS`/GitHub digest:

```sh
mise use -g github:lciszewski27/tuitone@latest   # global tool (drop -g for a project-local mise.toml)
mise use -g github:lciszewski27/tuitone@0.1.7    # pin a version instead of tracking latest
tuitone
```

Project-local equivalent in `mise.toml`:

```toml
[tools]
"github:lciszewski27/tuitone" = "latest"
```

The same conventional layout (`tuitone-linux-x86_64.tar.gz`, holding
`bin/tuitone` under a versioned top-level directory) is what other
archive-based package managers expect, so ubi-style installers and aqua
registry entries can point at it unchanged.
Note that — like the manual tarball — a mise install still needs the
system `libmpv` (the `mpv` package); mise manages the tuitone binary
itself, not its runtime libraries. Linux x86_64 only, for now.

#### [Nix](https://nixos.org)

The repo ships a flake (`flake.nix` + `nix/tuitone.nix`, with a legacy
`default.nix` for non-flake users). Unlike the tarball, the Nix build
compiles from source against nixpkgs' `libmpv` and wraps `ffmpeg` +
`yt-dlp` onto `PATH`, so no system packages are needed beyond Nix itself:

```sh
nix run github:lciszewski27/tuitone                       # run it, nothing installed
nix profile install github:lciszewski27/tuitone           # install into your profile
nix build                                                 # from a checkout -> ./result/bin/tuitone
nix develop                                               # dev shell: cargo + libmpv + ffmpeg + yt-dlp
nix-env -i -f default.nix                                # legacy, no flakes required
```

On older Nix without flakes enabled, prefix the flake commands with
`--experimental-features 'nix-command flakes'`. Home Manager / overlay
users can consume the package directly:

```nix
# flake input: tuitone.url = "github:lciszewski27/tuitone";
home.packages = [
  inputs.tuitone.packages.${pkgs.stdenv.hostPlatform.system}.tuitone
];
# or expose it in a package set: overlays = [ inputs.tuitone.overlays.default ];  ->  pkgs.tuitone
```

#### Windows

Unzip `tuitone-windows-x86_64.zip` and run `tuitone.exe` with `libmpv-2.dll` kept beside it (the loader looks there first). `[player] mpv_binary` is ignored since playback moved in-process; if libmpv cannot be loaded the TUI still starts and reports the error on first play (or use `--no-player`).

### From source

```sh
# 1. Clone the repository
git clone https://github.com/lciszewski27/tuitone.git
cd tuitone

# 2. Build the release binary
cargo build --release

# 3. Run it
./target/release/tuitone                  # TUI (needs libmpv)
./target/release/tuitone --no-player      # demo mode, no audio (UI testing)
```

Or with cargo directly: `cargo install --git https://github.com/lciszewski27/tuitone`

### Quick start (CLI playground)

```sh
tuitone search "metallica" -n 50                 # quick YTM search
tuitone search "metallica" -n 50 --pages 3       # pagination debug
tuitone browse MPREb_EvUaRykfAC1                 # album/playlist/artist tracks (+ releases for artists)
tuitone lyrics "Metallica" "Master of Puppets" --duration 515
tuitone spectrum "https://example/audio.m4a" --format m4a
tuitone modules                                  # list installed .arch modules
tuitone media                                    # diagnose OS media controls (playwire)
tuitone discord                                  # diagnose Discord Rich Presence
tuitone module-resolve "Master of Puppets - Metallica"   # why YTM instead of the module?
tuitone module-config <id>                       # show module settings (secrets stay hidden)
tuitone module-config <id> apiToken '…'          # save a secret
tuitone package modules/example /tmp/example.arch
tuitone check /tmp/example.arch
tuitone module-test /tmp/example.arch "demo"
```

## ⌨️ Keyboard shortcuts

| Key | Action |
|---|---|
| `/` then `Enter` | Search mode (type query, Enter searches; `↑/↓` picks a suggestion). `Backspace` outside typing clears the whole query and starts typing immediately |
| `Enter` | Play highlighted entry — **works on every tab**: track plays directly; album/playlist **opens its tracklist** (Enter inside plays from there); artist opens the **artist page** (Top 5 + Albums/EPs with live preview). On **Queue** it plays the selected row; with an empty search box it plays the highlighted **For you** pick |
| `j/k` or `↑/↓`, `Tab` | Navigate / switch result tab (tabs show counts). Reaching the end of a list loads the next page of results. On the empty-search **Discover** screen `Tab` switches between *Recent searches* and *For you*. On an **artist page** `Tab` switches between the left list and the preview pane |
| `1-7`, `,` | Screens: **Now Playing** / Search / Queue / Library / Help / Settings (Browse is a Search sub-view) |
| `Space` | Play/pause (**resumes** the restored session after a restart; at EOF it restarts the track) |
| `n` / `p` (`N`) | Next / previous |
| `r` | Cycle repeat: **off → all → one** (all = loop queue, one = loop track; manual `n` still skips under repeat-one). In Library plain `r` keeps its history-sync meaning |
| `S` | Toggle shuffle (next track is a random pick, never the current one) |
| `←/→` or `b/f` | Seek ∓10s |
| `+` / `-` | Volume (step configurable in Settings) |
| `a` | Add highlighted entry to queue (whole album/playlist/artist on those tabs; Search/Library/Browse only — elsewhere it does nothing, so a stray press can't mutate the queue) |
| `A` / `B` | Quick jump: artist page / album page of the current track (resolved in the background when the track carries no ids) |
| `x` | Queue: remove the selected track (stops playback if it was the current one) |
| `l` | Like current track (favorites) |
| `m` | Toggle modules on/off |
| `s` / `q` | Stop / quit |
| `,` in Settings | Enter toggles, ←/→ adjusts, saved to `config.toml` |

## 🧩 Modules (`.arch`, QuickJS)

Compatible with the ArchiveTune module spec v1: ZIP with `manifest.json` + `provider.js` (+ optional `icon.png`), `sha256` verified, `module.exports = { searchTracks, getTrackStreamUrl, ... }`. **ArchiveTune extension packages** (`"runtime": "extension"`, `registerExtension({ searchTracks, download, ... })`) are supported too: `download` is adapted to stream resolution, `file.download`/`file.downloadSegments` transfers are captured, and `downloadSegments@1`/`preparedContext@1` runtime features are accepted.

- Install: `tuitone package <dir> out.arch`, then copy to the modules dir (or download the `.arch` yourself).
- Settings: each module's `settings` render as typed values; required credentials block playback until set in `<id>.settings.json`. Secrets are never logged.
- Resolution order: enabled modules by `priority`, then YouTube Music. Module failures fall through to the next provider.
- Per-module enable/disable: Settings (`5` or `,`) → **Tab** to the module pane → ↑↓ select → Enter toggles. Persisted as `<id>.disabled` next to the `.arch`, applies to the next playback/lyrics lookup.
- Unsupported: `appAttestation@1` (no Android Keystore on desktop) — attested modules are rejected with a clear error.

See [MODULES.md](MODULES.md) for the full authoring guide and [modules/example/](modules/example/) for a working demo (search + stream + lyrics, offline-capable).

## 🛠️ Tech Stack & Architecture

| Layer | Choice |
|---|---|
| Language | Rust 1.95+ |
| UI | ratatui + crossterm (9 built-in themes + custom themes in `~/.config/tuitone/themes/`, one module per screen) |
| Playback | embedded libmpv (`libmpv2` bindings) on a dedicated thread, Tokio channels + property-observer events, `config=no` for determinism |
| Streaming | InnerTube multi-client (VISIONOS → ANDROID_VR → ANDROID_MUSIC → WEB_REMIX+decipher → TVHTML5_SIMPLY → yt-dlp), ArchiveTune-style |
| Modules | QuickJS (rquickjs) with sandboxed host APIs |
| Desktop | OS media controls via playwire (MPRIS on Linux, SMTC on Windows, Now Playing on macOS); Discord Rich Presence IPC |
| Analysis | Symphonia (+ pure-Rust Opus) decode → 24-band FFT spectrum; ffmpeg fallback for manifests |

### Project structure

```
src/
  main.rs        CLI (tui / login / account / history / suggest / search / package / check /
                 inspect / modules / module-test / module-resolve / browse / module-config /
                 lyrics / spectrum / discord / media)
  app/           App state split by concern (mod.rs struct + new/run loop; playback, search,
                 browse, prepare, media, keys, persistence, storyboard modules)
  config/        TOML config + XDG (Linux) / AppData (Windows) paths
  core/          model.rs (Track/Album/Artist/Playlist/ArtistRelease/StreamInfo/Lyrics) +
                 provider.rs (MusicProvider trait)
  cover/         Cover art: ratatui-image probe (Kitty/Sixel/iTerm2/halfblocks) + thumb cache
  providers/     mod.rs + local.rs stub; ytmusic/ (ArchiveTune-core-style multi-client in
                 client.rs, auth in auth.rs, in-process decipher in decipher.rs, response
                 parsing in parse.rs; suggestions, home feed, history sync, yt-dlp last resort)
  modules/       archive_tune/ (manifest.rs spec validation / package.rs .arch ZIP+sha256 /
                 manager.rs install/order/resolve/matcher), runtime/ (QuickJS + host APIs +
                 Promise draining), native/ (reserved for a future native API)
  player/        mod.rs (async Player API + demo mode) / backend.rs (embedded libmpv on a
                 dedicated thread, never opens a window; Tokio channels)
  platform/      media_controls/ (state.rs + playwire service: MPRIS/SMTC/Now Playing)
  history/       Session restore state + search-history/liked/listening-history files
  spectrum/      mod.rs background decode (Symphonia + Opus, local file:// included) + bands.rs FFT into 24 bands
  lyrics/        mod.rs lyrics providers (module → unison → lrc.red → lrclib → SimpMusic → KuGou) + source chooser; parse.rs LRC/TTML parsing
  discord/       Discord Rich Presence
  canvas.rs      Storyboard/canvas video frames for the Now Playing pane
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

UI conventions: every screen is a set of rounded cards; a card title never truncates a key hint mid-word (`theme::card_hint` drops the hint first); panes wider than ~90–96 cells sit side by side, narrower ones stack vertically. Each screen is snapshot-tested with ratatui's `TestBackend` at 110 and 70 columns.

## ⚡ Performance & footprint

Measured on the maintainer's machine (AMD Ryzen 5 5600X, 16 GiB RAM, Linux,
2026-12-11) with the release binary — your numbers will vary, especially
anything network-bound. Reproduce with [`scripts/benchmark.sh`](scripts/benchmark.sh).

| Metric | Measured |
|---|---|
| Release binary size | ~18 MiB (stripped, LTO) |
| CLI spawn (`tuitone --help`, median of 15) | ~74 ms (mostly dynamic-linker work on the large dependency closure) |
| TUI spawn → first frame (`--no-player`, via pty) | ~0.3 s |
| Idle memory, demo mode (`--no-player`, nothing playing) | ~64 MiB PSS median (54–64 MiB; ~116 MiB RSS incl. shared pages) |
| Idle memory, libmpv attached (nothing playing) | ~60–71 MiB PSS median across runs (~112–123 MiB RSS) |
| `tuitone search queen -n 5` | ~0.7–0.9 s (dominated by the YouTube Music round-trip) |
| Hermetic test suite | 104 tests in ~0.3 s (excluding compile time) |

Notes: PSS (proportional set size) is the honest footprint — RSS counts
shared-library pages (libmpv, ffmpeg, TLS) in full for every process.
Startup spikes above these medians briefly while the home feed, cover art,
and session queue load; the medians above are steady-state idle samples
over ~9 s. Playback itself is delegated to the linked libmpv, and the
spectrum adds a background decode thread only while a stream plays.

### Playback flow (ArchiveTune core model)

1. User picks a track → `App::play_track` (also fetches thumbnail → cover art). Stream resolution and lyrics fetching run in background tasks, so the TUI keeps responding while a module/provider is queried.
2. If modules are enabled: each enabled module runs `searchTracks(query, 10, ctx)` → best match (title/artist agreement, live/remix/cover markers) → `getTrackStreamUrl(id, quality, ctx)` → headless libmpv `loadfile`. Module lyrics via `getLyrics`.
3. Otherwise (or on module failure): `YtMusic::player_stream` tries the anonymous direct-URL clients (`VISIONOS` → `ANDROID_VR` → `ANDROID_MUSIC`, ArchiveTune's fallback order; visitorData primed once, each best-bitrate URL probe-validated with `Range: bytes=0-0` before use), then `WEB_REMIX` — requests include the player-JS `signatureTimestamp` (ArchiveTune `useSignatureTimestamp`), without which YouTube answers `UNPLAYABLE` and returns no `playbackTracking`. WEB_REMIX's ciphered formats are deciphered in-process (player-JS signature/`n` functions evaluated in QuickJS, NewPipe-style); only if every InnerTube path fails does resolution fall through to `yt-dlp -g`. The `playbackTracking` URL from whichever player response answered is carried over so history sync still works. At EOF, libmpv's end-of-file edge (`EndFile` EOF event / `eof-reached`) drives **Autoplay next**; if the queue ends and **Autoplay similar** is on, radio picks keep the music going.
4. Searching runs five parallel InnerTube queries; each tab keeps its continuation token, so scrolling near the end of a list fetches and appends the next page (`SearchResults::continuations` + `MusicProvider::search_more`).

## 📁 Files & configuration

- Config: `~/.config/tuitone/config.toml` (`%APPDATA%\tuitone\tuitone\config\config.toml` on Windows; created on first run, saved as soon as a setting changes and again on exit; untouched configs are never rewritten — hand edits and typos are preserved)
- Themes: `~/.config/tuitone/themes/*.toml` (custom palettes, any number of files; alongside the config directory on Windows; pick them in Settings → Theme, or set `[ui] theme` in `config.toml`)
- Modules: `~/.local/share/tuitone/modules/*.arch` (+ `<id>.settings.json` for credentials)
- Favorites: `~/.local/share/tuitone/liked.json`
- Session: `~/.local/share/tuitone/session.json` (current track, queue + position, volume, modules on/off — restored on launch, opens on Now Playing)
- Search history: `~/.local/share/tuitone/search_history.json` (recent searches on the empty search screen)
- Listening history: `~/.local/share/tuitone/history.json` (local "Recently played"; synced to YouTube Music when signed in — check with `tuitone history [--remote]` or Library → `r`)
- Settings live in `config.toml` (`[player] autoplay_next/autoplay_similar/repeat/shuffle/seek_step_secs/volume_step`, `[ui] show_lyrics_pane/theme/transparent_background`, `[spectrum] enabled`, `[media] enabled`, `[discord]`, `[ytmusic] save_history/history_threshold_secs`, `[lyrics] providers/timeout_secs/quickshell_ipc/quickshell_socket`) and are editable from the Settings screen. See [config.example.toml](config.example.toml) for a fully commented starting point.

### Quickshell lyrics IPC (Linux)

With `[lyrics] quickshell_ipc = true` (the default; toggleable in Settings → **Quickshell lyrics IPC**), tuitone listens on `$XDG_RUNTIME_DIR/tuitone/lyrics.sock` (override with `[lyrics] quickshell_socket`). Quickshell connects with `Quickshell.Io.Socket` + `SplitParser` and receives one JSON object per line: on connect it immediately gets the latest state, then every update. A message always carries `type` (`"tuitone.lyrics"`), `version`, `state` (`pending` / `ready` / `unavailable` / `cleared`), `track_id`, `title`, `artist`, `artists`, `album`, `duration_secs`, `format` (`ttml` / `lrc` / `syllable` / `plain` / `none`), `lyrics` (raw text in `format`), `lines` (pre-parsed `start`/`end`/`text`/`backing`/`words`/`credit` entries for timesync), `lyrics_author` and `source_url`. Use `title`/`artist` to match the active MPRIS track. A `pending` message is sent as soon as a track starts; `ready`/`unavailable` follows when the lookup finishes.

### Themes

Built in: **Tokyo Night** (default), **Catppuccin Mocha**, **Catppuccin Latte**, **Rosé Pine**, **Rosé Pine Moon**, **Rosé Pine Dawn**, **Gruvbox Dark**, **Nord**, **Dracula**. Settings → **Transparent background** (`[ui] transparent_background = true`) clears the app/header/card panel fills (`Color::Reset`) so transparent or blurred terminal backgrounds show through, while text, borders, accents, pills and selection highlights stay coloured. In **Settings → Theme**, `Enter` opens the picker (arrow keys move, `Enter` applies, `Esc` closes) and `←/→` cycles directly; the selection persists as `[ui] theme` in `config.toml`.

Custom themes are TOML tables placed in `~/.config/tuitone/themes/*.toml` (several files and several themes per file are welcome; a single `themes.toml` also works). Colours are `#RRGGBB`/`#RGB`; omitted keys inherit from `extends` (default `tokyo-night`). Example:

```toml
# ~/.config/tuitone/themes/plain.toml
[my-theme]
label = "My Theme"
extends = "rose-pine"
accent = "#6cb6ff"
accent2 = "#b48ead"
```

Theme files are watched for hot reload (background poll, ~0.3 s): when matugen/pywal/wallust or you edit a theme file, the new palette applies immediately without restarting, and added/removed themes show up in the Settings picker live. A partially written/invalid file keeps the previous good palette until the write settles.

Drop-in generator examples live in [examples/themes](examples/themes/): `plain.toml`, `generate.py` (adaptive light/dark generator for pywal, wallust and base16), `pywal.toml`, `matugen.toml`, `wallust.toml` and `base16.toml`, with a key reference and setup notes in [examples/themes/README.md](examples/themes/README.md). Partial custom themes with a light `bg` and no `extends` inherit the light Catppuccin Latte base automatically, and hex colors may omit the leading `#`.

## 📊 Status & known gaps

- **Implemented**: YTM search + pagination, browse (album/playlist/artist incl. releases), stream resolution (direct clients → in-process decipher → yt-dlp), suggestions, account/history sync with session-expiry detection, lyrics (module → unison → lrc.red → lrclib → SimpMusic → KuGou, with a source-picker popup), cover art, module `fetch` host API, spectrum downloader, OS media controls, Discord RPC.
- **Local files**: the `LocalProvider` is still a stub — tuitone currently plays YouTube Music and `.arch` providers only.
- **Windows**: supported natively (embedded libmpv via `libmpv-2.dll` beside the exe, Discord RPC over named pipes). The Windows release is a zip with `tuitone.exe` + `libmpv-2.dll`; `yt-dlp` remains optional.
- YouTube Music uses private InnerTube endpoints; Google can change or break them at any time (the decipher and client profiles ride out most player changes; yt-dlp remains as a safety net). Login is optional and only needed for suggestions/history.
- Release binaries are built by CI for Linux x86_64 (`tuitone-linux-x86_64.tar.gz` with a `bin/` + `share/` FHS layout — installable by mise's GitHub backend, other archive-based package managers, or by extracting into `~/.local`; needs a system libmpv) and Windows x86_64 (zip with the exe + `libmpv-2.dll`), published with `SHA256SUMS`. A Nix flake in the repo root builds from source instead (`nix run github:lciszewski27/tuitone`). The backend code is platform-generic (no Unix/Windows-specific playback paths), so macOS/BSD builds only need a libmpv to link against; they are not built by CI yet.

## 🤝 Contributing

Issues and pull requests are welcome. Before sending a PR:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release
```

Network-dependent tests are `#[ignore]`d so CI stays hermetic — run `cargo test -- --ignored` when touching the provider or spectrum (`cargo test -- --ignored spectrum::` needs fixtures under `/tmp/spec_test/`; see `AGENTS.md`). Conventions and invariants worth breaking nothing of are collected in [AGENTS.md](AGENTS.md).

Release flow: bump `version` in `Cargo.toml`, add a `CHANGELOG.md` entry, commit, then push a matching tag (`git tag vX.Y.Z && git push origin vX.Y.Z`). The **Release** workflow checks that the tag matches the crate version, builds the Linux tarball (`tuitone-linux-x86_64.tar.gz`: a versioned `tuitone-vX.Y.Z-linux-x86_64/` tree with `bin/tuitone` + `share/` desktop/icon/docs — the layout mise's GitHub backend and other archive installers consume) and the Windows zip (exe + bundled `libmpv-2.dll`), and publishes them with `SHA256SUMS` and generated release notes. The Nix flake needs no release-time edit: `flake.nix`/`default.nix` read the version from `Cargo.toml`.

Never paste a YouTube/Google cookie into an issue — it is a full account session. `tuitone login` stores it in `config.toml` with owner-only permissions on Unix.

## 📄 License

MIT — see [LICENSE](LICENSE). Not affiliated with Google/YouTube. Modules are third-party code: review `.arch` files (they are ZIPs with readable `provider.js`) before installing, same as ArchiveTune.
