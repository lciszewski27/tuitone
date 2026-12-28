# AGENTS.md

Guidance for coding agents working in this repository. Read this before making
changes; it records the conventions and invariants that are easy to break and
expensive to discover later.

## Orientation (60 seconds)

```sh
cargo build                 # debug binary at target/debug/tuitone
./target/debug/tuitone --help
./target/debug/tuitone --no-player          # TUI without libmpv (safe UI work)
./target/debug/tuitone search "queen" -n 5  # provider smoke test
cargo test                  # hermetic suite
```

Prefer `--no-player` when iterating on the UI: it needs no audio device and no
libmpv. Building links the system `libmpv` on Linux (the `mpv` package
provides the runtime library; `libmpv-dev` the linker symlink CI installs).
`RUST_LOG=debug` (or `--log debug`) surfaces provider/module decisions
without changing code.

## What this project is

`tuitone` is a cross-platform music TUI in Rust: YouTube Music is the default
provider, and `.arch` QuickJS modules (the ArchiveTune module format) are first
class audio sources. Playback is delegated to libmpv embedded in-process
(headless: no window, no OSD); the app itself never opens one either.

Reference implementations for behaviour we mirror live on this machine (not in
this repo) under `Projects/Active/archivetune_tidal/` and
`Projects/Active/semitonearchivetune/`. When a feature claims to follow
"ArchiveTune", read the Kotlin source there rather than guessing.

## Required checks before you finish

CI runs these and fails the build otherwise:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

`clippy` is deny-by-default for warnings: never leave a warning behind, and do
not `#[allow]` one to make it pass unless the lint is genuinely wrong here.

Network-dependent tests are `#[ignore]`d so CI stays hermetic. Run them when you
touch the provider or the spectrum analyzer:

```sh
cargo test -- --ignored
```

Some ignored tests need fixtures under `/tmp/spec_test/` (a FLAC at
`tone.flac`, an extensionless copy at `audio_no_ext`). Generate them with:

```sh
mkdir -p /tmp/spec_test
ffmpeg -hide_banner -loglevel error -f lavfi \
  -i "sine=frequency=440:sample_rate=48000:duration=6" -ac 2 \
  /tmp/spec_test/tone.flac
cp /tmp/spec_test/tone.flac /tmp/spec_test/audio_no_ext
```

## Layout

```
src/
  main.rs          clap CLI: tui, login, account, history, suggest, search,
                   package, check, inspect, modules, module-test,
                   module-resolve, browse, module-config, lyrics, spectrum
  app/             App state split by concern: mod.rs (struct, new/run loop),
                   playback.rs, search.rs, browse.rs, prepare.rs (lyrics/
                   covers/canvas), media.rs, keys.rs, persistence.rs,
                   storyboard.rs; background message channels, queue/play flow
  config/          TOML config + XDG/AppData paths, defaults (`d_*` fns)
  core/            model.rs (Track/Album/Artist/Playlist/StreamInfo/Lyrics) +
                   provider.rs (the `MusicProvider` trait every source implements)
  providers/       mod.rs (default provider) / local.rs stub /
                   ytmusic/ (mod.rs = client impl + fallback order,
                   client.rs profiles, auth.rs cookies/SAPISIDHASH,
                   decipher.rs player-JS extraction, parse.rs responses;
                   history sync, yt-dlp fallback)
  modules/         archive_tune/ (manifest.rs validation / package.rs .arch
                   ZIP+sha256 / manager.rs install/order/resolve/matcher) +
                   runtime/ (QuickJS + host APIs) + native/ (reserved)
  player/          mod.rs (async Player API + demo mode) / backend.rs
                   (embedded libmpv on a dedicated thread; Tokio command/
                   snapshot channels, property-observer events)
  platform/        media_controls/ (state.rs snapshot/commands +
                   mod.rs playwire service: MPRIS/SMTC/Now Playing)
  history/         session state + search-history/liked/listening-history files
  cover/           ratatui-image picker + thumbnail cache
  spectrum/        mod.rs (background decode) + bands.rs (24-band FFT)
  lyrics/          mod.rs (provider chain) + parse.rs (LRC/TTML parsing)
  discord/         Rich Presence
  canvas.rs        storyboard/canvas video frames for the Now Playing pane
  ui/              one module per screen (see below)
```

