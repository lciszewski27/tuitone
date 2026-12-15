//! Discord Rich Presence: shows the current track on your Discord profile.
//!
//! Needs a Discord application Client ID (`discord.client_id` in config,
//! from https://discord.com/developers → Applications). Without it (or
//! without the Discord desktop client running) presence stays off and the
//! TUI is unaffected — all IPC runs on a background thread.
//!
//! The IPC client is implemented here directly instead of via the
//! `discord-rich-presence` crate: that crate's Windows backend opened
//! `\\?\pipe\discord-ipc-N`, a path form `CreateFile` rejects for named
//! pipes (the working form is `\\.\pipe\...`), so RPC never connected
//! on Windows. One framing/handshake implementation over a Unix socket
//! (Unix) or a named-pipe `File` (Windows) keeps both platforms alike.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Update sent from the TUI thread to the presence thread.
#[derive(Debug, Clone)]
pub enum PresenceMsg {
    NowPlaying {
        title: String,
        artist: String,
        album: Option<String>,
        /// `https://music.youtube.com/watch?v=…` — shown as a button.
        url: Option<String>,
        /// Track cover art (thumbnail URL). Discord renders external
        /// https URLs directly as the large image — no portal upload needed.
        cover_url: Option<String>,
        /// Unix seconds.
        start_epoch: i64,
        /// Unix seconds, when the duration is known.
        end_epoch: Option<i64>,
        paused: bool,
    },
    Clear,
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Start timestamps for a track at `position_secs` into it.
pub fn timestamps(position_secs: f64, duration_secs: Option<f64>) -> (i64, Option<i64>) {
    let now = now_epoch();
    let start = now.saturating_sub(position_secs.max(0.0) as i64);
    let end = duration_secs
        .filter(|d| *d > 0.0)
        .map(|d| start.saturating_add(d as i64));
    (start, end)
}

/// All IPC endpoints to probe: Unix socket files on Unix, named pipes on
/// Windows. Replicates discord-rich-presence's search (XDG_RUNTIME_DIR →
/// TMPDIR → TMP → TEMP, then /tmp), plus snap subpaths.
#[cfg(unix)]
fn ipc_candidates() -> Vec<std::path::PathBuf> {
    let mut bases: Vec<String> = Vec::new();
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(base) = std::env::var(key) {
            if !bases.contains(&base) {
                bases.push(base);
            }
        }
    }
    if !bases.iter().any(|b| b == "/tmp") {
        bases.push("/tmp".into());
    }
    let mut out = Vec::new();
    for base in &bases {
        for sub in [
            "",
            "app/com.discordapp.Discord/",
            "snap.discord-canary/",
            "snap.discord/",
        ] {
            for i in 0..10 {
                out.push(
                    std::path::PathBuf::from(base)
                        .join(sub)
                        .join(format!("discord-ipc-{i}")),
                );
            }
        }
    }
    out
}

#[cfg(windows)]
fn ipc_candidates() -> Vec<std::path::PathBuf> {
    // `\\.\pipe\` is the only path form CreateFile accepts for named
    // pipes; `\\?\pipe\` (extended-length prefix) fails with
    // ERROR_INVALID_NAME — that was the discord-rich-presence crate's bug.
    (0..10)
        .map(|i| std::path::PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}")))
        .collect()
}

#[cfg(unix)]
fn ipc_available(path: &Path) -> bool {
    path.exists()
}

#[cfg(windows)]
fn ipc_available(path: &Path) -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .is_ok()
}

/// A connected Discord IPC stream, platform-neutral.
trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}
type Conn = Box<dyn ReadWrite + Send>;

#[cfg(unix)]
fn connect_ipc(path: &Path) -> Result<Conn, String> {
    use std::os::unix::net::UnixStream;
    let s = UnixStream::connect(path)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("socket setup failed: {e}"))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("socket setup failed: {e}"))?;
    Ok(Box::new(s))
}

#[cfg(windows)]
fn connect_ipc(path: &Path) -> Result<Conn, String> {
    // Blocking open: CreateFile on a named pipe waits for the server
    // instance, which Discord provides while it runs. Byte-mode pipes
    // need no extra flags through std.
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    Ok(Box::new(f))
}

