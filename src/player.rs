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
use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv};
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

// ---------------------------------------------------------------------------
// Backend thread: owns the libmpv handle and nothing else touches it.
// ---------------------------------------------------------------------------

struct BackendCfg {
    volume: u8,
    log_file: PathBuf,
    /// Clone of the command sender, handed to mpv's wakeup callback.
    wakeup_tx: UnboundedSender<Cmd>,
}

/// Mirror of the player state as seen by the backend thread. Updated from
/// mpv events (mostly observed-property changes), pushed to the UI side as
/// `Snapshot`s whenever it changes.
#[derive(Debug)]
struct Mirror {
    file_loaded: bool,
    paused: bool,
    position_secs: f64,
    /// Last duration mpv reported. Preserved across EOF unload (mpv may
    /// stop answering `duration` in idle): the footer and end-of-track
    /// logic both need it; load/stop clear it explicitly.
    duration_secs: Option<f64>,
    eof_reached: bool,
    endfile_reason: Option<libmpv2_sys::mpv_end_file_reason>,
    last_event_error: Option<String>,
    last_sent: Option<Snapshot>,
}

impl Mirror {
    fn new() -> Self {
        Self {
            file_loaded: false,
            paused: false,
            position_secs: 0.0,
            duration_secs: None,
            eof_reached: false,
            endfile_reason: None,
            last_event_error: None,
            last_sent: None,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            state: if !self.file_loaded || self.eof_reached {
                PlayState::Stopped
            } else if self.paused {
                PlayState::Paused
            } else {
                PlayState::Playing
            },
            position_secs: self.position_secs,
            duration_secs: self.duration_secs,
            eof_reached: self.eof_reached,
        }
    }

    /// Push a snapshot if it changed. Returns false when the UI side is
    /// gone (channel closed) — the backend thread then exits.
    fn push(&mut self, evt_tx: &UnboundedSender<Snapshot>) -> bool {
        let snap = self.snapshot();
        if self.last_sent.as_ref() == Some(&snap) {
            return true;
        }
        self.last_sent = Some(snap.clone());
        evt_tx.send(snap).is_ok()
    }
}

