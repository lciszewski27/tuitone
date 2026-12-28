# Changelog

All notable changes to tuitone are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project aims to follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.7] - 2026-12-28

### Added
- Quickshell lyrics IPC on Linux: with `[lyrics] quickshell_ipc = true`
  (default; toggle in Settings → **Quickshell lyrics IPC**), tuitone serves
  the current track's lyrics as newline-delimited JSON on a local Unix
  socket (`$XDG_RUNTIME_DIR/tuitone/lyrics.sock`, overridable via
  `[lyrics] quickshell_socket`). Each message carries `state`
  (`pending`/`ready`/`unavailable`/`cleared`), track metadata for MPRIS
  matching, the raw lyrics and pre-parsed timed lines; a `pending` state is
  announced at track start, updates follow on lyrics arrival, source
  switch, replay and stop, and a newly connected client immediately
  receives the latest state.
- The lyrics source chosen with `L` is remembered per track in
  `lyrics_choice.json` and restored automatically the next time the same
  track's lyrics load; if the upstream text changes, the choice is matched
  by source/author instead of exact text.

### Changed
- Updated `tokio` to 1.55.0, `zip` to 9.10.0, `tracing` to 0.1.45 and
  `tracing-subscriber` to 0.3.24.
- The Help screen's file list shows the real per-platform paths (collapsed
  to `~` or `%APPDATA%` on Windows) instead of always Linux XDG paths.

### Fixed
- Settings could be lost on Windows: `config.toml` was only written on a
  clean exit, and Windows console apps are commonly terminated without
  running that path (closing the console window, Ctrl+Break). Changes are
  now flushed to disk as soon as they happen (and again on exit), save
  failures are reported in the status line and log instead of discarded,
  and config writes on Windows go through a temp file + replace fallback so
  a mid-write kill cannot truncate the file (`write_atomic` for JSON state
  got the same fallback). A theme fallback after a hot-reloaded theme was
  removed is marked dirty, and config serialization errors propagate.
- Artist pages showed no artwork for albums/EPs: YouTube Music artist
  release shelves wrap thumbnails under `thumbnailRenderer`; both shapes
  are now parsed so the preview covers appear.
- The spectrum analyzer lagged behind playback (and took seconds to catch
  up after seeking) because YouTube's CDN throttles plain GETs to roughly
  realtime; spectrum downloads now send `Range: bytes=0-` (unless the
  caller already set a `Range` header).

## [0.1.6] - 2026-12-18

### Added
- Theme switching in Settings → Theme: **Tokyo Night** (default),
  **Catppuccin Mocha**, **Catppuccin Latte**, **Rosé Pine**, **Rosé Pine
  Moon**, **Rosé Pine Dawn**, **Gruvbox Dark**, **Nord** and **Dracula**.
  Enter opens a picker with palette swatches, ←/→ cycles directly, and the
  choice is saved as `[ui] theme` in `config.toml`. Custom themes are TOML
  tables in `~/.config/tuitone/themes/*.toml` (multiple files/themes per
  file; colours inherit from `extends`, default `tokyo-night`; broken files
  are skipped with a log warning). The UI palette is now resolved at draw
  time, so changes apply instantly across every screen. Theme files are
  watched in the background for hot reload: when a generator (matugen,
  pywal, wallust, …) rewrites an active theme, the palette updates without
  restarting, and new/removed themes appear in the Settings picker live;
  partially written or invalid files keep the last good theme until they
  settle. Examples for plain hand-written themes, pywal, matugen, wallust
  and base16 are under `examples/themes/`.
- Transparent background option (Settings → **Transparent background**,
  `[ui] transparent_background = true`): app, header and card/popup panel
  fills resolve to the terminal default (`Reset`) so transparent or blurred
  terminal backgrounds show through, while text, borders, accents, pills and
  selection highlights stay coloured.
