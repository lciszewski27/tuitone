//! Headless audio backend: libmpv embedded in the TUI process.
//!
//! Architecture (replaces the old external `mpv` daemon + JSON IPC):
//!
//! * One dedicated OS thread owns the `libmpv2::Mpv` handle. libmpv is
//!   never touched from the async/event-loop side, so a slow mpv call can
//!   never stall the UI.
//! * The async side talks to that thread over Tokio mpsc channels:
//!   commands (load/toggle/seek/…) one way, playback snapshots the other.
//! * Playback state is event-driven: the backend thread observes the
//!   `time-pos`, `duration`, `pause` and `eof-reached` properties and
//!   pushes a snapshot whenever anything changes. mpv's wakeup callback
//!   posts into the command channel, so `wait_event` never busy-polls.
//! * The player NEVER opens a window: `--vo=null`, `vid=no`,
//!   `--audio-display=no`, `--force-window=no`, `config=no` (the user's
//!   interactive mpv.conf must not leak in — a `keep-open` there silently
//!   breaks autoplay-next). A `--no-player` demo mode exists for UI
//!   testing without audio (or libmpv).
//!
//! The public `Player` API (async methods + pub state fields) is unchanged
//! from the daemon version, so `app.rs` does not care which backend runs.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

/// A point-in-time copy of everything the UI polls out of the player.
/// Produced on the libmpv thread, applied by `poll()` on the async side.
#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    state: PlayState,
    position_secs: f64,
    duration_secs: Option<f64>,
    eof_reached: bool,
}