fn write_frame(w: &mut dyn Write, opcode: u32, payload: &[u8]) -> Result<(), String> {
    let mut frame = opcode.to_le_bytes().to_vec();
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    w.write_all(&frame)
        .map_err(|e| format!("IPC write failed: {e}"))
}

fn read_frame(r: &mut dyn Read) -> Result<(u32, Vec<u8>), String> {
    let mut hdr = [0u8; 8];
    r.read_exact(&mut hdr)
        .map_err(|e| format!("IPC read failed: {e}"))?;
    let op = u32::from_le_bytes(hdr[..4].try_into().unwrap());
    let len = u32::from_le_bytes(hdr[4..].try_into().unwrap()) as usize;
    if len > 65_536 {
        return Err(format!("IPC frame too large ({len} bytes)"));
    }
    let mut buf = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut buf)
            .map_err(|e| format!("IPC payload truncated: {e}"))?;
    }
    Ok((op, buf))
}

/// One Discord IPC connection: handshake on connect, SET_ACTIVITY frames
/// after. Replies to activity updates are deliberately not read: they
/// are small, infrequent, and Discord tolerates a client that only
/// writes — while a blocking read on a Windows pipe (no read timeout in
/// std) could wedge the presence thread forever if a reply never came.
struct Client {
    stream: Conn,
    nonce: u64,
}

impl Client {
    /// Connect to the first reachable Discord endpoint and handshake.
    /// `Err` distinguishes "no Discord" (last candidate error) from an
    /// explicit handshake rejection (bad Application ID).
    fn connect(client_id: &str) -> Result<Client, String> {
        let mut last_err = "no Discord IPC endpoint found".to_string();
        for path in ipc_candidates() {
            let mut stream = match connect_ipc(&path) {
                Ok(s) => s,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            let payload = serde_json::json!({"v": 1, "client_id": client_id}).to_string();
            if let Err(e) = write_frame(&mut *stream, 0, payload.as_bytes()) {
                last_err = e;
                continue;
            }
            match read_frame(&mut *stream) {
                Ok((2, body)) => {
                    // Opcode 2 (CLOSE), e.g. {"code": 4000, "message":
                    // "Invalid Client ID"}. Retrying other pipes cannot
                    // fix a rejected Application ID.
                    let v: serde_json::Value =
                        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
                    let msg = v
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("handshake rejected");
                    let code = v.get("code").map(|c| c.to_string()).unwrap_or_default();
                    return Err(format!(
                        "Discord rejected the handshake ({code} {msg}) — wrong Application ID? Paste the numeric ID from https://discord.com/developers → your application → General Information"
                    ));
                }
                Ok(_) => return Ok(Client { stream, nonce: 0 }),
                Err(e) => last_err = e,
            }
        }
        Err(format!(
            "{last_err} — is the Discord desktop client running?"
        ))
    }

    fn set_activity(&mut self, activity: Option<serde_json::Value>) -> Result<(), String> {
        self.nonce += 1;
        let payload = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity,
            },
            "nonce": self.nonce.to_string(),
        })
        .to_string();
        write_frame(&mut *self.stream, 1, payload.as_bytes())
    }

    fn close(&mut self) {
        let _ = write_frame(&mut *self.stream, 2, b"{}");
    }
}

/// Validate the Application ID with a real handshake and read the reply.
/// Unlike discord-rich-presence (which ignores handshake rejections), this
/// distinguishes "Discord not running" from "unknown Application ID".
pub fn validate_client_id(client_id: &str) -> Result<(), String> {
    let id = client_id.trim();
    if id.is_empty() {
        return Err("client_id is empty".into());
    }
    // `connect` already maps the no-endpoint case to an explanatory error.
    Client::connect(id).map(|mut c| c.close())
}