- Generator theme examples work for light schemes too: custom theme hex
  colors may omit the leading `#` (base16/wallust stripped forms), a partial
  theme with a light `bg` and no `extends` inherits the light Catppuccin
  Latte base, the matugen example uses mode-following Material surface
  roles (with corrected `[config]` instructions and `-m light`/`-m smart`
  note), pywal/wallust templates no longer use dark-biased ANSI slots for
  panels, base16 maps light/dark roles correctly, and a new
  `examples/themes/generate.py` derives brightness-aware surfaces for
  pywal, wallust and base16 output.
- Linux releases ship as `tuitone-linux-x86_64.tar.gz` instead of a bare
  executable: a versioned top-level directory holding `bin/tuitone` plus
  the desktop entry, icon and docs under `share/`. The conventional
  layout (an OS/arch-tagged `.tar.gz` asset with `bin/` inside) lets
  archive-based package managers install tuitone directly —
  `mise use -g github:lciszewski27/tuitone@latest` (mise's GitHub
  backend auto-detects the asset and the `bin/` directory), and the
  tarball also extracts cleanly into `~/.local`. Covered by the existing
  `SHA256SUMS` as before; the system-libmpv runtime requirement is
  unchanged.
- Nix support: a flake (`flake.nix`, `nix/tuitone.nix`) plus a legacy
  `default.nix`. `nix run github:lciszewski27/tuitone`,
  `nix profile install …`, a Home Manager-friendly package and overlay,
  and a `nix develop` shell (cargo + libmpv + ffmpeg + yt-dlp). The Nix
  build links nixpkgs' libmpv and wraps ffmpeg/yt-dlp onto `PATH`; the
  package version is derived from `Cargo.toml`, so releases need no Nix
  edits.

### Changed
- Updated `tokio` to 1.54.2 (dependency patch release).

### Fixed
- Cover art was missing for album and playlist tracks: current YouTube Music
  browse responses wrap the page header in `musicResponsiveHeaderRenderer`
  (inside `contents`) instead of the legacy top-level `musicDetailHeaderRenderer`,
  so header artwork extraction returned nothing. Tracklist rows carry no
  thumbnails of their own, leaving tracks from album/playlist pages with no
  cover in Now Playing and the album page's header fallback on "No art".
- Repeat-one could switch to a different track or stop at end-of-track.
  Tracks started from the search autocomplete dropdown were played without
  being added to the queue, leaving `queue_pos` stale or empty; repeat-one
  then replayed the stale queue entry or never fired. All play paths now
  keep the queue position pointing at the playing track, repeat-one
  reconciles against the track that is actually playing (even after the
  queue was cleared), and a cleared queue at EOF no longer silently plays
  the stale search results.
- Repeat/autoplay could stay disabled after a failed resolve or load: the
  "EOF consumed" flag was set even when the player was not at EOF and was
  never cleared, and a manual skip past the last track set it while the
  track kept playing. It is now raised only at a real EOF and cleared when
  a new playback starts.
- A late "autoplay similar" radio reply could hijack playback mid-song if
  the user had already started or stopped another track while the request
  was in flight; replies for a seed that is no longer current are ignored.
- The Settings description for "Autoplay next track" described autoplay
  similar instead.

## [0.1.5] - 2026-12-16

### Added
- Album and playlist pages open with an artwork header — square cover beside
  the title, artist, track count and runtime — instead of a plain metadata
  line. The cover is fetched in the background into the existing browse slot
  (with a loading placeholder), and falls back to the first track's artwork
  when the provider has no album image.
- Repeat modes, cycled with `r`: **off → all → one**. `all` loops the
  whole queue (wrapping to the first track, also on a manual `n` at the
  end; it wins over autoplay-similar at the queue end), `one` loops the
  current track at end-of-track while a manual skip still advances. In
  Library plain `r` keeps its history-sync meaning (`R` cycles there).
  A non-off mode also advances at track end when autoplay-next is off.
  Persisted as `[player] repeat = "off" | "all" | "one"`; parsing is
  lenient so a mistyped value reads as `off` instead of failing load.
