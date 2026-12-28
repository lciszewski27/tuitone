//! Application state + event loop.

use crate::config::{modules_dir, Config, RepeatMode};
use crate::core::{
    Album, Artist, Lyrics, Playlist, SearchKind, SearchResults, StreamInfo, Suggestions, Track,
};
use crate::modules::archive_tune::manager::ModuleManager;
use crate::player::{PlayState, Player};
use crate::providers::{self, LocalProvider};
use anyhow::Result;
use std::sync::Arc;

/// Rows on the Settings screen (booleans + steppers).
#[cfg(target_os = "linux")]
pub const SETTINGS_ROWS: usize = 16;
/// Rows on the Settings screen (booleans + steppers).
#[cfg(not(target_os = "linux"))]
pub const SETTINGS_ROWS: usize = 15;

#[cfg(target_os = "linux")]
fn configured_lyrics_socket(cfg: &crate::config::LyricsConfig) -> Option<std::path::PathBuf> {
    let raw = cfg.quickshell_socket.trim();
    if raw.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(raw))
    }
}

mod browse;
mod keys;
mod media;
mod persistence;
mod playback;
mod prepare;
mod search;
mod storyboard;

use crate::history::{
    fmt_dur, load_history, load_liked, load_lyrics_choices, load_search_history, load_session,
};

/// Normal click tracking + SGR coordinates only. Crossterm's
/// EnableMouseCapture also turns on 1003 motion reporting, which floods
/// the event loop whenever the pointer moves. Windows uses crossterm's
/// native capture path instead.
#[cfg(not(windows))]
const MOUSE_ON: &str = "\x1b[?1000h\x1b[?1006h";
#[cfg(not(windows))]
const MOUSE_OFF: &str = "\x1b[?1006l\x1b[?1000l";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Search,
    /// Album/artist/playlist tracklist opened from Search (Enter on a
    /// result row). A sub-view of Search: header still highlights the
    /// Search tab, Esc returns to the results.
    Browse,
    Queue,
    Library,
    Settings,
    Help,
    NowPlaying,
}

/// Which pane has the keyboard on the empty-search (Discover) screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverPane {
    ForYou,
    Recent,
}

/// Which pane has the keyboard on the Library screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryPane {
    Favorites,
    History,
}

/// Starter queries shown when the user has no search history yet.
pub fn starter_queries() -> &'static [&'static str] {
    &[
        "lofi hip hop",
        "daft punk",
        "queen",
        "miles davis",
        "synthwave",
        "film scores",
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    Tracks,
    Albums,
    Artists,
    Playlists,
}

/// Which pane has the keyboard on the Settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsFocus {
    Options,
    Modules,
}

/// Windows reports key-up events in addition to key-down ones, so acting on
/// both doubles every keystroke (↓ moves two rows, typing inserts two chars).
/// Unix only reports presses unless keyboard enhancement is enabled.
fn is_actionable_key(kind: crossterm::event::KeyEventKind) -> bool {
    !matches!(kind, crossterm::event::KeyEventKind::Release)
}

pub struct App {
    pub cfg: Config,
    pub provider: Arc<dyn crate::core::MusicProvider>,
    pub modules: Arc<ModuleManager>,
    pub player: Player,
    pub screen: Screen,
    pub search_tab: SearchTab,
    pub query: String,
    /// Cursor position in `query`, as a char index (0..=char count).
    /// Only meaningful while typing in the search box; every edit helper
    /// maintains it, and wholesale query replacements reset it to the end.
    pub query_cursor: usize,
    pub results: SearchResults,
    pub sel_track: usize,
    pub sel_album: usize,
    pub sel_artist: usize,
    pub sel_playlist: usize,
    pub queue: Vec<Track>,
    pub queue_pos: Option<usize>,
    /// Cursor on the Queue screen (independent from what is playing).
    pub queue_sel: usize,
    pub liked: Vec<Track>,
    pub current: Option<Track>,
    pub current_info: Option<String>,
    pub lyrics: Option<Lyrics>,
    /// Parsed line timings when the lyrics are synced (LRC), for the
    /// Now Playing highlight. Empty for plain text.
    pub lyrics_lines: Vec<crate::lyrics::LrcLine>,
    pub lyrics_scroll: u16,
    /// Every lyrics candidate the providers returned for the current
    /// track (priority order, deduplicated). The first is applied by
    /// default; `L` reopens the chooser popup to switch sources.
    pub lyrics_choices: Vec<Lyrics>,
    /// 4-line previews per candidate for the chooser popup.
    pub lyrics_choice_previews: Vec<Vec<String>>,
    pub lyrics_choice_sel: usize,
    pub lyrics_overlay: bool,
    /// Remembered lyrics-source choice per track id (`lyrics_choice.json`).
    pub lyrics_prefs: crate::history::LyricsPrefs,
    /// Theme picker popup opened from Settings → Theme (Enter).
    pub theme_overlay: bool,
    pub theme_sel: usize,
    /// A lyrics fetch for the current track is in flight (the lyrics
    /// pane animates a "fetching…" indicator meanwhile).
    pub lyrics_pending: bool,
    /// Help screen scroll offset (the help text is taller than a
    /// standard 24-row terminal's pane).
    pub help_scroll: u16,
    pub status: String,
    pub use_modules: bool,
    pub should_quit: bool,
    pub input_mode: bool,
    no_player: bool,
    /// Discord Rich Presence sender (background thread). None = disabled.
    discord_tx: Option<std::sync::mpsc::Sender<crate::discord::PresenceMsg>>,
    /// Real-time spectrum analyzer for the current stream (own thread,
    /// own decode — mpv is untouched). None = disabled/unsupported format.
    pub spectrum: Option<crate::spectrum::SpectrumAnalyzer>,
    /// Cover art cache (thumbnails) + current stateful image protocol.
    pub cover_cache: std::sync::Arc<crate::cover::CoverCache>,
    pub cover: std::sync::Arc<std::sync::Mutex<CoverSlot>>,
    /// Search-preview pane: highlighted result details + cover, fetched lazily.
    pub preview: std::sync::Arc<std::sync::Mutex<PreviewSlot>>,
    /// Restored playback position of `current` (cleared on first resume/play).
    resume_from: Option<f64>,
    /// Set when the user changed something persisted in config.toml
    /// (volume, modules toggle) — flushed to disk right away and again on
    /// exit, never when the config is untouched, so hand edits (even with
    /// typos) are not wiped.
    config_dirty: bool,
    /// Recent searches (newest first) shown when the search box is empty.
    pub search_history: Vec<String>,
    /// Discover (empty search) keyboard focus + recent-list cursor.
    pub discover_pane: DiscoverPane,
    pub discover_sel: usize,
    /// Locally recorded listening history (newest first, capped).
    pub history: Vec<Track>,
    /// Library screen focus + cursors.
    pub library_pane: LibraryPane,
    pub liked_sel: usize,
    pub history_sel: usize,
    /// Remote YouTube Music account history sync channel.
    history_tx: tokio::sync::mpsc::UnboundedSender<Result<Vec<Track>>>,
    history_rx: tokio::sync::mpsc::UnboundedReceiver<Result<Vec<Track>>>,
    pub history_syncing: bool,
    /// True when the in-flight history sync was triggered manually (`r`
    /// in Library): its result then owns the status line. The automatic
    /// startup sync stays quiet unless the session turned out dead.
    history_sync_manual: bool,
    /// The saved YT Music session is no longer recognized by the server
    /// (detected via history sync, which now verifies the session). While
    /// set, listen registration is skipped instead of retrying a dead
    /// credential every 30 s; restart after `tuitone login` to clear it.
    ytmusic_session_dead: bool,
    /// Remote autocomplete for the search box (debounced, stale replies dropped).
    pub suggestions: Suggestions,
    /// Highlighted autocomplete row (`queries` first, then recommended items).
    pub suggest_sel: Option<usize>,
    suggest_tx: tokio::sync::mpsc::UnboundedSender<SuggestMsg>,
    suggest_rx: tokio::sync::mpsc::UnboundedReceiver<SuggestMsg>,
    suggest_seq: u64,
    /// Telemetry URL for the current stream (history reporting).
    current_tracking: Option<String>,
    /// Whether the current listen was already sent to YouTube Music.
    pub history_registered: bool,
    /// Last history-report attempt (retry every 30 s until it succeeds).
    last_history_attempt: Option<std::time::Instant>,
    /// Background lyrics fetch (module → unison → lrc.red → lrclib).
    lyrics_tx: tokio::sync::mpsc::UnboundedSender<LyricsMsg>,
    lyrics_rx: tokio::sync::mpsc::UnboundedReceiver<LyricsMsg>,
    /// Background stream resolution: module search + stream URL / YTM
    /// resolve happen off the event loop, so pressing play never freezes it.
    play_tx: tokio::sync::mpsc::UnboundedSender<PlayMsg>,
    play_rx: tokio::sync::mpsc::UnboundedReceiver<PlayMsg>,
    play_seq: u64,
    /// Look up a YouTube Music telemetry URL for module/other-provider
    /// playback, so the listen still lands in the account history.
    tracking_tx: tokio::sync::mpsc::UnboundedSender<TrackingMsg>,
    tracking_rx: tokio::sync::mpsc::UnboundedReceiver<TrackingMsg>,
    /// Seconds actually played of the current track (seek/pause-safe),
    /// used for the history threshold instead of the raw player position.
    history_listen_secs: f64,
    last_listen_pos: f64,
    /// Home feed ("For you") shown while the search box is empty.
    pub home: Vec<Track>,
    pub home_sel: usize,
    pub home_loading: bool,
    home_rx: tokio::sync::mpsc::UnboundedReceiver<Result<Vec<Track>>>,
    /// Infinite scroll: append the next search page when the cursor nears
    /// the end of the loaded list.
    more_tx: tokio::sync::mpsc::UnboundedSender<MoreMsg>,
    more_rx: tokio::sync::mpsc::UnboundedReceiver<MoreMsg>,
    more_inflight: [bool; 4],
    search_gen: u64,
    /// Selected row in the Settings options pane.
    pub settings_sel: usize,
    /// Built-in themes + custom ones loaded from the themes folder.
    pub themes: crate::ui::theme::ThemeBook,
    /// Theme files/folders the hot-reload watcher checks.
    theme_sources: Vec<std::path::PathBuf>,
    /// Which Settings pane owns the keyboard (options list or module list).
    pub settings_focus: SettingsFocus,
    /// Cursor in the Settings → Modules list.
    pub module_sel: usize,
    /// True while a new track is resolving/loading. Prevents the autoplay
    /// end-of-track check from firing again against the previous track's
    /// stale mpv state (which used to skip the whole queue).
    autoplay_guard: bool,
    /// This EOF was already consumed (autoplay fired, or the advance
    /// failed) — do not fire again for the same EOF. Cleared when mpv
    /// leaves EOF (new track loaded / seek back), edge-detected in `run`.
    eof_suppressed: bool,
    /// Last module resolution attempts (shown in Settings → Modules & Status).
    pub module_attempts: Vec<crate::modules::archive_tune::manager::ModuleAttempt>,
    /// Previous volume before `m` (mute) was pressed.
    mute_prev_volume: Option<u8>,
    /// When the player state/position was last polled. Between polls the
    /// position is extrapolated so the visualizer/progress move every frame.
    last_player_poll: std::time::Instant,
    /// Linux-only Quickshell lyrics IPC server (`[lyrics] quickshell_ipc`).
    #[cfg(target_os = "linux")]
    lyrics_ipc: Option<crate::platform::lyrics_ipc::LyricsIpc>,
    /// OS media-controls integration (playwire). `None` = disabled,
    /// demo mode, or already stopped from Settings. Commands from desktop
    /// clients arrive on `media_cmd_rx` and run here on the event loop.
    media: Option<crate::platform::media_controls::MediaService>,
    media_cmd_tx: tokio::sync::mpsc::UnboundedSender<crate::platform::media_controls::MediaCommand>,
    media_cmd_rx:
        tokio::sync::mpsc::UnboundedReceiver<crate::platform::media_controls::MediaCommand>,
    /// Background search replies (searching used to await the provider
    /// inline, freezing the TUI until YouTube answered).
    search_tx: tokio::sync::mpsc::UnboundedSender<SearchMsg>,
    search_rx: tokio::sync::mpsc::UnboundedReceiver<SearchMsg>,
    /// Background album/playlist/artist browse replies (same freeze bug).
    browse_tx: tokio::sync::mpsc::UnboundedSender<BrowseMsg>,
    browse_rx: tokio::sync::mpsc::UnboundedReceiver<BrowseMsg>,
    browse_seq: u64,
    /// Browse screen state: the opened album/artist/playlist tracklist.
    pub browse_title: String,
    pub browse_kind_label: String,
    pub browse_subtitle: String,
    pub browse_tracks: Vec<Track>,
    pub browse_sel: usize,
    /// Artist page state (Browse opened on an artist): left pane shows
    /// logo + Top tracks + Albums/EPs; right pane previews the selected
    /// release (artwork + tracklist) or the highlighted top track.
    pub browse_is_artist: bool,
    pub browse_albums: Vec<crate::core::ArtistRelease>,
    pub browse_eps: Vec<crate::core::ArtistRelease>,
    /// Keyboard focus: false = left list, true = right preview list.
    pub browse_pane_right: bool,
    pub browse_preview_id: String,
    pub browse_preview_title: String,
    pub browse_preview_kind: String,
    pub browse_preview_year: Option<u32>,
    pub browse_preview_tracks: Vec<Track>,
    pub browse_preview_sel: usize,
    pub browse_preview_loading: bool,
    pub browse_preview_track: Option<Track>,
    pub browse_release_cache: std::collections::HashMap<String, Vec<Track>>,
    /// Artist logo (small) and preview artwork (large) image slots.
    pub browse_logo: Arc<std::sync::Mutex<BrowseImageSlot>>,
    pub browse_cover: Arc<std::sync::Mutex<BrowseImageSlot>>,
    /// Animated canvas for the Now Playing cover pane.
    pub canvas: Arc<std::sync::Mutex<CanvasSlot>>,
    /// Storyboard spec of the current stream, kept so enabling the
    /// canvas toggle mid-track can re-kick the fallback source.
    pub current_storyboard_spec: Option<String>,
    /// Clickable link regions from the last drawn frame (lyrics credits).
    /// The UI clears and repopulates them on every draw; a left click
    /// opens the URL in the system browser.
    pub click_targets: std::sync::Mutex<Vec<ClickTarget>>,
}

