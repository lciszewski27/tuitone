use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn proj() -> Option<ProjectDirs> {
    ProjectDirs::from("pl", "tuitone", "tuitone")
}

pub fn data_dir() -> PathBuf {
    proj()
        .map(|p| p.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}
pub fn config_dir() -> PathBuf {
    proj()
        .map(|p| p.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}
pub fn cache_dir() -> PathBuf {
    proj()
        .map(|p| p.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("tuitone"))
}
pub fn modules_dir() -> PathBuf {
    data_dir().join("modules")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "d_provider")]
    pub default_provider: String,
    #[serde(default)]
    pub ytmusic: YtMusicConfig,
    #[serde(default)]
    pub player: PlayerConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub discord: DiscordConfig,
    #[serde(default)]
    pub lyrics: LyricsConfig,
    #[serde(default)]
    pub spectrum: SpectrumConfig,
    /// OS media controls (playwire). The `[media]` section; the legacy
    /// `[mpris]` section name is still accepted.
    #[serde(default, alias = "mpris")]
    pub media: MediaConfig,
    #[serde(default)]
    pub canvas: CanvasConfig,
    /// Resolved config path (`--config` or the default). Set by `load`;
    /// saves go back to this file, never silently to the default path.
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
}

/// Write a file that may hold credentials (config, module settings and
/// storage): owner-only (0600) on Unix from creation, so there is no
/// window where another local user can read it. Rewriting an existing
/// file keeps its old mode, so chmod explicitly after writing too.
pub(crate) fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(contents.as_bytes())?;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Ok(())
    }
    #[cfg(not(unix))]
    {
        // Windows: write a sibling temp file and replace, so a crash or a
        // kill mid-write can't leave a truncated config behind. If the
        // replace is refused (another process holding the file open
        // without delete sharing), fall back to an in-place write.
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp_os);
        std::fs::write(&tmp, contents)?;
        match std::fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                std::fs::write(path, contents)
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CanvasConfig {
    /// Optional Spotify `sp_dc` cookie value. Enables the Spotify
    /// canvaz source (ArchiveTune parity): with it, canvas lookup can
    /// also resolve Spotify's animated artwork. Empty = disabled.
    /// Sensitive: it is a Spotify session credential — never share it.
    #[serde(default)]
    pub spotify_sp_dc: String,
    /// Optional Spotify `sp_key` cookie value (companion to sp_dc).
    #[serde(default)]
    pub spotify_sp_key: String,
}