- Shuffle toggle with `S`: the next track is a random queue pick, never
  the current one (`[player] shuffle`). Both modes have Settings rows
  (Repeat cycles with Enter/←/→), are announced on the status line, and
  show as chips in the player footer and in the queue stats while
  active. OS media controls report Next correctly under both modes.

### Changed
- UI refresh across every screen: a Tokyo Night-inspired palette, borderless
  header/footer chrome, cards with right-aligned key hints, pill tabs and
  status chips, aligned duration columns, centered empty states, and a
  poster-style Now Playing hero and Queue rail. Track durations no longer
  render inside brackets.
- `theme::card_hint` replaces `fit_title` for card titles with key hints: the
  hint is dropped whole before the title truncates, and is right-aligned on
  the border instead of appended to the title.
- Lyrics attribution shows short labels instead of long URLs — `Lyrics from
  Unison`, `submitted by <name>`, and `via <author>` for other sources — so a
  credit line never truncates mid-URL. Linked labels are accent-underlined;
  left-clicking one opens its song, curator, or source page in the system
  browser.

### Fixed
- Discord Rich Presence never connected on Windows: the
  `discord-rich-presence` crate opened `\\?\pipe\discord-ipc-N`, a path form
  `CreateFile` rejects for named pipes. RPC now uses an in-house IPC client
  (`\\.\pipe\...` on Windows, Unix socket elsewhere, one shared framing and
  handshake), and activity timestamps are sent in milliseconds as the IPC
  schema requires (seconds were read by Discord as 1970 dates, breaking the
  elapsed timer on every platform).
- Repeat-one kept breaking at end-of-track. It first replayed through the
  full `play_track` path, re-resolving the stream and re-fetching lyrics,
  cover and spectrum on every loop. An in-place restart then sought to 0
  with mpv — but at EOF mpv has unloaded the file (`keep-open=no`), so
  that seek restarted nothing and left a dead `Stopped` state (EOF flag
  cleared) that neither repeat-one nor Space could revive. The backend
  now reloads the same stream on an EOF toggle and reports Playing only
  once the demuxer delivers, falling back to a full provider reload if
  that fails; Space reloads the current track through the provider
  whenever playback still could not restart.
- Config save duplicated the canonical `[media]` table into files that
  still had the legacy `[mpris]` table (kept as a serde alias), so the
  next load died with `duplicate field \`media\`` and the app would not
  start. Load now self-heals such files (canonical table wins) and
  save drops the legacy table whenever `[media]` is written.

## [0.1.4] - 2026-12-11

### Added
- Resolved-stream format and bitrate shown next to the provider label
  (status line, footer, queue rail), e.g. `ytmusic:VISIONOS · Opus ·
  160 kbps`, derived from whatever the provider reported (mime codecs,
  bitrate, googlevideo URL parameters). When nothing is known, only the
  provider is shown.
- GitHub issue/PR templates (bug reports warn against pasting cookie
  values) and a measured "Performance & footprint" section in the README
  (~18 MiB binary, ~60–71 MiB idle PSS), reproducible via
  `scripts/benchmark.sh`.

### Changed
- Playback backend migrated from an external `mpv` daemon (JSON IPC over a
  Unix socket / Windows named pipe) to libmpv embedded in-process
  (`libmpv2` bindings). A dedicated thread owns the player handle; the UI
  talks to it over Tokio channels and playback state now arrives from
  property-observer events instead of polling. Seeking, volume, pause,
  streaming headers, DASH/HLS/FLAC demuxer hints, EOF/autoplay and error
  reporting (via the same `mpv.log` tail) behave as before, and the
  `Player` API is unchanged. `[player] mpv_binary` is now ignored.
  Linux needs a system libmpv at runtime (the `mpv` package); the Windows
  release is now a zip with `libmpv-2.dll` beside `tuitone.exe` instead
  of a single exe with an embedded `mpv.exe`. The spectrum analyzer
  (Symphonia) is untouched.