/// Human-readable diagnostics for `tuitone discord`.
/// Checks, in order: configured ID → IPC endpoints → Discord process →
/// connect/handshake → a test activity (set + cleared).
pub fn probe(client_id: &str) -> Vec<String> {
    let mut out = Vec::new();

    // 1. IPC endpoints.
    let mut all: Vec<String> = Vec::new();
    for p in ipc_candidates() {
        if ipc_available(&p) {
            let s = p.display().to_string();
            if !all.contains(&s) {
                all.push(s);
            }
        }
    }
    if all.is_empty() {
        #[cfg(unix)]
        let hint = "checked XDG_RUNTIME_DIR/TMPDIR/TMP/TEMP and /tmp → discord-ipc-0..9";
        #[cfg(windows)]
        let hint = r"checked \\.\pipe\discord-ipc-0..9";
        out.push(format!(
            "socket: NONE FOUND ({hint}; is the Discord desktop client running as the same user?)"
        ));
    } else {
        out.push(format!("socket: found {}", all.join(", ")));
    }

    // 2. Discord process (Linux /proc scan; best effort elsewhere).
    #[cfg(target_os = "linux")]
    {
        let mut procs = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if let Ok(comm) = std::fs::read_to_string(format!("/proc/{name}/comm")) {
                    let c = comm.trim().to_lowercase();
                    if c.contains("discord") || c.contains("vesktop") || c.contains("armcord") {
                        procs.push(format!("{} ({})", name, comm.trim()));
                    }
                }
            }
        }
        if procs.is_empty() {
            out.push(
                "process: no Discord/Vesktop/ArmCord process found — start the Discord DESKTOP client (browser tabs don't expose RPC)".into(),
            );
        } else {
            out.push(format!("process: running ({})", procs.join(", ")));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        out.push(
            "process: skipped (non-Linux) — make sure the Discord desktop client is running".into(),
        );
    }

    // 3-4. Validate the ID with a real handshake, then a test activity.
    if client_id.trim().is_empty() {
        out.push(
            "connect: SKIPPED — client_id is empty (paste the Application ID from https://discord.com/developers → Applications)".into(),
        );
        return out;
    }
    if all.is_empty() {
        out.push("connect: SKIPPED — no IPC socket to connect to".into());
        return out;
    }
    match validate_client_id(client_id) {
        Ok(()) => out.push("handshake: OK — Discord accepted the Application ID".into()),
        Err(e) => {
            out.push(format!("handshake: FAILED — {e}"));
            return out;
        }
    }
    match Client::connect(client_id.trim()) {
        Ok(mut c) => {
            out.push("connect: OK (socket + handshake sent)".into());
            let (start, end) = timestamps(0.0, Some(200.0));
            let test = PresenceMsg::NowPlaying {
                title: "tuitone connection test".into(),
                artist: "if you see this, RPC works".into(),
                album: None,
                url: None,
                cover_url: None,
                start_epoch: start,
                end_epoch: end,
                paused: false,
            };
            let set_ok = apply(&mut c, &test).is_ok();
            let _ = c.set_activity(None);
            c.close();
            if set_ok {
                out.push("activity: OK — test status was set and cleared".into());
            } else {
                out.push("activity: FAILED — Discord rejected the update (wrong Application ID? Activity Status disabled in Discord Settings → Activity Privacy?)".into());
            }
        }
        Err(e) => out.push(format!("connect: FAILED ({e})")),
    }
    out.push(
        "note: Discord Settings → Activity Privacy needs “Display current activity” ON".into(),
    );
    out
}

/// Spawn the background presence thread. Never blocks the caller;
/// reconnects on its own when Discord (re)starts.
pub fn start(client_id: String) -> Sender<PresenceMsg> {
    let (tx, rx) = mpsc::channel::<PresenceMsg>();
    std::thread::spawn(move || {
        let mut client: Option<Client> = None;
        let mut last: Option<PresenceMsg> = None;
        loop {
            // (Re)connect when needed.
            if client.is_none() {
                match Client::connect(&client_id) {
                    Ok(mut c) => {
                        // Re-apply the last known state after a reconnect.
                        if let Some(m) = last.clone() {
                            let _ = apply(&mut c, &m);
                        }
                        client = Some(c);
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_secs(30));
                        continue;
                    }
                }
            }
            match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(msg) => {
                    // Record the new state BEFORE applying: if apply fails
                    // we drop the client and reconnect re-applies `last` —
                    // recording after success meant a failed Clear was lost
                    // and the stale track resurrected on reconnect.
                    last = match &msg {
                        PresenceMsg::Clear => None,
                        other => Some(other.clone()),
                    };
                    let ok = client
                        .as_mut()
                        .map(|c| apply(c, &msg).is_ok())
                        .unwrap_or(false);
                    if !ok {
                        client = None; // will reconnect + re-apply `last`
                        continue;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Stay connected; Discord keeps rendering from timestamps.
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(c) = client.as_mut() {
                        let _ = c.set_activity(None);
                        c.close();
                    }
                    break;
                }
            }
        }
    });
    tx
}