fn d_provider() -> String {
    "ytmusic".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YtMusicConfig {
    /// Optional custom visitorData (raises YTM limits; saved by `tuitone login`).
    #[serde(default)]
    pub visitor_data: String,
    /// YouTube Music login cookie (`LOGIN_INFO` + `SAPISID`). This is what
    /// `tuitone login` stores — same model as ArchiveTune (SAPISIDHASH).
    /// Sensitive: never share it, it is a full account session.
    #[serde(default)]
    pub cookie: String,
    /// Google OAuth access token (Bearer), alternative to the cookie.
    /// Short-lived (~1 h) — prefer the cookie for everyday use.
    #[serde(default)]
    pub auth_token: String,
    /// Brand-account page id (`X-Goog-PageId`), saved by `tuitone login`.
    #[serde(default)]
    pub data_sync_id: String,
    /// Google account slot (`X-Goog-AuthUser`), default 0.
    #[serde(default)]
    pub account_index: u32,
    /// Account name/email from the last successful login (display only).
    #[serde(default)]
    pub account_name: String,
    #[serde(default)]
    pub account_email: String,
    /// Write listens into YouTube Music history (requires login).
    #[serde(default = "d_true")]
    pub save_history: bool,
    /// Seconds of playback before a listen is registered (ArchiveTune: 30).
    #[serde(default = "d_history_threshold")]
    pub history_threshold_secs: u64,
    /// Language/region, e.g. "en", "pl".
    #[serde(default = "d_hl")]
    pub hl: String,
    #[serde(default = "d_gl")]
    pub gl: String,
    /// Preferred YouTube audio quality: "high" | "medium" | "low".
    #[serde(default = "d_quality")]
    pub quality: String,
}
fn d_history_threshold() -> u64 {
    30
}
fn d_hl() -> String {
    "en".into()
}
fn d_gl() -> String {
    "US".into()
}
fn d_quality() -> String {
    "high".into()
}
impl Default for YtMusicConfig {
    fn default() -> Self {
        Self {
            visitor_data: String::new(),
            cookie: String::new(),
            auth_token: String::new(),
            data_sync_id: String::new(),
            account_index: 0,
            account_name: String::new(),
            account_email: String::new(),
            save_history: true,
            history_threshold_secs: d_history_threshold(),
            hl: d_hl(),
            gl: d_gl(),
            quality: d_quality(),
        }
    }
}

/// How playback loops when a track (or the queue) ends. Stored in
/// `config.toml` as the strings `"off"` / `"all"` / `"one"` (see
/// [`PlayerConfig::repeat`]); parsing is lenient so a hand-edited or
/// mistyped value falls back to `Off` instead of failing the whole
/// config load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    /// Play through the queue once, then stop (or autoplay similar).
    #[default]
    Off,
    /// Loop the whole queue: after the last track, wrap to the first.
    All,
    /// Loop the current track: replay it when it ends. Manual `n`
    /// still skips ahead — only the automatic end-of-track advance
    /// replays.
    One,
}

impl RepeatMode {
    /// Next mode in the `r`-key cycle: off → all → one → off.
    pub fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }

    /// Previous mode in the cycle (Settings ←/→ on the Repeat row).
    pub fn cycle_back(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::One,
            RepeatMode::One => RepeatMode::All,
            RepeatMode::All => RepeatMode::Off,
        }
    }

    /// Canonical `config.toml` spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            RepeatMode::Off => "off",
            RepeatMode::All => "all",
            RepeatMode::One => "one",
        }
    }

    /// Upper-case label for settings rows and chips.
    pub fn label(self) -> &'static str {
        match self {
            RepeatMode::Off => "OFF",
            RepeatMode::All => "ALL",
            RepeatMode::One => "ONE",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerConfig {
    /// "mpv" (default; embedded libmpv, multi-platform) or "none" (demo).
    #[serde(default = "d_backend")]
    pub backend: String,
    /// Ignored since the libmpv migration (playback no longer spawns an
    /// mpv binary). Kept so existing config files keep parsing.
    #[serde(default = "d_mpv_bin")]
    pub mpv_binary: String,
    #[serde(default = "d_volume")]
    pub volume: u8,
    #[serde(default)]
    pub ytdlp_binary: String,
    /// Start the next track when one ends (Settings → Autoplay next).
    #[serde(default = "d_true")]
    pub autoplay_next: bool,
    /// When the queue ends, append a few "For you" picks and keep playing
    /// (Settings → Autoplay similar).
    #[serde(default)]
    pub autoplay_similar: bool,
    /// Loop mode: "off" (default) | "all" (whole queue) | "one" (current
    /// track). Aliases "queue"/"playlist" mean "all", "track"/"1" mean
    /// "one"; anything else parses as "off" (see `repeat_mode`).
    /// A non-off mode also advances at end-of-track when `autoplay_next`
    /// is off — looping means the music continues.
    #[serde(default)]
    pub repeat: String,
    /// `n`/auto-advance picks a random queue track (never the current
    /// one) instead of the next in order. Toggled with `S`.
    #[serde(default)]
    pub shuffle: bool,
    /// Seconds skipped by ←/→ (Settings → Seek step).
    #[serde(default = "d_seek_step")]
    pub seek_step_secs: u64,
    /// Volume delta for +/− (Settings → Volume step).
    #[serde(default = "d_volume_step")]
    pub volume_step: u8,
}
fn d_seek_step() -> u64 {
    10
}
fn d_volume_step() -> u8 {
    5
}
fn d_backend() -> String {
    "mpv".into()
}
fn d_mpv_bin() -> String {
    "mpv".into()
}
fn d_volume() -> u8 {
    80
}
impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            backend: d_backend(),
            mpv_binary: d_mpv_bin(),
            volume: d_volume(),
            ytdlp_binary: "yt-dlp".into(),
            autoplay_next: true,
            autoplay_similar: false,
            repeat: RepeatMode::Off.as_str().to_string(),
            shuffle: false,
            seek_step_secs: d_seek_step(),
            volume_step: d_volume_step(),
        }
    }
}

