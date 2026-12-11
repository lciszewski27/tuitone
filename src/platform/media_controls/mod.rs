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

pub mod state;

pub use state::{MediaCommand, PlaybackStatus, Snapshot};

use state::map_event;

use std::sync::{Arc, Mutex, MutexGuard};

/// Playback status as reported to the OS media widget.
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
