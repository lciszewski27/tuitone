//! Linux-only Quickshell lyrics IPC.
//!
//! Serves newline-delimited JSON on `$XDG_RUNTIME_DIR/tuitone/lyrics.sock`
//! (fallback: `$TMPDIR/tuitone-<uid>/lyrics.sock`). Each connected client
//! immediately receives the latest state, then every update. A message
//! carries the track metadata (for matching against MPRIS) and the lyrics
//! in their original format (`ttml` / `lrc` / `syllable` / `plain`) plus
//! pre-parsed timed lines so Quickshell can sync without re-implementing
//! the parsers.

use crate::core::{Lyrics, Track};
use crate::lyrics::LrcLine;
use anyhow::{Context, Result};
use serde::Serialize;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const PROTOCOL: &str = "tuitone.lyrics";
const VERSION: u32 = 1;
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const WRITE_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_CLIENTS: usize = 32;

/// Timed word inside a lyric line (TTML spans / enhanced LRC tags).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// One lyric line. `start`/`end` are seconds since track start; `end` is
/// absent when the provider did not give one (plain lyrics have no lines).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub start: f64,
    pub end: Option<f64>,
    pub text: String,
    pub backing: Option<String>,
    pub words: Vec<Word>,
    pub credit: bool,
}

/// JSON object sent to Quickshell. All keys are always present so clients
/// can parse a stable shape (`lyrics` is `null`, `lines` is `[]` when a
/// track has no lyrics yet / at all).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Message {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub version: u32,
    /// "pending" (fetch in progress), "ready", "unavailable" (fetch
    /// finished with no lyrics), or "cleared" (nothing playing).
    pub state: &'static str,
    pub track_id: String,
    pub title: String,
    /// Joined artist line (`"A, B"`), matching MPRIS `xesam:artist`.
    pub artist: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_secs: Option<u32>,
    /// "none" | "ttml" | "lrc" | "syllable" | "plain"
    pub format: String,
    /// Raw lyrics in `format`.
    pub lyrics: Option<String>,
    pub lines: Vec<Line>,
    /// Provider's credit/author for the lyrics (not the song artist).
    pub lyrics_author: Option<String>,
    pub source_url: Option<String>,
}

impl Message {
    pub fn cleared() -> Self {
        Self {
            kind: PROTOCOL,
            version: VERSION,
            state: "cleared",
            track_id: String::new(),
            title: String::new(),
            artist: String::new(),
            artists: Vec::new(),
            album: None,
            duration_secs: None,
            format: "none".into(),
            lyrics: None,
            lines: Vec::new(),
            lyrics_author: None,
            source_url: None,
        }
    }

    pub fn pending(track: &Track) -> Self {
        Self::with_state(track, "pending", None, &[])
    }

    /// Build the state for a track once the lyrics lookup has settled
    /// (`lyrics == None` means unavailable).
    pub fn for_track(track: &Track, lyrics: Option<&Lyrics>, lines: &[LrcLine]) -> Self {
        let state = if lyrics.is_some() {
            "ready"
        } else {
            "unavailable"
        };
        Self::with_state(track, state, lyrics, lines)
    }

    fn with_state(
        track: &Track,
        state: &'static str,
        lyrics: Option<&Lyrics>,
        lines: &[LrcLine],
    ) -> Self {
        let format = lyrics
            .map(|l| normalize_format(&l.format))
            .unwrap_or_else(|| "none".into());
        let parsed = if lyrics.is_some() {
            lines
                .iter()
                .map(|l| Line {
                    start: l.time_secs,
                    end: l.end_secs,
                    text: l.text.clone(),
                    backing: l.backing.clone(),
                    words: l
                        .words
                        .iter()
                        .map(|w| Word {
                            start: w.start,
                            end: w.end,
                            text: w.text.clone(),
                        })
                        .collect(),
                    credit: l.credit,
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            kind: PROTOCOL,
            version: VERSION,
            state,
            track_id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artists.join(", "),
            artists: track.artists.clone(),
            album: track.album.clone(),
            duration_secs: track.duration_secs,
            format,
            lyrics: lyrics.map(|l| l.text.clone()),
            lines: parsed,
            lyrics_author: lyrics.and_then(|l| l.author.clone()),
            source_url: lyrics.and_then(|l| l.source_url.clone()),
        }
    }
}

fn normalize_format(raw: &str) -> String {
    let f = raw.trim().to_ascii_lowercase();
    if f.is_empty() {
        "plain".into()
    } else {
        f
    }
}

/// Where the IPC socket lives. `XDG_RUNTIME_DIR` is the normal location;
/// without it fall back to a per-uid directory under the temp dir.
pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return dir.join("tuitone").join("lyrics.sock");
        }
    }
    let uid = std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(0);
    std::env::temp_dir()
        .join(format!("tuitone-{uid}"))
        .join("lyrics.sock")
}