impl PlayerConfig {
    /// Parsed loop mode (case-insensitive, aliases accepted, unknown
    /// values → `Off` so a typo in `config.toml` never breaks loading).
    pub fn repeat_mode(&self) -> RepeatMode {
        match self.repeat.trim().to_ascii_lowercase().as_str() {
            "all" | "queue" | "playlist" => RepeatMode::All,
            "one" | "track" | "song" | "1" => RepeatMode::One,
            _ => RepeatMode::Off,
        }
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.repeat = mode.as_str().to_string();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "d_true")]
    pub show_lyrics_pane: bool,
    #[serde(default = "d_true")]
    pub show_queue: bool,
    /// Animate the storyboard frames as a canvas-style loop in the
    /// Now Playing cover pane (ArchiveTune-style canvas).
    #[serde(default = "d_true")]
    pub show_canvas: bool,
    /// Colour theme key: a built-in ("tokyo-night", "catppuccin-mocha",
    /// "catppuccin-latte", "rose-pine", "rose-pine-moon", "rose-pine-dawn",
    /// "gruvbox-dark", "nord", "dracula") or a table from `themes.toml`.
    /// Unknown values fall back to Tokyo Night instead of failing load.
    #[serde(default = "d_theme")]
    pub theme: String,
    /// Leave the terminal background transparent (no app/panel fills) so
    /// transparent/blurred terminal themes show through. Text, borders,
    /// accents, pills and selection highlights stay coloured.
    #[serde(default)]
    pub transparent_background: bool,
}
fn d_true() -> bool {
    true
}
fn d_theme() -> String {
    "tokyo-night".into()
}
impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_lyrics_pane: true,
            show_queue: true,
            show_canvas: true,
            theme: d_theme(),
            transparent_background: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    #[serde(default = "d_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub proxy: String,
}
fn d_timeout() -> u64 {
    20
}
impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            timeout_secs: d_timeout(),
            proxy: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscordConfig {
    /// Show the current track on your Discord profile (needs the Discord
    /// desktop client running).
    #[serde(default)]
    pub enabled: bool,
    /// Application Client ID from https://discord.com/developers → Applications.
    /// Empty = presence stays off.
    #[serde(default)]
    pub client_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsConfig {
    /// Provider priority, first hit wins. Known names (case/punctuation
    /// insensitive): "unison" (Better Lyrics, word-timed TTML), "lrcred"
    /// (lrc.red, word-timed TTML), "lrclib" (line-timed LRC).
    /// Unknown names are skipped; empty falls back to the default order.
    #[serde(default = "d_lyrics_providers")]
    pub providers: Vec<String>,
    /// Shared time budget (seconds) for all built-in providers combined.
    #[serde(default = "d_lyrics_timeout")]
    pub timeout_secs: u64,
    /// Linux only: stream the current track's lyrics as newline-delimited
    /// JSON on a local Unix socket for Quickshell (see
    /// `platform::lyrics_ipc`). On by default; toggle in Settings or here.
    #[serde(default = "d_true")]
    pub quickshell_ipc: bool,
    /// Optional override for the lyrics IPC Unix socket path (Linux only).
    /// Empty = `$XDG_RUNTIME_DIR/tuitone/lyrics.sock` (falling back to
    /// `$TMPDIR/tuitone-<uid>/lyrics.sock`).
    #[serde(default)]
    pub quickshell_socket: String,
}
fn d_lyrics_providers() -> Vec<String> {
    vec![
        "unison".into(),
        "lrcred".into(),
        "lrclib".into(),
        "simpmusic".into(),
        "kugou".into(),
    ]
}
fn d_lyrics_timeout() -> u64 {
    12
}
impl Default for LyricsConfig {
    fn default() -> Self {
        Self {
            providers: d_lyrics_providers(),
            timeout_secs: d_lyrics_timeout(),
            quickshell_ipc: true,
            quickshell_socket: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpectrumConfig {
    /// Real-time spectrum analyzer (own decode of the played stream).
    /// Disable on metered connections — analysis downloads the audio
    /// a second time, in the background.
    #[serde(default = "d_spectrum_enabled")]
    pub enabled: bool,
    /// Decoder used for HLS/DASH manifests (and as a fallback when the native
    /// decoder cannot read a progressive container). `ffmpeg` is optional;
    /// without it, manifests show the animated fallback bars.
    #[serde(default = "d_ffmpeg_bin")]
    pub ffmpeg_binary: String,
}
fn d_spectrum_enabled() -> bool {
    true
}
fn d_ffmpeg_bin() -> String {
    "ffmpeg".into()
}
impl Default for SpectrumConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ffmpeg_binary: d_ffmpeg_bin(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaConfig {
    /// Publish playback to the OS media controls via playwire (MPRIS on
    /// Linux — same `org.mpris.MediaPlayer2.tuitone` identity as before —
    /// SMTC on Windows, Now Playing on macOS), and receive media keys /
    /// widget commands from there. Ignored when running with
    /// `--no-player`.
    #[serde(default = "d_true")]
    pub enabled: bool,
}
impl Default for MediaConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default_provider: d_provider(),
            ytmusic: YtMusicConfig::default(),
            player: PlayerConfig::default(),
            ui: UiConfig::default(),
            network: NetworkConfig::default(),
            discord: DiscordConfig::default(),
            lyrics: LyricsConfig::default(),
            spectrum: SpectrumConfig::default(),
            media: MediaConfig::default(),
            canvas: CanvasConfig::default(),
            config_path: None,
        }
    }
}

impl Config {
    pub fn load(path: Option<&str>) -> Result<Self> {
        let mut cfg = Config::default();
        let p = match path {
            Some(s) => PathBuf::from(s),
            None => config_dir().join("config.toml"),
        };
        if p.exists() {
            let txt = std::fs::read_to_string(&p)
                .with_context(|| format!("cannot read {}", p.display()))?;
            let mut table: toml::Table = toml::from_str(&txt).context("invalid config.toml")?;
            // Self-heal files a legacy save broke (see `drop_legacy_mpris`):
            // both `[media]` and its alias `[mpris]` present would
            // otherwise fail as a duplicate `media` field.
            if table.contains_key("media") {
                drop_legacy_mpris(&mut table);
            }
            cfg = toml::Value::Table(table)
                .try_into()
                .context("invalid config.toml")?;
        } else if path.is_none() {
            // Write a default config on first launch (owner-only: it will
            // eventually hold the session cookie).
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = write_private(&p, &toml::to_string_pretty(&cfg).unwrap_or_default());
        }
        cfg.config_path = Some(p);
        Ok(cfg)
    }

    /// Save, preserving anything we don't understand (typos, future keys):
    /// our values overwrite, unknown keys survive. Writes back to the file
    /// `load` read (respecting `--config`), owner-only on Unix.
    pub fn save(&self) -> Result<()> {
        let p = self
            .config_path
            .clone()
            .unwrap_or_else(|| config_dir().join("config.toml"));
        std::fs::create_dir_all(p.parent().unwrap())?;
        let mut table: toml::Table = std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default();
        let mine = toml::Value::try_from(self)
            .context("serialize config")?
            .as_table()
            .cloned()
            .context("config did not serialize as a TOML table")?;
        // We always write the canonical `[media]` table; a legacy
        // `[mpris]` table in the file must go, or the merged result
        // has both and the next load dies on a duplicate field.
        if mine.contains_key("media") {
            drop_legacy_mpris(&mut table);
        }
        merge_toml(&mut table, mine);
        write_private(&p, &toml::to_string_pretty(&table)?)?;
        Ok(())
    }
}

/// Remove the legacy `[mpris]` table. `[mpris]` was the pre-rename name
/// of `[media]` and is kept as a serde alias on load, but having both
/// tables in one file is a duplicate-field error. Callers invoke this
/// only when the canonical `[media]` table is (being) written, so a
/// lone legacy table still loads through the alias.
fn drop_legacy_mpris(table: &mut toml::Table) {
    table.remove("mpris");
}

fn merge_toml(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge_toml(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_unknown_keys() {
        let mut base: toml::Table =
            toml::from_str("[Discord]\nenabled = true\n[other]\nx = 1\n").unwrap();
        let over: toml::Table = toml::from_str("[discord]\nenabled = true\n").unwrap();
        merge_toml(&mut base, over);
        // Typo'd / future sections survive a save.
        assert!(base.contains_key("Discord"));
        assert!(base.contains_key("discord"));
        assert!(base.contains_key("other"));
        // Our values win on conflict.
        let mut base2: toml::Table = toml::from_str("[a]\nx = 1\ny = 2\n").unwrap();
        let over2: toml::Table = toml::from_str("[a]\nx = 9\n").unwrap();
        merge_toml(&mut base2, over2);
        assert_eq!(base2["a"]["x"].as_integer(), Some(9));
        assert_eq!(base2["a"]["y"].as_integer(), Some(2));
    }

    #[test]
    fn repeat_mode_parses_leniently_and_cycles() {
        let mut pc = PlayerConfig::default();
        assert_eq!(pc.repeat_mode(), RepeatMode::Off);
        pc.repeat = "all".into();
        assert_eq!(pc.repeat_mode(), RepeatMode::All);
        pc.repeat = " ONE ".into();
        assert_eq!(pc.repeat_mode(), RepeatMode::One);
        pc.repeat = "queue".into();
        assert_eq!(pc.repeat_mode(), RepeatMode::All);
        pc.repeat = "track".into();
        assert_eq!(pc.repeat_mode(), RepeatMode::One);
        // A typo must not break config loading — it reads as off.
        pc.repeat = "al".into();
        assert_eq!(pc.repeat_mode(), RepeatMode::Off);
        pc.repeat = String::new();
        assert_eq!(pc.repeat_mode(), RepeatMode::Off);

        pc.set_repeat_mode(RepeatMode::One);
        assert_eq!(pc.repeat, "one");
        assert_eq!(RepeatMode::Off.cycle(), RepeatMode::All);
        assert_eq!(RepeatMode::All.cycle(), RepeatMode::One);
        assert_eq!(RepeatMode::One.cycle(), RepeatMode::Off);
        assert_eq!(RepeatMode::One.cycle_back(), RepeatMode::All);
        assert_eq!(RepeatMode::All.cycle_back(), RepeatMode::Off);
        assert_eq!(RepeatMode::Off.cycle_back(), RepeatMode::One);
    }

    #[test]
    fn ui_theme_defaults_and_parses() {
        let cfg: Config = toml::from_str("[ui]\nshow_canvas = false\n").unwrap();
        assert_eq!(cfg.ui.theme, "tokyo-night");
        let cfg: Config = toml::from_str("[ui]\ntheme = \"rose-pine-moon\"\n").unwrap();
        assert_eq!(cfg.ui.theme, "rose-pine-moon");
        assert!(!cfg.ui.transparent_background);
        let cfg: Config = toml::from_str("[ui]\ntransparent_background = true\n").unwrap();
        assert!(cfg.ui.transparent_background);
    }

    #[test]
    fn quickshell_lyrics_ipc_defaults_on_and_is_configurable() {
        let cfg: Config = toml::from_str("[lyrics]\n").unwrap();
        assert!(cfg.lyrics.quickshell_ipc);
        assert!(cfg.lyrics.quickshell_socket.is_empty());
        let cfg: Config = toml::from_str(
            "[lyrics]\nquickshell_ipc = false\nquickshell_socket = \"/tmp/custom-lyrics.sock\"\n",
        )
        .unwrap();
        assert!(!cfg.lyrics.quickshell_ipc);
        assert_eq!(cfg.lyrics.quickshell_socket, "/tmp/custom-lyrics.sock");
    }

    #[test]
    fn repeat_and_shuffle_roundtrip_through_toml() {
        let cfg: Config = toml::from_str("[player]\nrepeat = \"one\"\nshuffle = true\n").unwrap();
        assert_eq!(cfg.player.repeat_mode(), RepeatMode::One);
        assert!(cfg.player.shuffle);

        // Older configs without the keys keep working (defaults).
        let cfg: Config = toml::from_str("[player]\nvolume = 90\n").unwrap();
        assert_eq!(cfg.player.repeat_mode(), RepeatMode::Off);
        assert!(!cfg.player.shuffle);
    }

    fn temp_config(name: &str, contents: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "tuitone-config-test-{}-{name}.toml",
            std::process::id()
        ));
        std::fs::write(&p, contents).unwrap();
        p
    }

    #[test]
    fn load_heals_file_with_both_media_and_legacy_mpris() {
        // Regression: a save used to merge [media] into a legacy file
        // while keeping [mpris], bricking the next load with
        // "duplicate field `media`". The canonical table wins.
        let p = temp_config(
            "both",
            "[media]\nenabled = true\n[mpris]\nenabled = false\n",
        );
        let cfg = Config::load(p.to_str()).unwrap();
        assert!(cfg.media.enabled);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn load_accepts_lone_legacy_mpris_table() {
        let p = temp_config("legacy", "[mpris]\nenabled = false\n");
        let cfg = Config::load(p.to_str()).unwrap();
        assert!(!cfg.media.enabled);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn save_drops_legacy_mpris_instead_of_duplicating_media() {
        let p = temp_config("save", "[mpris]\nenabled = false\n");
        let cfg = Config::load(p.to_str()).unwrap();
        assert!(!cfg.media.enabled);
        cfg.save().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            !text.contains("[mpris]"),
            "legacy table survived save:\n{text}"
        );
        assert!(text.contains("[media]"), "canonical table missing:\n{text}");
        // And the saved file loads again, keeping the legacy value.
        let reloaded = Config::load(p.to_str()).unwrap();
        assert!(!reloaded.media.enabled);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn save_roundtrips_transparent_background_and_ui_settings() {
        // Regression: a setting toggled in the UI must survive a save and
        // come back on the next launch (including on Windows, where saves
        // used to be lost with the process).
        let p = temp_config("transparency", "[ui]\ntheme = \"dracula\"\n");
        let mut cfg = Config::load(p.to_str()).unwrap();
        cfg.ui.transparent_background = true;
        cfg.save().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.contains("transparent_background = true"),
            "transparency missing from saved config:\n{text}"
        );
        let reloaded = Config::load(p.to_str()).unwrap();
        assert!(reloaded.ui.transparent_background);
        assert_eq!(reloaded.ui.theme, "dracula");
        let _ = std::fs::remove_file(&p);
    }
}