/// Commands from the async side to the libmpv thread. `Wakeup` is posted
/// by mpv's wakeup callback (from mpv's own threads) purely to interrupt
/// the backend's blocking receive so it can drain the event queue.
enum Cmd {
    Wakeup,
    EnsureStarted {
        reply: oneshot::Sender<Result<()>>,
    },
    Load {
        url: String,
        headers: HashMap<String, String>,
        lavf: Option<&'static str>,
        reply: oneshot::Sender<Result<Snapshot>>,
    },
    Toggle {
        reply: oneshot::Sender<Result<Snapshot>>,
    },
    SetPaused {
        paused: bool,
        reply: oneshot::Sender<Result<Snapshot>>,
    },
    Stop,
    Seek {
        delta: f64,
        reply: oneshot::Sender<Result<()>>,
    },
    SeekTo {
        pos: f64,
        reply: oneshot::Sender<Result<()>>,
    },
    SetVolume {
        volume: u8,
        reply: oneshot::Sender<Result<()>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

pub struct Player {
    volume: u8,
    pub state: PlayState,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    /// mpv reported end-of-file for the loaded file (edge the autoplay
    /// logic fires on; cleared by load/stop/seeking away from the end).
    pub eof_reached: bool,
    pub current_url: Option<String>,
    demo: bool,
    /// Wall-clock of the previous poll (demo mode advances in real time).
    last_tick: Instant,
    log_file: PathBuf,
    /// Command channel to the libmpv thread (None until started / after quit).
    cmd_tx: Option<UnboundedSender<Cmd>>,
    /// Playback snapshots pushed by the libmpv thread.
    evt_rx: Option<UnboundedReceiver<Snapshot>>,
    join: Option<std::thread::JoinHandle<()>>,
    /// The backend thread reported successful libmpv initialization.
    backend_ready: bool,
}

impl Player {
    /// `_mpv_bin` is accepted for API compatibility with the old
    /// external-binary backend and ignored: libmpv is linked into the
    /// process now (system library on Linux/macOS/BSD, `libmpv-2.dll`
    /// beside the executable on Windows). `[player] mpv_binary` in the
    /// config is likewise ignored.
    pub fn new(_mpv_bin: String, volume: u8, demo: bool) -> Self {
        Self {
            volume,
            state: PlayState::Stopped,
            position_secs: 0.0,
            duration_secs: None,
            eof_reached: false,
            current_url: None,
            demo,
            last_tick: Instant::now(),
            log_file: crate::config::cache_dir().join("mpv.log"),
            cmd_tx: None,
            evt_rx: None,
            join: None,
            backend_ready: false,
        }
    }

    /// Drop backend handles if the libmpv thread has died (panic inside
    /// mpv must not wedge every subsequent command): the next
    /// `ensure_started` spawns a fresh one, like the old daemon reap.
    fn reap_if_dead(&mut self) {
        let dead = self.join.as_ref().is_some_and(|j| j.is_finished());
        if dead {
            self.join = None;
            self.cmd_tx = None;
            self.evt_rx = None;
            self.backend_ready = false;
            self.current_url = None;
            self.state = PlayState::Stopped;
        }
    }

    fn send(&self, cmd: Cmd) -> Result<()> {
        let tx = self
            .cmd_tx
            .as_ref()
            .context("libmpv backend is not running (install libmpv or use --no-player)")?;
        tx.send(cmd)
            .map_err(|_| anyhow::anyhow!("libmpv backend thread died"))
    }

    fn apply(&mut self, s: Snapshot) {
        self.state = s.state;
        self.position_secs = s.position_secs;
        self.duration_secs = s.duration_secs;
        self.eof_reached = s.eof_reached;
    }

    /// Start the libmpv thread if needed. Idempotent; also the respawn
    /// point after a backend death.
    pub async fn ensure_started(&mut self) -> Result<()> {
        if self.demo {
            return Ok(());
        }
        self.reap_if_dead();
        if self.backend_ready && self.cmd_tx.is_some() {
            return Ok(());
        }
        if self.cmd_tx.is_none() {
            // Fresh diagnostics per session so `mpv.log` tail matches this run.
            if let Some(parent) = self.log_file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::remove_file(&self.log_file);
            let (cmd_tx, cmd_rx) = unbounded_channel::<Cmd>();
            let (evt_tx, evt_rx) = unbounded_channel::<Snapshot>();
            let cfg = BackendCfg {
                volume: self.volume,
                log_file: self.log_file.clone(),
                wakeup_tx: cmd_tx.clone(),
            };
            let join = std::thread::Builder::new()
                .name("libmpv".to_string())
                .spawn(move || backend_main(cmd_rx, evt_tx, cfg))
                .context("cannot spawn the libmpv playback thread")?;
            self.cmd_tx = Some(cmd_tx);
            self.evt_rx = Some(evt_rx);
            self.join = Some(join);
        }
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::EnsureStarted { reply: rtx })?;
        let r = await_reply(rrx).await;
        self.backend_ready = r.is_ok();
        r
    }

    /// Map a module/provider format hint to an ffmpeg demuxer name.
    /// Extensionless DASH/HLS URLs need this — probing alone often fails.
    /// A FLAC label is also honoured so a lossless module stream is opened by
    /// the FLAC demuxer even when the URL has no suffix.
    fn lavf_format(format_hint: Option<&str>) -> Option<&'static str> {
        let h = format_hint.unwrap_or("").to_lowercase();
        if h.contains("dash") || h.contains("mpd") {
            Some("dash")
        } else if h.contains("hls") || h.contains("m3u") || h.contains("mpegurl") {
            Some("hls")
        } else if h.contains("flac") {
            Some("flac")
        } else {
            None
        }
    }

