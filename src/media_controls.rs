//! OS media-controls integration via the cross-platform `playwire` crate:
//! MPRIS on Linux, SMTC on Windows, Now Playing on macOS — behind one API.
//!
//! The app publishes immutable [`Snapshot`]s (track metadata, status,
//! volume, position) and receives [`MediaCommand`]s (Next/Play/Seek/…)
//! over a channel, executed on the event loop — same shape the previous
//! hand-rolled MPRIS service had, so `app.rs` barely notices the swap.
//! Playwire owns the platform plumbing (D-Bus name, `PropertiesChanged`
//! diffing, SMTC timeline, remote-command registration); this module is
//! only the translation layer between our snapshot/command vocabulary
//! and playwire's.
//!
//! Platform notes:
//! - Windows SMTC must attach to a window; a TUI has none of its own, so
//!   we hand playwire the console window's HWND (`GetConsoleWindow`).
//!   Without a registered AppUserModelID the media flyout may say
//!   "Unknown app" — acceptable, and the track metadata still shows.
//! - macOS Now Playing needs a running `NSApplication`; a pure CLI
//!   process may never appear in Control Center. Creation failing (or
//!   being a no-op) is expected there — the service degrades silently.
//! - Linux keeps the exact identity clients knew: bus name
//!   `org.mpris.MediaPlayer2.tuitone`, `DesktopEntry=tuitone`.
//!
//! Failure policy (as before): media controls must never take the TUI
//! down. If the platform service is unreachable at startup the service
//! stays detached and `publish` becomes a no-op.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Playback status as reported to the OS media widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

/// Commands arriving from the OS (media keys, widgets, `playerctl`),
/// executed by the app event loop.
#[derive(Debug, Clone)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Relative seek, microseconds (positive = forward).
    SeekRelativeUs(i64),
    /// Absolute seek, microseconds since track start. Playwire's Linux
    /// backend already validates this against the published track id and
    /// duration; the other backends validate against their timeline.
    SeekToUs(i64),
    /// Absolute volume, 0.0..=1.0.
    SetVolume(f64),
    Quit,
    OpenUri(String),
}

/// Immutable playback state shared between the TUI thread and the media
/// service. Built by `App::sync_media`, converted to a playwire
/// `PlaybackState` on publish (playwire diffs internally, so publishing
/// an unchanged snapshot every tick is cheap).
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub status: PlaybackStatus,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    /// Canonical track URL (MPRIS `xesam:url` on Linux): YT Music watch
    /// URL, a local stream URL from an `OpenUri` call, or a module stream
    /// URL. Ignored by the Windows/macOS backends.
    pub url: Option<String>,
    /// Cover art URL.
    pub art_url: Option<String>,
    /// Raw provider track id (sanitized by playwire's backend into the
    /// `mpris:trackid` object path on Linux). Empty = no track.
    pub track_id: String,
    /// Track length in microseconds, when known.
    pub length_us: Option<i64>,
    /// Current position in microseconds.
    pub position_us: i64,
    /// Volume 0.0..=1.0 (tuitone allows up to 130% internally; the excess
    /// is clamped here, and only Linux backends publish volume at all).
    pub volume: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_seek: bool,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            title: String::new(),
            artists: Vec::new(),
            album: None,
            url: None,
            art_url: None,
            track_id: String::new(),
            length_us: None,
            position_us: 0,
            volume: 0.8,
            can_go_next: false,
            can_go_previous: false,
            can_seek: false,
        }
    }
}

impl Snapshot {
    fn has_track(&self) -> bool {
        !self.title.is_empty() || !self.track_id.is_empty()
    }

    /// Translate to playwire's vocabulary. `Stopped` publishes no track:
    /// playwire reports that as Stopped and clears the widget, matching
    /// what the old MPRIS `PlaybackStatus=Stopped` conveyed. A paused
    /// player keeps its track (Paused, metadata intact).
    fn to_playwire(&self) -> playwire::PlaybackState {
        let track = if self.status != PlaybackStatus::Stopped && self.has_track() {
            Some(playwire::Track {
                id: if self.track_id.is_empty() {
                    self.title.clone()
                } else {
                    self.track_id.clone()
                },
                title: self.title.clone(),
                artists: self.artists.clone(),
                album: self.album.clone().unwrap_or_default(),
                artwork_url: self.art_url.clone().unwrap_or_default(),
                url: self.url.clone().unwrap_or_default(),
            })
        } else {
            None
        };
        playwire::PlaybackState {
            track,
            playing: self.status == PlaybackStatus::Playing,
            position: Duration::from_micros(self.position_us.max(0) as u64),
            duration: self
                .length_us
                .filter(|l| *l > 0)
                .map(|l| Duration::from_micros(l as u64)),
            volume: self.volume,
            // Repeat/shuffle are not implemented in the TUI; playwire
            // publishes the read-only equivalents (Off/false).
            repeat: playwire::Repeat::Off,
            shuffle: false,
            capabilities: playwire::Capabilities {
                can_go_next: self.can_go_next,
                can_go_previous: self.can_go_previous,
                can_seek: self.can_seek,
            },
        }
    }
}