`ui/` is split by concern, and the split is load-bearing:

- `theme.rs` — active palette handles (`pub(super)`), built-in themes +
  `themes/` TOML loading, theme picker, `card`, `card_hint`,
  `truncate_text`, `truncate_spans`. **All styling lives here.**
- `header.rs`, `search.rs`, `queue.rs`, `library.rs`, `settings.rs`, `now.rs` —
  one screen each, exporting a single `pub(super) fn draw_*`.
- `visualizer.rs` — spectrum bars/labels/colors **and** synced-lyrics rendering.
- `player.rs` (in `ui/`) — the now-playing footer.
- `mod.rs` — `draw()`, the screen dispatch, and the cross-screen snapshot tests.

Add a new screen as a new module + one dispatch arm; do not grow `mod.rs`.

## UI rules

These were fixed after they caused real bugs; keep them.

1. **Never clip a hint mid-word.** Card titles built from a label plus key
   hints must go through `theme::card_hint(title, Some(hint), focused, width)`.
   It drops the hint entirely before truncating `title`, because
   `n/p next/p╮` is worse than no hint. `card(format!("… · …"))` with a hint is
   a smell.
2. **Responsive panes.** Side-by-side splits need room for their columns: 96
   cells for Settings/Library, 90 for the two-column Help. Below the threshold
   they stack vertically (see `draw_settings`, `draw_library`, `draw_help`).
   Two half panes at 70 columns truncate every label to ~8 cells, so
   `test narrow_screens_stack_and_stay_readable` guards this.
3. **Say what is actually drawn.** The visualizer label comes from
   `App::spectrum_is_live()` and the same predicate drives `big_spectrum`; a
   paused or stopped player renders flat silence, not a fake animated
   spectrum. Do not reintroduce a decorative fallback that is indistinguishable
   from real bars while paused.
4. **Do not repeat the track title.** It owns the footer's first line. Status
   strings carry the action, not the title again.
5. **Avoid terminal-specific glyphs.** Nerd Font icons (e.g. `U+F17B`) render as
   boxes on stock fonts; prefer plain ASCII or well-supported box-drawing.
6. **Text-only terminals** get the full pane for the spectrum; cover art only
   renders under Kitty/Sixel/iTerm2. Halfblocks are enabled for the big cover
   but not for the small footer thumbnail, which degenerates into noise at that
   size.
7. Every screen must survive the `TestBackend` snapshots in `ui/mod.rs` at both
   110 and 70 columns. Add an assertion there when you add a screen.
8. **Modifier keys are not letters.** `on_key` handles Ctrl+C/Ctrl+Q quit
   centrally and ignores other Ctrl combos; Char arms must never fire on
   Ctrl+letter (Ctrl+C once cleared the queue). Long screens (Help) scroll
   via `App::help_scroll` instead of clipping at 24 rows.

## Spectrum / visualizer (FLAC and friends)

The analyzer must work for every source, and previously did not:

- `file://` URLs are supported (`spectrum::local_path`) — module streams are
  materialized as local manifests, and local media hits this path.
- Extensionless CDN URLs and mismatched hints are fine: `decode_buffer_to_bands`
  tries the URL suffix, then the caller's `format_hint`, then no hint.
- `file://` is read once (bounded by `MAX_BYTES`); HTTP is streamed first and
  only re-fetched if the container needs seeking.
- FFT bins are split between neighbouring bands (bilinear), not snapped, so the
  bars stay continuous.

When you touch decode, run `cargo test -- --ignored spectrum::`. The live tests
cover HTTP FLAC, `file://` FLAC, and extensionless-without-hint.