/// A clickable link drawn in the last frame, in terminal cell coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickTarget {
    pub rect: ratatui::layout::Rect,
    pub url: String,
}

/// One image slot for the Browse screen (artist logo / release cover),
/// keyed by the resolved thumbnail URL like `CoverSlot` entries.
#[derive(Default)]
pub struct BrowseImageSlot {
    pub key: Option<String>,
    pub proto: Option<ratatui_image::protocol::StatefulProtocol>,
    /// Fetch in flight: the UI shows "loading" instead of "no art".
    pub pending: bool,
}

/// Animated canvas state for Now Playing: frames (BetterLyrics /
/// Tidal / Apple canvas video, storyboard fallback) decoded in the
/// background, cycled by `App::tick_canvas` while playing.
pub struct CanvasSlot {
    pub key: Option<String>,
    pub frames: Vec<std::sync::Arc<image::DynamicImage>>,
    /// Pre-built image protocols per frame (built on the fetch thread),
    /// parallel to `frames`. `proto` holds the currently displayed
    /// frame's protocol; tick swaps protocols instead of re-encoding
    /// an image on the UI thread every 167 ms (that re-encode — clone +
    /// resize + PNG/sixel encode of a 480×480 frame, several times a
    /// second — was the canvas lag).
    pub protos: Vec<Option<ratatui_image::protocol::StatefulProtocol>>,
    pub idx: usize,
    pub proto: Option<ratatui_image::protocol::StatefulProtocol>,
    pub last_swap: std::time::Instant,
    pub frame_ms: u64,
}