/// Last lines of the mpv log, for actionable error messages.
fn log_tail(log_file: &std::path::Path, n: usize) -> String {
    let txt = std::fs::read_to_string(log_file).unwrap_or_default();
    let lines: Vec<&str> = txt.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return format!("(no mpv log yet at {})", log_file.display());
    }
    lines
        .iter()
        .rev()
        .take(n)
        .rev()
        .map(|s| s.trim().chars().take(220).collect::<String>())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn backend_main(
    mut cmd_rx: UnboundedReceiver<Cmd>,
    evt_tx: UnboundedSender<Snapshot>,
    cfg: BackendCfg,
) {
    let log_path = cfg.log_file.to_string_lossy().into_owned();
    let volume = cfg.volume as i64;
    // Fully headless, deterministic config: `config=no` keeps the user's
    // interactive mpv.conf (uosc scripts, keep-open, loop settings, …)
    // out — a keep-open config makes mpv loop/pause at EOF instead of
    // ending the track, which silently breaks autoplay-next. Diagnostics
    // still go to the log file (`msg-level=all=warn`).
    let init_result = Mpv::with_initializer(|init| {
        for (name, value) in [
            ("config", "no"),
            ("vo", "null"),
            ("audio-display", "no"),
            ("force-window", "no"),
            ("input-default-bindings", "no"),
            ("input-cursor", "no"),
            ("resume-playback", "no"),
            ("audio-pitch-correction", "yes"),
            ("loop-file", "no"),
            ("loop-playlist", "no"),
            ("keep-open", "no"),
            ("osd-level", "0"),
            // Streams are resolved by the providers (yt-dlp fallback lives
            // there, not in mpv): without this, a failed direct load makes
            // mpv's ytdl_hook spawn yt-dlp on the same URL — a slow,
            // confusing second failure that masks the real error in the
            // log tail shown to the user.
            ("ytdl", "no"),
            ("msg-level", "all=warn"),
            ("log-file", log_path.as_str()),
        ] {
            let _ = init.set_option(name, value);
        }
        Ok::<(), libmpv2::Error>(())
    });
    let (mut mpv_opt, init_error): (Option<Mpv>, Option<String>) = match init_result {
        Ok(m) => (Some(m), None),
        Err(e) => {
            tracing::warn!("cannot initialize libmpv: {e}");
            (
                None,
                Some(format!(
                    "cannot initialize libmpv: {e} (install libmpv — the `mpv` package \
                     provides it on Linux; on Windows ship libmpv-2.dll next to \
                     tuitone.exe — or use --no-player)"
                )),
            )
        }
    };

    let mut mirror = Mirror::new();
    if let Some(mpv) = mpv_opt.as_mut() {
        // mpv calls this from its own threads whenever events arrive;
        // posting a Wakeup command is all it may do (never block there).
        let wakeup_tx = cfg.wakeup_tx.clone();
        mpv.set_wakeup_callback(move || {
            let _ = wakeup_tx.send(Cmd::Wakeup);
        });
        let _ = mpv.set_property("volume", volume);
        let _ = mpv.set_property("vid", "no");
        for ev in [
            libmpv2::events::mpv_event_id::StartFile,
            libmpv2::events::mpv_event_id::FileLoaded,
            libmpv2::events::mpv_event_id::EndFile,
            libmpv2::events::mpv_event_id::PlaybackRestart,
            libmpv2::events::mpv_event_id::Shutdown,
        ] {
            let _ = mpv.enable_event(ev);
        }
        // Event-driven state: these fire on change instead of being polled.
        let _ = mpv.observe_property("time-pos", Format::Double, 1);
        let _ = mpv.observe_property("duration", Format::Double, 1);
        let _ = mpv.observe_property("pause", Format::Flag, 1);
        let _ = mpv.observe_property("eof-reached", Format::Flag, 1);
    }

    // Blocking receive on a plain OS thread (no runtime context here, so
    // `blocking_recv` is legal). Wakeup commands keep it responsive to
    // mpv events without any polling timeout.
    while let Some(cmd) = cmd_rx.blocking_recv() {
        let Some(mpv) = mpv_opt.as_ref() else {
            // Initialization failed: answer what we can, stay alive for Shutdown.
            match cmd {
                Cmd::EnsureStarted { reply } => {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        "{}",
                        init_error.as_deref().unwrap_or("libmpv unavailable")
                    )));
                }
                Cmd::Load { reply, .. } | Cmd::Toggle { reply } | Cmd::SetPaused { reply, .. } => {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        "{}",
                        init_error.as_deref().unwrap_or("libmpv unavailable")
                    )));
                }
                Cmd::Seek { reply, .. }
                | Cmd::SeekTo { reply, .. }
                | Cmd::SetVolume { reply, .. } => {
                    let _ = reply.send(Err(anyhow::anyhow!(
                        "{}",
                        init_error.as_deref().unwrap_or("libmpv unavailable")
                    )));
                }
                Cmd::Shutdown { reply } => {
                    let _ = reply.send(());
                    break;
                }
                Cmd::Stop | Cmd::Wakeup => {}
            }
            continue;
        };

        match cmd {
            Cmd::Wakeup => {
                if !drain_events(mpv, &mut mirror, &evt_tx) {
                    break;
                }
            }
            Cmd::EnsureStarted { reply } => {
                let _ = reply.send(Ok(()));
            }
            Cmd::Load {
                url,
                headers,
                lavf,
                reply,
            } => {
                let r = backend_load(
                    mpv,
                    &mut mirror,
                    &evt_tx,
                    &url,
                    &headers,
                    lavf,
                    &cfg.log_file,
                );
                let _ = reply.send(r);
            }
            Cmd::Toggle { reply } => {
                let r = backend_toggle(mpv, &mut mirror, &evt_tx);
                let _ = reply.send(r);
            }
            Cmd::SetPaused { paused, reply } => {
                let r = backend_set_paused(mpv, &mut mirror, &evt_tx, paused);
                let _ = reply.send(r);
            }
            Cmd::Stop => {
                let _ = mpv.command("stop", &[]);
                mirror.file_loaded = false;
                mirror.paused = false;
                mirror.position_secs = 0.0;
                mirror.duration_secs = None;
                mirror.eof_reached = false;
                mirror.endfile_reason = None;
                if !mirror.push(&evt_tx) {
                    break;
                }
            }
            Cmd::Seek { delta, reply } => {
                let r = mpv
                    .command("seek", &[&delta.to_string(), "relative"])
                    .map_err(anyhow::Error::from);
                let _ = reply.send(r);
            }
            Cmd::SeekTo { pos, reply } => {
                let r = mpv
                    .command("seek", &[&pos.to_string(), "absolute"])
                    .map_err(anyhow::Error::from);
                let _ = reply.send(r);
            }
            Cmd::SetVolume { volume, reply } => {
                let r = mpv
                    .set_property("volume", i64::from(volume))
                    .map_err(anyhow::Error::from);
                let _ = reply.send(r);
            }
            Cmd::Shutdown { reply } => {
                let _ = reply.send(());
                break;
            }
        }
    }
    // mpv_opt (and its wakeup callback) drop here, on this thread.
}