`player::lavf_format` maps DASH/HLS and an explicit FLAC label to an ffmpeg
demuxer. Progressive codecs are deliberately left to mpv's own probing; do not
add forced demuxers for them without a failing case in hand.

## Provider invariants (YouTube Music)

- Every InnerTube player request must send `signatureTimestamp` on WEB clients
  (`InnertubeClient::use_signature_timestamp`, resolved from the player JS and
  cached). Without it YouTube answers `UNPLAYABLE` and omits
  `playbackTracking`, which silently disables history sync.
- `playbackTracking` is extracted from the player response **independently** of
  whether a direct format exists; a ciphered-only response still yields the
  telemetry URL, and it must survive the `yt-dlp` fallback.
- History reporting is an account feature: only attach the tracking URL when
  signed in, and keep the app from retrying it when logged out.
- Search continuation tokens are scoped per tab (`parse_search(v, kind)`);
  never copy the mixed response's token into Albums/Artists/Playlists — a
  wrong-kind page exhausts that tab's pagination. If every parallel search
  fails, `search()` returns the error rather than empty-Ok results.
- Secret-bearing files (`config.toml`, `<id>.settings.json`,
  `<id>.storage.json`) are written via `config::write_private` (0600 on
  Unix from creation, chmod after rewrite). `Config::save` writes back to
  the `--config` path recorded at load, not the default path.

## Modules

`.arch` packaging, the manifest schema, host APIs and limits are documented in
[MODULES.md](MODULES.md). That file is the contract; update it and the tests
together if you change runtime behaviour. Modules are untrusted JavaScript:
never weaken the ZIP/size/checksum validation, and keep credentials in
`<id>.settings.json`, never in the package.

## State, persistence and I/O

- Config lives in `config.toml` and is only rewritten when `config_dirty` is
  set, so hand edits and typos are preserved. Changes are flushed as soon as
  they happen (`App::persist_config`) and again on exit, because on Windows
  the process is often terminated without running the exit path (closing the
  console window, Ctrl+Break). Preserve that.
- Credentials are written `0600` on Unix (`protect_config`) and are never
  printed or logged; secret helpers must keep showing `(set, hidden)`.
- Session, history, liked and search-history files live under
  `config::data_dir()`; adding a new one means adding it to the Help screen's
  file list.
- Anything that can block (network, module JS, yt-dlp, cover decode, spectrum
  download) must run off the event loop and report back through an `mpsc`
  channel polled in `App::run`. The UI must never stall on I/O.

## Error handling

- Library code returns `anyhow::Result`; propagate context with
  `.with_context(...)` where the message will reach a user.
- User-facing failures belong in `app.status` (short, actionable). Do not let a
  background failure panic the TUI.
- The terminal is restored by a panic hook and on normal exit; keep both paths
  intact when touching `App::run`.

## Git and scope

- Do not commit unless asked. When asked, follow the repository's existing
  history style and the attribution footer provided in the session.
- Keep changes focused: this repo values a small diff over opportunistic
  refactors. If a refactor is warranted, do it as its own change with tests.

## Windows

Native support is a real target: Discord uses named pipes, and playback
links libmpv in-process (the Windows release ships `libmpv-2.dll` beside the
exe; `build.rs` generates the MSVC import lib from `TUITONE_LIBMPV_DIR`).
The player backend itself is platform-generic Rust — no `cfg(unix)` paths —
so macOS/BSD need only a libmpv to link. Anything using `std::os::unix::*`,
raw Unix sockets, `0700`/`0600` semantics, or `/`-rooted paths elsewhere
needs a `#[cfg(windows)]` branch and a `cargo check --all-targets` that
still passes. Never read a `bool` property back through libmpv2
(`get_property::<bool>` is unsound there — it reads into a 1-byte slot
while mpv writes a C int); `pause`/`eof-reached` come from observed
property events instead (see `refresh` in `player/backend.rs`).