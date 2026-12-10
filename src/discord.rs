//! Discord Rich Presence: shows the current track on your Discord profile.
//!
//! Needs a Discord application Client ID (`discord.client_id` in config,
//! from https://discord.com/developers → Applications). Without it (or
//! without the Discord desktop client running) presence stays off and the
//! TUI is unaffected — all IPC runs on a background thread.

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
    (0..10)
        .map(|i| std::path::PathBuf::from(format!(r"\\.\pipe\discord-ipc-{i}")))
        .collect()
}

#[cfg(unix)]
fn ipc_available(path: &std::path::Path) -> bool {
    path.exists()
}

#[cfg(windows)]
fn ipc_available(path: &std::path::Path) -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .is_ok()
}

/// Find a Discord IPC endpoint (Unix socket or Windows named pipe).
pub fn find_ipc_socket() -> Option<std::path::PathBuf> {
    ipc_candidates().into_iter().find(|p| ipc_available(p))
}

#[cfg(unix)]
fn connect_ipc(path: &std::path::Path) -> Result<std::os::unix::net::UnixStream, String> {
    use std::os::unix::net::UnixStream;
    let s = UnixStream::connect(path)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("socket setup failed: {e}"))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("socket setup failed: {e}"))?;
    Ok(s)
}

#[cfg(windows)]
fn connect_ipc(path: &std::path::Path) -> Result<std::fs::File, String> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))
}

/// Validate the Application ID with a real handshake and read the reply.
/// Unlike discord-rich-presence (which ignores handshake rejections), this
/// distinguishes "Discord not running" from "unknown Application ID".
pub fn validate_client_id(client_id: &str) -> Result<(), String> {
    use std::io::{Read, Write};

    let id = client_id.trim();
    if id.is_empty() {
        return Err("client_id is empty".into());
    }
    let path = find_ipc_socket().ok_or_else(|| {
        "no Discord IPC socket found — is the Discord desktop client running?".to_string()
    })?;
    let mut s = connect_ipc(&path)?;
    let payload = serde_json::json!({"v": 1, "client_id": id}).to_string();
    let mut frame = (0u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload.as_bytes());
    s.write_all(&frame)
        .map_err(|e| format!("handshake send failed: {e}"))?;
    let mut hdr = [0u8; 8];
    s.read_exact(&mut hdr)
        .map_err(|e| format!("no handshake reply (Discord closed the connection?): {e}"))?;
    let (op, len) = (
        u32::from_le_bytes(hdr[..4].try_into().unwrap()),
        u32::from_le_bytes(hdr[4..].try_into().unwrap()) as usize,
    );
    if len > 65536 {
        return Err("handshake reply too large".into());
    }
    let mut buf = vec![0u8; len];
    if len > 0 {
        s.read_exact(&mut buf)
            .map_err(|e| format!("handshake reply truncated: {e}"))?;
    }
    let v: serde_json::Value =
        serde_json::from_slice(&buf).map_err(|e| format!("bad handshake reply: {e}"))?;
    // Opcode 2 (CLOSE), e.g. {"code": 4000, "message": "Invalid Client ID"}.
    if op == 2 {
        let msg = v
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("handshake rejected");
        let code = v.get("code").map(|c| c.to_string()).unwrap_or_default();
        return Err(format!(
            "Discord rejected the handshake ({code} {msg}) — wrong Application ID? Paste the numeric ID from https://discord.com/developers → your application → General Information"
        ));
    }
    Ok(())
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
    use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
    match DiscordIpcClient::new(client_id.trim()) {
        Ok(mut c) => match c.connect() {
            Ok(()) => {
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
                let _ = c.clear_activity();
                let _ = c.close();
                if set_ok {
                    out.push("activity: OK — test status was set and cleared".into());
                } else {
                    out.push("activity: FAILED — Discord rejected the update (wrong Application ID? Activity Status disabled in Discord Settings → Activity Privacy?)".into());
                }
            }
            Err(e) => out.push(format!("connect: FAILED ({e})")),
        },
        Err(e) => out.push(format!("client: FAILED ({e})")),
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
        use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
        let mut client: Option<DiscordIpcClient> = None;
        let mut last: Option<PresenceMsg> = None;
        loop {
            // (Re)connect when needed.
            if client.is_none() {
                match DiscordIpcClient::new(&client_id) {
                    Ok(mut c) => match c.connect() {
                        Ok(()) => {
                            client = Some(c);
                            // Re-apply the last known state after a reconnect.
                            if let Some(m) = last.clone() {
                                if let Some(c) = client.as_mut() {
                                    let _ = apply(c, &m);
                                }
                            }
                        }
                        Err(_) => {
                            std::thread::sleep(Duration::from_secs(30));
                            continue;
                        }
                    },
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
                        let _ = c.clear_activity();
                        let _ = c.close();
                    }
                    break;
                }
            }
        }
    });
    tx
}

fn apply(
    c: &mut discord_rich_presence::DiscordIpcClient,
    msg: &PresenceMsg,
) -> Result<(), Box<dyn std::error::Error>> {
    use discord_rich_presence::{
        activity::{Activity, ActivityType, Assets, Button, Timestamps},
        DiscordIpc,
    };
    match msg {
        PresenceMsg::Clear => {
            c.clear_activity()?;
        }
        PresenceMsg::NowPlaying {
            title,
            artist,
            album,
            url,
            cover_url,
            start_epoch,
            end_epoch,
            paused,
        } => {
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
            let mut ts = Timestamps::new().start(*start_epoch);
            if !paused {
                if let Some(end) = end_epoch {
                    ts = ts.end(*end);
                }
            }
            let mut act = Activity::new()
                .details(title)
                .state(&state)
                .activity_type(ActivityType::Listening)
                .timestamps(ts);
            let caption = album
                .clone()
                .filter(|a| !a.is_empty() && a != "—")
                .unwrap_or_else(|| title.clone());
            if let Some(img) = cover_url {
                if !img.is_empty() {
                    act = act.assets(Assets::new().large_image(img).large_text(&caption));
                }
            }
            if let Some(u) = url {
                act = act.buttons(vec![Button::new("Open in YouTube Music", u)]);
            }
            c.set_activity(act)?;
        }
    }
    Ok(())
}