/// Drain all queued mpv events without blocking. Returns false when the
/// UI side has gone away.
fn drain_events(mpv: &Mpv, mirror: &mut Mirror, evt_tx: &UnboundedSender<Snapshot>) -> bool {
    loop {
        match mpv.wait_event(0.0) {
            None => return true,
            Some(r) => {
                if !handle_event(mpv, mirror, evt_tx, r) {
                    return false;
                }
            }
        }
    }
}

/// Apply one mpv event to the mirror and push a snapshot if anything
/// changed. Returns false when the UI side has gone away.
fn handle_event(
    mpv: &Mpv,
    m: &mut Mirror,
    evt_tx: &UnboundedSender<Snapshot>,
    r: libmpv2::Result<Event<'_>>,
) -> bool {
    use libmpv2::mpv_end_file_reason as efr;
    match r {
        Err(e) => {
            // libmpv2 surfaces EndFile-with-error (and utf8 failures) here.
            tracing::debug!("libmpv event error: {e}");
            m.last_event_error = Some(e.to_string());
        }
        Ok(Event::PropertyChange { name, change, .. }) => match (name, change) {
            ("time-pos", PropertyData::Double(v)) => {
                m.file_loaded = true;
                m.position_secs = v;
            }
            ("time-pos", PropertyData::None) => {
                m.file_loaded = false;
            }
            // Preserve the last known duration: at EOF in idle mpv stops
            // reporting one, and footer/end-of-track logic needs it.
            ("duration", PropertyData::Double(v)) => {
                m.duration_secs = Some(v);
            }
            ("pause", PropertyData::Flag(b)) => {
                m.paused = b;
            }
            ("eof-reached", PropertyData::Flag(b)) => {
                m.eof_reached = b;
            }
            _ => {}
        },
        Ok(Event::StartFile) => {
            m.file_loaded = true;
            m.eof_reached = false;
            m.position_secs = 0.0;
            m.duration_secs = None;
            m.endfile_reason = None;
            m.last_event_error = None;
        }
        Ok(Event::FileLoaded) => {
            m.file_loaded = true;
        }
        Ok(Event::EndFile(reason)) => {
            m.file_loaded = false;
            m.endfile_reason = Some(reason);
            if reason == efr::Eof || reason == efr::Error {
                // The autoplay edge. Position/duration stay preserved so
                // the footer still shows the finished track.
                m.eof_reached = true;
            } else if reason == efr::Stop {
                m.eof_reached = false;
            }
        }
        Ok(Event::PlaybackRestart) => refresh(mpv, m),
        Ok(Event::Shutdown) => {
            m.file_loaded = false;
        }
        Ok(_) => {}
    }
    m.push(evt_tx)
}