/// Translate a playwire event into our command vocabulary. `None` =
/// nothing for the app to do (Raise has no TUI equivalent; shuffle/repeat
/// toggles are ignored because the modes aren't implemented; GoTo needs
/// a published track list, which we don't send).
fn map_event(ev: playwire::Event) -> Option<MediaCommand> {
    use playwire::Event as E;
    Some(match ev {
        E::Play => MediaCommand::Play,
        E::Pause => MediaCommand::Pause,
        E::PlayPause => MediaCommand::PlayPause,
        E::Stop => MediaCommand::Stop,
        E::Next => MediaCommand::Next,
        E::Previous => MediaCommand::Previous,
        E::SeekTo(d) => MediaCommand::SeekToUs(d.as_micros() as i64),
        E::SeekBy(secs) => MediaCommand::SeekRelativeUs((secs * 1_000_000.0) as i64),
        E::SetVolume(v) => MediaCommand::SetVolume(v),
        E::OpenUri(uri) => MediaCommand::OpenUri(uri),
        E::Quit => MediaCommand::Quit,
        _ => return None,
    })
}

fn lock_controls(
    m: &Mutex<Option<playwire::MediaControls>>,
) -> MutexGuard<'_, Option<playwire::MediaControls>> {
    // A poisoned lock here must never take down the media task or the TUI.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle kept by the app: publish snapshots in, commands flow out through
/// the channel passed to [`start`]. `None` inside = detached (platform
/// unavailable at startup); publishing is then a silent no-op.
pub struct MediaService {
    controls: Arc<Mutex<Option<playwire::MediaControls>>>,
}

impl MediaService {
    /// Publish the current state. Playwire diffs against the last
    /// published snapshot, so calling this every loop iteration (even
    /// with only the position changed) does not spam the OS.
    pub fn publish(&self, snap: Snapshot) {
        let state = snap.to_playwire();
        let mut guard = lock_controls(&self.controls);
        if let Some(controls) = guard.as_mut() {
            if let Err(e) = controls.set_state(&state) {
                // Publish errors are documented as transient (a window
                // being torn down, a D-Bus hiccup) — retry next tick.
                tracing::debug!("media-controls publish failed (will retry): {e}");
            }
        }
    }
}

/// Start the OS media-controls service. `cmd_tx` receives commands from
/// media keys / widgets. Never fails the caller: without a session bus,
/// a console window, or platform support the service stays detached.
pub fn start(cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>) -> MediaService {
    let config = playwire::PlayerConfig::new("tuitone")
        .desktop_entry("tuitone")
        .supported_uri_schemes(vec![
            "http".to_string(),
            "https".to_string(),
            "file".to_string(),
        ])
        .supported_mime_types(
            [
                "audio/mpeg",
                "audio/mp4",
                "audio/flac",
                "audio/ogg",
                "audio/opus",
                "audio/webm",
                "application/dash+xml",
                "application/vnd.apple.mpegurl",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        );
    #[cfg(windows)]
    let config = match console_hwnd() {
        Some(hwnd) => config.hwnd(hwnd),
        None => config,
    };

    let handler_tx = cmd_tx.clone();
    let controls = playwire::MediaControls::new(config, move |ev| {
        // Called from an OS thread: hand off, never block or publish back.
        if let Some(cmd) = map_event(ev) {
            let _ = handler_tx.send(cmd);
        }
    });
    let controls = match controls {
        Ok(c) => {
            tracing::debug!("media-controls: registered with the OS media service");
            Some(c)
        }
        Err(e) => {
            tracing::warn!(
                "media-controls unavailable ({e}) — desktop media keys disabled \
                 (set [media] enabled = false to silence this)"
            );
            None
        }
    };
    MediaService {
        controls: Arc::new(Mutex::new(controls)),
    }
}

/// The console window SMTC attaches to on Windows. `None` when launched
/// without a console (shouldn't happen for a TUI, but then media
/// controls are simply unavailable).
#[cfg(windows)]
fn console_hwnd() -> Option<u64> {
    extern "system" {
        fn GetConsoleWindow() -> *mut std::ffi::c_void;
    }
    let hwnd = unsafe { GetConsoleWindow() };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as usize as u64)
    }
}

