//! Application state + event loop.

use crate::config::{modules_dir, Config};
use crate::core::{
    Album, Artist, Lyrics, Playlist, SearchKind, SearchResults, StreamInfo, Suggestions, Track,
};
use crate::modules::manager::ModuleManager;
use crate::player::{PlayState, Player};
use crate::providers::{self, LocalProvider};
use anyhow::Result;
use std::sync::Arc;

/// Rows on the Settings screen (booleans + steppers).
pub const SETTINGS_ROWS: usize = 11;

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
    /// (volume, modules toggle) — only then do we rewrite the file on exit,
    /// so hand edits (even with typos) are never wiped.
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
    /// Settings screen cursor.
    pub settings_sel: usize,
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
    pub module_attempts: Vec<crate::modules::manager::ModuleAttempt>,
    /// Previous volume before `m` (mute) was pressed.
    mute_prev_volume: Option<u8>,
    /// When the player state/position was last polled. Between polls the
    /// position is extrapolated so the visualizer/progress move every frame.
    last_player_poll: std::time::Instant,
    /// MPRIS desktop integration (Linux session bus). `None` = disabled,
    /// demo mode, or already stopped from Settings. Commands from desktop
    /// clients arrive on `mpris_cmd_rx` and run here on the event loop.
    mpris: Option<crate::mpris::MprisService>,
    mpris_cmd_tx: tokio::sync::mpsc::UnboundedSender<crate::mpris::MediaCommand>,
    mpris_cmd_rx: tokio::sync::mpsc::UnboundedReceiver<crate::mpris::MediaCommand>,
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
}

/// One image slot for the Browse screen (artist logo / release cover),
/// keyed by the resolved thumbnail URL like `CoverSlot` entries.
#[derive(Default)]
pub struct BrowseImageSlot {
    pub key: Option<String>,
    pub proto: Option<ratatui_image::protocol::StatefulProtocol>,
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

/// Parsed storyboard spec (`<template>|<w>#<h>#<count>#<cols>#<rows>#…`
/// per level): sprite-sheet geometry for the canvas animation.
struct StoryboardSpec {
    template: String,
    level: usize,
    width: u32,
    height: u32,
    count: u32,
    cols: u32,
    rows: u32,
}

fn parse_storyboard_spec(spec: &str) -> Option<StoryboardSpec> {
    let mut parts = spec.split('|');
    let template = parts.next()?.to_string();
    let mut best: Option<StoryboardSpec> = None;
    for (level, seg) in parts.enumerate() {
        let nums: Vec<u32> = seg
            .split('#')
            .map(|s| s.trim().parse::<u32>().unwrap_or(0))
            .collect();
        if nums.len() < 5 {
            continue;
        }
        let (width, height, count, cols, rows) = (nums[0], nums[1], nums[2], nums[3], nums[4]);
        if width == 0 || height == 0 || cols == 0 || rows == 0 {
            continue;
        }
        let bigger = best
            .as_ref()
            .map(|b| width * height > b.width * b.height)
            .unwrap_or(true);
        if bigger {
            best = Some(StoryboardSpec {
                template: template.clone(),
                level,
                width,
                height,
                count,
                cols,
                rows,
            });
        }
    }
    best
}

fn storyboard_sheet_url(sb: &StoryboardSpec, sheet: u32, padded: bool) -> String {
    let n = if padded {
        format!("{sheet:02}")
    } else {
        sheet.to_string()
    };
    sb.template
        .replace("$L", &sb.level.to_string())
        .replace("$N", &n)
}

/// Download storyboard sprite sheets and crop them into frames
/// (fallback canvas source when no video canvas resolved).
fn storyboard_frames(
    client: &reqwest::blocking::Client,
    spec: &str,
) -> Vec<std::sync::Arc<image::DynamicImage>> {
    let Some(sb) = parse_storyboard_spec(spec) else {
        return Vec::new();
    };
    let mut frames: Vec<std::sync::Arc<image::DynamicImage>> = Vec::new();
    let mut sheet = 0u32;
    'sheets: while frames.len() < 48 {
        let mut got = false;
        for padded in [false, true] {
            let url = storyboard_sheet_url(&sb, sheet, padded);
            let Ok(resp) = client.get(&url).send() else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(bytes) = resp.bytes() else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            for r in 0..sb.rows {
                for c in 0..sb.cols {
                    let x = c * sb.width;
                    let y = r * sb.height;
                    if x + sb.width > img.width() || y + sb.height > img.height() {
                        continue;
                    }
                    let cell = img.crop_imm(x, y, sb.width, sb.height).thumbnail(480, 480);
                    frames.push(std::sync::Arc::new(cell));
                    if frames.len() >= 48 {
                        break 'sheets;
                    }
                }
            }
            got = true;
            break;
        }
        if !got {
            break;
        }
        sheet += 1;
        if (frames.len() as u32) >= sb.count {
            break;
        }
    }
    frames
}

/// One selectable row of the artist page's left list.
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
    attempts: Vec<crate::modules::manager::ModuleAttempt>,
    resolved: Result<(StreamInfo, String)>,
}

/// Module-first, provider-second resolution shared by the background task.
async fn resolve_playback(
    track: &Track,
    modules: Arc<ModuleManager>,
    provider: Arc<dyn crate::core::MusicProvider>,
    use_modules: bool,
) -> (
    Vec<crate::modules::manager::ModuleAttempt>,
    Result<(StreamInfo, String)>,
) {
    // A track that already carries a direct stream URL (MPRIS OpenUri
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
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct SessionState {
    #[serde(default)]
    current: Option<Track>,
    #[serde(default)]
    current_info: Option<String>,
    #[serde(default)]
    queue: Vec<Track>,
    #[serde(default)]
    queue_pos: Option<usize>,
    #[serde(default)]
    position_secs: f64,
    #[serde(default = "d_session_volume")]
    volume: u8,
    #[serde(default = "d_session_modules")]
    use_modules: bool,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            current: None,
            current_info: None,
            queue: Vec::new(),
            queue_pos: None,
            position_secs: 0.0,
            volume: d_session_volume(),
            use_modules: d_session_modules(),
        }
    }
}

fn d_session_volume() -> u8 {
    80
}
fn d_session_modules() -> bool {
    true
}

fn session_path() -> std::path::PathBuf {
    crate::config::data_dir().join("session.json")
}