enum Cmd {
    Publish(String),
    Shutdown,
}

/// Handle to the background Unix-socket server. Dropping it stops the
/// server thread and removes the socket file.
pub struct LyricsIpc {
    tx: Option<Sender<Cmd>>,
    worker: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl LyricsIpc {
    /// Start the server on `path`, or on the default [`socket_path`] when
    /// no override is configured.
    pub fn start(path: Option<&Path>) -> Result<Self> {
        let path = path.map(Path::to_path_buf).unwrap_or_else(socket_path);
        Self::start_at(path)
    }

    fn start_at(path: PathBuf) -> Result<Self> {
        let parent = path
            .parent()
            .context("lyrics IPC socket path has no parent directory")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));

        if path.exists() {
            // A live tuitone owns the socket; do not steal it. A leftover
            // socket from a crashed process refuses connections and is safe
            // to replace.
            if UnixStream::connect(&path).is_ok() {
                anyhow::bail!("lyrics IPC socket already in use: {}", path.display());
            }
            let _ = std::fs::remove_file(&path);
        }

        let listener = UnixListener::bind(&path)
            .with_context(|| format!("binding lyrics IPC socket {}", path.display()))?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        listener
            .set_nonblocking(true)
            .context("making lyrics IPC listener non-blocking")?;