/// Diagnostics for `tuitone media`, one line per check (like Discord's).
pub async fn probe(enabled: bool) -> Vec<String> {
    let mut out = Vec::new();
    out.push(format!(
        "enabled: {enabled} ([media] in config.toml; the legacy [mpris] section is still accepted)"
    ));
    #[cfg(target_os = "linux")]
    {
        out.push("backend: MPRIS via playwire (D-Bus session bus)".into());
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        if addr.is_empty() {
            out.push(
                "session bus: DBUS_SESSION_BUS_ADDRESS is unset — start tuitone inside a \
                 desktop session (GNOME/KDE) or run `dbus-launch` first"
                    .into(),
            );
        } else {
            out.push(format!("session bus address: {addr}"));
            out.push(
                "player: while the TUI runs, `playerctl -l` should list `tuitone` \
                 (or `busctl --user list | grep -i tuitone`)"
                    .into(),
            );
        }
    }
    #[cfg(target_os = "windows")]
    {
        out.push("backend: SMTC via playwire (System Media Transport Controls)".into());
        match console_hwnd() {
            Some(hwnd) => out.push(format!(
                "console window: HWND {hwnd:#x} — SMTC attaches to it; use the \
                 Windows media overlay (Win+?) or hardware media keys while tuitone runs"
            )),
            None => out.push(
                "console window: none found (launched without a terminal) — \
                 media controls will be unavailable"
                    .into(),
            ),
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push(
            "backend: Now Playing via playwire (MPNowPlayingInfoCenter) — needs a \
             running NSApplication, which a plain CLI process may not have; \
             media controls can silently stay absent on macOS"
                .into(),
        );
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    out.push("backend: unsupported on this platform (playwire has no integration here)".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_publishes_no_track() {
        let snap = Snapshot {
            status: PlaybackStatus::Stopped,
            title: "Song".into(),
            track_id: "abc".into(),
            ..Default::default()
        };
        let state = snap.to_playwire();
        assert!(state.track.is_none());
        assert!(!state.playing);
    }

    #[test]
    fn paused_keeps_track_and_metadata() {
        let snap = Snapshot {
            status: PlaybackStatus::Paused,
            title: "Song".into(),
            artists: vec!["A".into(), "B".into()],
            album: Some("Album".into()),
            art_url: Some("https://example.com/a.jpg".into()),
            url: Some("https://music.youtube.com/watch?v=x".into()),
            track_id: "abc".into(),
            length_us: Some(200_000_000),
            position_us: 42_000_000,
            volume: 0.7,
            can_go_next: true,
            can_seek: true,
            ..Default::default()
        };
        let state = snap.to_playwire();
        let track = state.track.expect("paused keeps its track");
        assert_eq!(track.id, "abc");
        assert_eq!(track.title, "Song");
        assert_eq!(track.artists, vec!["A".to_string(), "B".to_string()]);
        assert_eq!(track.album, "Album");
        assert_eq!(track.artwork_url, "https://example.com/a.jpg");
        assert!(!state.playing);
        assert_eq!(state.position, Duration::from_secs(42));
        assert_eq!(state.duration, Some(Duration::from_secs(200)));
        assert!(state.capabilities.can_go_next);
        assert!(state.capabilities.can_seek);
        assert!(!state.capabilities.can_go_previous);
    }

    #[test]
    fn playing_without_id_falls_back_to_title() {
        let snap = Snapshot {
            status: PlaybackStatus::Playing,
            title: "Only Title".into(),
            ..Default::default()
        };
        let state = snap.to_playwire();
        assert!(state.playing);
        assert_eq!(state.track.expect("track").id, "Only Title");
    }

    #[test]
    fn event_mapping_covers_transport_and_seek() {
        use playwire::Event as E;
        assert!(matches!(map_event(E::Play), Some(MediaCommand::Play)));
        assert!(matches!(map_event(E::Pause), Some(MediaCommand::Pause)));
        assert!(matches!(
            map_event(E::PlayPause),
            Some(MediaCommand::PlayPause)
        ));
        assert!(matches!(map_event(E::Stop), Some(MediaCommand::Stop)));
        assert!(matches!(map_event(E::Next), Some(MediaCommand::Next)));
        assert!(matches!(
            map_event(E::Previous),
            Some(MediaCommand::Previous)
        ));
        assert!(matches!(
            map_event(E::SeekTo(Duration::from_secs(90))),
            Some(MediaCommand::SeekToUs(90_000_000))
        ));
        assert!(matches!(
            map_event(E::SeekBy(-10.0)),
            Some(MediaCommand::SeekRelativeUs(-10_000_000))
        ));
        assert!(matches!(
            map_event(E::SetVolume(0.25)),
            Some(MediaCommand::SetVolume(v)) if (v - 0.25).abs() < f64::EPSILON
        ));
        assert!(matches!(
            map_event(E::OpenUri("https://x".into())),
            Some(MediaCommand::OpenUri(_))
        ));
        assert!(matches!(map_event(E::Quit), Some(MediaCommand::Quit)));
        // Not implemented in the TUI: dropped, not forwarded.
        assert!(map_event(E::SetShuffle(true)).is_none());
        assert!(map_event(E::SetRepeat(playwire::Repeat::All)).is_none());
        assert!(map_event(E::Raise).is_none());
        assert!(map_event(E::GoTo("entry-1".into())).is_none());
    }
}