impl Default for CanvasSlot {
    fn default() -> Self {
        Self {
            key: None,
            frames: Vec::new(),
            protos: Vec::new(),
            idx: 0,
            proto: None,
            last_swap: std::time::Instant::now(),
            frame_ms: 350,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseRow {
    Top(usize),
    Album(usize),
    Ep(usize),
}

/// Background search reply; `gen` drops replies for superseded queries.
struct SearchMsg {
    gen: u64,
    query: String,
    result: Result<SearchResults>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseKind {
    Album,
    Playlist,
    Artist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseMode {
    /// Open the fetched tracklist in the Browse screen (no playback yet).
    View,
    /// Append the fetched tracks to the queue.
    Queue,
    /// Fetch one release's tracklist for the artist-page preview pane
    /// (`label` carries the release id).
    Preview,
    /// "Autoplay similar" radio picks for a finished queue.
    Similar,
}

/// Parameters of one background browse fetch (see `request_browse`).
struct BrowseRequest<'a> {
    kind: BrowseKind,
    mode: BrowseMode,
    id: &'a str,
    label: &'a str,
    subtitle: &'a str,
    seed_id: &'a str,
    image_url: Option<String>,
}

/// Background browse reply (album/playlist/artist tracks, or radio picks
/// for [`BrowseMode::Similar`], where `label`/`seed_id` describe the seed).
struct BrowseMsg {
    seq: u64,
    kind: BrowseKind,
    mode: BrowseMode,
    label: String,
    /// Secondary line for the Browse header (album artists, playlist
    /// author, "Top songs"); empty when not applicable.
    subtitle: String,
    seed_id: String,
    /// Artist-page releases (View on an artist only; empty otherwise).
    releases: Vec<crate::core::ArtistRelease>,
    /// Artist thumbnail URL for the page logo (View on an artist only).
    image_url: Option<String>,
    result: Result<Vec<Track>>,
}

/// Background autocomplete reply; `seq` discards out-of-order responses.
struct SuggestMsg {
    seq: u64,
    result: Result<Suggestions>,
}

/// Background YouTube-Music tracking lookup reply.
struct TrackingMsg {
    track_id: String,
    url: Option<String>,
}

/// Background stream-resolution reply.
struct PlayMsg {
    seq: u64,
    track: Track,
    attempts: Vec<crate::modules::archive_tune::manager::ModuleAttempt>,
    resolved: Result<(StreamInfo, String)>,
}

/// Module-first, provider-second resolution shared by the background task.
async fn resolve_playback(
    track: &Track,
    modules: Arc<ModuleManager>,
    provider: Arc<dyn crate::core::MusicProvider>,
    use_modules: bool,
) -> (
    Vec<crate::modules::archive_tune::manager::ModuleAttempt>,
    Result<(StreamInfo, String)>,
) {
    // A track that already carries a direct stream URL (media OpenUri
    // handoff, local files) plays as-is — no module search or provider
    // resolve round-trip (which would fail on the URL-as-id).
    if let Some(url) = track.stream_url.as_deref().filter(|u| !u.is_empty()) {
        let hint = url
            .rsplit('.')
            .next()
            .filter(|ext| ext.len() <= 5 && !ext.contains('/'))
            .map(|ext| ext.to_string());
        return (
            Vec::new(),
            Ok((
                StreamInfo {
                    url: url.to_string(),
                    mime_type: None,
                    codecs: None,
                    bitrate: None,
                    sample_rate: None,
                    headers: Default::default(),
                    expires_at_ms: None,
                    resolved_by: "direct".into(),
                    format_hint: hint,
                    playback_tracking: None,
                    storyboard_spec: None,
                },
                "direct".to_string(),
            )),
        );
    }
    let mut attempts = Vec::new();
    if use_modules && !modules.modules.is_empty() {
        let (resolved, a) = modules.resolve_via_modules(track).await;
        attempts = a;
        if let Some((mid, info)) = resolved {
            return (attempts, Ok((info, format!("module {mid}"))));
        }
    }
    let res = match provider.resolve_stream(track).await {
        Ok(info) => {
            let note = info.resolved_by.clone();
            Ok((info, note))
        }
        Err(e) => Err(e),
    };
    (attempts, res)
}

/// Background lyrics reply (matched against the current track id).
/// `candidates` holds every provider result in priority order (usually
/// just one); the chooser popup lets the user switch between them.
struct LyricsMsg {
    track_id: String,
    candidates: Vec<Lyrics>,
}

/// Background "load more search results" reply.
struct MoreMsg {
    /// Search generation; replies from an older query are dropped.
    gen: u64,
    kind: SearchKind,
    /// The token this request consumed (restored if the request fails).
    token: String,
    result: Result<SearchResults>,
}

#[derive(Default)]
pub struct CoverSlot {
    pub key: Option<String>,
    /// Protocol for the big Now Playing cover.
    pub proto: Option<ratatui_image::protocol::StatefulProtocol>,
    /// Separate protocol for the small footer thumbnail — rendering the same
    /// stateful protocol at two very different sizes forces a re-encode on
    /// every frame (and made the big cover flicker / look tiny).
    pub proto_small: Option<ratatui_image::protocol::StatefulProtocol>,
    /// Third protocol for the Queue screen's Now Playing rail — same
    /// one-size-per-protocol rule as `proto_small`.
    pub proto_queue: Option<ratatui_image::protocol::StatefulProtocol>,
}

/// Details + cover of the currently highlighted search result.
#[derive(Default)]
pub struct PreviewSlot {
    /// Thumbnail URL (hq) currently shown (or being fetched).
    pub key: Option<String>,
    pub proto: Option<ratatui_image::protocol::StatefulProtocol>,
    pub pending: bool,
    pub kind: String,
    pub title: String,
    pub lines: Vec<String>,
}

/// Persisted session: what was playing when the app closed.
impl App {
    pub async fn new(cfg: Config, no_player: bool) -> Result<Self> {
        let provider = providers::default_provider(&cfg)?;
        let mut modules = ModuleManager::new(modules_dir());
        let _ = modules.load_from_disk();
        let modules = Arc::new(modules);
        let session = load_session();
        let mut cfg = cfg;
        // Restored volume wins over the config file.
        if session.volume > 0 {
            cfg.player.volume = session.volume.min(130);
        }
        let player = Player::new(
            cfg.player.mpv_binary.clone(),
            cfg.player.volume,
            no_player || cfg.player.backend == "none",
        );
        let liked = load_liked();
        let queue_pos = session
            .queue_pos
            .filter(|&i| !session.queue.is_empty() && i < session.queue.len());
        let queue_sel = queue_pos
            .unwrap_or(0)
            .min(session.queue.len().saturating_sub(1));
        let has_last = session.current.is_some();
        // The footer's first line already shows the title, so the resume note
        // carries only the action and the saved position.
        let mut resume_note = match (&session.current, session.position_secs) {
            (Some(_), pos) if pos > 5.0 => {
                format!("Session restored · Space resumes from {}", fmt_dur(pos))
            }
            (Some(_), _) => "Session restored · Space resumes".to_string(),
            _ => "Press / to search • ? for help • 1-7 screens".into(),
        };
        // Validate the Discord Application ID up front: the IPC library
        // silently ignores handshake rejections, which otherwise looks
        // exactly like "Discord doesn't work".
        let (suggest_tx, suggest_rx) = tokio::sync::mpsc::unbounded_channel();
        let (more_tx, more_rx) = tokio::sync::mpsc::unbounded_channel();
        let (lyrics_tx, lyrics_rx) = tokio::sync::mpsc::unbounded_channel();
        let (play_tx, play_rx) = tokio::sync::mpsc::unbounded_channel();
        let (tracking_tx, tracking_rx) = tokio::sync::mpsc::unbounded_channel();
        let (history_tx, history_rx) = tokio::sync::mpsc::unbounded_channel();
        let (search_tx, search_rx) = tokio::sync::mpsc::unbounded_channel();
        let (browse_tx, browse_rx) = tokio::sync::mpsc::unbounded_channel();
        let (media_cmd_tx, media_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        // Fetch the home feed once in the background: personalized when
        // signed in, trending otherwise. Startup never waits on the network.
        let (home_tx, home_rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let p = provider.clone();
            tokio::spawn(async move {
                let _ = home_tx.send(p.home_suggestions().await);
            });
        }
        // Also pull YouTube Music account history in the background when signed in.
        let history_syncing =
            if !no_player && provider.account().is_some() && cfg.ytmusic.save_history {
                let p = provider.clone();
                let tx = history_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(p.account_history().await);
                });
                true
            } else {
                false
            };
        let discord_tx = if cfg.discord.enabled && !cfg.discord.client_id.trim().is_empty() {
            match crate::discord::validate_client_id(cfg.discord.client_id.trim()) {
                Ok(()) => Some(crate::discord::start(
                    cfg.discord.client_id.trim().to_string(),
                )),
                Err(e) => {
                    tracing::warn!("discord disabled: {e}");
                    if session.current.is_none() {
                        resume_note = format!("Discord RPC off ({e}) — run `tuitone discord`");
                    }
                    None
                }
            }
        } else {
            None
        };
        // Linux-only Quickshell lyrics IPC. Demo mode stays socket-free so
        // unit tests and `--no-player` UI work never touch the filesystem.
        #[cfg(target_os = "linux")]
        let lyrics_ipc = if cfg.lyrics.quickshell_ipc && !no_player {
            let socket = configured_lyrics_socket(&cfg.lyrics);
            match crate::platform::lyrics_ipc::LyricsIpc::start(socket.as_deref()) {
                Ok(ipc) => {
                    tracing::debug!("lyrics-ipc: listening on {}", ipc.path().display());
                    Some(ipc)
                }
                Err(e) => {
                    tracing::warn!("lyrics-ipc unavailable: {e:#}");
                    None
                }
            }
        } else {
            None
        };
        // OS media controls via playwire. Demo mode stays service-free so
        // unit tests and `--no-player` UI work never touch the OS.
        let media = if cfg.media.enabled && !no_player {
            Some(crate::platform::media_controls::start(media_cmd_tx.clone()))
        } else {
            None
        };
        // Themes: built-ins plus user themes from `themes/` beside the
        // config file (several `*.toml` files, or a single `themes.toml`).
        // A broken file is logged and skipped; an unknown selected key
        // falls back to Tokyo Night with a status note.
        let themes_dir = cfg
            .config_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|dir| dir.to_path_buf())
            .unwrap_or_else(crate::config::config_dir);
        let theme_sources = vec![themes_dir.join("themes"), themes_dir.join("themes.toml")];
        let (themes, themes_warning) = crate::ui::theme::ThemeBook::load(&theme_sources);
        if let Some(warning) = themes_warning {
            tracing::warn!("themes file ignored ({warning})");
        }
        if themes.find(&cfg.ui.theme).is_none() {
            let fallback = themes.default_entry();
            let (key, label) = (fallback.key.clone(), fallback.label.clone());
            resume_note = format!("Theme '{}' not found — using {label}", cfg.ui.theme);
            cfg.ui.theme = key;
        }
        let app = Self {
            cfg,
            provider,
            modules,
            player,
            //Land on Now Playing when something was playing, Search otherwise.
            screen: if has_last {
                Screen::NowPlaying
            } else {
                Screen::Search
            },
            search_tab: SearchTab::Tracks,
            query: String::new(),
            query_cursor: 0,
            results: SearchResults::default(),
            sel_track: 0,
            sel_album: 0,
            sel_artist: 0,
            sel_playlist: 0,
            queue: session.queue,
            queue_pos,
            queue_sel,
            liked,
            current: session.current,
            current_info: session.current_info,
            lyrics: None,
            lyrics_lines: Vec::new(),
            lyrics_scroll: 0,
            lyrics_choices: Vec::new(),
            lyrics_choice_previews: Vec::new(),
            lyrics_choice_sel: 0,
            lyrics_overlay: false,
            lyrics_prefs: load_lyrics_choices(),
            theme_overlay: false,
            theme_sel: 0,
            lyrics_pending: false,
            status: resume_note,
            use_modules: session.use_modules,
            should_quit: false,
            input_mode: false,
            no_player,
            resume_from: if session.position_secs > 5.0 {
                Some(session.position_secs)
            } else {
                None
            },
            config_dirty: false,
            cover_cache: std::sync::Arc::new(crate::cover::CoverCache::new()),
            cover: std::sync::Arc::new(std::sync::Mutex::new(CoverSlot::default())),
            preview: std::sync::Arc::new(std::sync::Mutex::new(PreviewSlot::default())),
            discord_tx,
            spectrum: None,
            search_history: load_search_history(),
            discover_pane: DiscoverPane::ForYou,
            discover_sel: 0,
            history: load_history(),
            library_pane: LibraryPane::Favorites,
            liked_sel: 0,
            history_sel: 0,
            history_tx,
            history_rx,
            history_syncing,
            history_sync_manual: false,
            ytmusic_session_dead: false,
            suggestions: Suggestions::default(),
            suggest_sel: None,
            suggest_tx,
            suggest_rx,
            suggest_seq: 0,
            current_tracking: None,
            history_registered: false,
            history_listen_secs: 0.0,
            last_listen_pos: 0.0,
            last_history_attempt: None,
            lyrics_tx,
            lyrics_rx,
            play_tx,
            play_rx,
            play_seq: 0,
            tracking_tx,
            tracking_rx,
            home: Vec::new(),
            home_sel: 0,
            home_loading: true,
            home_rx,
            more_tx,
            more_rx,
            more_inflight: [false; 4],
            search_gen: 0,
            help_scroll: 0,
            settings_sel: 0,
            themes,
            theme_sources,
            settings_focus: SettingsFocus::Options,
            module_sel: 0,
            autoplay_guard: false,
            eof_suppressed: false,
            module_attempts: Vec::new(),
            mute_prev_volume: None,
            last_player_poll: std::time::Instant::now(),
            #[cfg(target_os = "linux")]
            lyrics_ipc,
            media,
            media_cmd_tx,
            media_cmd_rx,
            search_tx,
            search_rx,
            browse_tx,
            browse_rx,
            browse_seq: 0,
            browse_title: String::new(),
            browse_kind_label: String::new(),
            browse_subtitle: String::new(),
            browse_tracks: Vec::new(),
            browse_sel: 0,
            browse_is_artist: false,
            browse_albums: Vec::new(),
            browse_eps: Vec::new(),
            browse_pane_right: false,
            browse_preview_id: String::new(),
            browse_preview_title: String::new(),
            browse_preview_kind: String::new(),
            browse_preview_year: None,
            browse_preview_tracks: Vec::new(),
            browse_preview_sel: 0,
            browse_preview_loading: false,
            browse_preview_track: None,
            browse_release_cache: std::collections::HashMap::new(),
            browse_logo: Arc::new(std::sync::Mutex::new(BrowseImageSlot::default())),
            browse_cover: Arc::new(std::sync::Mutex::new(BrowseImageSlot::default())),
            canvas: Arc::new(std::sync::Mutex::new(CanvasSlot::default())),
            current_storyboard_spec: None,
            click_targets: std::sync::Mutex::new(Vec::new()),
        };
        // Publish the restored session (if any) right away: desktop media
        // controls should show the last track even before space is pressed.
        app.sync_media();
        app.broadcast_lyrics_current();
        Ok(app)
    }

    /// Drop the previous frame's click targets (called at the start of
    /// every draw, before widgets register the links they render).
    pub fn clear_click_targets(&self) {
        if let Ok(mut targets) = self.click_targets.lock() {
            targets.clear();
        }
    }

    /// Record a clickable link rect for the current frame.
    pub fn register_link(&self, rect: ratatui::layout::Rect, url: &str) {
        let url = url.trim();
        if rect.width == 0 || rect.height == 0 || url.is_empty() {
            return;
        }
        if let Ok(mut targets) = self.click_targets.lock() {
            targets.push(ClickTarget {
                rect,
                url: url.to_string(),
            });
        }
    }

    /// The link under a terminal cell, if any.
    pub fn link_at(&self, column: u16, row: u16) -> Option<String> {
        let targets = self.click_targets.lock().ok()?;
        targets
            .iter()
            .rev()
            .find(|t| {
                column >= t.rect.x
                    && column < t.rect.x.saturating_add(t.rect.width)
                    && row >= t.rect.y
                    && row < t.rect.y.saturating_add(t.rect.height)
            })
            .map(|t| t.url.clone())
    }

    /// Left-click on a registered link opens it in the system browser.
    /// Returns whether anything changed (so the caller redraws).
    fn on_mouse(&mut self, m: crossterm::event::MouseEvent) -> bool {
        use crossterm::event::{MouseButton, MouseEventKind};
        if !matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            return false;
        }
        let Some(url) = self.link_at(m.column, m.row) else {
            return false;
        };
        match crate::platform::open_url(&url) {
            Ok(()) => self.status = "Opened link in browser".into(),
            Err(e) => self.status = format!("Could not open link: {e}"),
        }
        true
    }

    /// One terminal event: keys go to the key handler, mouse clicks may
    /// follow a link, resizes mark the frame dirty. Returns whether the
    /// frame needs a redraw.
    async fn handle_terminal_event(&mut self) -> bool {
        match crossterm::event::read() {
            Ok(crossterm::event::Event::Key(k)) if is_actionable_key(k.kind) => {
                self.on_key(k).await;
                true
            }
            Ok(crossterm::event::Event::Mouse(m)) => self.on_mouse(m),
            Ok(crossterm::event::Event::Resize(..)) => true,
            _ => false,
        }
    }

    pub async fn run(&mut self) -> Result<()> {
        use crossterm::execute;
        use crossterm::terminal::disable_raw_mode;
        use crossterm::terminal::LeaveAlternateScreen;
        use crossterm::terminal::{enable_raw_mode, EnterAlternateScreen};
        use ratatui::Terminal;

        // A panic in raw mode otherwise leaves the user with an unusable
        // terminal (no echo, no line breaks). Restore first, then report.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = crossterm::terminal::disable_raw_mode();
            #[cfg(not(windows))]
            let _ = crossterm::execute!(
                std::io::stderr(),
                crossterm::style::Print(MOUSE_OFF),
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::cursor::Show
            );
            #[cfg(windows)]
            let _ = crossterm::execute!(
                std::io::stderr(),
                crossterm::event::DisableMouseCapture,
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::cursor::Show
            );
            default_hook(info);
        }));

        enable_raw_mode()?;
        let mut stdout = std::io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        #[cfg(not(windows))]
        execute!(stdout, crossterm::style::Print(MOUSE_ON))?;
        #[cfg(windows)]
        execute!(stdout, crossterm::event::EnableMouseCapture)?;
        let backend = ratatui::backend::CrosstermBackend::new(stdout);
        let mut term = Terminal::new(backend)?;

        // Probe terminal graphics support once (Kitty/Sixel/iTerm2/halfblocks).
        crate::cover::init_picker();

        // Start the player (mpv) in the background
        let _ = self.player.ensure_started().await;
        // Watch the themes folder so generator output (matugen/pywal/…)
        // lands live; dropping the stop handle stops the thread on exit.
        let (theme_tx, mut theme_rx) = tokio::sync::mpsc::unbounded_channel();
        let _theme_stop = crate::ui::theme::spawn_watcher(self.theme_sources.clone(), theme_tx);

        // If we restored a session, fetch its cover + preview art right away
        // so Now Playing is not empty on launch.
        if let Some(t) = self.current.clone() {
            self.kick_cover(&t);
        }

        // Redraw strategy: ~20 fps while playing (the spectrum/progress
        // extrapolate between the slower mpv polls, so bars move smoothly),
        // otherwise only when something actually changed — the old loop
        // repainted the whole frame 20×/s even when idle/paused, burning
        // CPU in the background for a static screen. A 1 s fallback keeps
        // async arrivals (cover art, lyrics) appearing promptly.
        let mut dirty = true;
        let mut last_draw = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(std::time::Instant::now);
        let mut last_checkpoint = std::time::Instant::now();
        // Previous poll's EOF flag, for edge-detecting "left EOF" (new
        // track loaded / seeked back), which re-arms autoplay.
        let mut prev_eof = false;
        while !self.should_quit {
            let playing = self.player.state == PlayState::Playing;
            self.tick_canvas();
            if dirty
                || (playing && last_draw.elapsed() >= std::time::Duration::from_millis(50))
                || last_draw.elapsed() >= std::time::Duration::from_secs(1)
            {
                term.draw(|f| crate::ui::draw(f, self))?;
                dirty = false;
                last_draw = std::time::Instant::now();
            }
            // While paused/stopped a longer wait is fine: poll() still
            // returns the instant a key arrives, so input never lags.
            let wait = if playing {
                std::time::Duration::from_millis(50)
            } else {
                std::time::Duration::from_millis(250)
            };
            if crossterm::event::poll(wait)? {
                dirty |= self.handle_terminal_event().await;
                // Drain a burst of queued keys (fast typing/paste) before
                // repainting, instead of one full frame per keystroke.
                let mut handled = 0;
                while handled < 8 && crossterm::event::poll(std::time::Duration::ZERO)? {
                    dirty |= self.handle_terminal_event().await;
                    handled += 1;
                }
            }
            // Persist settings as soon as they change instead of waiting
            // for shutdown: on Windows the process is often killed without
            // running the exit path (closing the console window).
            self.persist_config();
            // Playback snapshots arrive event-driven from the libmpv
            // thread; poll() just drains them. The UI interpolates
            // position in between.
            if self.last_player_poll.elapsed() >= std::time::Duration::from_millis(200) {
                let (prev_state, prev_pos, prev_dur) = (
                    self.player.state.clone(),
                    self.player.position_secs as i64,
                    self.player.duration_secs,
                );
                self.player.poll().await;
                self.last_player_poll = std::time::Instant::now();
                if self.player.state != prev_state
                    || self.player.position_secs as i64 != prev_pos
                    || self.player.duration_secs != prev_dur
                {
                    dirty = true;
                }
                // Leaving EOF (new track loaded, seek back) re-arms
                // autoplay: clear both the guard and the consumed-EOF
                // suppression exactly on that edge.
                if prev_eof && !self.player.eof_reached {
                    self.autoplay_guard = false;
                    self.eof_suppressed = false;
                }
                prev_eof = self.player.eof_reached;
            }
            dirty |= self.poll_suggestions();
            dirty |= self.poll_search();
            dirty |= self.poll_home();
            dirty |= self.poll_more();
            dirty |= self.poll_lyrics();
            dirty |= self.poll_browse().await;
            dirty |= self.poll_play().await;
            dirty |= self.poll_theme_reload(&mut theme_rx);
            dirty |= self.poll_tracking();
            dirty |= self.poll_account_history();
            dirty |= self.poll_media_commands().await;
            dirty |= self.maybe_register_history().await;
            // Publish playback state to the OS media service (playwire
            // diffs internally; position updates stay silent).
            self.sync_media();
            // Media console commands and theme hot-reload can dirty the
            // config too; flush those without waiting for the next key.
            self.persist_config();
            // Checkpoint the session (position etc.) about every 30 s —
            // wall-clock based, no longer tied to the repaint rate.
            if last_checkpoint.elapsed() >= std::time::Duration::from_secs(30) {
                self.save_session();
                self.send_presence();
                last_checkpoint = std::time::Instant::now();
            }
            // Auto-advance when the track ends (Settings → Autoplay next).
            // Keyed on mpv's explicit EOF flag, not on position/duration
            // arithmetic: at EOF mpv may drop `duration` or reset
            // `time-pos`, which made the old check silently never fire
            // (track ends, next track stays stopped). `autoplay_guard`
            // covers the resolution window; `eof_suppressed` consumes
            // this EOF so a failed advance cannot skip the whole queue.
            if self.want_eof_advance()
                && !self.autoplay_guard
                && !self.eof_suppressed
                && self.player.state == PlayState::Stopped
                && self.player.eof_reached
                && self.current.is_some()
            {
                self.autoplay_guard = true;
                self.eof_suppressed = true;
                self.player.position_secs = 0.0;
                self.player.duration_secs = None;
                self.next_at_eof().await;
            }
        }

        // Flush a pending setting change before tearing the terminal down:
        // a cleanup error below must not skip persistence.
        self.persist_config();

        // Never leave the cursor hidden behind a restored terminal (some cover
        // protocols hide it; the panic hook already shows it on crashes).
        #[cfg(not(windows))]
        let _ = execute!(
            term.backend_mut(),
            crossterm::cursor::Show,
            crossterm::style::Print(MOUSE_OFF)
        );
        #[cfg(windows)]
        let _ = execute!(
            term.backend_mut(),
            crossterm::cursor::Show,
            crossterm::event::DisableMouseCapture
        );
        disable_raw_mode()?;
        execute!(term.backend_mut(), LeaveAlternateScreen)?;
        // Persist session (track, queue, position, volume) + any config
        // change that failed to flush earlier.
        self.save_session();
        self.persist_config();
        // Detach the OS media controls, clear Discord presence, then shut
        // the embedded libmpv backend down.
        self.media = None;
        if let Some(tx) = self.discord_tx.take() {
            let _ = tx.send(crate::discord::PresenceMsg::Clear);
        }
        self.player.quit_daemon().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::persistence::append_tracks;
    use super::storyboard::*;
    use super::*;
    use crate::history::session_path;

    fn test_track() -> Track {
        Track {
            id: "x".into(),
            title: "T".into(),
            artists: vec!["A".into()],
            album: None,
            album_id: None,
            duration_secs: Some(200),
            explicit: None,
            isrc: None,
            thumbnail_url: None,
            provider: "t".into(),
            stream_url: None,
        }
    }

    #[test]
    fn ignores_key_release_events() {
        use crossterm::event::KeyEventKind;
        assert!(is_actionable_key(KeyEventKind::Press));
        assert!(is_actionable_key(KeyEventKind::Repeat));
        assert!(!is_actionable_key(KeyEventKind::Release));
    }

    #[tokio::test]
    async fn search_line_editing_moves_and_splices_at_cursor() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.screen = Screen::Search;
        app.input_mode = true;
        app.set_query("metalica".into());
        assert_eq!(app.query_cursor, 8);
        // Left x3, then insert the missing "l" mid-word.
        for _ in 0..3 {
            app.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE))
                .await;
        }
        assert_eq!(app.query_cursor, 5);
        app.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE))
            .await;
        assert_eq!(app.query, "metallica");
        assert_eq!(app.query_cursor, 6);
        // Delete removes the char AT the cursor ("i"), Backspace the
        // one before it (the inserted "l").
        app.on_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE))
            .await;
        app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE))
            .await;
        assert_eq!(app.query, "metalca");
        // Home/End, then Ctrl+U (kill to start) and retype, Ctrl+K.
        app.on_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE))
            .await;
        assert_eq!(app.query_cursor, 0);
        app.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE))
            .await;
        assert_eq!(app.query_cursor, app.query.chars().count());
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL))
            .await;
        assert_eq!(app.query, "");
        assert_eq!(app.query_cursor, 0);
        app.set_query("hello world".into());
        app.on_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL))
            .await;
        app.on_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL))
            .await;
        assert_eq!(app.query, "");
    }

    #[tokio::test]
    async fn search_ctrl_w_deletes_word_and_unicode_is_safe() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.screen = Screen::Search;
        app.input_mode = true;
        // Trailing spaces then word: Ctrl+W removes "  world" (shell-style).
        app.set_query("hello world  ".into());
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL))
            .await;
        assert_eq!(app.query, "hello ");
        app.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL))
            .await;
        assert_eq!(app.query, "");
        // Multibyte chars: cursor is a char index, splicing never splits.
        app.set_query("Björk — \u{1F600}".into());
        app.query_cursor = 0;
        app.on_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE))
            .await;
        assert_eq!(app.query, "jörk — \u{1F600}");
        app.query_cursor = app.query.chars().count();
        app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE))
            .await;
        assert_eq!(app.query, "jörk — ");
        // Alt+Backspace = word delete too.
        app.set_query("one two".into());
        app.on_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT))
            .await;
        assert_eq!(app.query, "one ");
    }

    #[tokio::test]
    async fn unison_credit_appended_as_last_line_and_chooser_switches() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        let ttml = r#"<tt><body><div><p begin="0.000" end="1.000"><span begin="0.000" end="1.000">hello</span></p></div></body></tt>"#;
        let unison = Lyrics {
            format: "ttml".into(),
            text: ttml.into(),
            author: Some("boidu".into()),
            source_url: Some("https://unison.betterlyrics.org/song/Ugr4KKK_SqY".into()),
            author_url: Some("https://unison.betterlyrics.org/curator/abc123".into()),
        };
        app.apply_lyrics(Some(unison.clone()));
        // Blank separator + two credit lines ("submitted by" on its own
        // row), all flagged credit so they render dim gray at the end.
        let credits: Vec<&crate::lyrics::LrcLine> =
            app.lyrics_lines.iter().filter(|l| l.credit).collect();
        assert_eq!(credits.len(), 3, "blank + credit + submitted-by");
        assert_eq!(credits[0].text, "");
        assert!(credits[1].text.starts_with("Lyrics from Unison"));
        assert!(
            credits[2].text.starts_with("submitted by boidu"),
            "submitted-by gets its own line: {}",
            credits[2].text
        );
        assert!(app.lyrics_lines.last().unwrap().credit);
        // display_text must not duplicate the credit.
        let shown = crate::lyrics::display_text(app.lyrics.as_ref().unwrap(), &app.lyrics_lines);
        assert_eq!(shown.matches("Lyrics from Unison").count(), 1);
        // Chooser: switching candidates replaces lyrics and closes popup.
        let other = Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]plain version".into(),
            author: Some("lrclib".into()),
            source_url: Some("https://lrclib.net".into()),
            author_url: None,
        };
        app.lyrics_choices = vec![unison, other];
        app.lyrics_overlay = true;
        app.lyrics_choose(1);
        assert!(!app.lyrics_overlay);
        assert!(app.lyrics.as_ref().unwrap().text.contains("plain version"));
        assert!(app.lyrics_lines.iter().all(|l| !l.text.contains("Unison")));
        assert!(app.status.contains("lrclib"), "status: {}", app.status);
    }

    #[tokio::test]
    async fn lyrics_choice_remembers_source_per_track() {
        let p = crate::history::lyrics_choice_path();
        let backup = std::fs::read_to_string(&p).ok();
        let _ = std::fs::remove_file(&p);

        let first = Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]first version".into(),
            author: Some("lrclib".into()),
            source_url: Some("https://lrclib.net".into()),
            author_url: None,
        };
        let second = Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]second version".into(),
            author: Some("lrc.red".into()),
            source_url: Some("https://lrc.red/s/ISRC".into()),
            author_url: None,
        };

        let mut app = App::new(Config::default(), true).await.unwrap();
        let mut track = test_track();
        track.id = "lyrics-pref-test".into();
        app.current = Some(track);
        app.lyrics_choices = vec![first.clone(), second.clone()];
        app.lyrics_overlay = true;
        app.lyrics_choose(1);
        assert!(app.lyrics.as_ref().unwrap().text.contains("second version"));
        let pick = app
            .lyrics_prefs
            .get("lyrics-pref-test")
            .cloned()
            .expect("choice recorded in memory");
        let saved = crate::history::load_lyrics_choices();
        assert_eq!(saved.get("lyrics-pref-test"), Some(&pick));

        // Fresh app (as after restart) picks the remembered source even
        // though provider order puts `first` at index 0.
        let mut app2 = App::new(Config::default(), true).await.unwrap();
        app2.current = app.current.clone();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(LyricsMsg {
            track_id: "lyrics-pref-test".into(),
            candidates: vec![first.clone(), second.clone()],
        })
        .unwrap();
        app2.lyrics_rx = rx;
        assert!(app2.poll_lyrics());
        assert!(app2
            .lyrics
            .as_ref()
            .unwrap()
            .text
            .contains("second version"));
        assert_eq!(app2.lyrics_choice_sel, 1);

        // Upstream text edits keep the same source/author match working.
        let edited = Lyrics {
            text: "[00:01.00]second version (edited)".into(),
            ..second.clone()
        };
        assert_eq!(
            crate::lyrics::match_lyrics_pick(&[first, edited, second], &pick),
            Some(2)
        );

        match backup {
            Some(b) => {
                let _ = std::fs::write(&p, b);
            }
            None => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    #[tokio::test]
    async fn lyrics_credit_links_are_clickable_without_printing_urls() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.screen = Screen::NowPlaying;
        app.cfg.ui.show_lyrics_pane = true;
        let curator =
            "https://unison.betterlyrics.org/curator/1aa18576c0fc8e936376de10d844b7ed239f61c65b8a5";
        let song = "https://unison.betterlyrics.org/song/Ugr4KKK_SqY";
        let unison = Lyrics {
            format: "ttml".into(),
            text: r#"<tt><body><div><p begin="0.000" end="1.000"><span begin="0.000" end="1.000">hello</span></p></div></body></tt>"#.into(),
            author: Some("Ciszek".into()),
            source_url: Some(song.into()),
            author_url: Some(curator.into()),
        };
        app.apply_lyrics(Some(unison));

        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let (w, h) = (120u16, 40u16);
        let backend = TestBackend::new(w, h);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| crate::ui::draw(f, &app)).unwrap();
        let buf = term.backend().buffer();
        let mut text = String::new();
        for y in 0..h {
            for x in 0..w {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("Lyrics from Unison"), "{text}");
        assert!(text.contains("submitted by Ciszek"), "{text}");
        // Long URLs are click targets, never rendered text in the pane.
        assert!(!text.contains("/curator/"), "{text}");
        assert!(!text.contains("/song/"), "{text}");
        let targets = app.click_targets.lock().unwrap().clone();
        assert_eq!(targets.len(), 2, "targets: {targets:?}");
        let label_at = |rect: ratatui::layout::Rect| -> String {
            let mut s = String::new();
            for x in rect.x..rect.x + rect.width {
                s.push_str(buf[(x, rect.y)].symbol());
            }
            s
        };
        let song_target = targets.iter().find(|t| t.url == song).expect("song link");
        assert_eq!(label_at(song_target.rect), "Lyrics from Unison");
        let curator_target = targets
            .iter()
            .find(|t| t.url == curator)
            .expect("curator link");
        assert_eq!(label_at(curator_target.rect), "submitted by Ciszek");
        assert_eq!(
            app.link_at(song_target.rect.x + 2, song_target.rect.y)
                .as_deref(),
            Some(song)
        );
        assert_eq!(
            app.link_at(curator_target.rect.x + 4, curator_target.rect.y)
                .as_deref(),
            Some(curator)
        );
        assert_eq!(app.link_at(0, 0), None);

        // Plain-format lyrics take the wrapped path but still register links.
        let plain = Lyrics {
            format: "plain".into(),
            text: "hello\nworld".into(),
            author: Some("Ciszek".into()),
            source_url: Some(song.into()),
            author_url: Some(curator.into()),
        };
        app.apply_lyrics(Some(plain));
        term.draw(|f| crate::ui::draw(f, &app)).unwrap();
        let targets = app.click_targets.lock().unwrap().clone();
        assert_eq!(targets.len(), 2, "targets: {targets:?}");
        assert!(targets.iter().any(|t| t.url == curator));

        // Non-Unison providers get a compact clickable "via <author>" line.
        let lrc = Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]hello".into(),
            author: Some("lrclib".into()),
            source_url: Some("https://lrclib.net/api/very/long/path".into()),
            author_url: None,
        };
        app.apply_lyrics(Some(lrc));
        term.draw(|f| crate::ui::draw(f, &app)).unwrap();
        let buf = term.backend().buffer();
        let mut text = String::new();
        for y in 0..h {
            for x in 0..w {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        assert!(text.contains("via lrclib"), "{text}");
        assert!(!text.contains("https://lrclib.net"), "{text}");
        let targets = app.click_targets.lock().unwrap().clone();
        assert_eq!(targets.len(), 1, "targets: {targets:?}");
        assert_eq!(targets[0].url, "https://lrclib.net/api/very/long/path");
    }

    #[tokio::test]
    async fn canvas_tick_cycles_cached_protocols_without_rebuilding() {
        // The tick must swap pre-built protocols (putting the outgoing
        // one back into its cache slot), never encode a new protocol
        // per frame on the UI thread — that was the canvas lag.
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.player.state = PlayState::Playing;
        let frames: Vec<std::sync::Arc<image::DynamicImage>> = (0..3)
            .map(|_| std::sync::Arc::new(image::DynamicImage::new_rgba8(8, 8)))
            .collect();
        {
            let mut slot = app.canvas.lock().unwrap();
            slot.key = Some("k".into());
            slot.proto = Some(crate::cover::make_protocol(&frames[0]));
            slot.frames = frames;
            slot.protos = (0..3).map(|_| None).collect();
            slot.frame_ms = 0;
            slot.idx = 0;
            slot.last_swap = std::time::Instant::now() - std::time::Duration::from_secs(1);
        }
        app.tick_canvas();
        {
            let slot = app.canvas.lock().unwrap();
            assert_eq!(slot.idx, 1);
            assert!(slot.proto.is_some(), "frame 1 protocol shown");
            assert!(slot.protos[0].is_some(), "frame 0 protocol cached back");
            assert!(slot.protos[1].is_none(), "frame 1 protocol taken out");
            assert!(slot.protos[2].is_none());
        }
        app.tick_canvas();
        app.tick_canvas();
        let slot = app.canvas.lock().unwrap();
        assert_eq!(slot.idx, 0, "wraps around the loop");
        assert!(slot.proto.is_some());
        // All three frames now have cached protocols (one held in proto).
        let cached = slot.protos.iter().filter(|p| p.is_some()).count();
        assert_eq!(cached, 2, "two cached + one active = all frames built once");
    }

    #[test]
    fn append_more_dedupes_by_id() {
        let mk = |id: &str| Track {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        };
        let mut tracks = vec![mk("a")];
        let added = append_tracks(&mut tracks, vec![mk("a"), mk("b"), mk("c")]);
        assert_eq!(added, 2);
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[1].id, "b");
    }

    #[tokio::test]
    async fn add_to_queue_only_from_search_or_library() {
        // `a` pressed on an unrelated screen (Settings, Queue itself,
        // Now Playing) must not silently queue the highlighted search
        // result — the classic misclick this guard exists for.
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.results.tracks = vec![test_track()];
        app.query = "x".into();
        for screen in [
            Screen::Queue,
            Screen::NowPlaying,
            Screen::Settings,
            Screen::Help,
            Screen::Browse,
        ] {
            app.screen = screen;
            app.add_selected_to_queue();
            assert!(app.queue.is_empty(), "queue mutated from {screen:?}");
        }
        app.screen = Screen::Search;
        app.add_selected_to_queue();
        assert_eq!(app.queue.len(), 1);
    }

    #[tokio::test]
    async fn session_save_load_restore() {
        // Don't clobber a real user session: back it up, restore afterwards.
        let p = session_path();
        let backup = std::fs::read_to_string(&p).ok();
        let _ = std::fs::remove_file(&p);

        // 1) save path
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.current = Some(test_track());
        app.current_info = Some("src".into());
        app.queue = vec![test_track()];
        app.queue_pos = Some(0);
        app.player.position_secs = 42.0;
        app.cfg.player.volume = 66;
        app.use_modules = false;
        app.save_session();
        let loaded = load_session();
        assert_eq!(loaded.current.unwrap().title, "T");
        assert_eq!(loaded.queue.len(), 1);
        assert_eq!(loaded.queue_pos, Some(0));
        assert!((loaded.position_secs - 42.0).abs() < 0.01);
        assert_eq!(loaded.volume, 66);
        assert!(!loaded.use_modules);

        // 2) restore path in App::new (lands on Now Playing with resume pos)
        let app2 = App::new(Config::default(), true).await.unwrap();
        assert_eq!(app2.screen, Screen::NowPlaying);
        assert_eq!(app2.resume_from, Some(42.0));
        assert_eq!(app2.cfg.player.volume, 66);
        assert!(!app2.use_modules);
        assert_eq!(app2.queue.len(), 1);
        assert!(
            app2.status.contains("Session restored"),
            "status: {}",
            app2.status
        );

        // 3) out-of-range queue_pos is clamped away, empty session → Search
        let _ = std::fs::remove_file(&p);
        let app3 = App::new(Config::default(), true).await.unwrap();
        assert_eq!(app3.screen, Screen::Search);
        assert_eq!(app3.resume_from, None);

        match backup {
            Some(b) => {
                let _ = std::fs::write(&p, b);
            }
            None => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    #[tokio::test]
    async fn album_browse_kicks_cover_from_image_url() {
        // Regression: opening an album/playlist page never kicked its
        // cover into browse_cover (only the artist page handled images),
        // so the cover area stayed on the ♪ placeholder. The slot key is
        // set synchronously by the kick; the fetch itself runs in the
        // background and may fail (example.com) without affecting this.
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.browse_seq = 7;
        let mut track = test_track();
        track.thumbnail_url = Some("https://example.com/track=w60-h60".into());
        let _ = app.browse_tx.send(BrowseMsg {
            seq: 7,
            kind: BrowseKind::Album,
            mode: BrowseMode::View,
            label: "Album".into(),
            subtitle: "Artist".into(),
            seed_id: String::new(),
            releases: Vec::new(),
            image_url: Some("https://example.com/album=w60-h60".into()),
            result: Ok(vec![track]),
        });
        assert!(app.poll_browse().await);
        assert_eq!(app.screen, Screen::Browse);
        let slot = app.browse_cover.lock().unwrap();
        assert_eq!(
            slot.key.as_deref(),
            Some("https://example.com/album=w500-h500")
        );
    }

    #[tokio::test]
    async fn album_browse_falls_back_to_first_track_cover() {
        // Opening an album from a track/album page can arrive without an
        // `image_url`; the header must still use the tracklist's stamped
        // thumbnail instead of staying on "No art".
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.browse_seq = 3;
        let mut track = test_track();
        track.thumbnail_url = Some("https://example.com/cover=w60-h60".into());
        let _ = app.browse_tx.send(BrowseMsg {
            seq: 3,
            kind: BrowseKind::Album,
            mode: BrowseMode::View,
            label: "Album".into(),
            subtitle: "Artist".into(),
            seed_id: String::new(),
            releases: Vec::new(),
            image_url: None,
            result: Ok(vec![track]),
        });
        assert!(app.poll_browse().await);
        let slot = app.browse_cover.lock().unwrap();
        assert_eq!(
            slot.key.as_deref(),
            Some("https://example.com/cover=w500-h500")
        );
    }

    #[test]
    fn storyboard_spec_picks_largest_level() {
        let spec = "https://i.ytimg.com/sb/VID/storyboard3_L$L/$N.jpg?sqp=x|48#27#120#10#10#5000#0#default#0#0#0|80#45#120#10#10#5000#0#default#0#0#0";
        let sb = parse_storyboard_spec(spec).expect("parsed spec");
        assert_eq!(sb.level, 1);
        assert_eq!(
            (sb.width, sb.height, sb.count, sb.cols, sb.rows),
            (80, 45, 120, 10, 10)
        );
        assert_eq!(
            storyboard_sheet_url(&sb, 3, false),
            "https://i.ytimg.com/sb/VID/storyboard3_L1/3.jpg?sqp=x"
        );
        assert_eq!(
            storyboard_sheet_url(&sb, 3, true),
            "https://i.ytimg.com/sb/VID/storyboard3_L1/03.jpg?sqp=x"
        );
        assert!(parse_storyboard_spec("no pipes here").is_none());
        assert!(parse_storyboard_spec("tpl|0#0#0#0#0").is_none());
    }

    #[tokio::test]
    async fn discord_presence_wiring() {
        // Disabled config → no sender, send_presence is a no-op.
        let mut plain = App::new(Config::default(), true).await.unwrap();
        assert!(plain.discord_tx.is_none());
        let _ = plain.current.take();
        plain.send_presence();
        // Dead sender is dropped instead of panicking or leaking.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        app.discord_tx = Some(tx);
        app.current = Some(test_track());
        app.player.position_secs = 10.0;
        app.send_presence();
        assert!(app.discord_tx.is_none());
        // Validation rejects garbage IDs without a real handshake round-trip
        // when no socket exists; with a socket it asks Discord itself.
        let bad = crate::discord::validate_client_id("123");
        assert!(bad.is_err());
        assert!(crate::discord::validate_client_id("").is_err());
    }

    #[tokio::test]
    async fn repeat_and_shuffle_advance_plans() {
        use super::playback::Advance;
        let mk = |id: &str| Track {
            id: id.into(),
            title: id.into(),
            ..Default::default()
        };
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.queue = vec![mk("a"), mk("b"), mk("c")];

        // Repeat off, at the last track: manual and automatic both end
        // (autoplay_similar is off by default).
        app.queue_pos = Some(2);
        assert_eq!(app.advance_plan(false), Advance::End);
        assert_eq!(app.advance_plan(true), Advance::End);

        // Repeat all wraps to the first track, manual and automatic —
        // and wins over autoplay-similar at the queue end.
        app.cfg.player.set_repeat_mode(RepeatMode::All);
        assert_eq!(app.advance_plan(false), Advance::Play(0));
        assert_eq!(app.advance_plan(true), Advance::Play(0));
        app.cfg.player.autoplay_similar = true;
        assert_eq!(app.advance_plan(true), Advance::Play(0));
        app.cfg.player.autoplay_similar = false;

        // Repeat one: automatic EOF replays the current track, a manual
        // skip at the last track ends, and mid-queue manual skips move on.
        app.cfg.player.set_repeat_mode(RepeatMode::One);
        assert_eq!(app.advance_plan(true), Advance::ReplayAt(2));
        assert_eq!(app.advance_plan(false), Advance::End);
        app.queue_pos = Some(0);
        assert_eq!(app.advance_plan(false), Advance::Play(1));
        assert_eq!(app.advance_plan(true), Advance::ReplayAt(0));

        // Repeat one with nothing queued yet falls back to the first
        // track instead of replaying nothing.
        app.queue_pos = None;
        assert_eq!(app.advance_plan(true), Advance::Play(0));

        // Shuffle: never the current track, never "end of queue" —even
        // at the last index (repeat off here).
        app.cfg.player.set_repeat_mode(RepeatMode::Off);
        app.cfg.player.shuffle = true;
        for pos in [0usize, 1, 2] {
            app.queue_pos = Some(pos);
            for _ in 0..16 {
                match app.advance_plan(false) {
                    Advance::Play(i) => assert_ne!(i, pos, "shuffle picked current"),
                    other => panic!("shuffle at {pos} should play elsewhere, got {other:?}"),
                }
            }
        }
        // Single-track queue: shuffle has nowhere else to pick, so it
        // falls back to the normal end-of-queue behaviour.
        app.queue = vec![mk("only")];
        app.queue_pos = Some(0);
        assert_eq!(app.advance_plan(false), Advance::End);
    }

    #[test]
    fn shuffle_index_never_picks_current() {
        for len in 2..9usize {
            for current in 0..len {
                for _ in 0..32 {
                    let pick = super::playback::shuffle_index(current, len);
                    assert_ne!(pick, current, "len={len} current={current}");
                    assert!(pick < len);
                }
            }
        }
    }

    #[tokio::test]
    async fn repeat_cycle_and_shuffle_toggle_update_config_and_status() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        assert_eq!(app.cfg.player.repeat_mode(), RepeatMode::Off);
        // Default config: autoplay-next on, repeat off → EOF advances.
        assert!(app.cfg.player.autoplay_next);
        assert!(app.want_eof_advance());
        app.cfg.player.autoplay_next = false;
        assert!(!app.want_eof_advance());

        app.cycle_repeat(1);
        assert_eq!(app.cfg.player.repeat_mode(), RepeatMode::All);
        assert!(app.status.contains("Repeat: all"), "{}", app.status);
        assert!(app.config_dirty);
        // Looping implies continuation even with autoplay-next off.
        assert!(app.want_eof_advance());

        app.cycle_repeat(1);
        assert_eq!(app.cfg.player.repeat_mode(), RepeatMode::One);
        app.cycle_repeat(1);
        assert_eq!(app.cfg.player.repeat_mode(), RepeatMode::Off);
        assert!(!app.want_eof_advance());
        // Backwards cycle from off lands on one (Settings ←).
        app.cycle_repeat(-1);
        assert_eq!(app.cfg.player.repeat_mode(), RepeatMode::One);

        app.toggle_shuffle();
        assert!(app.cfg.player.shuffle);
        assert!(app.status.contains("Shuffle: ON"), "{}", app.status);
        app.toggle_shuffle();
        assert!(!app.cfg.player.shuffle);
        assert!(app.status.contains("Shuffle: OFF"), "{}", app.status);
    }

    #[tokio::test]
    async fn repeat_one_restarts_in_place_without_refetching_lyrics() {
        // Regression: repeat-one used to replay via play_track, which
        // cleared the lyrics and re-resolved/re-fetched everything on
        // every loop. It must restart the loaded stream at 0 instead.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let track = test_track();
        app.queue = vec![track.clone()];
        app.queue_pos = Some(0);
        app.current = Some(track);
        app.cfg.player.set_repeat_mode(RepeatMode::One);
        app.lyrics = Some(Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]keep me".into(),
            author: None,
            author_url: None,
            source_url: None,
        });
        // Player at EOF, as the run loop leaves it before advancing.
        app.player.current_url = Some("http://example.test/song".into());
        app.player.state = PlayState::Stopped;
        app.player.eof_reached = true;
        app.player.position_secs = 199.0;
        app.player.duration_secs = None;
        app.history_listen_secs = 25.0;
        let play_seq_before = app.play_seq;

        app.next_at_eof().await;

        assert_eq!(app.player.state, PlayState::Playing);
        assert!(!app.player.eof_reached);
        assert_eq!(app.player.position_secs, 0.0);
        // Duration restored from the track until the next poll.
        assert_eq!(app.player.duration_secs, Some(200.0));
        // Nothing re-resolved or re-fetched: same play sequence, and
        // the lyrics are the very ones that were loaded.
        assert_eq!(app.play_seq, play_seq_before);
        assert_eq!(
            app.lyrics.as_ref().map(|l| l.text.as_str()),
            Some("[00:01.00]keep me")
        );
        assert_eq!(app.history_listen_secs, 0.0);
        assert_eq!(app.queue_pos, Some(0));
        assert!(app.status.contains("Repeat one"), "{}", app.status);
        // The consumed EOF/guard are released for the next loop's end.
        assert!(!app.autoplay_guard);
        assert!(!app.eof_suppressed);
    }

    #[tokio::test]
    async fn play_queued_puts_autocomplete_picks_in_the_queue() {
        // Regression: playing a track straight from the search
        // autocomplete dropdown bypassed the queue, leaving `queue_pos`
        // stale (or None). Repeat-one then replayed a previously queued
        // track or stopped at EOF instead of looping the playing one.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let a = test_track();
        let mut b = test_track();
        b.id = "b".into();
        b.title = "B".into();
        b.stream_url = Some("file:///tmp/spec_test/tone.flac".into());
        app.queue = vec![a];
        app.queue_pos = Some(0);
        app.queue_sel = 0;

        app.play_queued(b.clone()).await;

        assert_eq!(app.queue.len(), 2);
        assert_eq!(app.queue.last().map(|t| t.id.as_str()), Some("b"));
        assert_eq!(app.queue_pos, Some(1));
        assert_eq!(app.queue_sel, 1);
    }

    #[tokio::test]
    async fn repeat_one_replays_current_track_despite_stale_queue_pos() {
        // Regression: with `queue_pos` pointing at another entry, repeat-one
        // replayed that stale track instead of the one that ended.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let stale = test_track();
        let mut playing = test_track();
        playing.id = "b".into();
        playing.title = "B".into();
        playing.duration_secs = Some(123);
        app.queue = vec![stale];
        app.queue_pos = Some(0);
        app.current = Some(playing.clone());
        app.cfg.player.set_repeat_mode(RepeatMode::One);
        app.player.current_url = Some("http://example.test/song".into());
        app.player.state = PlayState::Stopped;
        app.player.eof_reached = true;
        app.player.position_secs = 120.0;
        app.player.duration_secs = None;

        app.next_at_eof().await;

        // The playing track was added and marked as the queue entry to
        // replay; the stale queue[0] was not restarted.
        assert_eq!(app.queue.first().map(|t| t.id.as_str()), Some("x"));
        assert_eq!(app.queue.get(1).map(|t| t.id.as_str()), Some("b"));
        assert_eq!(app.queue_pos, Some(1));
        assert_eq!(app.player.state, PlayState::Playing);
        assert_eq!(app.player.position_secs, 0.0);
        assert_eq!(app.player.duration_secs, Some(123.0));
        assert!(app.status.contains("Repeat one"), "{}", app.status);
    }

    #[tokio::test]
    async fn repeat_one_still_loops_current_after_queue_cleared() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        let playing = test_track();
        app.queue.clear();
        app.queue_pos = None;
        app.current = Some(playing.clone());
        app.cfg.player.set_repeat_mode(RepeatMode::One);
        app.player.current_url = Some("http://example.test/song".into());
        app.player.state = PlayState::Stopped;
        app.player.eof_reached = true;
        app.player.duration_secs = None;

        app.next_at_eof().await;

        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.queue[0].id, playing.id);
        assert_eq!(app.queue_pos, Some(0));
        assert_eq!(app.player.state, PlayState::Playing);
        assert!(app.status.contains("Repeat one"), "{}", app.status);
    }

    #[tokio::test]
    async fn eof_with_cleared_queue_does_not_play_search_results() {
        // Regression: an empty queue at EOF was refilled from the stale
        // search results and played the first result instead of ending.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let t = test_track();
        app.current = Some(t.clone());
        app.queue.clear();
        app.queue_pos = None;
        app.results.tracks = vec![t];
        app.cfg.player.autoplay_next = true;
        app.cfg.player.autoplay_similar = false;

        app.next_at_eof().await;

        assert!(app.queue.is_empty(), "queue was rebuilt: {:?}", app.queue);
        assert_eq!(app.play_seq, 0, "a search result was started");
        assert!(app.status.contains("End of queue"), "{}", app.status);
    }

    #[tokio::test]
    async fn failed_play_suppresses_eof_only_when_at_eof() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        let t = test_track();

        // Failed manual play mid-track: the still-playing track's future
        // EOF must not stay suppressed.
        app.play_seq = 1;
        app.player.eof_reached = false;
        app.play_tx
            .send(PlayMsg {
                seq: 1,
                track: t.clone(),
                attempts: Vec::new(),
                resolved: Err(anyhow::anyhow!("no stream")),
            })
            .unwrap();
        app.poll_play().await;
        assert!(!app.autoplay_guard);
        assert!(!app.eof_suppressed);

        // Failed advance at EOF: consume that EOF so the loop does not
        // re-fire against it.
        app.play_seq = 2;
        app.player.eof_reached = true;
        app.play_tx
            .send(PlayMsg {
                seq: 2,
                track: t,
                attempts: Vec::new(),
                resolved: Err(anyhow::anyhow!("no stream")),
            })
            .unwrap();
        app.poll_play().await;
        assert!(!app.autoplay_guard);
        assert!(app.eof_suppressed);
    }

    #[tokio::test]
    async fn manual_skip_at_queue_end_does_not_suppress_eof() {
        // Regression: pressing `n` on the last track with repeat-one set
        // `eof_suppressed` while the track kept playing, so when it really
        // ended repeat-one did not fire.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let t = test_track();
        app.queue = vec![t.clone()];
        app.queue_pos = Some(0);
        app.current = Some(t);
        app.cfg.player.set_repeat_mode(RepeatMode::One);
        app.player.state = PlayState::Playing;
        app.player.eof_reached = false;

        app.next().await;

        assert!(app.status.contains("End of queue"), "{}", app.status);
        assert!(!app.eof_suppressed);
        assert_eq!(
            app.advance_plan(true),
            super::playback::Advance::ReplayAt(0)
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn quickshell_lyrics_ipc_defaults_on_and_toggles() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        assert!(app.cfg.lyrics.quickshell_ipc);
        app.screen = Screen::Settings;
        app.settings_sel = 15;
        app.activate_setting();
        assert!(!app.cfg.lyrics.quickshell_ipc);
        assert!(app.config_dirty);
        assert!(
            app.status.contains("Quickshell lyrics IPC: OFF"),
            "{}",
            app.status
        );
        app.activate_setting();
        assert!(app.cfg.lyrics.quickshell_ipc);
        assert!(
            app.status.contains("Quickshell lyrics IPC: ON"),
            "{}",
            app.status
        );
    }

    #[tokio::test]
    async fn transparent_background_toggle_updates_config() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.screen = Screen::Settings;
        app.settings_sel = 14;
        assert!(!app.cfg.ui.transparent_background);
        app.activate_setting();
        assert!(app.cfg.ui.transparent_background);
        assert!(app.config_dirty);
        assert!(
            app.status.contains("Transparent background: ON"),
            "{}",
            app.status
        );
        app.activate_setting();
        assert!(!app.cfg.ui.transparent_background);
        assert!(
            app.status.contains("Transparent background: OFF"),
            "{}",
            app.status
        );
    }

    #[tokio::test]
    async fn config_changes_flush_to_disk_immediately() {
        // Settings must be on disk as soon as they change, not only on a
        // clean exit (Windows kills the process when its console closes).
        let path = std::env::temp_dir().join(format!(
            "tuitone-app-config-flush-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[ui]\ntheme = \"dracula\"\n").unwrap();
        let cfg = Config::load(path.to_str()).unwrap();
        let mut app = App::new(cfg, true).await.unwrap();
        app.screen = Screen::Settings;
        app.settings_sel = 14;
        app.activate_setting();
        assert!(app.config_dirty);
        app.persist_config();
        assert!(!app.config_dirty);
        let reloaded = Config::load(path.to_str()).unwrap();
        assert!(reloaded.ui.transparent_background);
        assert_eq!(reloaded.ui.theme, "dracula");
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn theme_picker_and_cycle_update_settings() {
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.screen = Screen::Settings;
        app.settings_sel = 13;
        assert_eq!(app.cfg.ui.theme, "tokyo-night");

        // Enter on the Theme row opens the picker at the current theme.
        app.activate_setting();
        assert!(app.theme_overlay);
        assert_eq!(app.theme_sel, 0);
        app.theme_overlay_move(1);
        app.theme_choose(app.theme_sel);
        assert!(!app.theme_overlay);
        assert_eq!(app.cfg.ui.theme, "catppuccin-mocha");
        assert!(app.config_dirty);
        assert!(app.status.contains("Catppuccin Mocha"), "{}", app.status);

        // ←/→ on the row cycles without opening the picker.
        app.adjust_setting(-1);
        assert_eq!(app.cfg.ui.theme, "tokyo-night");
        assert!(!app.theme_overlay);
        assert!(app.status.contains("Tokyo Night"), "{}", app.status);
    }

    #[tokio::test]
    async fn poll_theme_reload_applies_updates_and_guards_partial_writes() {
        use crate::ui::theme::{ThemeBook, ThemeReload};
        let dir =
            std::env::temp_dir().join(format!("tuitone-themes-reload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("custom.toml"),
            "[custom]\nlabel = \"Custom\"\naccent = \"#111111\"\n",
        )
        .unwrap();
        let mut app = App::new(Config::default(), true).await.unwrap();
        app.cfg.ui.theme = "custom".into();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        // Valid reload of a custom theme applies immediately.
        let (book, warning) = ThemeBook::load(std::slice::from_ref(&dir));
        assert_eq!(warning, None);
        tx.send(ThemeReload {
            book,
            warning: None,
        })
        .unwrap();
        assert!(app.poll_theme_reload(&mut rx));
        assert_eq!(
            app.themes.find("custom").unwrap().palette.accent,
            ratatui::style::Color::Rgb(0x11, 0x11, 0x11)
        );

        // Partial/invalid rewrite: the new book lacks `custom` and carries
        // a warning, so the last good theme must stay applied.
        let bad_dir = dir.join("bad");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(bad_dir.join("custom.toml"), "[custom]\naccent = \"oops\"\n").unwrap();
        let (bad_book, bad_warning) = ThemeBook::load(&[bad_dir]);
        assert!(bad_warning.is_some());
        tx.send(ThemeReload {
            book: bad_book,
            warning: bad_warning,
        })
        .unwrap();
        assert!(!app.poll_theme_reload(&mut rx));
        assert!(app.themes.find("custom").is_some());
        assert_eq!(app.cfg.ui.theme, "custom");

        // Clean deletion of the theme (no warning): fall back to default.
        let (empty_book, warning) = ThemeBook::load(&[]);
        assert!(warning.is_none());
        tx.send(ThemeReload {
            book: empty_book,
            warning: None,
        })
        .unwrap();
        assert!(app.poll_theme_reload(&mut rx));
        assert_eq!(app.cfg.ui.theme, "tokyo-night");
        assert!(app.status.contains("removed"), "{}", app.status);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stale_similar_reply_does_not_hijack_playback() {
        // Autoplay-similar radio fetch is async; if the user started
        // another track meanwhile, its late reply must be ignored
        // instead of starting a radio pick mid-song.
        let mut app = App::new(Config::default(), true).await.unwrap();
        let mut b = test_track();
        b.id = "b".into();
        b.title = "B".into();
        app.current = Some(b.clone());
        app.queue = vec![b];
        app.queue_pos = Some(0);
        app.browse_seq = 1;
        app.browse_tx
            .send(BrowseMsg {
                seq: 1,
                kind: BrowseKind::Album,
                mode: BrowseMode::Similar,
                label: "old seed".into(),
                subtitle: String::new(),
                seed_id: "x".into(),
                releases: Vec::new(),
                image_url: None,
                result: Ok(vec![test_track()]),
            })
            .unwrap();

        app.poll_browse().await;

        assert_eq!(app.queue.len(), 1);
        assert_eq!(app.current.as_ref().map(|t| t.id.as_str()), Some("b"));
        assert_eq!(app.queue_pos, Some(0));
        assert_eq!(app.play_seq, 0);
    }
}