fn load_session() -> SessionState {
    std::fs::read_to_string(session_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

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
        let (mpris_cmd_tx, mpris_cmd_rx) = tokio::sync::mpsc::unbounded_channel();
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
        // MPRIS on the session bus (Linux). Demo mode stays bus-free so
        // unit tests and `--no-player` UI work never claim a bus name.
        let mpris = if cfg.mpris.enabled && !no_player {
            Some(crate::mpris::start(mpris_cmd_tx.clone()))
        } else {
            None
        };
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
            settings_focus: SettingsFocus::Options,
            module_sel: 0,
            autoplay_guard: false,
            eof_suppressed: false,
            module_attempts: Vec::new(),
            mute_prev_volume: None,
            last_player_poll: std::time::Instant::now(),
            mpris,
            mpris_cmd_tx,
            mpris_cmd_rx,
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
        };
        // Publish the restored session (if any) right away: desktop media
        // controls should show the last track even before space is pressed.
        app.sync_mpris();
        Ok(app)
    }

    /// One terminal event: keys go to the key handler, resizes just mark
    /// the frame dirty (the caller repaints after handling).
    async fn handle_terminal_event(&mut self) {
        match crossterm::event::read() {
            Ok(crossterm::event::Event::Key(k)) if is_actionable_key(k.kind) => {
                self.on_key(k).await;
            }
            _ => {}
        }
    }

    /// Write via a sibling temp file + rename: these JSON files are
    /// checkpointed every few seconds, and a kill/power loss mid-write
    /// must not truncate them (loaders silently fall back to empty,
    /// losing the whole session/liked list).
    fn write_atomic(path: &std::path::Path, contents: &str) {
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp_os);
        if std::fs::write(&tmp, contents).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn save_session(&self) {
        let st = SessionState {
            current: self.current.clone(),
            current_info: self.current_info.clone(),
            queue: self.queue.clone(),
            queue_pos: self.queue_pos,
            position_secs: self.player.position_secs,
            volume: self.cfg.player.volume,
            use_modules: self.use_modules,
        };
        let p = session_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self::write_atomic(&p, &serde_json::to_string_pretty(&st).unwrap_or_default());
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
            let _ = crossterm::execute!(
                std::io::stderr(),
                crossterm::terminal::LeaveAlternateScreen,
                crossterm::cursor::Show
            );
            default_hook(info);
        }));

        enable_raw_mode()?;
        let mut stdout = std::io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = ratatui::backend::CrosstermBackend::new(stdout);
        let mut term = Terminal::new(backend)?;

        // Probe terminal graphics support once (Kitty/Sixel/iTerm2/halfblocks).
        crate::cover::init_picker();

        // Start the player (mpv) in the background
        let _ = self.player.ensure_started().await;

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
                self.handle_terminal_event().await;
                dirty = true;
                // Drain a burst of queued keys (fast typing/paste) before
                // repainting, instead of one full frame per keystroke.
                let mut handled = 0;
                while handled < 8 && crossterm::event::poll(std::time::Duration::ZERO)? {
                    self.handle_terminal_event().await;
                    handled += 1;
                }
            }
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
            dirty |= self.poll_tracking();
            dirty |= self.poll_account_history();
            dirty |= self.poll_mpris_commands().await;
            dirty |= self.maybe_register_history().await;
            // Publish playback state to desktop clients (MPRIS diffing
            // suppresses signal spam; position updates stay silent).
            self.sync_mpris();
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
            if self.cfg.player.autoplay_next
                && !self.autoplay_guard
                && !self.eof_suppressed
                && self.player.state == PlayState::Stopped
                && self.player.eof_reached
                && self.current.is_some()
                && self.queue_pos.is_some()
            {
                self.autoplay_guard = true;
                self.eof_suppressed = true;
                self.player.position_secs = 0.0;
                self.player.duration_secs = None;
                self.next().await;
            }
        }

        // Never leave the cursor hidden behind a restored terminal (some cover
        // protocols hide it; the panic hook already shows it on crashes).
        let _ = execute!(term.backend_mut(), crossterm::cursor::Show);
        disable_raw_mode()?;
        execute!(term.backend_mut(), LeaveAlternateScreen)?;
        // Persist session (track, queue, position, volume) + config (only when
        // the user actually changed something, so hand edits are never wiped).
        self.save_session();
        if self.config_dirty {
            let _ = self.cfg.save();
        }
        // Release the MPRIS bus name, clear Discord presence, then shut
        // the embedded libmpv backend down.
        self.mpris = None;
        if let Some(tx) = self.discord_tx.take() {
            let _ = tx.send(crate::discord::PresenceMsg::Clear);
        }
        self.player.quit_daemon().await;
        Ok(())
    }

    fn save_liked(&self) {
        let p = crate::config::data_dir().join("liked.json");
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.liked).unwrap_or_default(),
        );
    }

    fn yt_watch_url(t: &Track) -> Option<String> {
        let id = t.id.trim();
        let looks_like_video_id = id.len() == 11
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if looks_like_video_id {
            Some(format!("https://music.youtube.com/watch?v={id}"))
        } else {
            None
        }
    }

    /// Push the current playback state to Discord (best effort, never blocks).
    fn send_presence(&mut self) {
        let Some(tx) = self.discord_tx.clone() else {
            return;
        };
        let msg = match self.current.as_ref() {
            None => crate::discord::PresenceMsg::Clear,
            Some(t) => {
                let paused = self.player.state != PlayState::Playing;
                let (start, end) = crate::discord::timestamps(
                    self.player.position_secs,
                    self.player.duration_secs,
                );
                crate::discord::PresenceMsg::NowPlaying {
                    title: t.title.clone(),
                    artist: t.artist_line(),
                    album: t.album.clone(),
                    url: Self::yt_watch_url(t),
                    cover_url: t
                        .thumbnail_url
                        .clone()
                        .map(|u| crate::cover::hq_thumb(&u))
                        .filter(|u| !u.is_empty()),
                    start_epoch: start,
                    end_epoch: end,
                    paused,
                }
            }
        };
        if tx.send(msg).is_err() {
            // Presence thread is gone; stop trying.
            self.discord_tx = None;
        }
    }

    /// Publish the current playback state to desktop media controls
    /// (no-op when MPRIS is off). Called every loop iteration; the
    /// service suppresses `PropertiesChanged` spam internally.
    fn sync_mpris(&self) {
        let Some(svc) = &self.mpris else {
            return;
        };
        use crate::mpris::{PlaybackStatus, Snapshot};
        let status = match self.player.state {
            PlayState::Playing => PlaybackStatus::Playing,
            PlayState::Paused => PlaybackStatus::Paused,
            PlayState::Stopped => PlaybackStatus::Stopped,
        };
        let (title, artists, album, url, art_url, track_id, length_us) = match self.current.as_ref()
        {
            Some(t) => {
                let dur = self
                    .player
                    .duration_secs
                    .or_else(|| t.duration_secs.map(|s| s as f64));
                (
                    t.title.clone(),
                    t.artists.clone(),
                    t.album.clone().filter(|a| !a.trim().is_empty() && a != "—"),
                    Self::yt_watch_url(t).or_else(|| t.stream_url.clone()),
                    t.thumbnail_url
                        .as_deref()
                        .map(crate::cover::hq_thumb)
                        .filter(|u| !u.is_empty()),
                    crate::mpris::track_object_path(if t.id.is_empty() { &t.title } else { &t.id }),
                    dur.map(|d| (d * 1_000_000.0) as i64),
                )
            }
            None => (
                String::new(),
                Vec::new(),
                None,
                None,
                None,
                crate::mpris::no_track_path(),
                None,
            ),
        };
        // "Next" exists when the queue has a following track, when the
        // results can seed one (mirrors `next()`), or when autoplay
        // similar will fetch radio picks at the end of the queue.
        let can_go_next = match self.queue_pos {
            Some(i) => i + 1 < self.queue.len(),
            None => !self.queue.is_empty() || !self.results.tracks.is_empty(),
        } || (self.cfg.player.autoplay_similar && self.current.is_some());
        let has_track = self.current.is_some();
        svc.publish(Snapshot {
            status,
            title,
            artists,
            album,
            url,
            art_url,
            track_id,
            length_us,
            position_us: (self.playback_position().max(0.0) * 1_000_000.0) as i64,
            volume: (self.cfg.player.volume.min(100) as f64) / 100.0,
            can_go_next,
            can_go_previous: self.queue_pos.map(|i| i > 0).unwrap_or(false),
            can_play: has_track,
            can_pause: has_track && self.player.state != PlayState::Stopped,
            can_seek: has_track && length_us.is_some(),
            can_control: has_track,
        });
    }

    /// Resume playback for a Play command: unpause normally, but reload
    /// the (kept) current track after an MPRIS Stop unloaded it in mpv.
    async fn mpris_play(&mut self) {
        if self.player.state == PlayState::Stopped {
            if let Some(t) = self.current.clone() {
                if t.provider == "mpris" {
                    if let Some(url) = t.stream_url.clone() {
                        self.open_uri(url).await;
                        return;
                    }
                }
                self.play_track(t).await;
            }
        } else if self.player.state == PlayState::Paused {
            let _ = self.player.set_paused(false).await;
            self.send_presence();
        }
    }

    /// Play a bare stream URL handed over by a desktop client
    /// (`OpenUri`, e.g. `playerctl` file/URL handoff): loaded directly,
    /// no provider resolution, no history/lyrics lookups.
    async fn open_uri(&mut self, uri: String) {
        let uri = uri.trim().to_string();
        if !(uri.starts_with("http://")
            || uri.starts_with("https://")
            || uri.starts_with("file://"))
        {
            self.status = "MPRIS OpenUri: unsupported URI scheme".into();
            return;
        }
        // Cancel any in-flight provider resolution for the previous track.
        self.play_seq = self.play_seq.wrapping_add(1);
        self.autoplay_guard = true;
        let title = uri
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.split(['?', '#'])
                    .next()
                    .unwrap_or(s)
                    .trim_end_matches('/')
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uri.clone());
        let track = Track {
            id: uri.clone(),
            title,
            artists: Vec::new(),
            album: None,
            album_id: None,
            duration_secs: None,
            explicit: None,
            isrc: None,
            thumbnail_url: None,
            provider: "mpris".into(),
            stream_url: Some(uri.clone()),
        };
        if !self.queue.iter().any(|x| x.id == track.id) {
            self.queue.push(track.clone());
        }
        self.queue_pos = self.queue.iter().position(|x| x.id == track.id);
        self.queue_sel = self.queue_pos.unwrap_or(0);
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.resume_from = None;
        self.current_tracking = None;
        self.history_registered = true;
        let hint = uri.rsplit('.').next().filter(|ext| ext.len() <= 5);
        let headers = std::collections::HashMap::new();
        match self.player.load(&uri, &headers, hint).await {
            Ok(()) => {
                self.autoplay_guard = false;
                self.current = Some(track);
                self.current_info = Some("via MPRIS".into());
                self.restart_spectrum(&uri, &headers, hint);
                self.status = "Playing (via MPRIS)".into();
                self.save_session();
                self.send_presence();
            }
            Err(e) => {
                self.status = format!("MPRIS OpenUri failed: {e:#}");
                // Resolution is over: release the guard (it used to stay
                // set forever after a failure, killing autoplay until a
                // manual play happened to succeed) and suppress this EOF
                // so the loop cannot skip the queue on the stale EOF.
                self.autoplay_guard = false;
                self.eof_suppressed = true;
            }
        }
        self.sync_mpris();
    }

    /// Execute commands received from desktop media clients.
    async fn poll_mpris_commands(&mut self) -> bool {
        use crate::mpris::MediaCommand as Cmd;
        let mut any = false;
        while let Ok(cmd) = self.mpris_cmd_rx.try_recv() {
            any = true;
            match cmd {
                Cmd::Play => self.mpris_play().await,
                Cmd::Pause => {
                    if self.player.state == PlayState::Playing {
                        let _ = self.player.set_paused(true).await;
                        self.send_presence();
                    }
                }
                Cmd::PlayPause => {
                    if self.player.state == PlayState::Stopped && self.current.is_some() {
                        self.mpris_play().await;
                    } else {
                        let _ = self.player.toggle().await;
                        self.send_presence();
                    }
                }
                Cmd::Stop => {
                    // Keep the track + queue position (unlike the `s` key,
                    // which clears them): Play reloads and resumes it.
                    let _ = self.player.stop().await;
                    self.play_seq = self.play_seq.wrapping_add(1);
                    self.resume_from = None;
                    self.clear_now_playing();
                    self.spectrum = None;
                    self.current_tracking = None;
                    self.history_registered = true;
                    self.history_listen_secs = 0.0;
                    self.last_listen_pos = 0.0;
                    self.status = "Stopped".into();
                    self.save_session();
                    self.send_presence();
                }
                Cmd::Next => self.next().await,
                Cmd::Previous => {
                    // Standard player behaviour: well into the track,
                    // Previous restarts it; near the start it goes back.
                    if self.playback_position() > 3.0 {
                        let _ = self.player.seek_to(0.0).await;
                    } else {
                        self.prev().await;
                    }
                }
                Cmd::SeekRelativeUs(us) => {
                    let _ = self.player.seek(us as f64 / 1_000_000.0).await;
                }
                Cmd::SeekToUs(us) => {
                    let _ = self.player.seek_to(us as f64 / 1_000_000.0).await;
                }
                Cmd::SetVolume(v) => {
                    let vol = (v.clamp(0.0, 1.0) * 100.0).round() as u8;
                    self.cfg.player.volume = vol;
                    self.mute_prev_volume = None;
                    let _ = self.player.set_volume(vol).await;
                    self.config_dirty = true;
                    self.save_session();
                }
                Cmd::Quit => {
                    self.should_quit = true;
                }
                Cmd::OpenUri(uri) => self.open_uri(uri).await,
            }
        }
        if any {
            self.sync_mpris();
        }
        any
    }

    pub fn toggle_like_current(&mut self) {
        match self.current.clone() {
            Some(t) => self.toggle_like_track(t),
            None => self.status = "Nothing playing to like".into(),
        }
    }

    /// Like/unlike an arbitrary track (e.g. the highlighted Library row,
    /// which is usually not what is currently playing).
    pub fn toggle_like_track(&mut self, t: Track) {
        if self.liked.iter().any(|x| x.id == t.id) {
            self.liked.retain(|x| x.id != t.id);
            self.status = "Removed from favorites".into();
        } else {
            self.liked.push(t);
            self.status = "Added to favorites ♥".into();
        }
        self.save_liked();
    }

    /// The highlighted track on the Library screen (either pane).
    pub fn library_selected_track(&self) -> Option<Track> {
        match self.library_pane {
            LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
            LibraryPane::History => self.history.get(self.history_sel).cloned(),
        }
    }

    /// Kick off a search in the background. This used to `await` the
    /// provider inline, freezing the whole TUI (not even the "Searching…"
    /// status could paint) until YouTube answered.
    pub fn do_search(&mut self) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.status = format!("Searching: {q} …");
        self.search_gen = self.search_gen.wrapping_add(1);
        let gen = self.search_gen;
        self.more_inflight = [false; 4];
        let provider = self.provider.clone();
        let tx = self.search_tx.clone();
        tokio::spawn(async move {
            let result = provider.search(&q, 50).await;
            let _ = tx.send(SearchMsg {
                gen,
                query: q,
                result,
            });
        });
    }

    /// Apply a finished background search (stale generations dropped).
    fn poll_search(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.search_rx.try_recv() {
            if msg.gen != self.search_gen {
                continue;
            }
            changed = true;
            let q = msg.query;
            match msg.result {
                Ok(r) => {
                    let n = r.tracks.len();
                    let na = r.albums.len();
                    let nar = r.artists.len();
                    let np = r.playlists.len();
                    self.results = r;
                    self.sel_track = 0;
                    self.sel_album = 0;
                    self.sel_artist = 0;
                    self.sel_playlist = 0;
                    self.status = format!(
                        "Found {n} tracks · {na} albums · {nar} artists · {np} playlists for “{q}”"
                    );
                    self.record_search(&q);
                    self.suggestions = Suggestions::default();
                    self.suggest_sel = None;
                    // Invalidate any in-flight autocomplete for the previous prefix.
                    self.suggest_seq = self.suggest_seq.wrapping_add(1);
                    self.kick_preview();
                }
                Err(e) => {
                    self.status = format!("Search error: {e:#}");
                }
            }
        }
        changed
    }

    pub fn selected_track(&self) -> Option<Track> {
        self.results.tracks.get(self.sel_track).cloned()
    }

    /// (Re)start the real-time spectrum analyzer for a resolved stream.
    /// DASH/HLS manifests and undecodable formats yield None (UI falls
    /// back to decorative bars). Never blocks: all work happens
    /// in the analyzer's own thread.
    fn restart_spectrum(
        &mut self,
        url: &str,
        headers: &std::collections::HashMap<String, String>,
        format_hint: Option<&str>,
    ) {
        self.spectrum = if self.cfg.spectrum.enabled {
            crate::spectrum::SpectrumAnalyzer::start(
                url,
                headers,
                format_hint,
                &self.cfg.spectrum.ffmpeg_binary,
            )
        } else {
            None
        };
    }

    pub async fn play_track(&mut self, t: Track) {
        self.autoplay_guard = true;
        self.status = format!("Resolving: {} — {} …", t.title, t.artist_line());
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.resume_from = None;
        self.current_tracking = None;
        self.history_registered = false;
        self.last_history_attempt = None;
        self.history_listen_secs = 0.0;
        self.last_listen_pos = 0.0;
        self.kick_cover(&t);
        // Resolve the stream in the background: module JS search and YTM
        // requests can take seconds and used to freeze the whole TUI.
        self.play_seq = self.play_seq.wrapping_add(1);
        let seq = self.play_seq;
        let modules = self.modules.clone();
        let provider = self.provider.clone();
        let use_modules = self.use_modules;
        let track = t.clone();
        let tx = self.play_tx.clone();
        tokio::spawn(async move {
            let (attempts, resolved) =
                resolve_playback(&track, modules, provider, use_modules).await;
            let _ = tx.send(PlayMsg {
                seq,
                track,
                attempts,
                resolved,
            });
        });
    }

    /// Apply a finished background resolution: load into mpv (fast) and
    /// update the now-playing state.
    async fn poll_play(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.play_rx.try_recv() {
            if msg.seq != self.play_seq {
                continue;
            }
            changed = true;
            self.module_attempts = msg.attempts;
            match msg.resolved {
                Ok((info, note)) => {
                    self.status = "Starting playback …".into();
                    match self
                        .player
                        .load(&info.url, &info.headers, info.format_hint.as_deref())
                        .await
                    {
                        Ok(()) => {
                            self.autoplay_guard = false;
                            self.current = Some(msg.track.clone());
                            self.current_info = Some(note.clone());
                            if let Some(pos) = self.resume_from.take() {
                                let _ = self.player.seek(pos).await;
                                self.player.position_secs = pos.max(0.0);
                                self.last_listen_pos = pos.max(0.0);
                                self.status = format!("Resumed from {} ({note})", fmt_dur(pos));
                            } else {
                                self.status = format!("Playing ({note})");
                            }
                            self.restart_spectrum(
                                &info.url,
                                &info.headers,
                                info.format_hint.as_deref(),
                            );
                            self.current_storyboard_spec = info.storyboard_spec.clone();
                            self.kick_canvas(&msg.track.clone(), info.storyboard_spec.as_deref());
                            self.current_tracking = info.playback_tracking.clone();
                            self.history_registered = false;
                            self.last_history_attempt = None;
                            // Reporting the listen writes to the account
                            // history, so it needs a login; without one the
                            // lookup/retry would just fail every 30 s.
                            if self.current_tracking.is_none()
                                && self.cfg.ytmusic.save_history
                                && !self.ytmusic_session_dead
                                && self.provider.account().is_some()
                            {
                                self.request_tracking_lookup(&msg.track);
                            }
                            self.record_history(&msg.track);
                            self.request_lyrics(&msg.track);
                            self.save_session();
                            self.send_presence();
                        }
                        Err(e) => {
                            self.status = format!("Playback error: {e:#}");
                            self.autoplay_guard = false;
                            self.eof_suppressed = true;
                        }
                    }
                }
                Err(e) => {
                    self.status = format!("No stream available: {e:#}");
                    self.autoplay_guard = false;
                    self.eof_suppressed = true;
                }
            }
        }
        changed
    }

    /// Remember a search (newest first, deduped, capped).
    fn record_search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        self.search_history.retain(|x| !x.eq_ignore_ascii_case(q));
        self.search_history.insert(0, q.to_string());
        self.search_history.truncate(20);
        self.save_search_history();
    }

    /// Remember a listen locally (newest first, deduped by track id).
    fn record_history(&mut self, t: &Track) {
        self.history.retain(|x| x.id != t.id);
        self.history.insert(0, t.clone());
        self.history.truncate(100);
        self.save_history();
    }

    fn save_search_history(&self) {
        let p = search_history_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.search_history).unwrap_or_default(),
        );
    }

    fn save_history(&self) {
        let p = history_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.history).unwrap_or_default(),
        );
    }

    // ── Search-box line editing ──────────────────────────────────────
    // `query_cursor` is a char index; all splicing goes through these
    // helpers so multibyte text can never be cut mid-character.

    /// Byte offset of char index `n` (clamped to the end).
    fn query_byte_at(&self, n: usize) -> usize {
        self.query
            .char_indices()
            .nth(n)
            .map(|(i, _)| i)
            .unwrap_or(self.query.len())
    }

    fn query_char_count(&self) -> usize {
        self.query.chars().count()
    }

    /// Replace the whole query (suggestion accepted, discover pick, …):
    /// cursor lands at the end, ready for more typing.
    fn set_query(&mut self, q: String) {
        self.query_cursor = q.chars().count();
        self.query = q;
    }

    fn query_insert_char(&mut self, c: char) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.insert(b, c);
        self.query_cursor += 1;
    }

    fn query_backspace(&mut self) {
        if self.query_cursor > 0 {
            self.query_cursor -= 1;
            let b = self.query_byte_at(self.query_cursor);
            self.query.remove(b);
        }
    }

    fn query_delete(&mut self) {
        if self.query_cursor < self.query_char_count() {
            let b = self.query_byte_at(self.query_cursor);
            self.query.remove(b);
        }
    }

    /// Delete the word before the cursor: trailing whitespace first,
    /// then the word itself (shell Ctrl+W semantics).
    fn query_delete_word_back(&mut self) {
        let chars: Vec<char> = self.query.chars().collect();
        let mut start = self.query_cursor.min(chars.len());
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let (b0, b1) = (
            self.query_byte_at(start),
            self.query_byte_at(self.query_cursor),
        );
        self.query.drain(b0..b1);
        self.query_cursor = start;
    }

    /// Ctrl+U: delete everything before the cursor.
    fn query_delete_to_start(&mut self) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.drain(..b);
        self.query_cursor = 0;
    }

    /// Ctrl+K: delete everything after the cursor.
    fn query_delete_to_end(&mut self) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.truncate(b);
    }

    /// Ask the provider for autocomplete (debounced). Stale replies are
    /// dropped by sequence number, so typing fast stays responsive.
    fn request_suggestions(&mut self) {
        let q = self.query.trim().to_string();
        self.suggest_seq = self.suggest_seq.wrapping_add(1);
        self.suggest_sel = None;
        if q.chars().count() < 2 {
            self.suggestions = Suggestions::default();
            return;
        }
        let seq = self.suggest_seq;
        let provider = self.provider.clone();
        let tx = self.suggest_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            let result = provider.suggestions(&q).await;
            let _ = tx.send(SuggestMsg { seq, result });
        });
    }

    fn poll_suggestions(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.suggest_rx.try_recv() {
            if msg.seq != self.suggest_seq {
                continue;
            }
            changed = true;
            match msg.result {
                Ok(s) => {
                    self.suggestions = s;
                    let total = self.suggestions.queries.len() + self.suggestions.items.len();
                    if total == 0 {
                        self.suggest_sel = None;
                    } else if let Some(i) = self.suggest_sel {
                        self.suggest_sel = Some(i.min(total - 1));
                    }
                }
                Err(e) => {
                    tracing::debug!("suggestions failed: {e:#}");
                    self.suggestions = Suggestions::default();
                }
            }
        }
        changed
    }

    fn poll_home(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.home_rx.try_recv() {
            changed = true;
            self.home_loading = false;
            match result {
                Ok(tracks) => {
                    self.home = tracks;
                    if self.home.is_empty() {
                        self.home_sel = 0;
                    } else {
                        self.home_sel = self.home_sel.min(self.home.len() - 1);
                    }
                }
                Err(e) => tracing::debug!("home feed failed: {e:#}"),
            }
        }
        changed
    }

    fn move_suggest(&mut self, d: i32) {
        let total = self.suggestions.queries.len() + self.suggestions.items.len();
        if total == 0 {
            self.suggest_sel = None;
            return;
        }
        self.suggest_sel = Some(match self.suggest_sel {
            None if d >= 0 => 0,
            None => total - 1,
            Some(i) => ((i as i32 + d).rem_euclid(total as i32)) as usize,
        });
    }

    /// Send the listen to YouTube Music once enough of the track played
    /// (ArchiveTune registers history after 30 s by default).
    async fn maybe_register_history(&mut self) -> bool {
        // Count real playback time: seeking or resuming a saved position must
        // not instantly satisfy the threshold.
        let pos = self.player.position_secs;
        if self.player.state == PlayState::Playing {
            let delta = (pos - self.last_listen_pos).clamp(0.0, 2.0);
            self.history_listen_secs += delta;
        }
        self.last_listen_pos = pos;
        // A session the server no longer recognizes will never register a
        // listen; skip instead of retrying every 30 s forever. The status
        // line already told the user to run `tuitone login`.
        if self.history_registered || !self.cfg.ytmusic.save_history || self.ytmusic_session_dead {
            return false;
        }
        let Some(url) = self.current_tracking.clone() else {
            return false;
        };
        // ArchiveTune HISTORY_DURATION_MIN/MAX: 1..=60 s.
        let threshold = self.cfg.ytmusic.history_threshold_secs.clamp(1, 60) as f64;
        if self.history_listen_secs < threshold {
            return false;
        }
        // Retry failed reports, but at most once every 30 s.
        if let Some(at) = self.last_history_attempt {
            if at.elapsed() < std::time::Duration::from_secs(30) {
                return false;
            }
        }
        let Some(t) = self.current.clone() else {
            return false;
        };
        self.last_history_attempt = Some(std::time::Instant::now());
        let provider = self.provider.clone();
        match provider.register_playback(&t, &url).await {
            Ok(()) => {
                self.history_registered = true;
                self.status = "History synced to YouTube Music".into();
            }
            Err(e) => {
                tracing::debug!("history registration failed (will retry): {e:#}");
                self.status = format!("History sync failed (retrying): {e:#}");
            }
        }
        true
    }

    /// Fetch YouTube Music account history (`FEmusic_history`) in the background.
    pub fn request_account_history(&mut self) {
        if self.provider.account().is_none() {
            self.status = "Sign in first (`tuitone login`) to sync YouTube Music history".into();
            return;
        }
        if self.history_syncing {
            return;
        }
        self.history_syncing = true;
        self.history_sync_manual = true;
        self.status = "Syncing history from YouTube Music …".into();
        let p = self.provider.clone();
        let tx = self.history_tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(p.account_history().await);
        });
    }

    fn poll_account_history(&mut self) -> bool {
        let mut changed = false;
        while let Ok(res) = self.history_rx.try_recv() {
            self.history_syncing = false;
            changed = true;
            // A manual sync (`r`) owns the status line for its result;
            // the automatic startup sync only speaks up when the saved
            // session turned out to be dead (see Err arm).
            let manual = std::mem::take(&mut self.history_sync_manual);
            match res {
                Ok(remote) => {
                    let remote_n = remote.len();
                    if manual {
                        self.status =
                            format!("Synced {remote_n} tracks from your YouTube Music history");
                    }
                    if !remote.is_empty() {
                        // Merge remote history (newest first) with local history,
                        // keeping local-only tracks while avoiding duplicates.
                        let mut merged: Vec<Track> = Vec::with_capacity(100);
                        let mut seen = std::collections::HashSet::new();
                        for t in remote.into_iter().chain(self.history.iter().cloned()) {
                            if seen.insert(t.id.clone()) {
                                merged.push(t);
                                if merged.len() >= 100 {
                                    break;
                                }
                            }
                        }
                        self.history = merged;
                        self.history_sel =
                            self.history_sel.min(self.history.len().saturating_sub(1));
                        self.save_history();
                    }
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let session_dead = msg.contains("session expired");
                    if session_dead {
                        self.ytmusic_session_dead = true;
                    }
                    if session_dead || manual {
                        self.status = format!("YT Music history sync failed: {msg}");
                    }
                    tracing::debug!("account history sync failed: {msg}");
                }
            }
        }
        changed
    }

    /// Start fetching lyrics in the background, so starting a track never
    /// blocks the event loop. Results arrive via `poll_lyrics`.
    fn request_lyrics(&mut self, t: &Track) {
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.lyrics_pending = true;
        self.lyrics_choices.clear();
        self.lyrics_choice_previews.clear();
        self.lyrics_choice_sel = 0;
        self.lyrics_overlay = false;
        let modules = self.modules.clone();
        let provider = self.provider.clone();
        let use_modules = self.use_modules;
        let order = crate::lyrics::normalize_order(&self.cfg.lyrics.providers);
        let timeout = self.cfg.lyrics.timeout_secs;
        let track = t.clone();
        let tx = self.lyrics_tx.clone();
        tokio::spawn(async move {
            let mut candidates: Vec<Lyrics> = Vec::new();
            if use_modules {
                if let Some(l) = modules.lyrics_via_modules(&track).await {
                    candidates.push(l);
                }
            }
            if candidates.is_empty() {
                candidates = crate::lyrics::fetch_all_lyrics(&track, &order, timeout).await;
                if candidates.is_empty() {
                    if let Some(l) = provider.lyrics(&track).await.unwrap_or(None) {
                        candidates.push(l);
                    }
                }
            }
            let _ = tx.send(LyricsMsg {
                track_id: track.id.clone(),
                candidates,
            });
        });
    }

    fn poll_lyrics(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            let current_matches = self
                .current
                .as_ref()
                .map(|c| c.id == msg.track_id)
                .unwrap_or(false);
            if !current_matches {
                continue;
            }
            changed = true;
            self.lyrics_pending = false;
            self.lyrics_choices = msg.candidates.clone();
            self.lyrics_choice_previews = msg
                .candidates
                .iter()
                .map(crate::lyrics::preview_lines)
                .collect();
            self.lyrics_choice_sel = 0;
            // The configured provider order decides what shows first;
            // the chooser popup opens only on demand (`L`) when the
            // default source looks wrong — never unprompted.
            self.apply_lyrics(msg.candidates.first().cloned());
        }
        changed
    }

    /// Switch the displayed lyrics to another fetched candidate
    /// (chooser popup selection).
    fn lyrics_choose(&mut self, idx: usize) {
        if let Some(l) = self.lyrics_choices.get(idx).cloned() {
            let label = crate::lyrics::source_label(&l);
            self.lyrics_choice_sel = idx;
            self.apply_lyrics(Some(l));
            self.lyrics_overlay = false;
            self.status = format!("Lyrics source: {label}");
        }
    }

    fn lyrics_overlay_move(&mut self, d: i32) {
        let n = self.lyrics_choices.len();
        if n == 0 {
            return;
        }
        let cur = self.lyrics_choice_sel.min(n - 1) as i32;
        self.lyrics_choice_sel = (cur + d).rem_euclid(n as i32) as usize;
    }

    /// Ask the provider to find this track on YouTube Music (useful when the
    /// stream came from a module) and return its history telemetry URL.
    fn request_tracking_lookup(&mut self, t: &Track) {
        let provider = self.provider.clone();
        let track = t.clone();
        let tx = self.tracking_tx.clone();
        tokio::spawn(async move {
            let url = provider.playback_tracking_for(&track).await.ok().flatten();
            tracing::debug!(
                "history tracking lookup for {}: {}",
                track.id,
                if url.is_some() { "found" } else { "none" }
            );
            let _ = tx.send(TrackingMsg {
                track_id: track.id,
                url,
            });
        });
    }

    fn poll_tracking(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.tracking_rx.try_recv() {
            let current_matches = self
                .current
                .as_ref()
                .map(|c| c.id == msg.track_id)
                .unwrap_or(false);
            if current_matches && self.current_tracking.is_none() {
                if let Some(url) = msg.url {
                    self.current_tracking = Some(url);
                    self.last_history_attempt = None;
                    changed = true;
                    tracing::debug!("history tracking found for {}", msg.track_id);
                }
            }
        }
        changed
    }

    fn apply_lyrics(&mut self, found: Option<Lyrics>) {
        if let Some(l) = found.as_ref() {
            if l.format == "ttml" {
                self.lyrics_lines = crate::lyrics::parse_ttml(&l.text);
                if self.lyrics_lines.is_empty() {
                    self.lyrics_lines = crate::lyrics::parse_lrc(&l.text);
                }
            } else if l.format == "lrc" || l.format == "syllable" {
                self.lyrics_lines = crate::lyrics::parse_lrc(&l.text);
            } else {
                self.lyrics_lines.clear();
            }
            // Unison requires its credit at the END of the lyrics:
            // append it after a blank separator line, one synced line
            // per credit line ("submitted by …" gets its own row), all
            // flagged `credit` so they render dim gray instead of being
            // karaoke-highlighted. Plain lyrics get the same text via
            // display_text instead.
            if !self.lyrics_lines.is_empty() {
                if let Some(credit) = crate::lyrics::attribution_line(l) {
                    let t = self
                        .lyrics_lines
                        .last()
                        .map(|x| x.end_secs.unwrap_or(x.time_secs))
                        .unwrap_or(0.0);
                    let mut push_credit = |text: &str| {
                        self.lyrics_lines.push(crate::lyrics::LrcLine {
                            time_secs: t,
                            end_secs: None,
                            text: text.to_string(),
                            words: Vec::new(),
                            backing: None,
                            credit: true,
                        });
                    };
                    push_credit("");
                    for line in credit.lines() {
                        push_credit(line);
                    }
                }
            }
        } else {
            self.lyrics_lines.clear();
        }
        self.lyrics = found;
    }

    /// Whether the canvas animation is live (frames decoded, toggle on).
    pub fn canvas_active(&self) -> bool {
        self.cfg.ui.show_canvas
            && self
                .canvas
                .lock()
                .map(|s| s.proto.is_some())
                .unwrap_or(false)
    }

    fn clear_canvas(&self) {
        if let Ok(mut s) = self.canvas.lock() {
            s.key = None;
            s.frames.clear();
            s.protos.clear();
            s.proto = None;
            s.idx = 0;
        }
    }

    /// Drop per-track artwork/lyrics so a stopped player never shows the
    /// previous track's cover or karaoke lines over "Nothing playing".
    fn clear_now_playing(&mut self) {
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.lyrics_pending = false;
        self.lyrics_overlay = false;
        self.clear_canvas();
        if let Ok(mut slot) = self.cover.lock() {
            slot.key = None;
            slot.proto = None;
            slot.proto_small = None;
            slot.proto_queue = None;
        }
    }

    /// Advance the canvas animation one frame when due (called each
    /// loop iteration; the frame swap itself is the only work).
    fn tick_canvas(&self) {
        if !self.cfg.ui.show_canvas || self.player.state != PlayState::Playing {
            return;
        }
        let Ok(mut slot) = self.canvas.lock() else {
            return;
        };
        if slot.frames.len() < 2
            || slot.last_swap.elapsed() < std::time::Duration::from_millis(slot.frame_ms)
        {
            return;
        }
        // Swap pre-built protocols (no image clone/encode here — that
        // happened once per frame on the fetch thread). The outgoing
        // protocol goes back into its cache slot for the next loop.
        let prev = slot.idx.min(slot.frames.len() - 1);
        let next = (prev + 1) % slot.frames.len();
        if slot.protos.len() != slot.frames.len() {
            // Frames were replaced without rebuilding the cache (should
            // not happen — kick_canvas rebuilds both); fall back to a
            // fresh protocol for this frame only.
            slot.protos = (0..slot.frames.len()).map(|_| None).collect();
        }
        if slot.protos[next].is_none() {
            slot.protos[next] = Some(crate::cover::make_protocol(&slot.frames[next]));
        }
        slot.protos[prev] = slot.proto.take();
        slot.proto = slot.protos[next].take();
        slot.idx = next;
        slot.last_swap = std::time::Instant::now();
    }

    /// Start (or keep) the canvas animation for a track: resolves a
    /// BetterLyrics / Tidal / Apple canvas video and extracts frames
    /// on a background thread, falling back to storyboard sprite
    /// frames. Failures just leave the static cover in place.
    fn kick_canvas(&self, track: &Track, storyboard_spec: Option<&str>) {
        if !self.cfg.ui.show_canvas {
            self.clear_canvas();
            return;
        }
        let key = format!("{}|{}|{}", track.id, track.title, track.artists.join(", "));
        {
            let Ok(mut slot) = self.canvas.lock() else {
                return;
            };
            if slot.key.as_deref() == Some(key.as_str()) {
                return;
            }
            slot.key = Some(key.clone());
            slot.frames.clear();
            slot.protos.clear();
            slot.proto = None;
            slot.idx = 0;
            slot.frame_ms = 350;
        }
        let slot = self.canvas.clone();
        let title = track.title.clone();
        let artist = track.artists.join(", ");
        let sp_dc = self.cfg.canvas.spotify_sp_dc.clone();
        let sp_key = self.cfg.canvas.spotify_sp_key.clone();
        let spec_owned = storyboard_spec.map(str::to_string);
        std::thread::spawn(move || {
            let Some(client) = crate::canvas::blocking_client() else {
                return;
            };
            let mut frames: Vec<std::sync::Arc<image::DynamicImage>> = Vec::new();
            let mut frame_ms = 350u64;
            if let Some(cached) = crate::canvas::cached_frames(&key) {
                frames = cached;
                frame_ms = crate::canvas::FRAME_MS;
            } else if !title.is_empty() && !artist.is_empty() {
                if let Some(url) =
                    crate::canvas::resolve_video_url(&client, &title, &artist, &sp_dc, &sp_key)
                {
                    frames = crate::canvas::extract_frames(&client, &url);
                    if frames.len() >= 2 {
                        frame_ms = crate::canvas::FRAME_MS;
                        crate::canvas::store_frames(&key, &frames);
                    }
                }
            }
            if frames.len() < 2 {
                if let Some(spec) = &spec_owned {
                    frames = storyboard_frames(&client, spec);
                }
            }
            if frames.len() < 2 {
                return;
            }
            // Build every frame's protocol HERE (fetch thread), so the
            // UI thread never encodes an image when the animation ticks.
            let protos: Vec<Option<ratatui_image::protocol::StatefulProtocol>> = frames
                .iter()
                .map(|f| Some(crate::cover::make_protocol(f)))
                .collect();
            if let Ok(mut s) = slot.lock() {
                if s.key.as_deref() == Some(key.as_str()) {
                    s.idx = 0;
                    s.frame_ms = frame_ms;
                    s.last_swap = std::time::Instant::now();
                    let mut protos = protos;
                    s.proto = protos.first_mut().and_then(|p| p.take());
                    s.protos = protos;
                    s.frames = frames;
                }
            }
        });
    }

    /// Fetch the track thumbnail in the background and build a
    /// terminal-graphics protocol for it. Never blocks playback:
    /// failures just leave the placeholder in place.
    fn kick_cover(&self, t: &Track) {
        let raw = match t.thumbnail_url.clone() {
            Some(u) if !u.is_empty() => crate::cover::hq_thumb(&u),
            _ => {
                // No thumbnail on the row (album tracklists, some
                // browse rows): fall back to the BetterLyrics/Apple
                // static artwork for this exact song before giving up
                // to the placeholder — keyed like a normal cover so a
                // stale result can never overwrite a newer track.
                let key = format!("bl-static:{}|{}", t.title, t.artists.join(", "));
                if let Ok(slot) = self.cover.lock() {
                    if slot.key.as_deref() == Some(key.as_str()) && slot.proto.is_some() {
                        return;
                    }
                }
                if let Ok(mut slot) = self.cover.lock() {
                    slot.key = Some(key.clone());
                    slot.proto = None;
                    slot.proto_small = None;
                    slot.proto_queue = None;
                }
                let slot_arc = self.cover.clone();
                let title = t.title.clone();
                let artist = t.artists.join(", ");
                std::thread::spawn(move || {
                    let Some(client) = crate::canvas::blocking_client() else {
                        return;
                    };
                    let Some(url) = crate::canvas::better_lyrics_static(&client, &title, &artist)
                    else {
                        return;
                    };
                    let Ok(resp) = client.get(&url).send() else {
                        return;
                    };
                    if !resp.status().is_success() {
                        return;
                    }
                    let Ok(bytes) = resp.bytes() else {
                        return;
                    };
                    let Ok(img) = image::load_from_memory(&bytes) else {
                        return;
                    };
                    let img = std::sync::Arc::new(img);
                    let proto = crate::cover::make_protocol(&img);
                    let proto_small = crate::cover::make_protocol(&img);
                    let proto_queue = crate::cover::make_protocol(&img);
                    if let Ok(mut s) = slot_arc.lock() {
                        if s.key.as_deref() == Some(key.as_str()) {
                            s.proto = Some(proto);
                            s.proto_small = Some(proto_small);
                            s.proto_queue = Some(proto_queue);
                        }
                    }
                });
                return;
            }
        };
        // Skip if this exact image is already shown.
        if let Ok(slot) = self.cover.lock() {
            if slot.key.as_deref() == Some(&raw)
                && slot.proto.is_some()
                && slot.proto_small.is_some()
                && slot.proto_queue.is_some()
            {
                return;
            }
        }
        if let Ok(mut slot) = self.cover.lock() {
            slot.key = Some(raw.clone());
            slot.proto = None;
            slot.proto_small = None;
            slot.proto_queue = None;
        }
        let cache = self.cover_cache.clone();
        let slot_arc = self.cover.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        handle.spawn(async move {
            let img = cache.fetch(&raw).await;
            let Some(img) = img else { return };
            let proto = crate::cover::make_protocol(&img);
            let proto_small = crate::cover::make_protocol(&img);
            let proto_queue = crate::cover::make_protocol(&img);
            if let Ok(mut s) = slot_arc.lock() {
                if s.key.as_deref() == Some(&raw) {
                    s.proto = Some(proto);
                    s.proto_small = Some(proto_small);
                    s.proto_queue = Some(proto_queue);
                }
            }
        });
    }

    /// Refresh the search-preview pane for the highlighted result.
    /// Meta updates synchronously; the image fetches in the background.
    fn kick_preview(&self) {
        let (url, kind, title, lines) = match self.search_tab {
            SearchTab::Tracks => match self.results.tracks.get(self.sel_track) {
                Some(t) => (
                    t.thumbnail_url.clone(),
                    "Track".to_string(),
                    t.title.clone(),
                    vec![
                        format!("Artist: {}", t.artist_line()),
                        format!("Album: {}", t.album.clone().unwrap_or_else(|| "—".into())),
                        format!("Duration: {}", t.duration_str()),
                        format!("ID: {}", t.id),
                        format!("Source: {}", t.provider),
                    ],
                ),
                None => (None, "Track".into(), "No results".into(), vec![]),
            },
            SearchTab::Albums => match self.results.albums.get(self.sel_album) {
                Some(a) => {
                    let mut lines = vec![
                        format!(
                            "Artist: {}",
                            if a.artists.is_empty() {
                                "—".into()
                            } else {
                                a.artists.join(", ")
                            }
                        ),
                        format!("ID: {}", a.id),
                        format!("Source: {}", a.provider),
                    ];
                    if let Some(y) = a.year {
                        lines.push(format!("Year: {y}"));
                    }
                    lines.push("Enter: browse album tracks".into());
                    (
                        a.thumbnail_url.clone(),
                        "Album".to_string(),
                        a.title.clone(),
                        lines,
                    )
                }
                None => (None, "Album".into(), "No results".into(), vec![]),
            },
            SearchTab::Artists => match self.results.artists.get(self.sel_artist) {
                Some(a) => (
                    a.thumbnail_url.clone(),
                    "Artist".to_string(),
                    a.name.clone(),
                    vec![
                        format!("ID: {}", a.id),
                        format!("Source: {}", a.provider),
                        "Enter: browse top songs".into(),
                    ],
                ),
                None => (None, "Artist".into(), "No results".into(), vec![]),
            },
            SearchTab::Playlists => match self.results.playlists.get(self.sel_playlist) {
                Some(p) => {
                    let mut lines =
                        vec![format!("ID: {}", p.id), format!("Source: {}", p.provider)];
                    if let Some(author) = p.author.as_ref().filter(|s| !s.trim().is_empty()) {
                        lines.push(format!("Author: {author}"));
                    }
                    if let Some(n) = p.track_count {
                        lines.push(format!("Tracks: {n}"));
                    }
                    lines.push("Enter: browse playlist tracks".into());
                    (
                        p.thumbnail_url.clone(),
                        "Playlist".to_string(),
                        p.title.clone(),
                        lines,
                    )
                }
                None => (None, "Playlist".into(), "No results".into(), vec![]),
            },
        };
        let hq = url
            .map(|u| crate::cover::hq_thumb(&u))
            .filter(|s| !s.is_empty());
        let mut slot = match self.preview.lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        slot.kind = kind;
        slot.title = title;
        slot.lines = lines;
        if slot.key == hq && (slot.proto.is_some() || slot.pending || hq.is_none()) {
            return;
        }
        slot.key = hq.clone();
        slot.proto = None;
        slot.pending = hq.is_some();
        if let Some(u) = hq {
            let cache = self.cover_cache.clone();
            let slot_arc = self.preview.clone();
            if tokio::runtime::Handle::try_current().is_ok() {
                tokio::spawn(async move {
                    let img = cache.fetch(&u).await;
                    if let Some(img) = img {
                        let proto = crate::cover::make_protocol(&img);
                        if let Ok(mut s) = slot_arc.lock() {
                            if s.key.as_deref() == Some(&u) {
                                s.proto = Some(proto);
                                s.pending = false;
                            }
                        }
                    } else if let Ok(mut s) = slot_arc.lock() {
                        if s.key.as_deref() == Some(&u) {
                            s.pending = false;
                        }
                    }
                });
            } else {
                slot.pending = false;
            }
        }
    }

    /// Search-history items for the Discover screen; starter queries when the
    /// user has no history yet.
    pub fn discover_recent(&self) -> Vec<String> {
        if self.search_history.is_empty() {
            starter_queries().iter().map(|s| s.to_string()).collect()
        } else {
            self.search_history.iter().take(12).cloned().collect()
        }
    }

    /// Enter on the Discover screen: play a For-you pick or run the
    /// highlighted recent/starter search.
    pub async fn discover_activate(&mut self) {
        match self.discover_pane {
            DiscoverPane::ForYou => self.play_home_selected().await,
            DiscoverPane::Recent => {
                let items = self.discover_recent();
                if let Some(q) = items.get(self.discover_sel).cloned() {
                    self.set_query(q);
                    self.input_mode = false;
                    self.suggestions = Suggestions::default();
                    self.do_search();
                }
            }
        }
    }

    /// Play the highlighted "For you" pick (empty search box).
    pub async fn play_home_selected(&mut self) {
        let Some(t) = self.home.get(self.home_sel).cloned() else {
            return;
        };
        if !self.queue.iter().any(|x| x.id == t.id) {
            self.queue.push(t.clone());
            self.queue_pos = Some(self.queue.len() - 1);
        } else {
            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
        }
        self.queue_sel = self.queue_pos.unwrap_or(0);
        self.play_track(t).await;
    }

    pub async fn play_selected(&mut self) {
        // Every tab is playable: tracks play directly, albums/playlists/
        // artists resolve to their track list via browse and replace the queue.
        match self.screen {
            Screen::Search => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(t) = self.selected_track() {
                        if !self.queue.iter().any(|x| x.id == t.id) {
                            self.queue.push(t.clone());
                            self.queue_pos = Some(self.queue.len() - 1);
                        } else {
                            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
                        }
                        self.queue_sel = self.queue_pos.unwrap_or(0);
                        self.play_track(t).await;
                    }
                }
                SearchTab::Albums => self.play_selected_album(),
                SearchTab::Artists => self.play_selected_artist(),
                SearchTab::Playlists => self.play_selected_playlist(),
            },
            Screen::Browse => self.play_browse_selected().await,
            Screen::Queue => self.play_queue_selected().await,
            Screen::Library => self.play_selected_liked().await,
            _ => {
                // Queue/Modules/Help: fall back to the highlighted track.
                if let Some(t) = self.selected_track() {
                    self.play_track(t).await;
                }
            }
        }
    }

    pub fn selected_album(&self) -> Option<Album> {
        self.results.albums.get(self.sel_album).cloned()
    }
    pub fn selected_artist(&self) -> Option<Artist> {
        self.results.artists.get(self.sel_artist).cloned()
    }
    pub fn selected_playlist(&self) -> Option<Playlist> {
        self.results.playlists.get(self.sel_playlist).cloned()
    }

    /// Play an album: fetch its tracks, replace the queue, play the first.
    /// Play the track highlighted on the Queue screen.
    pub async fn play_queue_selected(&mut self) {
        if self.queue.is_empty() {
            self.status = "Queue is empty — add tracks with `a` or Enter in Search".into();
            return;
        }
        let i = self.queue_sel.min(self.queue.len() - 1);
        self.queue_sel = i;
        self.queue_pos = Some(i);
        let t = self.queue[i].clone();
        self.play_track(t).await;
        self.save_session();
    }

    /// Remove the highlighted track from the queue (`x` on the Queue screen).
    pub async fn remove_queue_selected(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let i = self.queue_sel.min(self.queue.len() - 1);
        self.queue.remove(i);
        if self.queue_pos == Some(i) {
            // Removing what is playing stops playback instead of silently
            // keeping a track that is no longer in the queue.
            let _ = self.player.stop().await;
            self.play_seq = self.play_seq.wrapping_add(1);
            self.current = None;
            self.current_info = None;
            self.resume_from = None;
            self.clear_now_playing();
            self.current_tracking = None;
            self.history_registered = true;
            self.spectrum = None;
            self.queue_pos = None;
        } else if let Some(p) = self.queue_pos {
            if p > i {
                self.queue_pos = Some(p - 1);
            }
        }
        self.queue_sel = i.min(self.queue.len().saturating_sub(1));
        self.status = "Removed from queue".into();
        self.save_session();
        self.send_presence();
    }

    pub fn play_selected_album(&mut self) {
        let Some(a) = self.selected_album() else {
            return;
        };
        self.status = format!("Loading album: {} …", a.title);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Album,
            mode: BrowseMode::View,
            id: &a.id,
            label: &a.title,
            subtitle: &a.artists.join(", "),
            seed_id: "",
            image_url: None,
        });
    }

    /// Play a playlist the same way.
    pub fn play_selected_playlist(&mut self) {
        let Some(p) = self.selected_playlist() else {
            return;
        };
        self.status = format!("Loading playlist: {} …", p.title);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Playlist,
            mode: BrowseMode::View,
            id: &p.id,
            label: &p.title,
            subtitle: p.author.as_deref().unwrap_or(""),
            seed_id: "",
            image_url: None,
        });
    }

    /// Play an artist: fetch top songs, replace the queue, play the first.
    pub fn play_selected_artist(&mut self) {
        let Some(a) = self.selected_artist() else {
            return;
        };
        self.status = format!("Loading top songs: {} …", a.name);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Artist,
            mode: BrowseMode::View,
            id: &a.id,
            label: &a.name,
            subtitle: "Top songs",
            seed_id: "",
            image_url: a.thumbnail_url.clone(),
        });
    }

    /// Selectable rows of the artist page's left list, in display order.
    fn browse_selectable(&self) -> Vec<BrowseRow> {
        let mut rows: Vec<BrowseRow> = (0..self.browse_tracks.len()).map(BrowseRow::Top).collect();
        rows.extend((0..self.browse_albums.len()).map(BrowseRow::Album));
        rows.extend((0..self.browse_eps.len()).map(BrowseRow::Ep));
        rows
    }

    /// Clear a browse image slot (selection moved to an item without
    /// artwork — without this the previous item's cover stays drawn
    /// next to the new item's details: the "wrong cover" bug).
    fn clear_browse_image(&self, slot: &Arc<std::sync::Mutex<BrowseImageSlot>>) {
        if let Ok(mut s) = slot.lock() {
            s.key = None;
            s.proto = None;
        }
    }

    /// Fetch one browse image (logo or preview cover) into its slot.
    fn kick_browse_image(&self, slot: &Arc<std::sync::Mutex<BrowseImageSlot>>, url: &str) {
        let raw = crate::cover::hq_thumb(url);
        if let Ok(s) = slot.lock() {
            if s.key.as_deref() == Some(&raw) && s.proto.is_some() {
                return;
            }
        }
        if let Ok(mut s) = slot.lock() {
            s.key = Some(raw.clone());
            s.proto = None;
        }
        let cache = self.cover_cache.clone();
        let slot_arc = slot.clone();
        tokio::spawn(async move {
            let Some(img) = cache.fetch(&raw).await else {
                return;
            };
            let proto = crate::cover::make_protocol(&img);
            if let Ok(mut s) = slot_arc.lock() {
                if s.key.as_deref() == Some(&raw) {
                    s.proto = Some(proto);
                }
            }
        });
    }

    /// Sync the artist-page preview (right pane) with the left selection:
    /// a top track shows its own details; an album/EP shows its artwork
    /// and tracklist (fetched in the background, cached by release id).
    fn refresh_browse_preview(&mut self) {
        if !self.browse_is_artist {
            return;
        }
        let Some(row) = self.browse_selectable().get(self.browse_sel).copied() else {
            return;
        };
        match row {
            BrowseRow::Top(i) => {
                self.browse_preview_id.clear();
                self.browse_preview_title.clear();
                self.browse_preview_kind.clear();
                self.browse_preview_year = None;
                self.browse_preview_tracks.clear();
                self.browse_preview_loading = false;
                self.browse_preview_sel = 0;
                self.browse_preview_track = self.browse_tracks.get(i).cloned();
                match self
                    .browse_preview_track
                    .as_ref()
                    .and_then(|t| t.thumbnail_url.as_deref())
                {
                    Some(url) => {
                        let url = url.to_string();
                        self.kick_browse_image(&self.browse_cover.clone(), &url);
                    }
                    None => self.clear_browse_image(&self.browse_cover.clone()),
                }
            }
            BrowseRow::Album(i) | BrowseRow::Ep(i) => {
                let rel = if matches!(row, BrowseRow::Album(_)) {
                    self.browse_albums.get(i).cloned()
                } else {
                    self.browse_eps.get(i).cloned()
                };
                let Some(rel) = rel else { return };
                if self.browse_preview_id == rel.id {
                    return;
                }
                self.browse_preview_id = rel.id.clone();
                self.browse_preview_title = rel.title.clone();
                self.browse_preview_kind = rel.kind.clone();
                self.browse_preview_year = rel.year;
                self.browse_preview_track = None;
                self.browse_preview_sel = 0;
                match rel.thumbnail_url.as_deref() {
                    Some(url) => {
                        let url = url.to_string();
                        self.kick_browse_image(&self.browse_cover.clone(), &url);
                    }
                    None => self.clear_browse_image(&self.browse_cover.clone()),
                }
                if let Some(cached) = self.browse_release_cache.get(&rel.id) {
                    self.browse_preview_tracks = cached.clone();
                    self.browse_preview_loading = false;
                } else {
                    self.browse_preview_tracks.clear();
                    self.browse_preview_loading = true;
                    self.browse_seq = self.browse_seq.wrapping_add(1);
                    let seq = self.browse_seq;
                    let provider = self.provider.clone();
                    let tx = self.browse_tx.clone();
                    let id = rel.id.clone();
                    let title = rel.title.clone();
                    tokio::spawn(async move {
                        let result = provider.album_tracks(&id).await;
                        let _ = tx.send(BrowseMsg {
                            seq,
                            kind: BrowseKind::Album,
                            mode: BrowseMode::Preview,
                            label: id,
                            subtitle: title,
                            seed_id: String::new(),
                            releases: Vec::new(),
                            image_url: None,
                            result,
                        });
                    });
                }
            }
        }
    }

    /// Enter inside the Browse screen: play the highlighted track with
    /// the whole opened tracklist as the queue (starting there).
    pub async fn play_browse_selected(&mut self) {
        if let Some(t) = self.browse_tracks.get(self.browse_sel).cloned() {
            self.queue = self.browse_tracks.clone();
            self.queue_pos = Some(self.browse_sel);
            self.queue_sel = self.browse_sel;
            self.play_track(t).await;
        }
    }

    /// `a` inside Browse queues the highlighted track; `A` queues the
    /// whole opened tracklist.
    fn add_browse_to_queue(&mut self, all: bool) {
        if all {
            let n = self.browse_tracks.len();
            if n == 0 {
                return;
            }
            self.queue.extend(self.browse_tracks.iter().cloned());
            self.status = format!("Added {n} tracks to queue ({} total)", self.queue.len());
        } else if let Some(t) = self.browse_tracks.get(self.browse_sel).cloned() {
            self.queue.push(t);
            self.queue_sel = self.queue.len() - 1;
            self.status = format!("Added to queue ({} tracks)", self.queue.len());
        }
    }

    /// Track that `A`/`B` quick-jumps operate on: the highlighted top
    /// track when browsing an artist page, otherwise what is playing.
    fn jump_target_track(&self) -> Option<Track> {
        if self.screen == Screen::Browse && self.browse_is_artist && !self.browse_pane_right {
            if let Some(BrowseRow::Top(i)) = self.browse_selectable().get(self.browse_sel) {
                if let Some(t) = self.browse_tracks.get(*i) {
                    return Some(t.clone());
                }
            }
        }
        self.current.clone()
    }

    /// `A`: open the artist page for a track. Artist browse ids are not
    /// stored on tracks, so the artist is found by name in the
    /// background (search -> pick -> fetch page data in one task).
    fn open_artist_for_track(&mut self, t: &Track) {
        let name = t
            .artists
            .first()
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| t.artist_line());
        self.open_release_by_name(BrowseKind::Artist, &name, &name);
    }

    /// `B`: open the album page for a track, directly when the track
    /// carries an album browse id, else via a background name search.
    fn open_album_for_track(&mut self, t: &Track) {
        if let Some(album_id) = t.album_id.as_deref().filter(|s| !s.is_empty()) {
            let label = t
                .album
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Album".to_string());
            self.status = format!("Loading album: {label} …");
            let subtitle = t.artist_line();
            self.request_browse(BrowseRequest {
                kind: BrowseKind::Album,
                mode: BrowseMode::View,
                id: album_id,
                label: &label,
                subtitle: &subtitle,
                seed_id: "",
                image_url: None,
            });
            return;
        }
        let Some(album) = t.album.clone().filter(|s| !s.trim().is_empty()) else {
            self.status = "Current track has no album info".into();
            return;
        };
        let query = format!("{album} {}", t.artist_line());
        self.open_release_by_name(BrowseKind::Album, &query, &album);
    }

    /// Background name->id resolution for `A`/`B`: search, pick the
    /// title/name match, fetch the page data, deliver it through the
    /// normal browse channel as a View message. `match_name` is the
    /// exact title/name to prefer when picking from search results.
    fn open_release_by_name(&mut self, kind: BrowseKind, query: &str, match_name: &str) {
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        self.status = format!(
            "Loading {}: {} …",
            match kind {
                BrowseKind::Artist => "artist",
                _ => "album",
            },
            match_name
        );
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let query = query.to_string();
        let match_name = match_name.to_string();
        tokio::spawn(async move {
            let fail = |tx: &tokio::sync::mpsc::UnboundedSender<BrowseMsg>| {
                let _ = tx.send(BrowseMsg {
                    seq,
                    kind,
                    mode: BrowseMode::View,
                    label: match_name.clone(),
                    subtitle: String::new(),
                    seed_id: String::new(),
                    releases: Vec::new(),
                    image_url: None,
                    result: Err(anyhow::anyhow!("no match for '{match_name}'")),
                });
            };
            let Ok(found) = provider.search(&query, 30).await else {
                fail(&tx);
                return;
            };
            match kind {
                BrowseKind::Artist => {
                    let artists = found.artists;
                    let picked = artists
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(match_name.trim()))
                        .cloned()
                        .or_else(|| artists.into_iter().next());
                    let Some(a) = picked else {
                        fail(&tx);
                        return;
                    };
                    let result = provider.artist_tracks(&a.id).await;
                    let releases = provider.artist_releases(&a.id).await.unwrap_or_default();
                    let _ = tx.send(BrowseMsg {
                        seq,
                        kind,
                        mode: BrowseMode::View,
                        label: a.name.clone(),
                        subtitle: "Top songs".to_string(),
                        seed_id: String::new(),
                        releases,
                        image_url: a.thumbnail_url.clone(),
                        result,
                    });
                }
                BrowseKind::Album => {
                    let albums = found.albums;
                    let picked = albums
                        .iter()
                        .find(|a| a.title.eq_ignore_ascii_case(match_name.trim()))
                        .cloned()
                        .or_else(|| albums.into_iter().next());
                    let Some(a) = picked else {
                        fail(&tx);
                        return;
                    };
                    let result = provider.album_tracks(&a.id).await;
                    let _ = tx.send(BrowseMsg {
                        seq,
                        kind,
                        mode: BrowseMode::View,
                        label: a.title.clone(),
                        subtitle: a.artists.join(", "),
                        seed_id: String::new(),
                        releases: Vec::new(),
                        image_url: None,
                        result,
                    });
                }
                BrowseKind::Playlist => {}
            }
        });
    }

    /// Enter in the artist page's right pane: play the previewed track
    /// with the previewed release's tracklist as the queue.
    pub async fn play_preview_selected(&mut self) {
        if let Some(t) = self
            .browse_preview_tracks
            .get(self.browse_preview_sel)
            .cloned()
        {
            self.queue = self.browse_preview_tracks.clone();
            self.queue_pos = Some(self.browse_preview_sel);
            self.queue_sel = self.browse_preview_sel;
            self.play_track(t).await;
        }
    }

    /// `a`/`A` in the right pane: queue the previewed track / the whole
    /// previewed release tracklist.
    fn queue_preview(&mut self, all: bool) {
        if all {
            let n = self.browse_preview_tracks.len();
            if n == 0 {
                return;
            }
            self.queue
                .extend(self.browse_preview_tracks.iter().cloned());
            self.status = format!("Added {n} tracks to queue ({} total)", self.queue.len());
        } else if let Some(t) = self
            .browse_preview_tracks
            .get(self.browse_preview_sel)
            .cloned()
        {
            self.queue.push(t);
            self.queue_sel = self.queue.len() - 1;
            self.status = format!("Added to queue ({} tracks)", self.queue.len());
        }
    }

    /// `a` in the artist page's left pane: on a top track, queue it; on
    /// an album/EP row, queue the whole release (background fetch).
    fn queue_selected_release(&mut self) {
        let Some(row) = self.browse_selectable().get(self.browse_sel).copied() else {
            return;
        };
        match row {
            BrowseRow::Top(_) => self.add_browse_to_queue(false),
            BrowseRow::Album(i) | BrowseRow::Ep(i) => {
                let rel = if matches!(row, BrowseRow::Album(_)) {
                    self.browse_albums.get(i).cloned()
                } else {
                    self.browse_eps.get(i).cloned()
                };
                if let Some(rel) = rel {
                    self.status = format!("Loading album: {} …", rel.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Album,
                        mode: BrowseMode::Queue,
                        id: &rel.id,
                        label: &rel.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
        }
    }

    async fn play_selected_liked(&mut self) {
        let track = match self.library_pane {
            LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
            LibraryPane::History => self.history.get(self.history_sel).cloned(),
        };
        if let Some(t) = track {
            if !self.queue.iter().any(|x| x.id == t.id) {
                self.queue.push(t.clone());
            }
            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
            // Keep the Queue cursor on the playing row (like Search play
            // does), so pressing `3` afterwards highlights the right track.
            if let Some(p) = self.queue_pos {
                self.queue_sel = p;
            }
            self.play_track(t).await;
        }
    }

    /// Add the highlighted entry (any tab) to the queue.
    ///
    /// Guarded to Search/Library: from any other screen there is no
    /// visible selection to add, and a stray `a` press (e.g. while in
    /// Settings or on Now Playing) must not silently mutate the queue
    /// with whatever search result happens to be highlighted.
    pub fn add_selected_to_queue(&mut self) {
        if !matches!(self.screen, Screen::Search | Screen::Library) {
            return;
        }
        if self.screen == Screen::Library {
            let track = match self.library_pane {
                LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
                LibraryPane::History => self.history.get(self.history_sel).cloned(),
            };
            if let Some(t) = track {
                self.queue.push(t);
                self.queue_sel = self.queue.len() - 1;
                self.status = format!("Added to queue ({} tracks)", self.queue.len());
            }
            return;
        }
        // Discover: `a` queues the highlighted For-you pick.
        if self.screen == Screen::Search && self.query.trim().is_empty() {
            if self.discover_pane == DiscoverPane::ForYou {
                if let Some(t) = self.home.get(self.home_sel).cloned() {
                    self.queue.push(t);
                    self.queue_sel = self.queue.len() - 1;
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            return;
        }
        match self.search_tab {
            SearchTab::Tracks => {
                if let Some(t) = self.selected_track() {
                    self.queue.push(t);
                    self.queue_sel = self.queue.len() - 1;
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            SearchTab::Albums => {
                if let Some(a) = self.selected_album() {
                    self.status = format!("Loading album: {} …", a.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Album,
                        mode: BrowseMode::Queue,
                        id: &a.id,
                        label: &a.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
            SearchTab::Artists => {
                if let Some(a) = self.selected_artist() {
                    self.status = format!("Loading top songs: {} …", a.name);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Artist,
                        mode: BrowseMode::Queue,
                        id: &a.id,
                        label: &a.name,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
            SearchTab::Playlists => {
                if let Some(p) = self.selected_playlist() {
                    self.status = format!("Loading playlist: {} …", p.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Playlist,
                        mode: BrowseMode::Queue,
                        id: &p.id,
                        label: &p.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
        }
    }

    pub async fn next(&mut self) {
        if self.queue.is_empty() {
            // Build a queue from the current results
            self.queue = self.results.tracks.clone();
            self.queue_pos = None;
        }
        let nxt = match self.queue_pos {
            None => 0,
            Some(i) => i + 1,
        };
        if nxt < self.queue.len() {
            self.queue_pos = Some(nxt);
            self.queue_sel = nxt;
            let t = self.queue[nxt].clone();
            self.play_track(t).await;
            return;
        }
        // Queue exhausted: Settings → Autoplay similar fetches YouTube Music
        // "Up Next" radio tracks for the current/last track, falling back to
        // "For you" picks only if no related tracks are available.
        if self.cfg.player.autoplay_similar {
            // Radio fetch runs in the background now (poll_browse applies
            // the picks, falling back to "For you" when radio is empty).
            // With no seed track there is nothing to fetch: fall straight
            // through to the in-memory home picks via an empty Similar reply.
            match self.current.clone().or_else(|| self.queue.last().cloned()) {
                Some(seed) => {
                    self.request_similar(&seed);
                    return;
                }
                None => {
                    let picks: Vec<Track> = self
                        .home
                        .iter()
                        .filter(|t| !self.queue.iter().any(|q| q.id == t.id))
                        .take(10)
                        .cloned()
                        .collect();
                    if !picks.is_empty() {
                        let n = picks.len();
                        self.queue.extend(picks);
                        self.queue_pos = Some(self.queue.len() - n);
                        self.queue_sel = self.queue.len() - n;
                        let t = self.queue[self.queue.len() - n].clone();
                        self.status = format!("Autoplay: {n} For you picks");
                        self.play_track(t).await;
                        return;
                    }
                }
            }
        }
        self.status = "End of queue".into();
        // Consume the EOF (if any) so the autoplay check cannot spin
        // on this end-of-queue state at every poll.
        self.eof_suppressed = true;
    }

    pub async fn prev(&mut self) {
        if let Some(i) = self.queue_pos {
            if i > 0 {
                self.queue_pos = Some(i - 1);
                self.queue_sel = i - 1;
                let t = self.queue[self.queue_pos.unwrap()].clone();
                self.play_track(t).await;
            }
        }
    }

    async fn on_key(&mut self, k: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        // Ctrl+C arrives as Char('c')+CONTROL in raw mode. Help promises it
        // quits; without this arm it fell through to Char('c') arms (clearing
        // the queue!) or typed "c" into the search box.
        if k.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            self.should_quit = true;
            return;
        }
        // Emacs-style line editing while typing in the search box. These
        // must be handled here, before the generic Ctrl guard below.
        if self.input_mode && k.modifiers.contains(KeyModifiers::CONTROL) {
            match k.code {
                KeyCode::Char('w') => {
                    self.query_delete_word_back();
                    self.request_suggestions();
                }
                KeyCode::Char('u') => {
                    self.query_delete_to_start();
                    self.request_suggestions();
                }
                KeyCode::Char('k') => {
                    self.query_delete_to_end();
                    self.request_suggestions();
                }
                KeyCode::Char('a') => self.query_cursor = 0,
                KeyCode::Char('e') => self.query_cursor = self.query_char_count(),
                KeyCode::Char('b') => self.query_cursor = self.query_cursor.saturating_sub(1),
                KeyCode::Char('f') => {
                    self.query_cursor = (self.query_cursor + 1).min(self.query_char_count())
                }
                KeyCode::Char('h') => {
                    self.query_backspace();
                    self.request_suggestions();
                }
                _ => {}
            }
            return;
        }
        // Other Ctrl+<key> combos are not commands: ignore them instead of
        // letting Char('n')/Char('s')/… arms fire on the bare letter.
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        // Lyrics source chooser popup (modal, drawn over the screen):
        // ↑↓/j/k move, Enter applies, 1-9 quick-picks, Esc/q keeps the
        // current source and closes.
        if self.lyrics_overlay {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => self.lyrics_overlay_move(1),
                KeyCode::Up | KeyCode::Char('k') => self.lyrics_overlay_move(-1),
                KeyCode::PageDown => {
                    let last = self.lyrics_choices.len().saturating_sub(1);
                    self.lyrics_choice_sel = (self.lyrics_choice_sel + 10).min(last);
                }
                KeyCode::PageUp => {
                    self.lyrics_choice_sel = self.lyrics_choice_sel.saturating_sub(10);
                }
                KeyCode::Home | KeyCode::Char('g') => self.lyrics_choice_sel = 0,
                KeyCode::End | KeyCode::Char('G') => {
                    self.lyrics_choice_sel = self.lyrics_choices.len().saturating_sub(1);
                }
                KeyCode::Enter => {
                    let idx = self.lyrics_choice_sel;
                    self.lyrics_choose(idx);
                }
                KeyCode::Esc | KeyCode::Char('q') => self.lyrics_overlay = false,
                KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                    let idx = (c as usize) - ('1' as usize);
                    self.lyrics_choose(idx);
                }
                _ => {}
            }
            return;
        }
        // Search input mode
        if self.input_mode {
            match k.code {
                KeyCode::Esc => {
                    // First Esc closes the autocomplete list, second exits input.
                    if self.suggest_sel.is_some() {
                        self.suggest_sel = None;
                    } else {
                        self.input_mode = false;
                        self.suggestions = Suggestions::default();
                        self.suggest_seq = self.suggest_seq.wrapping_add(1);
                    }
                }
                KeyCode::Enter => {
                    self.input_mode = false;
                    if let Some(i) = self.suggest_sel.take() {
                        let query_count = self.suggestions.queries.len();
                        if i < query_count {
                            self.set_query(self.suggestions.queries[i].clone());
                            self.suggestions = Suggestions::default();
                            self.do_search();
                        } else if let Some(t) = self.suggestions.items.get(i - query_count).cloned()
                        {
                            self.suggestions = Suggestions::default();
                            self.play_track(t).await;
                        } else {
                            self.do_search();
                        }
                    } else {
                        self.do_search();
                    }
                }
                KeyCode::Backspace => {
                    // Alt+Backspace deletes the previous word (shell habit);
                    // plain Backspace deletes one char before the cursor.
                    if k.modifiers.contains(KeyModifiers::ALT) {
                        self.query_delete_word_back();
                    } else {
                        self.query_backspace();
                    }
                    self.request_suggestions();
                }
                KeyCode::Left => {
                    self.query_cursor = self.query_cursor.saturating_sub(1);
                }
                KeyCode::Right => {
                    self.query_cursor = (self.query_cursor + 1).min(self.query_char_count());
                }
                KeyCode::Home => self.query_cursor = 0,
                KeyCode::End => self.query_cursor = self.query_char_count(),
                KeyCode::Delete => {
                    self.query_delete();
                    self.request_suggestions();
                }
                KeyCode::Char(c)
                    if !k.modifiers.contains(KeyModifiers::CONTROL)
                        && !k.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.query_insert_char(c);
                    self.request_suggestions();
                }
                KeyCode::Down | KeyCode::Tab => self.move_suggest(1),
                KeyCode::Up | KeyCode::BackTab => self.move_suggest(-1),
                _ => {}
            }
            return;
        }
        // Browse screen (opened album/artist/playlist tracklist):
        // navigate and play from here; Esc/Tab returns to the search
        // results with their selection intact. Everything else (),
        // numbers, q, Space, l) falls through to the global handlers.
        if self.screen == Screen::Browse {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_sel(1);
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_sel(-1);
                    return;
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    self.jump_edge(false);
                    return;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    self.jump_edge(true);
                    return;
                }
                KeyCode::Enter => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.play_preview_selected().await;
                    } else if self.browse_is_artist {
                        match self.browse_selectable().get(self.browse_sel) {
                            Some(BrowseRow::Top(_)) => self.play_browse_selected().await,
                            // On an album/EP row, Enter steps into the
                            // preview pane to pick a track.
                            Some(BrowseRow::Album(_)) | Some(BrowseRow::Ep(_)) => {
                                self.browse_pane_right = true;
                                self.status = format!(
                                    "Preview {} — Enter play · Tab back",
                                    self.browse_preview_title
                                );
                            }
                            None => {}
                        }
                    } else {
                        self.play_browse_selected().await;
                    }
                    return;
                }
                KeyCode::Char('a') => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.queue_preview(false);
                    } else if self.browse_is_artist {
                        self.queue_selected_release();
                    } else {
                        self.add_browse_to_queue(false);
                    }
                    return;
                }
                KeyCode::Char('A') => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.queue_preview(true);
                    } else if self.browse_is_artist {
                        match self.browse_selectable().get(self.browse_sel) {
                            Some(BrowseRow::Top(_)) => self.add_browse_to_queue(true),
                            _ => self.queue_selected_release(),
                        }
                    } else {
                        self.add_browse_to_queue(true);
                    }
                    return;
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    // Artist page: Tab switches pane focus (left list <->
                    // right preview). Everywhere else it leaves Browse.
                    let can_preview = self.browse_is_artist
                        && (!self.browse_preview_tracks.is_empty()
                            || self.browse_preview_loading
                            || self.browse_preview_track.is_some());
                    if can_preview {
                        self.browse_pane_right = !self.browse_pane_right;
                        self.status = if self.browse_pane_right {
                            "Preview pane — Enter play · Tab back".into()
                        } else {
                            "Left list · Tab preview".into()
                        };
                    } else {
                        self.screen = Screen::Search;
                    }
                    return;
                }
                KeyCode::Esc | KeyCode::Backspace => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.browse_pane_right = false;
                        self.status = "Left list · Tab preview".into();
                    } else {
                        self.screen = Screen::Search;
                    }
                    return;
                }
                _ => {}
            }
        }
        // Settings screen: navigate, toggle, adjust — then fall through for
        // global keys (q, numbers, /, ?).
        if self.screen == Screen::Settings {
            match k.code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.settings_focus = match self.settings_focus {
                        SettingsFocus::Options => SettingsFocus::Modules,
                        SettingsFocus::Modules => SettingsFocus::Options,
                    };
                    self.status = match self.settings_focus {
                        SettingsFocus::Options => {
                            "Settings: options — ↑↓ move, Enter toggle".into()
                        }
                        SettingsFocus::Modules => {
                            "Settings: modules — ↑↓ select, Enter enable/disable".into()
                        }
                    };
                    return;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_sel(1);
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_sel(-1);
                    return;
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.toggle_selected_module();
                    } else {
                        self.activate_setting();
                    }
                    return;
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') | KeyCode::Char('=') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.set_selected_module(true);
                    } else {
                        self.adjust_setting(1);
                    }
                    return;
                }
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.set_selected_module(false);
                    } else {
                        self.adjust_setting(-1);
                    }
                    return;
                }
                KeyCode::Esc => {
                    self.screen = Screen::Search;
                    return;
                }
                _ => {}
            }
        }
        match k.code {
            KeyCode::Backspace if self.screen == Screen::Search => {
                // Outside input mode this clears the old query and starts
                // typing immediately, so one key replaces a search.
                self.set_query(String::new());
                self.results = SearchResults::default();
                self.suggestions = Suggestions::default();
                self.suggest_seq = self.suggest_seq.wrapping_add(1);
                self.input_mode = true;
                self.status = "Type to search — Enter searches, Esc cancels".into();
                self.kick_preview();
            }
            KeyCode::Char('q') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('/') => {
                // Always jump to Search first — typing into another screen
                // left the input invisible and the results unseen.
                self.screen = Screen::Search;
                self.input_mode = true;
                self.request_suggestions();
            }
            KeyCode::Char('?') | KeyCode::Char('6') => {
                self.screen = Screen::Help;
                self.help_scroll = 0;
            }
            KeyCode::Char('1') => self.screen = Screen::NowPlaying,
            KeyCode::Char('2') => self.screen = Screen::Search,
            KeyCode::Char('3') => self.screen = Screen::Queue,
            KeyCode::Char('4') => self.screen = Screen::Library,
            KeyCode::Char('5') | KeyCode::Char(',') => self.screen = Screen::Settings,
            KeyCode::Esc if self.screen == Screen::Help => self.screen = Screen::Search,
            KeyCode::Tab => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_pane = match self.discover_pane {
                        DiscoverPane::ForYou => DiscoverPane::Recent,
                        DiscoverPane::Recent => DiscoverPane::ForYou,
                    };
                    self.status = match self.discover_pane {
                        DiscoverPane::ForYou => "Discover: For you — Enter plays, a queues".into(),
                        DiscoverPane::Recent => "Discover: recent searches — Enter searches".into(),
                    };
                } else if self.screen == Screen::Library {
                    self.library_pane = match self.library_pane {
                        LibraryPane::Favorites => LibraryPane::History,
                        LibraryPane::History => LibraryPane::Favorites,
                    };
                } else if self.screen == Screen::Search {
                    // Only Search has tabs: on other screens Tab must not
                    // silently cycle the hidden Search tab selection.
                    self.search_tab = match self.search_tab {
                        SearchTab::Tracks => SearchTab::Albums,
                        SearchTab::Albums => SearchTab::Artists,
                        SearchTab::Artists => SearchTab::Playlists,
                        SearchTab::Playlists => SearchTab::Tracks,
                    };
                }
            }
            KeyCode::BackTab => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_pane = match self.discover_pane {
                        DiscoverPane::ForYou => DiscoverPane::Recent,
                        DiscoverPane::Recent => DiscoverPane::ForYou,
                    };
                } else if self.screen == Screen::Library {
                    self.library_pane = match self.library_pane {
                        LibraryPane::Favorites => LibraryPane::History,
                        LibraryPane::History => LibraryPane::Favorites,
                    };
                } else if self.screen == Screen::Search {
                    self.search_tab = match self.search_tab {
                        SearchTab::Tracks => SearchTab::Playlists,
                        SearchTab::Albums => SearchTab::Tracks,
                        SearchTab::Artists => SearchTab::Albums,
                        SearchTab::Playlists => SearchTab::Artists,
                    };
                }
            }
            KeyCode::Enter => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_activate().await;
                } else if matches!(
                    self.screen,
                    Screen::Search | Screen::Queue | Screen::Library
                ) {
                    self.play_selected().await;
                }
            }
            KeyCode::Char(' ') => {
                // Resume a restored session when nothing is loaded yet.
                if self.current.is_some() && self.player.current_url.is_none() {
                    if let Some(t) = self.current.clone() {
                        let pos = self.resume_from;
                        self.play_track(t).await;
                        self.resume_from = pos;
                    }
                } else {
                    let _ = self.player.toggle().await;
                }
                self.save_session();
                self.send_presence();
            }
            KeyCode::Char('n') => self.next().await,
            KeyCode::Char('p') | KeyCode::Char('N') => self.prev().await,
            KeyCode::Char('s') => {
                let _ = self.player.stop().await;
                self.current = None;
                self.resume_from = None;
                self.clear_now_playing();
                self.status = "Stopped".into();
                self.spectrum = None;
                self.current_tracking = None;
                self.history_registered = true;
                self.history_listen_secs = 0.0;
                self.last_listen_pos = 0.0;
                self.play_seq = self.play_seq.wrapping_add(1);
                self.save_session();
                self.send_presence();
            }
            KeyCode::Char('r') if self.screen == Screen::Library => {
                self.request_account_history();
            }
            KeyCode::Char('l') => {
                // On Library, `l` acts on the highlighted row (the hint
                // says so); elsewhere it toggles the playing track.
                if self.screen == Screen::Library {
                    match self.library_selected_track() {
                        Some(t) => self.toggle_like_track(t),
                        None => self.status = "Nothing highlighted to like".into(),
                    }
                } else {
                    self.toggle_like_current();
                }
            }
            KeyCode::Char('L') => {
                // Reopen the lyrics source chooser for the current track.
                if self.lyrics_choices.len() > 1 {
                    self.lyrics_overlay = true;
                    self.status =
                        "Multiple lyrics sources — ↑↓ choose · Enter select · Esc keep".into();
                } else {
                    self.status = "Only one lyrics source for this track".into();
                }
            }
            KeyCode::Char('x') | KeyCode::Delete if self.screen == Screen::Queue => {
                self.remove_queue_selected().await;
            }
            KeyCode::Char('c') if self.screen == Screen::Queue => {
                self.queue.clear();
                self.queue_pos = None;
                self.queue_sel = 0;
                self.status = "Queue cleared".into();
                self.save_session();
            }
            KeyCode::Char('m') => {
                if self.cfg.player.volume > 0 {
                    self.mute_prev_volume = Some(self.cfg.player.volume);
                    self.cfg.player.volume = 0;
                    let _ = self.player.set_volume(0).await;
                    self.status = "Muted (press m to unmute)".into();
                } else {
                    let prev = self.mute_prev_volume.take().unwrap_or(80).max(10);
                    self.cfg.player.volume = prev;
                    let _ = self.player.set_volume(prev).await;
                    self.status = format!("Unmuted ({prev}%)");
                }
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                let step = self.cfg.player.volume_step.max(1);
                let v = self.cfg.player.volume.saturating_add(step).min(130);
                self.mute_prev_volume = None;
                self.cfg.player.volume = v;
                let _ = self.player.set_volume(v).await;
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Char('-') => {
                let step = self.cfg.player.volume_step.max(1);
                let v = self.cfg.player.volume.saturating_sub(step);
                self.mute_prev_volume = None;
                self.cfg.player.volume = v;
                let _ = self.player.set_volume(v).await;
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Right | KeyCode::Char('f') => {
                let step = self.cfg.player.seek_step_secs.max(1) as f64;
                let _ = self.player.seek(step).await;
                self.send_presence();
            }
            KeyCode::Left | KeyCode::Char('b') => {
                let step = self.cfg.player.seek_step_secs.max(1) as f64;
                let _ = self.player.seek(-step).await;
                self.send_presence();
            }
            KeyCode::Down | KeyCode::Char('j') if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_add(1).min(24);
            }
            KeyCode::Up | KeyCode::Char('k') if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            KeyCode::PageDown if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_add(10).min(24);
            }
            KeyCode::PageUp if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_sub(10);
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1),
            KeyCode::PageDown => self.move_sel(10),
            KeyCode::PageUp => self.move_sel(-10),
            KeyCode::Home | KeyCode::Char('g') if self.screen == Screen::Help => {
                self.help_scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') if self.screen == Screen::Help => {
                self.help_scroll = 24;
            }
            KeyCode::Home | KeyCode::Char('g') => self.jump_edge(false),
            KeyCode::End | KeyCode::Char('G') => self.jump_edge(true),
            KeyCode::Char('a') => {
                // Add the highlighted entry (any tab) to the queue.
                // add_selected_to_queue itself guards the screen, so a
                // stray press elsewhere cannot mutate the queue.
                self.add_selected_to_queue();
            }
            KeyCode::Char('A') => {
                // Quick jump: artist page of the current track.
                match self.jump_target_track() {
                    Some(t) => self.open_artist_for_track(&t),
                    None => self.status = "Nothing playing — A opens its artist page".into(),
                }
            }
            KeyCode::Char('B') => {
                // Quick jump: album page of the current track.
                match self.jump_target_track() {
                    Some(t) => self.open_album_for_track(&t),
                    None => self.status = "Nothing playing — B opens its album".into(),
                }
            }
            _ => {}
        }
        // Keep the details pane in sync with the highlight.
        if self.screen == Screen::Search {
            self.kick_preview();
        }
    }

    fn jump_edge(&mut self, to_end: bool) {
        let edge = |len: usize| if to_end { len.saturating_sub(1) } else { 0 };
        match self.screen {
            Screen::Browse => {
                if self.browse_is_artist && self.browse_pane_right {
                    self.browse_preview_sel = edge(self.browse_preview_tracks.len());
                } else if self.browse_is_artist {
                    self.browse_sel = edge(self.browse_selectable().len());
                    self.refresh_browse_preview();
                } else {
                    self.browse_sel = edge(self.browse_tracks.len());
                }
            }
            Screen::Queue => self.queue_sel = edge(self.queue.len()),
            Screen::Settings => {
                if self.settings_focus == SettingsFocus::Modules {
                    self.module_sel = edge(self.modules.modules.len());
                } else {
                    self.settings_sel = edge(SETTINGS_ROWS);
                }
            }
            Screen::Library => match self.library_pane {
                LibraryPane::Favorites => self.liked_sel = edge(self.liked.len()),
                LibraryPane::History => self.history_sel = edge(self.history.len()),
            },
            Screen::Search if self.query.trim().is_empty() => match self.discover_pane {
                DiscoverPane::ForYou => self.home_sel = edge(self.home.len()),
                DiscoverPane::Recent => self.discover_sel = edge(self.discover_recent().len()),
            },
            Screen::Search => match self.search_tab {
                SearchTab::Tracks => self.sel_track = edge(self.results.tracks.len()),
                SearchTab::Albums => self.sel_album = edge(self.results.albums.len()),
                SearchTab::Artists => self.sel_artist = edge(self.results.artists.len()),
                SearchTab::Playlists => self.sel_playlist = edge(self.results.playlists.len()),
            },
            _ => {}
        }
    }

    fn move_sel(&mut self, d: i32) {
        if self.screen == Screen::Browse {
            if self.browse_is_artist && self.browse_pane_right {
                let n = self.browse_preview_tracks.len();
                if n == 0 {
                    self.browse_preview_sel = 0;
                } else {
                    self.browse_preview_sel =
                        ((self.browse_preview_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
            } else if self.browse_is_artist {
                let n = self.browse_selectable().len();
                if n == 0 {
                    self.browse_sel = 0;
                } else {
                    self.browse_sel = ((self.browse_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    self.refresh_browse_preview();
                }
            } else {
                let n = self.browse_tracks.len();
                if n == 0 {
                    self.browse_sel = 0;
                } else {
                    self.browse_sel = ((self.browse_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
            }
            return;
        }
        if self.screen == Screen::Queue {
            let n = self.queue.len();
            if n == 0 {
                self.queue_sel = 0;
            } else {
                self.queue_sel = ((self.queue_sel as i32 + d).rem_euclid(n as i32)) as usize;
            }
            return;
        }
        if self.screen == Screen::Settings {
            if self.settings_focus == SettingsFocus::Modules {
                let n = self.modules.modules.len();
                if n == 0 {
                    self.module_sel = 0;
                } else {
                    self.module_sel = ((self.module_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
                return;
            }
            let n = SETTINGS_ROWS;
            self.settings_sel = ((self.settings_sel as i32 + d).rem_euclid(n as i32)) as usize;
            return;
        }
        if self.screen == Screen::Library {
            match self.library_pane {
                LibraryPane::Favorites => {
                    let n = self.liked.len();
                    self.liked_sel = if n == 0 {
                        0
                    } else {
                        ((self.liked_sel as i32 + d).rem_euclid(n as i32)) as usize
                    };
                }
                LibraryPane::History => {
                    let n = self.history.len();
                    self.history_sel = if n == 0 {
                        0
                    } else {
                        ((self.history_sel as i32 + d).rem_euclid(n as i32)) as usize
                    };
                }
            }
            return;
        }
        // Empty search box → Discover (Tab switches Recent / For you).
        if self.screen == Screen::Search && self.query.trim().is_empty() {
            match self.discover_pane {
                DiscoverPane::ForYou => {
                    let n = self.home.len();
                    if n > 0 {
                        self.home_sel = ((self.home_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    }
                }
                DiscoverPane::Recent => {
                    let n = self.discover_recent().len();
                    if n > 0 {
                        self.discover_sel =
                            ((self.discover_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    }
                }
            }
            return;
        }
        match self.search_tab {
            SearchTab::Tracks => {
                let n = self.results.tracks.len();
                if n == 0 {
                    return;
                }
                self.sel_track = ((self.sel_track as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Albums => {
                let n = self.results.albums.len().max(1);
                self.sel_album = ((self.sel_album as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Artists => {
                let n = self.results.artists.len().max(1);
                self.sel_artist = ((self.sel_artist as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Playlists => {
                let n = self.results.playlists.len().max(1);
                self.sel_playlist = ((self.sel_playlist as i32 + d).rem_euclid(n as i32)) as usize;
            }
        }
        self.maybe_load_more();
    }

    /// Selected row of the active search tab.
    fn selected_index(&self) -> usize {
        match self.search_tab {
            SearchTab::Tracks => self.sel_track,
            SearchTab::Albums => self.sel_album,
            SearchTab::Artists => self.sel_artist,
            SearchTab::Playlists => self.sel_playlist,
        }
    }

    fn selected_len(&self) -> usize {
        match self.search_tab {
            SearchTab::Tracks => self.results.tracks.len(),
            SearchTab::Albums => self.results.albums.len(),
            SearchTab::Artists => self.results.artists.len(),
            SearchTab::Playlists => self.results.playlists.len(),
        }
    }

    /// When the cursor approaches the end, fetch the next page in the
    /// background (infinite scroll). One request per tab at a time.
    fn maybe_load_more(&mut self) {
        if self.screen != Screen::Search || self.query.trim().is_empty() {
            return;
        }
        let len = self.selected_len();
        if len == 0 || self.selected_index() + 3 < len {
            return;
        }
        let kind = match self.search_tab {
            SearchTab::Tracks => SearchKind::Tracks,
            SearchTab::Albums => SearchKind::Albums,
            SearchTab::Artists => SearchKind::Artists,
            SearchTab::Playlists => SearchKind::Playlists,
        };
        let idx = kind_index(kind);
        if self.more_inflight[idx] {
            return;
        }
        let Some(token) = self.results.continuations.get(kind).map(str::to_string) else {
            return;
        };
        // Consume the token now: if this request fails, retry only after the
        // user moves again.
        self.results.continuations.set(kind, None);
        self.more_inflight[idx] = true;
        let gen = self.search_gen;
        let provider = self.provider.clone();
        let tx = self.more_tx.clone();
        tokio::spawn(async move {
            let result = provider.search_more(kind, &token).await;
            let _ = tx.send(MoreMsg {
                gen,
                kind,
                token,
                result,
            });
        });
    }

    fn poll_more(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.more_rx.try_recv() {
            let idx = kind_index(msg.kind);
            self.more_inflight[idx] = false;
            if msg.gen != self.search_gen {
                continue;
            }
            changed = true;
            match msg.result {
                Ok(mut more) => {
                    let next = more.continuations.get(msg.kind).map(str::to_string);
                    let added = match msg.kind {
                        SearchKind::Tracks => append_tracks(
                            &mut self.results.tracks,
                            std::mem::take(&mut more.tracks),
                        ),
                        SearchKind::Albums => append_albums(
                            &mut self.results.albums,
                            std::mem::take(&mut more.albums),
                        ),
                        SearchKind::Artists => append_artists(
                            &mut self.results.artists,
                            std::mem::take(&mut more.artists),
                        ),
                        SearchKind::Playlists => append_playlists(
                            &mut self.results.playlists,
                            std::mem::take(&mut more.playlists),
                        ),
                    };
                    // No new items or no token → this tab is exhausted.
                    self.results
                        .continuations
                        .set(msg.kind, if added > 0 { next } else { None });
                    if added > 0 {
                        self.status = format!(
                            "Loaded {added} more {} ({} total)",
                            match msg.kind {
                                SearchKind::Tracks => "songs",
                                SearchKind::Albums => "albums",
                                SearchKind::Artists => "artists",
                                SearchKind::Playlists => "playlists",
                            },
                            self.len_of(msg.kind)
                        );
                    }
                }
                Err(e) => {
                    // Keep the token so moving again retries this page.
                    self.results.continuations.set(msg.kind, Some(msg.token));
                    tracing::debug!("load more failed: {e:#}");
                }
            }
        }
        changed
    }

    /// Fetch album/playlist/artist tracks (or radio tracks for Similar)
    /// in the background. These used to await the provider inline and
    /// froze the TUI for the whole browse round-trip.
    fn request_browse(&mut self, req: BrowseRequest<'_>) {
        let BrowseRequest {
            kind,
            mode,
            id,
            label,
            subtitle,
            seed_id,
            image_url,
        } = req;
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let id = id.to_string();
        let label = label.to_string();
        let subtitle = subtitle.to_string();
        let seed_id = seed_id.to_string();
        tokio::spawn(async move {
            // BrowseMode::Similar/Preview never come through here (see
            // request_similar / refresh_browse_preview); View/Queue
            // both browse by id. An artist View also fetches the
            // Albums/EPs shelves for the left pane.
            let result = match kind {
                BrowseKind::Album => provider.album_tracks(&id).await,
                BrowseKind::Playlist => provider.playlist_tracks(&id).await,
                BrowseKind::Artist => provider.artist_tracks(&id).await,
            };
            let releases = if kind == BrowseKind::Artist && mode == BrowseMode::View {
                provider.artist_releases(&id).await.unwrap_or_default()
            } else {
                Vec::new()
            };
            let _ = tx.send(BrowseMsg {
                seq,
                kind,
                mode,
                label,
                subtitle,
                seed_id,
                releases,
                image_url,
                result,
            });
        });
    }

    /// "Autoplay similar": fetch Up Next radio tracks for the seed track
    /// in the background (previously an inline await inside `next()`).
    fn request_similar(&mut self, seed: &Track) {
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let seed = seed.clone();
        self.status = format!("Finding tracks similar to {} …", seed.title);
        tokio::spawn(async move {
            let result = provider.related_tracks(&seed).await;
            let _ = tx.send(BrowseMsg {
                seq,
                kind: BrowseKind::Album,
                mode: BrowseMode::Similar,
                label: seed.title.clone(),
                subtitle: String::new(),
                seed_id: seed.id.clone(),
                releases: Vec::new(),
                image_url: None,
                result,
            });
        });
    }

    /// Apply a finished background browse. Returns whether anything
    /// visible changed (for the redraw decision).
    async fn poll_browse(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.browse_rx.try_recv() {
            if msg.seq != self.browse_seq {
                continue;
            }
            changed = true;
            match msg.mode {
                BrowseMode::View => match msg.result {
                    Ok(tracks) if !tracks.is_empty() => {
                        // Open the tracklist screen; playback waits for an
                        // explicit Enter inside it (play_selected_* used
                        // to blast the first track immediately).
                        let n = tracks.len();
                        self.browse_kind_label = match msg.kind {
                            BrowseKind::Album => "Album".to_string(),
                            BrowseKind::Playlist => "Playlist".to_string(),
                            BrowseKind::Artist => "Artist".to_string(),
                        };
                        self.browse_title = msg.label.clone();
                        self.browse_subtitle = msg.subtitle.clone();
                        self.browse_sel = 0;
                        self.browse_pane_right = false;
                        self.browse_preview_id.clear();
                        self.browse_preview_title.clear();
                        self.browse_preview_kind.clear();
                        self.browse_preview_year = None;
                        self.browse_preview_tracks.clear();
                        self.browse_preview_sel = 0;
                        self.browse_preview_loading = false;
                        self.browse_preview_track = None;
                        if msg.kind == BrowseKind::Artist {
                            // Artist page: Top 5 (left list head) plus the
                            // Albums/EPs shelves; Singles join Albums.
                            self.browse_is_artist = true;
                            self.browse_albums = msg
                                .releases
                                .iter()
                                .filter(|r| r.kind != "EP")
                                .cloned()
                                .collect();
                            self.browse_eps = msg
                                .releases
                                .iter()
                                .filter(|r| r.kind == "EP")
                                .cloned()
                                .collect();
                            self.browse_tracks = tracks.into_iter().take(5).collect();
                            match msg.image_url.as_deref() {
                                Some(url) => {
                                    self.kick_browse_image(&self.browse_logo.clone(), url);
                                }
                                None => self.clear_browse_image(&self.browse_logo.clone()),
                            }
                            self.refresh_browse_preview();
                            self.status = format!(
                                "Artist {} — {} top tracks · {} albums · {} EPs · Enter play · Tab preview",
                                msg.label,
                                self.browse_tracks.len(),
                                self.browse_albums.len(),
                                self.browse_eps.len()
                            );
                        } else {
                            self.browse_is_artist = false;
                            self.browse_albums.clear();
                            self.browse_eps.clear();
                            self.browse_tracks = tracks;
                            self.status = format!(
                                "{} {} — {n} tracks · Enter play · a queue · Esc back",
                                self.browse_kind_label, msg.label
                            );
                        }
                        self.screen = Screen::Browse;
                    }
                    Ok(_) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => {
                                format!("Album {} has no playable tracks", msg.label)
                            }
                            BrowseKind::Playlist => {
                                format!("Playlist {} has no playable tracks", msg.label)
                            }
                            BrowseKind::Artist => {
                                format!("No playable songs found for {}", msg.label)
                            }
                        };
                    }
                    Err(e) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => format!("Cannot open album: {e:#}"),
                            BrowseKind::Playlist => format!("Cannot open playlist: {e:#}"),
                            BrowseKind::Artist => format!("Cannot open artist: {e:#}"),
                        };
                    }
                },
                BrowseMode::Preview => match msg.result {
                    Ok(tracks) => {
                        // Cache by release id even if the selection has
                        // already moved on (re-selecting then is instant).
                        self.browse_release_cache
                            .insert(msg.label.clone(), tracks.clone());
                        if msg.label == self.browse_preview_id {
                            self.browse_preview_tracks = tracks;
                            self.browse_preview_loading = false;
                            if self.browse_preview_sel >= self.browse_preview_tracks.len() {
                                self.browse_preview_sel = 0;
                            }
                        }
                    }
                    Err(e) => {
                        if msg.label == self.browse_preview_id {
                            self.browse_preview_loading = false;
                            self.status = format!("Cannot load {}: {e:#}", msg.subtitle);
                        }
                    }
                },
                BrowseMode::Queue => match msg.result {
                    Ok(ts) => {
                        let n = ts.len();
                        self.queue.extend(ts);
                        self.status = match msg.kind {
                            BrowseKind::Album => format!(
                                "Added album {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                            BrowseKind::Playlist => format!(
                                "Added playlist {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                            BrowseKind::Artist => format!(
                                "Added top songs of {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                        };
                    }
                    Err(e) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => format!("Cannot open album: {e:#}"),
                            BrowseKind::Playlist => format!("Cannot open playlist: {e:#}"),
                            BrowseKind::Artist => format!("Cannot open artist: {e:#}"),
                        };
                    }
                },
                BrowseMode::Similar => {
                    let seed_id = msg.seed_id.clone();
                    let mut picks: Vec<Track> = msg
                        .result
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|t| t.id != seed_id && !self.queue.iter().any(|q| q.id == t.id))
                        .take(15)
                        .collect();
                    let from_radio = !picks.is_empty();
                    if picks.is_empty() {
                        picks = self
                            .home
                            .iter()
                            .filter(|t| !self.queue.iter().any(|q| q.id == t.id))
                            .take(10)
                            .cloned()
                            .collect();
                    }
                    if picks.is_empty() {
                        self.status = "End of queue".into();
                        // Nothing is resolving any more. Release the
                        // guard, but keep this EOF suppressed so the
                        // autoplay check cannot re-fire on it forever.
                        self.autoplay_guard = false;
                        self.eof_suppressed = true;
                    } else {
                        let n = picks.len();
                        self.queue.extend(picks);
                        let first = self.queue.len() - n;
                        self.queue_pos = Some(first);
                        self.queue_sel = first;
                        self.status = if from_radio {
                            format!("Autoplay: {n} similar tracks (via {})", msg.label)
                        } else {
                            format!("Autoplay: {n} For you picks")
                        };
                        let t = self.queue[first].clone();
                        self.play_track(t).await;
                    }
                }
            }
        }
        changed
    }

    fn len_of(&self, kind: SearchKind) -> usize {
        match kind {
            SearchKind::Tracks => self.results.tracks.len(),
            SearchKind::Albums => self.results.albums.len(),
            SearchKind::Artists => self.results.artists.len(),
            SearchKind::Playlists => self.results.playlists.len(),
        }
    }

    /// Enter/Space on the Settings → Modules pane: enable/disable one module.
    fn toggle_selected_module(&mut self) {
        let Some((_, _, enabled)) = self.selected_module_info() else {
            self.status = "No modules installed".into();
            return;
        };
        self.set_selected_module(!enabled);
    }

    fn set_selected_module(&mut self, enabled: bool) {
        let Some((id, name, current)) = self.selected_module_info() else {
            self.status = "No modules installed".into();
            return;
        };
        if current == enabled {
            self.status = format!(
                "Module {name}: already {}",
                if enabled { "enabled" } else { "disabled" }
            );
            return;
        }
        match self.modules.set_enabled(&id, enabled) {
            Ok(()) => {
                self.status = format!(
                    "Module {name}: {} — applies to the next playback",
                    if enabled { "ENABLED" } else { "DISABLED" }
                );
            }
            Err(e) => {
                self.status = format!("Module {name}: cannot update state — {e:#}");
            }
        }
    }

    fn selected_module_info(&self) -> Option<(String, String, bool)> {
        let n = self.modules.modules.len();
        if n == 0 {
            return None;
        }
        let m = &self.modules.modules[self.module_sel.min(n - 1)];
        Some((m.id().to_string(), m.name(), self.modules.is_enabled(m)))
    }

    /// Enter/Space on the Settings screen: toggle bools, bump steppers.
    fn activate_setting(&mut self) {
        match self.settings_sel {
            0 => {
                self.cfg.player.autoplay_next = !self.cfg.player.autoplay_next;
                self.status = format!(
                    "Autoplay next: {}",
                    if self.cfg.player.autoplay_next {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            1 => {
                self.cfg.player.autoplay_similar = !self.cfg.player.autoplay_similar;
                self.status = format!(
                    "Autoplay similar when the queue ends: {}",
                    if self.cfg.player.autoplay_similar {
                        "ON (YouTube Music Radio)"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            2 => {
                self.use_modules = !self.use_modules;
                self.status = if self.use_modules {
                    "Modules: ENABLED".into()
                } else {
                    "Modules: DISABLED (YouTube Music only)".into()
                };
                self.save_session();
            }
            3 => {
                self.cfg.ytmusic.save_history = !self.cfg.ytmusic.save_history;
                let logged_in = !self.cfg.ytmusic.cookie.trim().is_empty()
                    || !self.cfg.ytmusic.auth_token.trim().is_empty();
                self.status = if self.cfg.ytmusic.save_history && !logged_in {
                    "History saving: ON — sign in with `tuitone login` to sync".into()
                } else {
                    format!(
                        "History saving: {}",
                        if self.cfg.ytmusic.save_history {
                            "ON"
                        } else {
                            "OFF"
                        }
                    )
                };
                self.config_dirty = true;
            }
            4 => self.adjust_setting(1),
            5 => self.adjust_setting(1),
            6 => self.adjust_setting(1),
            7 => {
                self.cfg.spectrum.enabled = !self.cfg.spectrum.enabled;
                if !self.cfg.spectrum.enabled {
                    self.spectrum = None;
                }
                self.status = format!(
                    "Spectrum: {} (applies to the next track)",
                    if self.cfg.spectrum.enabled {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            8 => {
                self.cfg.ui.show_lyrics_pane = !self.cfg.ui.show_lyrics_pane;
                self.status = format!(
                    "Lyrics pane: {}",
                    if self.cfg.ui.show_lyrics_pane {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            9 => {
                self.cfg.mpris.enabled = !self.cfg.mpris.enabled;
                if self.cfg.mpris.enabled {
                    if !cfg!(target_os = "linux") {
                        self.status =
                            "MPRIS: ON (Linux/D-Bus only — inactive on this platform)".into();
                    } else if self.no_player {
                        self.status = "MPRIS: ON (inactive in --no-player demo mode)".into();
                    } else {
                        if self.mpris.is_none() {
                            self.mpris = Some(crate::mpris::start(self.mpris_cmd_tx.clone()));
                        }
                        self.status = "MPRIS: ON (org.mpris.MediaPlayer2.tuitone)".into();
                    }
                } else {
                    // Dropping the service closes its channel, which ends
                    // the D-Bus task and releases the bus name.
                    self.mpris = None;
                    self.status = "MPRIS: OFF".into();
                }
                self.config_dirty = true;
            }
            10 => {
                self.cfg.ui.show_canvas = !self.cfg.ui.show_canvas;
                if !self.cfg.ui.show_canvas {
                    self.clear_canvas();
                } else if let Some(track) = self.current.clone() {
                    let spec = self.current_storyboard_spec.clone();
                    self.kick_canvas(&track, spec.as_deref());
                }
                self.status = format!(
                    "Canvas animation: {}",
                    if self.cfg.ui.show_canvas { "ON" } else { "OFF" }
                );
                self.config_dirty = true;
            }
            _ => {}
        }
    }

    /// ←/→ on the Settings screen: change numeric steps.
    fn adjust_setting(&mut self, delta: i32) {
        match self.settings_sel {
            4 => {
                let v = self.cfg.ytmusic.history_threshold_secs as i64 + delta as i64 * 5;
                self.cfg.ytmusic.history_threshold_secs = v.clamp(1, 60) as u64;
                self.status = format!(
                    "History threshold: {} s",
                    self.cfg.ytmusic.history_threshold_secs
                );
                self.config_dirty = true;
            }
            5 => {
                let v = self.cfg.player.seek_step_secs as i64 + delta as i64 * 5;
                self.cfg.player.seek_step_secs = v.clamp(1, 60) as u64;
                self.status = format!("Seek step: {} s", self.cfg.player.seek_step_secs);
                self.config_dirty = true;
            }
            6 => {
                let v = self.cfg.player.volume_step as i64 + delta as i64 * 5;
                self.cfg.player.volume_step = v.clamp(1, 30) as u8;
                self.status = format!("Volume step: {}", self.cfg.player.volume_step);
                self.config_dirty = true;
            }
            _ => {}
        }
    }

    /// Playback position with a short local extrapolation since the last mpv
    /// poll (capped so a stalled backend cannot run away). Used by the
    /// progress bar and the spectrum — both update at the redraw rate.
    pub fn playback_position(&self) -> f64 {
        if self.player.state == PlayState::Playing {
            let extra = self
                .last_player_poll
                .elapsed()
                .as_secs_f64()
                .clamp(0.0, 0.3);
            let est = self.player.position_secs + extra;
            match self.player.duration_secs {
                Some(d) if d > 0.0 => est.min(d),
                _ => est,
            }
        } else {
            self.player.position_secs
        }
    }

    pub fn progress(&self) -> (f64, Option<f64>) {
        (self.playback_position(), self.player.duration_secs)
    }

    /// Whether the visualizer is fed by decoded audio right now. The UI uses
    /// this one source of truth for both the card label and which bars to
    /// draw, so "live FFT" can never be shown over fake bars (or vice versa).
    pub fn spectrum_is_live(&self) -> bool {
        // AGENTS.md rule 3: paused/stopped must render flat silence, not
        // frozen bars labelled "live FFT". The decoded bands stay cached
        // across a pause, so the play state has to gate them here — this
        // predicate drives both the label and which bars are drawn.
        self.player.state == PlayState::Playing
            && self
                .spectrum
                .as_ref()
                .map(|s| s.spectrum_at(self.playback_position()).is_some())
                .unwrap_or(false)
    }

    /// Real spectral bands at the current position, if decoded yet.
    pub fn live_spectrum(&self) -> Option<crate::spectrum::BandLevels> {
        if self.player.state != PlayState::Playing {
            return None;
        }
        self.spectrum
            .as_ref()
            .and_then(|s| s.spectrum_at(self.playback_position()))
    }

    #[allow(dead_code)]
    pub fn is_demo(&self) -> bool {
        self.no_player
    }
}

fn kind_index(kind: SearchKind) -> usize {
    match kind {
        SearchKind::Tracks => 0,
        SearchKind::Albums => 1,
        SearchKind::Artists => 2,
        SearchKind::Playlists => 3,
    }
}

fn append_tracks(dst: &mut Vec<Track>, src: Vec<Track>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|t| t.id.clone()).collect();
    let before = dst.len();
    for t in src {
        if seen.insert(t.id.clone()) {
            dst.push(t);
        }
    }
    dst.len() - before
}

fn append_albums(dst: &mut Vec<Album>, src: Vec<Album>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|a| a.id.clone()).collect();
    let before = dst.len();
    for a in src {
        if seen.insert(a.id.clone()) {
            dst.push(a);
        }
    }
    dst.len() - before
}

fn append_artists(dst: &mut Vec<Artist>, src: Vec<Artist>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|a| a.id.clone()).collect();
    let before = dst.len();
    for a in src {
        if seen.insert(a.id.clone()) {
            dst.push(a);
        }
    }
    dst.len() - before
}

fn append_playlists(dst: &mut Vec<Playlist>, src: Vec<Playlist>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|p| p.id.clone()).collect();
    let before = dst.len();
    for p in src {
        if seen.insert(p.id.clone()) {
            dst.push(p);
        }
    }
    dst.len() - before
}

fn search_history_path() -> std::path::PathBuf {
    crate::config::data_dir().join("search_history.json")
}

fn history_path() -> std::path::PathBuf {
    crate::config::data_dir().join("history.json")
}

fn load_search_history() -> Vec<String> {
    std::fs::read_to_string(search_history_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn load_history() -> Vec<Track> {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn load_liked() -> Vec<Track> {
    let p = crate::config::data_dir().join("liked.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn fmt_dur(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

#[allow(dead_code)]
fn _assert_local_provider() {
    let _ = LocalProvider;
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
