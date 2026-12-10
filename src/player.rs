//! Headless audio backend: mpv as a background daemon (JSON IPC).
//!
//! The player NEVER opens a window:
//! `--vo=null --audio-display=no --force-window=no --no-video` plus
//! `--really-quiet --no-terminal --osd-level=0`, stdio fully nulled.
//! A `--no-player` demo mode exists for UI testing without audio.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// IPC endpoint used to talk to the mpv daemon.
///
/// Unix gets a temporary socket file; Windows gets a named pipe (mpv supports
/// `\\.\pipe\...` for `--input-ipc-server`). The PID keeps concurrent tuitone
/// instances from colliding.
fn ipc_endpoint() -> PathBuf {
    #[cfg(unix)]
    {
        std::env::temp_dir().join(format!("tuitone-mpv-{}.sock", std::process::id()))
    }
    #[cfg(windows)]
    {
        PathBuf::from(format!(r"\\.\pipe\tuitone-mpv-{}", std::process::id()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

pub struct Player {
    mpv_bin: PathBuf,
    socket: PathBuf,
    log_file: PathBuf,
    child: Option<tokio::process::Child>,
    volume: u8,
    pub state: PlayState,
    pub position_secs: f64,
    pub duration_secs: Option<f64>,
    /// mpv reported end-of-file for the loaded file (edge the autoplay
    /// logic fires on; cleared by load/stop/seeking away from the end).
    pub eof_reached: bool,
    /// Whether the previous poll still saw a loaded file. mpv at EOF
    /// either reports `eof-reached` (keep-open style) or unloads to
    /// idle and stops answering time-pos/duration at all — the
    /// loaded→unloaded transition at the end is EOF in that mode.
    prev_file_loaded: bool,
    pub current_url: Option<String>,
    demo: bool,
    /// Wall-clock of the previous poll (demo mode advances in real time).
    last_tick: std::time::Instant,
}

impl Player {
    pub fn new(mpv_bin: String, volume: u8, demo: bool) -> Self {
        // On Windows the release binary embeds mpv.exe; resolve that before
        // mpv is spawned. Demo mode must not unpack 100+ MB for nothing.
        let mpv_bin = if demo {
            mpv_bin
        } else {
            crate::bundled::resolve_mpv_binary(&mpv_bin)
        };
        let sock = ipc_endpoint();
        let log = crate::config::cache_dir().join("mpv.log");
        Self {
            mpv_bin: PathBuf::from(mpv_bin),
            socket: sock,
            log_file: log,
            child: None,
            volume,
            state: PlayState::Stopped,
            position_secs: 0.0,
            duration_secs: None,
            eof_reached: false,
            prev_file_loaded: false,
            current_url: None,
            demo,
            last_tick: std::time::Instant::now(),
        }
    }

    /// Fully headless mpv flags. No window, no OSD, no terminal output.
    /// Diagnostics still go to the log file (`--msg-level=all=warn`).
    fn mpv_args(&self) -> Vec<String> {
        vec![
            // Deterministic headless backend: the user's interactive
            // mpv.conf (uosc scripts, keep-open, loop settings, …) must
            // not leak into the daemon — a keep-open config makes mpv
            // loop/pause at EOF instead of ending the track, which
            // silently breaks autoplay-next.
            "--no-config".into(),
            "--idle=yes".into(),
            "--no-video".into(),
            "--vo=null".into(),
            "--audio-display=no".into(),
            "--force-window=no".into(),
            "--no-terminal".into(),
            "--msg-level=all=warn".into(),
            format!("--log-file={}", self.log_file.display()),
            "--osd-level=0".into(),
            "--no-input-default-bindings".into(),
            "--no-input-cursor".into(),
            "--no-resume-playback".into(),
            "--audio-pitch-correction=yes".into(),
            format!("--input-ipc-server={}", self.socket.display()),
            format!("--volume={}", self.volume),
        ]
    }

    pub async fn ensure_started(&mut self) -> Result<()> {
        if self.demo {
            return Ok(());
        }
        // Reap a dead daemon instead of trusting the stale handle forever:
        // a crashed mpv must be respawned on the next load, not error every
        // subsequent command until the whole app restarts.
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.child = None;
                self.current_url = None;
                self.state = PlayState::Stopped;
            }
        }
        if self.child.is_some() {
            return Ok(());
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
        // Fresh diagnostics per session so `mpv.log` tail always matches this run.
        if let Some(parent) = self.log_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&self.log_file);
        let mut cmd = tokio::process::Command::new(&self.mpv_bin);
        cmd.args(self.mpv_args());
        // Fully detached: no window, no console, no pipes leaking into the TUI.
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: never flash a console window on Windows.
            cmd.creation_flags(0x08000000);
        }
        // Keep the daemon quiet even if the binary ignores flags.
        cmd.env("MPV_VERBOSE", "no");
        let child = cmd.spawn().with_context(|| {
            format!(
                "cannot start mpv at {} (install mpv or use --no-player)",
                self.mpv_bin.display()
            )
        })?;
        self.child = Some(child);
        // Wait until the IPC endpoint accepts connections. A named pipe has no
        // filesystem entry to poll, so try a real connection instead.
        let mut connected = false;
        for _ in 0..100 {
            if self.connect().await.is_ok() {
                connected = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if !connected {
            tracing::warn!(
                "mpv IPC did not become ready at {} (is mpv installed?)",
                self.socket.display()
            );
        }
        // Force audio-only just in case.
        let _ = self.cmd(json!(["set_property", "vo", "null"])).await;
        // Belt and braces against any config still in effect: never
        // loop, never keep the finished file open at EOF.
        let _ = self.cmd(json!(["set_property", "loop-file", "no"])).await;
        let _ = self
            .cmd(json!(["set_property", "loop-playlist", "no"]))
            .await;
        let _ = self.cmd(json!(["set_property", "keep-open", false])).await;
        let _ = self
            .cmd(json!(["set_property", "force-window", false]))
            .await;
        let _ = self
            .cmd(json!(["set_property", "audio-display", false]))
            .await;
        Ok(())
    }

    /// Connect to mpv's IPC endpoint (Unix socket or Windows named pipe).
    #[cfg(unix)]
    async fn connect(&self) -> Result<tokio::net::UnixStream> {
        tokio::net::UnixStream::connect(&self.socket)
            .await
            .with_context(|| format!("no connection to mpv IPC at {}", self.socket.display()))
    }

    #[cfg(windows)]
    async fn connect(&self) -> Result<tokio::net::windows::named_pipe::NamedPipeClient> {
        use tokio::net::windows::named_pipe::ClientOptions;
        ClientOptions::new()
            .open(&self.socket)
            .with_context(|| format!("no connection to mpv IPC pipe {}", self.socket.display()))
    }

    async fn cmd(&self, command: Value) -> Result<Value> {
        let mut s = self.connect().await?;
        // request_id matching (like cmd_batch): async event lines can
        // arrive before the reply, and taking the first line misread
        // events as command results (e.g. a phantom `pause=false`).
        let mut msg = serde_json::to_string(&json!({"command": command, "request_id": 1}))?;
        msg.push('\n');
        s.write_all(msg.as_bytes()).await?;
        let mut r = BufReader::new(s);
        // A wedged daemon must fail fast, never freeze the event loop.
        for _ in 0..32 {
            let mut line = String::new();
            let n = tokio::time::timeout(std::time::Duration::from_secs(2), r.read_line(&mut line))
                .await
                .context("mpv IPC timeout waiting for reply")??;
            if n == 0 {
                anyhow::bail!("mpv IPC closed connection");
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("request_id").and_then(|x| x.as_u64()) == Some(1) {
                    return Ok(v);
                }
            }
        }
        anyhow::bail!("mpv IPC: reply not found")
    }

    /// Run several commands over ONE IPC connection, matched back by
    /// `request_id`. Polling used to open a fresh socket connection per
    /// property (4 connections × 5/second); mpv answers pipelined
    /// requests on the same connection in order, and the ids make the
    /// matching robust against any stray/event lines in between.
    /// Returns one reply per command, in order (`Null` on failure).
    async fn cmd_batch(&self, commands: &[Value]) -> Vec<Value> {
        let missing = vec![Value::Null; commands.len()];
        let mut s = match self.connect().await {
            Ok(s) => s,
            Err(_) => return missing,
        };
        let mut out = String::new();
        for (i, c) in commands.iter().enumerate() {
            let msg = json!({"command": c, "request_id": i + 1});
            out.push_str(&serde_json::to_string(&msg).unwrap_or_default());
            out.push('\n');
        }
        if s.write_all(out.as_bytes()).await.is_err() {
            return missing;
        }
        let mut r = BufReader::new(s);
        let mut by_id: std::collections::HashMap<usize, Value> = std::collections::HashMap::new();
        // Cap the lines read so a misbehaving daemon can never wedge us.
        let cap = commands.len() * 4 + 16;
        for _ in 0..cap {
            if by_id.len() >= commands.len() {
                break;
            }
            let mut line = String::new();
            // Per-read deadline: the line cap bounds count, not waiting.
            match tokio::time::timeout(std::time::Duration::from_secs(2), r.read_line(&mut line))
                .await
            {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                Ok(Ok(_)) => {}
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if let Some(id) = v.get("request_id").and_then(|x| x.as_u64()) {
                    by_id.insert(id as usize, v);
                }
            }
        }
        (1..=commands.len())
            .map(|i| by_id.remove(&i).unwrap_or(Value::Null))
            .collect()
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

    /// Last lines of the mpv log, for actionable error messages.
    fn log_tail(&self, n: usize) -> String {
        let txt = std::fs::read_to_string(&self.log_file).unwrap_or_default();
        let lines: Vec<&str> = txt.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return format!("(no mpv log yet at {})", self.log_file.display());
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

    async fn loadfile(&self, url: &str, lavf: Option<&str>) -> Result<Value> {
        if let Some(fmt) = lavf {
            // Newer mpv accepts per-file options; fall back to plain loadfile
            // when the daemon rejects the options object.
            let r = self
                .cmd(json!(["loadfile", url, "replace", -1, {"demuxer-lavf-format": fmt}]))
                .await?;
            let err = r.get("error").and_then(|e| e.as_str()).unwrap_or("");
            if err == "success" {
                return Ok(r);
            }
            if err.to_lowercase().contains("invalid") || err.to_lowercase().contains("unknown") {
                return self.cmd(json!(["loadfile", url, "replace"])).await;
            }
            return Ok(r);
        }
        self.cmd(json!(["loadfile", url, "replace"])).await
    }

    pub async fn load(
        &mut self,
        url: &str,
        headers: &std::collections::HashMap<String, String>,
        format_hint: Option<&str>,
    ) -> Result<()> {
        if self.demo {
            self.current_url = Some(url.to_string());
            self.state = PlayState::Playing;
            self.position_secs = 0.0;
            self.duration_secs = Some(210.0);
            self.eof_reached = false;
            self.prev_file_loaded = true;
            return Ok(());
        }
        self.ensure_started().await?;
        // mpv's `pause` is a global property that survives loadfile: a
        // track picked while paused (Space/media key) would otherwise
        // load paused and sit at 0:00 looking stopped. Always start
        // the new file playing — pause is a transport state for the
        // *current* track, not an instruction for the next one.
        let _ = self.cmd(json!(["set_property", "pause", false])).await;
        // Keep it audio-only for every load (playlists from modules/YT are audio).
        let _ = self.cmd(json!(["set_property", "vo", "null"])).await;
        let _ = self.cmd(json!(["set_property", "vid", "no"])).await;
        if !headers.is_empty() {
            let hv: Vec<String> = headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let _ = self
                .cmd(json!(["set_property", "http-header-fields", hv]))
                .await;
        } else {
            let _ = self
                .cmd(json!(["set_property", "http-header-fields", []]))
                .await;
        }
        let lavf = Self::lavf_format(format_hint);
        let r = self.loadfile(url, lavf).await?;
        if r.get("error").and_then(|e| e.as_str()) != Some("success") {
            anyhow::bail!("mpv rejected loadfile: {r} | {}", self.log_tail(6));
        }
        self.position_secs = 0.0;
        self.duration_secs = None;
        self.eof_reached = false;
        self.prev_file_loaded = false;
        // Wait for first signs of life: a manifest/playlist can load fine and
        // then die on 403 segments, DRM or a wrong demuxer. Catch instant
        // death loudly (so the app can fall through to the next provider),
        // but never block the UI long: on timeout assume buffering and let
        // playback continue — `poll()` will surface a later stall.
        let start = std::time::Instant::now();
        loop {
            // One batched probe per iteration (was 3 connections × 4/s).
            let probe = self
                .cmd_batch(&[
                    json!(["get_property", "time-pos"]),
                    json!(["get_property", "duration"]),
                    json!(["get_property", "eof-reached"]),
                ])
                .await;
            let pos = probe
                .first()
                .and_then(|r| r.get("data"))
                .and_then(|d| d.as_f64());
            if pos.map(|p| p > 0.05).unwrap_or(false) {
                break;
            }
            // Duration shows up as soon as the manifest is parsed, well before
            // the first audible frame — good enough to stop blocking the UI.
            let dur = probe
                .get(1)
                .and_then(|r| r.get("data"))
                .and_then(|d| d.as_f64())
                .filter(|d| *d > 0.0);
            if let Some(d) = dur {
                self.duration_secs = Some(d);
                break;
            }
            let eof = probe
                .get(2)
                .and_then(|r| r.get("data"))
                .and_then(|d| d.as_bool())
                .unwrap_or(false);
            if eof {
                self.state = PlayState::Stopped;
                anyhow::bail!(
                    "mpv stopped immediately (EOF/unsupported/DRM?): {}",
                    self.log_tail(8)
                );
            }
            if start.elapsed() > std::time::Duration::from_secs(5) {
                let count = self
                    .cmd(json!(["get_property", "playlist-count"]))
                    .await
                    .ok()
                    .and_then(|r| r.get("data").and_then(|d| d.as_u64()))
                    .unwrap_or(0);
                if count == 0 {
                    anyhow::bail!("mpv playlist empty after load: {}", self.log_tail(8));
                }
                tracing::debug!("stream slow to start, continuing optimistically");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        self.current_url = Some(url.to_string());
        self.state = PlayState::Playing;
        self.prev_file_loaded = true;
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
        if self.eof_reached {
            // Unpausing at EOF does nothing in mpv; restart the file.
            let _ = self.cmd(json!(["seek", 0.0, "absolute"])).await;
            let _ = self.cmd(json!(["set_property", "pause", false])).await;
            self.eof_reached = false;
            self.state = PlayState::Playing;
            return Ok(());
        }
        if self.current_url.is_none() {
            // No file loaded (stopped / daemon died): toggling pause on an
            // idle mpv would flip our state to "Playing" over silence.
            self.state = PlayState::Stopped;
            return Ok(());
        }
        self.ensure_started().await?;
        let paused: bool = self
            .cmd(json!(["get_property", "pause"]))
            .await?
            .get("data")
            .and_then(|d| d.as_bool())
            .unwrap_or(false);
        let _ = self.cmd(json!(["set_property", "pause", !paused])).await?;
        self.state = if !paused {
            PlayState::Paused
        } else {
            PlayState::Playing
        };
        Ok(())
    }

    /// Explicit pause/resume (MPRIS Play/Pause must not toggle blindly).
    pub async fn set_paused(&mut self, paused: bool) -> Result<()> {
        if self.demo {
            self.state = match (paused, self.state.clone()) {
                (true, _) => PlayState::Paused,
                (false, PlayState::Stopped) => PlayState::Stopped,
                (false, _) => PlayState::Playing,
            };
            return Ok(());
        }
        if self.child.is_none() {
            return Ok(());
        }
        let _ = self.cmd(json!(["set_property", "pause", paused])).await?;
        self.state = if paused {
            PlayState::Paused
        } else if self.state == PlayState::Stopped {
            // Unpausing an idle (stopped) mpv does not restart the file;
            // the caller reloads the track when it wants Play-after-Stop.
            PlayState::Stopped
        } else {
            PlayState::Playing
        };
        Ok(())
    }

    pub async fn stop(&mut self) -> Result<()> {
        self.position_secs = 0.0;
        self.duration_secs = None;
        self.eof_reached = false;
        self.prev_file_loaded = false;
        // Forget the loaded URL too: callers gate resume/reload on
        // `current_url.is_none()`, and toggle() must not "play" silence.
        self.current_url = None;
        if self.demo {
            self.state = PlayState::Stopped;
            return Ok(());
        }
        if self.child.is_none() {
            return Ok(());
        }
        let _ = self.cmd(json!(["stop"])).await;
        self.state = PlayState::Stopped;
        Ok(())
    }

    pub async fn quit_daemon(&mut self) {
        if self.child.is_none() {
            return;
        }
        let _ = self.cmd(json!(["quit"])).await;
        if let Some(mut c) = self.child.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c.wait()).await;
            // Force-kill if it lingers; never leave a window/process behind.
            let _ = c.kill().await;
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket);
    }

    pub async fn seek(&mut self, delta: f64) -> Result<()> {
        if self.demo {
            self.position_secs = (self.position_secs + delta).max(0.0);
            if self.duration_secs.is_some_and(|d| self.position_secs < d) {
                self.eof_reached = false;
            }
            return Ok(());
        }
        let _ = self.cmd(json!(["seek", delta, "relative"])).await?;
        Ok(())
    }

    /// Absolute seek (MPRIS `SetPosition`).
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
        let _ = self.cmd(json!(["seek", pos_secs, "absolute"])).await?;
        Ok(())
    }

    pub async fn set_volume(&mut self, v: u8) -> Result<()> {
        self.volume = v.min(130);
        if self.demo {
            return Ok(());
        }
        if self.child.is_some() {
            let _ = self
                .cmd(json!(["set_property", "volume", self.volume]))
                .await?;
        }
        Ok(())
    }

    /// Poll position/duration — called on every UI tick.
    pub async fn poll(&mut self) {
        if self.demo {
            let now = std::time::Instant::now();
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
            self.prev_file_loaded = self.current_url.is_some();
            return;
        }
        if self.child.is_none() {
            return;
        }
        // All four properties over a single IPC connection (see cmd_batch).
        let r = self
            .cmd_batch(&[
                json!(["get_property", "time-pos"]),
                json!(["get_property", "duration"]),
                json!(["get_property", "pause"]),
                json!(["get_property", "eof-reached"]),
            ])
            .await;
        if let Some(p) = r
            .first()
            .and_then(|x| x.get("data"))
            .and_then(|d| d.as_f64())
        {
            self.position_secs = p;
        }
        // Preserve the last known duration when mpv stops reporting one
        // (at EOF in idle it may vanish): the footer and the end-of-track
        // logic both need it, and load()/stop() clear it explicitly.
        if let Some(d) = r
            .get(1)
            .and_then(|x| x.get("data"))
            .and_then(|d| d.as_f64())
        {
            self.duration_secs = Some(d);
        }
        // `pause=false` is also mpv's answer when idle with no file
        // loaded; only trust it while a file is actually present, or a
        // stopped player would spuriously flip back to "Playing".
        let file_loaded = r
            .first()
            .and_then(|x| x.get("data"))
            .and_then(|d| d.as_f64())
            .is_some();
        if file_loaded {
            if let Some(paused) = r
                .get(2)
                .and_then(|x| x.get("data"))
                .and_then(|d| d.as_bool())
            {
                self.state = if paused {
                    PlayState::Paused
                } else {
                    PlayState::Playing
                };
            }
        }
        // Detect end of file (the autoplay edge). Two mpv shapes:
        // keep-open style reports eof-reached=true; plain idle style
        // unloads the file at EOF and time-pos/duration/eof-reached
        // all become unavailable. A loaded -> unloaded transition
        // while playing, with the preserved position at (or near)
        // the preserved duration, is EOF in that mode too. (Our own
        // stop()/load() reset state/position first, so they never
        // satisfy the near-end condition.)
        let eof_reported = r
            .get(3)
            .and_then(|x| x.get("data"))
            .and_then(|d| d.as_bool())
            .unwrap_or(false);
        let unloaded_at_end = self.prev_file_loaded
            && !file_loaded
            && self.state != PlayState::Stopped
            && self
                .duration_secs
                .is_some_and(|d| d > 0.0 && self.position_secs >= d - 2.0);
        self.eof_reached = eof_reported || unloaded_at_end;
        if self.eof_reached {
            self.state = PlayState::Stopped;
        }
        self.prev_file_loaded = file_loaded;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Best-effort: blocking kill is fine during teardown.
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
    }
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
    #[ignore = "needs mpv and /tmp/spec_test/tone.flac fixture (6s sine)"]
    async fn live_eof_detected_at_end_of_file() {
        // Real daemon (with --no-config): at EOF mpv unloads to idle
        // and time-pos/eof-reached become unavailable — poll() must
        // still surface EOF (loaded->unloaded at the end) so autoplay
        // can advance. This was the "next track stays stopped" bug.
        let mut p = Player::new("mpv".into(), 80, false);
        p.load("file:///tmp/spec_test/tone.flac", &Default::default(), None)
            .await
            .expect("load fixture");
        let start = std::time::Instant::now();
        loop {
            p.poll().await;
            if p.eof_reached {
                break;
            }
            if start.elapsed() > std::time::Duration::from_secs(20) {
                panic!(
                    "EOF not detected (state={:?}, pos={}, dur={:?}, loaded_prev={})",
                    p.state, p.position_secs, p.duration_secs, p.prev_file_loaded
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        assert_eq!(p.state, PlayState::Stopped);
        p.quit_daemon().await;
    }
}