/// The SET_ACTIVITY `activity` object for a NowPlaying update (`None`
/// for Clear). Timestamps are Unix **milliseconds** (the IPC schema) —
/// the previous crate-based code passed seconds, which Discord read as
/// 1970 dates.
fn activity_value(msg: &PresenceMsg) -> Option<serde_json::Value> {
    let PresenceMsg::NowPlaying {
        title,
        artist,
        album,
        url,
        cover_url,
        start_epoch,
        end_epoch,
        paused,
    } = msg
    else {
        return None;
    };
    let album = album.as_deref();
    let state = if *paused {
        format!("⏸ paused — {artist}")
    } else if let Some(a) = album {
        if a.is_empty() || a == "—" {
            artist.clone()
        } else {
            format!("{artist} — {a}")
        }
    } else {
        artist.clone()
    };
    let mut timestamps = serde_json::json!({
        "start": start_epoch.saturating_mul(1000),
    });
    if !paused {
        if let Some(end) = end_epoch {
            timestamps["end"] = serde_json::json!(end.saturating_mul(1000));
        }
    }
    let mut act = serde_json::json!({
        "details": title,
        "state": state,
        // ActivityTypes.Listening: renders as "Listening to …" with an
        // elapsed timer driven by the timestamps above.
        "type": 2,
        "timestamps": timestamps,
    });
    let caption = album
        .filter(|a| !a.is_empty() && *a != "—")
        .unwrap_or(title.as_str());
    if let Some(img) = cover_url.as_deref().filter(|u| !u.is_empty()) {
        act["assets"] = serde_json::json!({
            "large_image": img,
            "large_text": caption,
        });
    }
    if let Some(u) = url.as_deref() {
        act["buttons"] = serde_json::json!([
            {"label": "Open in YouTube Music", "url": u},
        ]);
    }
    Some(act)
}

fn apply(c: &mut Client, msg: &PresenceMsg) -> Result<(), String> {
    c.set_activity(activity_value(msg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now_playing(paused: bool) -> PresenceMsg {
        PresenceMsg::NowPlaying {
            title: "Song".into(),
            artist: "Artist".into(),
            album: Some("Album".into()),
            url: Some("https://music.youtube.com/watch?v=x".into()),
            cover_url: Some("https://img.test/cover.jpg".into()),
            start_epoch: 1_700_000_000,
            end_epoch: Some(1_700_000_200),
            paused,
        }
    }

    #[test]
    fn activity_timestamps_are_milliseconds() {
        let msg = match now_playing(false) {
            PresenceMsg::NowPlaying {
                title,
                artist,
                start_epoch,
                end_epoch,
                ..
            } => PresenceMsg::NowPlaying {
                title,
                artist,
                start_epoch,
                end_epoch,
                album: None,
                url: None,
                cover_url: None,
                paused: false,
            },
            other => other,
        };
        let act = activity_value(&msg).expect("NowPlaying has an activity");
        assert_eq!(act["timestamps"]["start"], 1_700_000_000_000i64);
        assert_eq!(act["timestamps"]["end"], 1_700_000_200_000i64);
        assert_eq!(act["type"], 2);
        assert_eq!(act["details"], "Song");
        assert_eq!(act["state"], "Artist");
        // No cover/button inputs -> no assets/buttons keys at all.
        assert!(act.get("assets").is_none());
        assert!(act.get("buttons").is_none());
        // Clear has no activity object.
        assert!(activity_value(&PresenceMsg::Clear).is_none());
    }

    #[test]
    fn paused_activity_omits_end_and_marks_state() {
        let act = activity_value(&now_playing(true)).expect("NowPlaying has an activity");
        assert!(act["timestamps"].get("end").is_none());
        assert_eq!(act["state"], "⏸ paused — Artist");
        assert_eq!(act["assets"]["large_image"], "https://img.test/cover.jpg");
        // Caption prefers the album over the title.
        assert_eq!(act["assets"]["large_text"], "Album");
        assert_eq!(act["buttons"][0]["label"], "Open in YouTube Music");
        assert_eq!(
            act["buttons"][0]["url"],
            "https://music.youtube.com/watch?v=x"
        );
    }
}
