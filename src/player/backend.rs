//! Backend thread: owns the libmpv handle and nothing else touches it.
//!
//! Spawned by [`super::Player::ensure_started`]; talks to the async side
//! over the command/snapshot channels defined in `super`.

use super::{Cmd, PlayState, Snapshot};
use anyhow::{Context, Result};
use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub(super) struct BackendCfg {
    pub(super) volume: u8,
    pub(super) log_file: PathBuf,
    /// Clone of the command sender, handed to mpv's wakeup callback.
    pub(super) wakeup_tx: UnboundedSender<Cmd>,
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
    /// Stream most recently handed to `loadfile`, kept so an EOF toggle
    /// (repeat-one / Space) can reload it: at EOF mpv unloads the file
    /// (`keep-open=no`), so seek+unpause there restarts nothing.
    current_file: Option<LoadedFile>,
}

/// A stream as loaded into mpv: everything needed to reload it verbatim.
#[derive(Debug, Clone)]
struct LoadedFile {
    url: String,
    headers: HashMap<String, String>,
    lavf: Option<&'static str>,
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
            current_file: None,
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

pub(super) fn backend_main(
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
                let r = backend_toggle(mpv, &mut mirror, &evt_tx, &cfg.log_file);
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
                mirror.current_file = None;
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
    m.current_file = Some(LoadedFile {
        url: url.to_string(),
        headers: headers.clone(),
        lavf,
    });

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
    log_file: &std::path::Path,
) -> Result<Snapshot> {
    if m.eof_reached {
        // At EOF mpv has already unloaded the file (keep-open=no): a
        // seek-to-0 + unpause restarts nothing, and optimistically
        // mirroring "Playing" only held until the next time-pos=None
        // flipped it back to Stopped with eof cleared — a dead state
        // Space/repeat-one could never leave. Reload the same stream
        // instead; backend_load probes until the demuxer delivers
        // position/duration, so the snapshot it returns is truthful
        // (and a dead stream errors here, letting the app fall back to
        // a full provider re-resolve).
        if let Some(file) = m.current_file.clone() {
            return backend_load(
                mpv,
                m,
                evt_tx,
                &file.url,
                &file.headers,
                file.lavf,
                log_file,
            );
        }
        // No stream to reload (backend restarted mid-track): stay
        // truthfully Stopped at EOF rather than inventing playback.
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