/// Synchronous property refresh, used at moments the event stream is
/// known to be settled (playback restart after a seek, end of the load
/// probe) — never in steady state. Only the f64 properties are read
/// synchronously: `pause`/`eof-reached` are already mirrored from their
/// observed-property events, and libmpv2's `bool` getter is unsound
/// (it reads into a 1-byte slot while mpv writes a C int for FLAG).
fn refresh(mpv: &Mpv, m: &mut Mirror) {
    if let Ok(p) = mpv.get_property::<f64>("time-pos") {
        m.file_loaded = true;
        m.position_secs = p;
    }
    if let Ok(d) = mpv.get_property::<f64>("duration") {
        m.duration_secs = Some(d);
    }
}

/// Set `http-header-fields` (a string-list property) via mpv_node FFI —
/// the safe libmpv2 API has no string-list setter. An empty map clears
/// the list, exactly like sending an empty array over the old IPC.
fn set_headers(mpv: &Mpv, headers: &HashMap<String, String>) {
    use libmpv2_sys::{
        mpv_format_MPV_FORMAT_NODE, mpv_format_MPV_FORMAT_NODE_ARRAY, mpv_format_MPV_FORMAT_STRING,
        mpv_node, mpv_node__bindgen_ty_1, mpv_node_list, mpv_set_property,
    };
    use std::ffi::{c_void, CString};
    let values: Vec<CString> = headers
        .iter()
        .map(|(k, v)| CString::new(format!("{k}: {v}")).unwrap_or_default())
        .collect();
    let mut nodes: Vec<mpv_node> = values
        .iter()
        .map(|s| mpv_node {
            u: mpv_node__bindgen_ty_1 {
                string: s.as_ptr().cast_mut(),
            },
            format: mpv_format_MPV_FORMAT_STRING,
        })
        .collect();
    let mut list = mpv_node_list {
        num: nodes.len() as std::os::raw::c_int,
        values: if nodes.is_empty() {
            std::ptr::null_mut()
        } else {
            nodes.as_mut_ptr()
        },
        keys: std::ptr::null_mut(),
    };
    let mut node = mpv_node {
        u: mpv_node__bindgen_ty_1 { list: &mut list },
        format: mpv_format_MPV_FORMAT_NODE_ARRAY,
    };
    let name = CString::new("http-header-fields").expect("static name");
    let rc = unsafe {
        mpv_set_property(
            mpv.ctx.as_ptr(),
            name.as_ptr(),
            mpv_format_MPV_FORMAT_NODE,
            &mut node as *mut mpv_node as *mut c_void,
        )
    };
    if rc < 0 {
        tracing::debug!("setting http-header-fields failed (mpv error {rc})");
    }
}