    pub async fn load(
        &mut self,
        url: &str,
        headers: &HashMap<String, String>,
        format_hint: Option<&str>,
    ) -> Result<()> {
        if self.demo {
            self.current_url = Some(url.to_string());
            self.state = PlayState::Playing;
            self.position_secs = 0.0;
            self.duration_secs = Some(210.0);
            self.eof_reached = false;
            return Ok(());
        }
        self.ensure_started().await?;
        let lavf = Self::lavf_format(format_hint);
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::Load {
            url: url.to_string(),
            headers: headers.clone(),
            lavf,
            reply: rtx,
        })?;
        // The backend waits for first signs of life (position/duration
        // observed, or EOF/empty-playlist failure) before replying —
        // see `backend_load`. The timeout here only guards a dead thread.
        let snap = await_reply(rrx).await?;
        self.apply(snap);
        self.current_url = Some(url.to_string());
        Ok(())
    }

    pub async fn toggle(&mut self) -> Result<()> {
        if self.demo {
            // Nothing loaded (never played, or stopped): Space must not
            // resurrect a phantom "Playing" state with no file behind it.
            // Callers that want resume-after-restore reload via load().
            if self.current_url.is_none() && !self.eof_reached {
                self.state = PlayState::Stopped;
                return Ok(());
            }
            if self.eof_reached {
                // Space at end-of-track restarts it, like real players.
                self.position_secs = 0.0;
                self.eof_reached = false;
                self.state = PlayState::Playing;
                return Ok(());
            }
            self.state = match self.state {
                PlayState::Playing => PlayState::Paused,
                _ => PlayState::Playing,
            };
            return Ok(());
        }
        if self.current_url.is_none() && !self.eof_reached {
            // No file loaded (stopped): toggling pause would flip our
            // state to "Playing" over silence.
            self.state = PlayState::Stopped;
            return Ok(());
        }
        self.ensure_started().await?;
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::Toggle { reply: rtx })?;
        let snap = await_reply(rrx).await?;
        self.apply(snap);
        Ok(())
    }

    /// Explicit pause/resume (OS media Play/Pause must not toggle blindly).
    pub async fn set_paused(&mut self, paused: bool) -> Result<()> {
        if self.demo {
            self.state = match (paused, self.state.clone()) {
                (true, _) => PlayState::Paused,
                (false, PlayState::Stopped) => PlayState::Stopped,
                (false, _) => PlayState::Playing,
            };
            return Ok(());
        }
        if self.cmd_tx.is_none() {
            return Ok(());
        }
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::SetPaused { paused, reply: rtx })?;
        let snap = await_reply(rrx).await?;
        self.apply(snap);
        Ok(())
    }

    pub async fn stop(&mut self) -> Result<()> {
        self.position_secs = 0.0;
        self.duration_secs = None;
        self.eof_reached = false;
        // Forget the loaded URL too: callers gate resume/reload on
        // `current_url.is_none()`, and toggle() must not "play" silence.
        self.current_url = None;
        self.state = PlayState::Stopped;
        if self.demo {
            return Ok(());
        }
        // Fire-and-forget: the command channel is ordered, so a later
        // load/shutdown still lands after this stop.
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::Stop);
        }
        Ok(())
    }

    pub async fn quit_daemon(&mut self) {
        self.backend_ready = false;
        if let Some(tx) = self.cmd_tx.take() {
            let (rtx, rrx) = oneshot::channel();
            if tx.send(Cmd::Shutdown { reply: rtx }).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(2), rrx).await;
            }
        }
        self.evt_rx = None;
        if let Some(join) = self.join.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = join.join();
            })
            .await;
        }
    }

    pub async fn seek(&mut self, delta: f64) -> Result<()> {
        if self.demo {
            self.position_secs = (self.position_secs + delta).max(0.0);
            if self.duration_secs.is_some_and(|d| self.position_secs < d) {
                self.eof_reached = false;
            }
            return Ok(());
        }
        if self.cmd_tx.is_none() {
            return Ok(());
        }
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::Seek { delta, reply: rtx })?;
        await_reply(rrx).await
    }

    /// Absolute seek (MPRIS `SetPosition` / media-widget scrubbing).
    pub async fn seek_to(&mut self, pos_secs: f64) -> Result<()> {
        let pos_secs = pos_secs.max(0.0);
        if self.demo {
            self.position_secs = match self.duration_secs {
                Some(d) if d > 0.0 => pos_secs.min(d),
                _ => pos_secs,
            };
            if self.duration_secs.is_some_and(|d| self.position_secs < d) {
                self.eof_reached = false;
            }
            return Ok(());
        }
        if self.cmd_tx.is_none() {
            return Ok(());
        }
        let (rtx, rrx) = oneshot::channel();
        self.send(Cmd::SeekTo {
            pos: pos_secs,
            reply: rtx,
        })?;
        await_reply(rrx).await
    }

    pub async fn set_volume(&mut self, v: u8) -> Result<()> {
        self.volume = v.min(130);
        if self.demo {
            return Ok(());
        }
        if self.cmd_tx.is_some() {
            let (rtx, rrx) = oneshot::channel();
            self.send(Cmd::SetVolume {
                volume: self.volume,
                reply: rtx,
            })?;
            await_reply(rrx).await?;
        }
        Ok(())
    }

    /// Drain snapshots pushed by the libmpv thread — called on every UI
    /// tick. This no longer talks to mpv at all: state arrives purely
    /// from property-change events on the backend thread.
    pub async fn poll(&mut self) {
        if self.demo {
            let now = Instant::now();
            let dt = now
                .duration_since(self.last_tick)
                .as_secs_f64()
                .clamp(0.0, 0.5);
            self.last_tick = now;
            if self.state == PlayState::Playing {
                self.position_secs += dt;
                if let Some(d) = self.duration_secs {
                    if self.position_secs >= d {
                        self.position_secs = d;
                        self.state = PlayState::Stopped;
                        self.eof_reached = true;
                    }
                }
            }
            return;
        }
        self.reap_if_dead();
        // Apply only the newest snapshot: intermediate ones are stale
        // the moment they are superseded.
        let latest = self.evt_rx.as_mut().and_then(|rx| {
            let mut last = None;
            while let Ok(snap) = rx.try_recv() {
                last = Some(snap);
            }
            last
        });
        if let Some(snap) = latest {
            self.apply(snap);
        }
    }
}