- Desktop media controls migrated from the hand-rolled Linux-only MPRIS
  service to [`playwire`](https://github.com/SFG5453/playwire): MPRIS on
  Linux (same `org.mpris.MediaPlayer2.tuitone` identity), SMTC on Windows
  (attached to the console window), Now Playing on macOS — so media keys
  and OS widgets work on every platform. Config section renamed
  `[mpris]` → `[media]` (the old name still parses), the diagnostic
  subcommand is now `tuitone media` (`mpris` kept as an alias), and the
  crate MSRV is now Rust 1.95 (playwire 2.2's requirement).
- Source tree reorganized into per-feature directories with no behavior
  changes: `app/` (split by concern: playback/search/browse/prepare/media/
  keys/persistence/storyboard), `core/` (model + provider trait),
  `player/` (async API + libmpv backend thread), `providers/` (local stub +
  `ytmusic/` split into client/auth/decipher/parse), `modules/`
  (`archive_tune/` format code vs `runtime/` QuickJS host, `native/`
  reserved), `platform/media_controls/` (state + playwire service),
  `history/` (session + history/liked/search-history files), and
  `config/`, `cover/`, `discord/`, `lyrics/` (+parse), `spectrum/` (+bands)
  as directory modules. CLI commands, config format, `.arch` format, and
  on-disk data files are unchanged.

### Fixed
- Intermittent playback failures on some VISIONOS-issued googlevideo
  tokens: the provider probe now sends the same open-ended range request
  mpv streams with (instead of a 1-byte bounded probe that bad tokens
  accepted), so unplayable tokens are rejected during resolution and the
  next client is tried; VISIONOS/ANDROID_VR also get one fresh-response
  retry before the yt-dlp fallback. mpv's `ytdl_hook` is disabled in the
  embedded backend (`ytdl=no`) so a failed direct load no longer spawns a
  masking yt-dlp retry — error reports now show the real cause.
- Signed-in configs resolving everything through yt-dlp: the saved
  (account) `visitorData` was being fed to the anonymous clients, and
  googlevideo 403s the tokens issued under it. Anonymous clients now
  always use freshly primed anonymous visitorData (as ArchiveTune's MWEB
  session does), restoring the fast direct-resolution path.
- Album and playlist pages never showed cover art: their browse requests
  carried no image URL and the browse-cover slot was never kicked for
  non-artist pages. Covers now load from the album/playlist thumbnail
  (falling back to the first track's).

## [0.1.3] - 2026-12-11

### Changed
- Dependencies updated (Dependabot round): `zip` 2→9, `rquickjs` 0.9→0.15
  (`Ctx::drain_jobs` replaces `execute_pending_job`), `sha1` 0.10→0.11
  (digest 0.11), `ratatui` 0.29→0.30 with `ratatui-image` 8→12
  (its `chafa-dyn` default feature is disabled — it needs the system
  libchafa; `Picker::halfblocks()` replaces the removed `from_fontsize`
  fallback), GitHub Actions bumped (checkout v7, upload-artifact v7,
  download-artifact v8, action-gh-release v3), plus a full `cargo update`.
  Second grouped round: `zbus` 5→6 (`service` feature for the interface
  macro, `RequestNameFlags::DO_NOT_QUEUE`, `zbus::Variant`/`ObjectPath`
  replace the deprecated `zvariant` aliases), `toml` 0.8→1,
  `discord-rich-presence` 0.2→1.1 (`DiscordIpcClient::new` is now
  infallible), `crossterm` 0.28→0.29, `base64` 0.22→0.23, `sha2`/`md-5`
  0.10→0.11 (all hashes now on digest 0.11); `enumflags2` dropped.
- Dependabot now groups all updates into a single PR per ecosystem
  instead of one PR per crate.

### Fixed
- Animated-canvas lag: frame image protocols are now built once on the
  fetch thread and swapped from a cache (previously each 167 ms tick
  cloned and re-encoded a 480×480 frame on the UI thread); extracted
  frames shrink to 320×320, matching the on-screen pane size.
- Ctrl+C now quits as documented (previously it cleared the queue on the
  Queue screen and typed "c" into the search box); other Ctrl+key combos
  no longer trigger bare-letter commands.
- Help screen is scrollable (j/k/arrows/PgUp/PgDn/g/G): its content no
  longer clips at standard 24-row terminals. Added PgUp/PgDn page
  movement (±10) on list screens.
- Paused/stopped playback no longer shows frozen spectrum bars labelled
  "live FFT" (flat silence instead, per AGENTS.md UI rule 3); stopping
  clears stale cover art / lyrics / canvas instead of showing the
  previous track's artwork over "Nothing playing".
- Library `l` (like) now acts on the highlighted row; playing from
  Library now moves the Queue cursor to the playing row.
- Discover card titles go through `theme::fit_title` (hints are dropped
  whole instead of clipped mid-word at 110/70 columns).
- mpv IPC replies are matched by `request_id` with a 2 s timeout: a
  wedged daemon can no longer freeze the TUI, event lines arriving
  before a reply are no longer misread as results, a crashed mpv is
  respawned on the next load, and Space after Stop no longer invents a
  phantom "Playing" state over silence.
- Provider: `playbackTracking` (history sync) is preserved when a
  player client bails without a usable format; WEB player requests are
  no longer sent without `signatureTimestamp`; search continuation
  tokens are scoped to their tab (previously one token was shared by
  all tabs and could exhaust the wrong one); a search where every
  parallel request fails now reports an error instead of empty results;
  untransformed (throttled) `n` URLs are skipped instead of accepted;
  durations ≥ 1 h parse (`H:MM:SS`) and render correctly; wrong-artist
  title matches no longer register history listens.
- Modules/security: `.arch` entries are size-capped before (and during)
  decompression (zip-bomb safe); module `fetch` and cover-art downloads
  stream with byte caps instead of buffering unbounded bodies; QuickJS
  runs with the documented 32 MiB / 1 MiB limits and a deadline
  interrupt handler; module storage, module settings and `config.toml`
  are written owner-only (0600) on Unix; `--config <path>` saves now go
  back to that file; the TTML parser survives characters like `İ`
  (previously a panic on the UI thread) and caps nesting/input size;
  canvas UUID/protobuf parsing is overflow-safe.
- Session/liked/history/search-history JSON writes are atomic
  (temp file + rename), so a kill mid-checkpoint cannot truncate them.

### Added
- Lyrics: SimpMusic and KuGou providers (ArchiveTune parity); all
  providers are queried in parallel in the configured order — the first
  hit shows by default and `L` opens a source-chooser popup with a
  4-line preview per candidate only when the default looks wrong.
  Unison lyrics now use the current Unison API and end with the
  required credit ("Lyrics from Unison — <song page>" + a separate
  "submitted by <name> (<curator link>)" line), rendered dim gray
  after a blank separator. The lyrics pane shows an animated
  "fetching lyrics" spinner while providers answer.
- Search-box line editing: ←/→/Home/End move the cursor (drawn at the
  editing position), Delete deletes forward, Alt+Backspace / Ctrl+W
  delete the previous word, Ctrl+U/Ctrl+K kill to start/end of line,
  Ctrl+A/Ctrl+E jump to start/end.
- `CHANGELOG.md`, `.github/dependabot.yml`, `.editorconfig`.
- `config.example.toml` now documents `[canvas]` and `ui.show_canvas`.

## [0.1.2] - 2026-12-09

- Animated canvas artwork, cover-art fallback fixes, spectrum decode budget.
- Album-page parsing polish; README rewrite for GitHub.

## [0.1.1] - 2026-12-07

- Tune version bump; FLAC visualizer and TUI polish carried over from 0.1.0 line.

## [0.1.0] - 2026-12-02

- Initial releases: YouTube Music provider (InnerTube + in-process
  decipher + yt-dlp fallback), `.arch` QuickJS modules, headless mpv
  daemon, browse/artist pages with quick jumps, autoplay, MPRIS,
  Discord Rich Presence, native Windows support with bundled mpv.