        let (tx, rx) = mpsc::channel();
        let worker_path = path.clone();
        let worker = thread::Builder::new()
            .name("lyrics-ipc".into())
            .spawn(move || server_loop(listener, rx, worker_path))
            .context("spawning lyrics IPC thread")?;
        Ok(Self {
            tx: Some(tx),
            worker: Some(worker),
            path,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Send a message to every connected client and remember it for
    /// clients that connect later. Never blocks.
    pub fn publish(&self, msg: &Message) {
        let Some(tx) = &self.tx else {
            return;
        };
        match serde_json::to_string(msg) {
            Ok(line) => {
                if tx.send(Cmd::Publish(line)).is_err() {
                    tracing::debug!("lyrics-ipc: server thread is gone");
                }
            }
            Err(e) => tracing::warn!("lyrics-ipc: failed to serialize message: {e}"),
        }
    }
}

impl Drop for LyricsIpc {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Cmd::Shutdown);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn server_loop(listener: UnixListener, rx: Receiver<Cmd>, path: PathBuf) {
    let mut clients: Vec<UnixStream> = Vec::new();
    let mut last: Option<String> = None;
    loop {
        // Accept every pending connection; a new client gets the latest
        // state right away so late-starting widgets are immediately in sync.
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                    if let Some(line) = last.as_deref() {
                        if write_line(&mut stream, line).is_err() {
                            continue;
                        }
                    }
                    if clients.len() < MAX_CLIENTS {
                        clients.push(stream);
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    tracing::debug!("lyrics-ipc: accept failed: {e}");
                    break;
                }
            }
        }
        match rx.recv_timeout(POLL_INTERVAL) {
            Ok(Cmd::Publish(line)) => {
                last = Some(line);
                if let Some(line) = last.as_deref() {
                    clients.retain_mut(|client| write_line(client, line).is_ok());
                }
            }
            Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    let _ = std::fs::remove_file(&path);
}

fn write_line(stream: &mut UnixStream, line: &str) -> std::io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::parse::SynWord;
    use std::io::{BufRead, BufReader};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_track() -> Track {
        Track {
            id: "vid123".into(),
            title: "Song".into(),
            artists: vec!["Artist A".into(), "Artist B".into()],
            album: Some("Album".into()),
            duration_secs: Some(200),
            ..Default::default()
        }
    }

    #[test]
    fn ready_message_is_json_with_metadata_and_synced_lines() {
        let track = test_track();
        let lyrics = Lyrics {
            format: "lrc".into(),
            text: "[00:01.00]Hello".into(),
            author: Some("submitter".into()),
            source_url: Some("https://example.test/song".into()),
            author_url: None,
        };
        let lines = vec![LrcLine {
            time_secs: 1.0,
            end_secs: Some(2.5),
            text: "Hello".into(),
            words: vec![SynWord {
                start: 1.0,
                end: 2.5,
                text: "Hello".into(),
            }],
            backing: Some("echo".into()),
            credit: false,
            link: None,
        }];
        let msg = Message::for_track(&track, Some(&lyrics), &lines);
        let v = serde_json::to_value(&msg).unwrap();
        assert_eq!(v["type"], "tuitone.lyrics");
        assert_eq!(v["version"], 1);
        assert_eq!(v["state"], "ready");
        assert_eq!(v["track_id"], "vid123");
        assert_eq!(v["title"], "Song");
        assert_eq!(v["artist"], "Artist A, Artist B");
        assert_eq!(v["artists"][1], "Artist B");
        assert_eq!(v["album"], "Album");
        assert_eq!(v["duration_secs"], 200);
        assert_eq!(v["format"], "lrc");
        assert_eq!(v["lyrics"], "[00:01.00]Hello");
        assert_eq!(v["lyrics_author"], "submitter");
        assert_eq!(v["source_url"], "https://example.test/song");
        assert_eq!(v["lines"][0]["start"], 1.0);
        assert_eq!(v["lines"][0]["end"], 2.5);
        assert_eq!(v["lines"][0]["text"], "Hello");
        assert_eq!(v["lines"][0]["backing"], "echo");
        assert_eq!(v["lines"][0]["words"][0]["text"], "Hello");
        assert_eq!(v["lines"][0]["credit"], false);
    }

    #[test]
    fn pending_unavailable_and_cleared_shapes() {
        let track = test_track();
        let pending = serde_json::to_value(Message::pending(&track)).unwrap();
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["title"], "Song");
        assert_eq!(pending["format"], "none");
        assert!(pending["lyrics"].is_null());
        assert_eq!(pending["lines"], serde_json::json!([]));

        let none = serde_json::to_value(Message::for_track(&track, None, &[])).unwrap();
        assert_eq!(none["state"], "unavailable");
        assert_eq!(none["format"], "none");

        let cleared = serde_json::to_value(Message::cleared()).unwrap();
        assert_eq!(cleared["state"], "cleared");
        assert_eq!(cleared["track_id"], "");
        assert!(cleared["lyrics"].is_null());
    }

    #[test]
    fn plain_format_is_preserved() {
        let track = test_track();
        let lyrics = Lyrics {
            format: String::new(),
            text: "line one\nline two".into(),
            author: None,
            source_url: None,
            author_url: None,
        };
        let v = serde_json::to_value(Message::for_track(&track, Some(&lyrics), &[])).unwrap();
        assert_eq!(v["format"], "plain");
        assert_eq!(v["lyrics"], "line one\nline two");
    }

    fn temp_socket(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!(
                "tuitone-lyrics-ipc-{}-{tag}-{nanos}",
                std::process::id()
            ))
            .join("lyrics.sock")
    }

    fn read_json(reader: &mut BufReader<UnixStream>) -> serde_json::Value {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.ends_with('\n'), "line must be newline-delimited");
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn broadcasts_updates_and_replays_latest_to_late_clients() {
        let path = temp_socket("broadcast");
        let dir = path.parent().unwrap().to_path_buf();
        let ipc = LyricsIpc::start(Some(&path)).unwrap();
        let track = test_track();

        let early = UnixStream::connect(&path).unwrap();
        early
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut early = BufReader::new(early);

        ipc.publish(&Message::pending(&track));
        assert_eq!(read_json(&mut early)["state"], "pending");

        // A client connecting after a publish gets the cached latest state.
        let late = UnixStream::connect(&path).unwrap();
        late.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut late = BufReader::new(late);
        assert_eq!(read_json(&mut late)["state"], "pending");

        // Subsequent updates go to both clients.
        ipc.publish(&Message::cleared());
        assert_eq!(read_json(&mut early)["state"], "cleared");
        assert_eq!(read_json(&mut late)["state"], "cleared");

        drop(ipc);
        assert!(!path.exists(), "socket file is removed on drop");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