async fn await_reply<T>(rx: oneshot::Receiver<Result<T>>) -> Result<T> {
    match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => anyhow::bail!("libmpv backend thread died"),
        Err(_) => anyhow::bail!("libmpv backend did not reply in time"),
    }
}

mod backend;
use backend::{backend_main, BackendCfg};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lavf_format_maps_lossless_and_manifests() {
        assert_eq!(Player::lavf_format(Some("flac")), Some("flac"));
        assert_eq!(Player::lavf_format(Some("audio/flac")), Some("flac"));
        assert_eq!(Player::lavf_format(Some("FLAC")), Some("flac"));
        assert_eq!(Player::lavf_format(Some("hls")), Some("hls"));
        assert_eq!(
            Player::lavf_format(Some("application/dash+xml")),
            Some("dash")
        );
        // Progressive codecs mpv probes on its own: never force a demuxer.
        assert_eq!(Player::lavf_format(Some("audio/mpeg")), None);
        assert_eq!(Player::lavf_format(Some("audio/mp4")), None);
        assert_eq!(Player::lavf_format(None), None);
    }

    #[tokio::test]
    async fn demo_poll_reports_eof_at_duration() {
        let mut p = Player::new("mpv".into(), 80, true);
        p.load("file:///tone.flac", &Default::default(), None)
            .await
            .unwrap();
        assert!(!p.eof_reached);
        p.position_secs = 210.0;
        p.poll().await;
        assert!(p.eof_reached);
        assert_eq!(p.state, PlayState::Stopped);
        // Space (toggle) at EOF restarts the track.
        p.toggle().await.unwrap();
        assert_eq!(p.state, PlayState::Playing);
        assert_eq!(p.position_secs, 0.0);
        assert!(!p.eof_reached);
    }

    #[tokio::test]
    async fn demo_stop_then_toggle_stays_stopped() {
        let mut p = Player::new("mpv".into(), 80, true);
        // Toggle with nothing ever loaded must not invent a Playing state.
        p.toggle().await.unwrap();
        assert_eq!(p.state, PlayState::Stopped);
        p.load("file:///tone.flac", &Default::default(), None)
            .await
            .unwrap();
        assert_eq!(p.state, PlayState::Playing);
        p.stop().await.unwrap();
        assert_eq!(p.state, PlayState::Stopped);
        assert!(p.current_url.is_none());
        p.toggle().await.unwrap();
        assert_eq!(p.state, PlayState::Stopped);
    }

    #[tokio::test]
    #[ignore = "needs libmpv and /tmp/spec_test/tone.flac fixture (6s sine)"]
    async fn live_toggle_at_eof_restarts_track() {
        // Regression: toggle at EOF used to seek 0 in mpv's idle state
        // (the file is unloaded at EOF with keep-open=no), mirror an
        // optimistic Playing, then fall back to a dead Stopped with eof
        // cleared — repeat-one reported success while nothing played and
        // Space could not revive it. The EOF branch now reloads the same
        // stream and only reports Playing once the demuxer delivers.
        let mut p = Player::new("mpv".into(), 80, false);
        p.load("file:///tmp/spec_test/tone.flac", &Default::default(), None)
            .await
            .expect("load fixture");
        let start = Instant::now();
        while !p.eof_reached && start.elapsed() < Duration::from_secs(15) {
            p.poll().await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(p.eof_reached, "EOF not detected (state={:?})", p.state);

        p.toggle().await.expect("toggle at EOF reloads the stream");
        assert_eq!(p.state, PlayState::Playing);
        assert!(!p.eof_reached);

        // Playback must really advance, not just claim to.
        let pos0 = p.position_secs;
        let start = Instant::now();
        while p.position_secs <= pos0 + 0.2 && start.elapsed() < Duration::from_secs(5) {
            p.poll().await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            p.position_secs > 0.2,
            "position did not advance after EOF restart: {}",
            p.position_secs
        );
        assert_eq!(p.state, PlayState::Playing);
        p.quit_daemon().await;
    }

    #[tokio::test]
    #[ignore = "needs libmpv and /tmp/spec_test/tone.flac fixture (6s sine)"]
    async fn live_eof_detected_at_end_of_file() {
        // Real embedded libmpv (--no-config): at EOF mpv unloads to idle
        // and time-pos/eof-reached become unavailable — the EndFile(EOF)
        // event must still surface EOF so autoplay can advance. This was
        // the "next track stays stopped" bug.
        let mut p = Player::new("mpv".into(), 80, false);
        p.load("file:///tmp/spec_test/tone.flac", &Default::default(), None)
            .await
            .expect("load fixture");
        let start = Instant::now();
        loop {
            p.poll().await;
            if p.eof_reached {
                break;
            }
            if start.elapsed() > Duration::from_secs(20) {
                panic!(
                    "EOF not detected (state={:?}, pos={}, dur={:?}, url={:?})",
                    p.state, p.position_secs, p.duration_secs, p.current_url
                );
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(p.state, PlayState::Stopped);
        p.quit_daemon().await;
    }

    #[tokio::test]
    #[ignore = "needs libmpv and /tmp/spec_test/audio_no_ext fixture (extensionless FLAC copy)"]
    async fn live_load_extensionless_flac_with_hint() {
        // The per-file `demuxer-lavf-format=flac` loadfile option must be
        // accepted by libmpv's command parsing; duration appears as soon
        // as the demuxer opens the extensionless stream.
        let mut p = Player::new("mpv".into(), 80, false);
        p.load(
            "file:///tmp/spec_test/audio_no_ext",
            &Default::default(),
            Some("flac"),
        )
        .await
        .expect("load extensionless FLAC with hint");
        assert_eq!(p.state, PlayState::Playing);
        assert!(
            p.duration_secs.is_some_and(|d| d > 1.0),
            "duration after load: {:?}",
            p.duration_secs
        );
        p.quit_daemon().await;
    }
}