fn backend_load(
    mpv: &Mpv,
    m: &mut Mirror,
    evt_tx: &UnboundedSender<Snapshot>,
    url: &str,
    headers: &HashMap<String, String>,
    lavf: Option<&'static str>,
    log_file: &std::path::Path,
) -> Result<Snapshot> {
    // `pause` is a global property that survives loadfile: a track picked
    // while paused (Space/media key) would otherwise load paused and sit
    // at 0:00 looking stopped. Always start the new file playing — pause
    // is a transport state for the *current* track, not an instruction
    // for the next one.
    let _ = mpv.set_property("pause", false);
    let _ = mpv.set_property("vo", "null");
    let _ = mpv.set_property("vid", "no");
    set_headers(mpv, headers);

    m.file_loaded = false;
    m.paused = false;
    m.position_secs = 0.0;
    m.duration_secs = None;
    m.eof_reached = false;
    m.endfile_reason = None;
    m.last_event_error = None;

    // Per-file demuxer override for extensionless DASH/HLS/FLAC URLs
    // (probing alone often fails on those); fall back to plain loadfile
    // when this mpv rejects the options argument.
    let loaded = match lavf {
        Some(fmt) => {
            let opt = format!("demuxer-lavf-format={fmt}");
            match mpv.command("loadfile", &[url, "replace", "-1", &opt]) {
                Ok(()) => Ok(()),
                Err(e) => {
                    tracing::debug!("loadfile with demuxer option failed ({e}); retrying plain");
                    mpv.command("loadfile", &[url, "replace"])
                }
            }
        }
        None => mpv.command("loadfile", &[url, "replace"]),
    };
    loaded.map_err(anyhow::Error::from).with_context(|| {
        format!(
            "libmpv rejected loadfile for {url}: {}",
            log_tail(log_file, 6)
        )
    })?;

    // Wait for first signs of life: a manifest/playlist can load fine and
    // then die on 403 segments, DRM or a wrong demuxer. Catch instant
    // death loudly (so the app can fall through to the next provider),
    // but never block long: on timeout assume buffering and let playback
    // continue — snapshots will surface a later stall.
    use libmpv2::mpv_end_file_reason as efr;
    let start = Instant::now();
    loop {
        if let Some(r) = mpv.wait_event(0.25) {
            if !handle_event(mpv, m, evt_tx, r) {
                anyhow::bail!("libmpv backend UI channel closed during load");
            }
        }
        if m.position_secs > 0.05 || m.duration_secs.is_some_and(|d| d > 0.0) {
            break;
        }
        // Duration shows up as soon as the manifest is parsed, well before
        // the first audible frame — good enough above. EOF / a loadfile
        // error event before either shows is instant death.
        let died = m.eof_reached
            || matches!(m.endfile_reason, Some(r) if r == efr::Eof || r == efr::Error)
            || m.last_event_error.is_some();
        if died {
            anyhow::bail!(
                "libmpv stopped immediately (EOF/unsupported/DRM?): {}",
                log_tail(log_file, 8)
            );
        }
        if start.elapsed() > Duration::from_secs(5) {
            let count = mpv.get_property::<i64>("playlist-count").unwrap_or(0);
            if count == 0 {
                anyhow::bail!(
                    "libmpv playlist empty after load: {}",
                    log_tail(log_file, 8)
                );
            }
            tracing::debug!("stream slow to start, continuing optimistically");
            break;
        }
    }
    refresh(mpv, m);
    let _ = m.push(evt_tx);
    Ok(m.snapshot())
}

fn backend_toggle(
    mpv: &Mpv,
    m: &mut Mirror,
    evt_tx: &UnboundedSender<Snapshot>,
) -> Result<Snapshot> {
    if m.eof_reached {
        // Unpausing at EOF does nothing in mpv; restart the file.
        let _ = mpv.command("seek", &["0", "absolute"]);
        let _ = mpv.set_property("pause", false);
        m.eof_reached = false;
        m.position_secs = 0.0;
        m.paused = false;
        m.file_loaded = true;
    } else if m.file_loaded {
        // The mirror's `paused` is kept current by the observed pause
        // property; see `refresh` for why bool is never read back.
        let paused = m.paused;
        mpv.set_property("pause", !paused)
            .map_err(anyhow::Error::from)?;
        m.paused = !paused;
    }
    let _ = m.push(evt_tx);
    Ok(m.snapshot())
}

fn backend_set_paused(
    mpv: &Mpv,
    m: &mut Mirror,
    evt_tx: &UnboundedSender<Snapshot>,
    paused: bool,
) -> Result<Snapshot> {
    mpv.set_property("pause", paused)
        .map_err(anyhow::Error::from)?;
    if m.file_loaded {
        m.paused = paused;
    }
    let _ = m.push(evt_tx);
    Ok(m.snapshot())
}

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
