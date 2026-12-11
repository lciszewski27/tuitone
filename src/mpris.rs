//! MPRIS desktop integration (Linux): publishes
//! `org.mpris.MediaPlayer2.tuitone` on the D-Bus session bus so GNOME/KDE
//! media controls, media keys and `playerctl` can drive playback.
//!
//! Architecture mirrors Discord RPC: a background task owns the D-Bus
//! connection and the interface objects; the TUI thread publishes immutable
//! [`Snapshot`]s (track metadata, status, volume, position) and receives
//! [`MediaCommand`]s (Next/Play/Seek/…) over a channel, executed on the
//! event loop. The task emits `PropertiesChanged` only when a non-position
//! property actually changed — `Position` is too chatty to signal (the
//! spec expects clients to extrapolate from `Rate`).
//!
//! On non-Linux platforms this module is a no-op with the same API, so the
//! rest of the app stays platform-agnostic.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Well-known bus name prefix. A second tuitone instance falls back to
/// `org.mpris.MediaPlayer2.tuitone-<pid>` so both can be listed.
pub const BUS_NAME: &str = "org.mpris.MediaPlayer2.tuitone";
pub const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
pub const PLAYER_INTERFACE: &str = "org.mpris.MediaPlayer2.Player";

/// Playback status as reported by the `PlaybackStatus` property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl PlaybackStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        }
    }
}

/// Commands arriving from D-Bus clients, executed by the app event loop.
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
    /// Absolute seek, microseconds since track start (already validated
    /// against the current track id by the D-Bus layer).
    SeekToUs(i64),
    /// Absolute volume, 0.0..=1.0.
    SetVolume(f64),
    Quit,
    OpenUri(String),
}

/// Immutable playback state shared between the TUI thread and the D-Bus
/// task. Built by `App::sync_mpris`, read by every property getter.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub status: PlaybackStatus,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    /// Canonical track URL (`xesam:url`): YT Music watch URL, a local
    /// stream URL from an `OpenUri` call, or a module stream URL.
    pub url: Option<String>,
    /// Cover art URL (`xesam:artUrl`).
    pub art_url: Option<String>,
    /// Valid D-Bus object path identifying the track
    /// (`/org/mpris/MediaPlayer2/Track/…`).
    pub track_id: String,
    /// Track length in microseconds (`mpris:length`), when known.
    pub length_us: Option<i64>,
    /// Current position in microseconds. Updated silently: never triggers
    /// a `PropertiesChanged` signal on its own.
    pub position_us: i64,
    /// Volume in the MPRIS range 0.0..=1.0 (mpv allows up to 130%; the
    /// excess is reported as 1.0, as the spec requires 0.0..=1.0).
    pub volume: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
    pub can_control: bool,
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
            track_id: no_track_path(),
            length_us: None,
            position_us: 0,
            volume: 0.8,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_seek: false,
            can_control: false,
        }
    }
}

impl Snapshot {
    /// Playback rate: 1.0 while playing, 0.0 otherwise (no variable-rate
    /// playback is supported, hence `MinimumRate`/`MaximumRate` are 1.0).
    pub fn rate(&self) -> f64 {
        match self.status {
            PlaybackStatus::Playing => 1.0,
            _ => 0.0,
        }
    }

    /// Whether everything that feeds the `Metadata` property matches.
    fn same_metadata(&self, other: &Self) -> bool {
        self.title == other.title
            && self.artists == other.artists
            && self.album == other.album
            && self.url == other.url
            && self.art_url == other.art_url
            && self.track_id == other.track_id
            && self.length_us == other.length_us
    }
}

/// Object path used when nothing is loaded (`mpris:trackid` of an empty
/// player still has to be a valid object path).
pub fn no_track_path() -> String {
    format!("{OBJECT_PATH}/Track/0")
}

/// Escape an arbitrary provider track id into a valid D-Bus object-path
/// element (`[A-Za-z0-9_]+`). Printable id bytes pass through; every other
/// byte becomes `_XX` (hex), which keeps distinct ids distinct. Overlong
/// ids are truncated and suffixed with a small hash so the path stays
/// well inside D-Bus limits.
pub fn track_object_path(id: &str) -> String {
    let mut out = String::with_capacity(id.len() + 4);
    for &b in id.as_bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' {
            out.push(b as char);
        } else {
            out.push('_');
            out.push_str(&format!("{b:02X}"));
        }
    }
    if out.is_empty() {
        out.push('0');
    }
    if out.len() > 180 {
        // FNV-1a over the original id, so truncation collisions are
        // vanishingly unlikely in practice.
        let mut hash: u32 = 0x811c_9dc5;
        for &b in id.as_bytes() {
            hash = (hash ^ b as u32).wrapping_mul(0x0100_0193);
        }
        out.truncate(170);
        out.push_str(&format!("_{hash:08X}"));
    }
    format!("{OBJECT_PATH}/Track/{out}")
}

/// Which player properties changed between two snapshots (for the
/// `PropertiesChanged` signal). `Position` is deliberately excluded.
pub fn changed_properties(old: &Snapshot, new: &Snapshot) -> Vec<&'static str> {
    let mut changed = Vec::new();
    if old.status != new.status {
        changed.push("PlaybackStatus");
        changed.push("Rate");
    }
    if !old.same_metadata(new) {
        changed.push("Metadata");
    }
    if old.volume != new.volume {
        changed.push("Volume");
    }
    if old.can_go_next != new.can_go_next {
        changed.push("CanGoNext");
    }
    if old.can_go_previous != new.can_go_previous {
        changed.push("CanGoPrevious");
    }
    if old.can_play != new.can_play {
        changed.push("CanPlay");
    }
    if old.can_pause != new.can_pause {
        changed.push("CanPause");
    }
    if old.can_seek != new.can_seek {
        changed.push("CanSeek");
    }
    if old.can_control != new.can_control {
        changed.push("CanControl");
    }
    changed
}

fn lock_snapshot(m: &Mutex<Snapshot>) -> MutexGuard<'_, Snapshot> {
    // A poisoned lock here must never take down the D-Bus task or the TUI.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle kept by the app: publish snapshots in, commands flow out through
/// the channel the caller passed to [`start`].
pub struct MprisService {
    snapshot: Arc<Mutex<Snapshot>>,
    /// Wakes the D-Bus task to diff + signal. `None` on non-Linux.
    notify_tx: Option<tokio::sync::mpsc::UnboundedSender<()>>,
}

impl MprisService {
    /// Replace the published state. Only changes to signalled properties
    /// wake the D-Bus task; a position-only update is stored silently.
    pub fn publish(&self, snap: Snapshot) {
        let notify = {
            let mut cur = lock_snapshot(&self.snapshot);
            let changed = !changed_properties(&cur, &snap).is_empty();
            *cur = snap;
            changed
        };
        if notify {
            if let Some(tx) = &self.notify_tx {
                let _ = tx.send(());
            }
        }
    }
}

/// Start the MPRIS service. `cmd_tx` receives commands from D-Bus clients.
/// Never blocks and never fails the caller: without a session bus the
/// service simply stays silent (publishes still update the snapshot).
pub fn start(cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>) -> MprisService {
    platform::start(cmd_tx)
}

/// Diagnostics for `tuitone mpris`, one line per check (like Discord's).
pub async fn probe(enabled: bool) -> Vec<String> {
    platform::probe(enabled).await
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::collections::HashMap as StdMap;
    // zbus 6: zvariant re-exports are deprecated; the types live at the
    // crate root now (Value -> Variant).
    use zbus::{ObjectPath, Variant as Value};

    pub fn start(cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>) -> MprisService {
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (notify_tx, mut notify_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let task_snapshot = snapshot.clone();
        tokio::spawn(async move {
            let conn = match zbus::Connection::session().await {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(
                        "mpris: no D-Bus session bus ({e}) — desktop controls disabled \
                         (set [mpris] enabled = false to silence this)"
                    );
                    return;
                }
            };
            let root = Root {
                snapshot: task_snapshot.clone(),
                cmd_tx: cmd_tx.clone(),
            };
            let player = Player {
                snapshot: task_snapshot.clone(),
                cmd_tx,
            };
            if let Err(e) = conn.object_server().at(OBJECT_PATH, root).await {
                tracing::warn!("mpris: cannot register root interface: {e}");
                return;
            }
            if let Err(e) = conn.object_server().at(OBJECT_PATH, player).await {
                tracing::warn!("mpris: cannot register player interface: {e}");
                return;
            }
            if !acquire_name(&conn).await {
                tracing::warn!("mpris: bus name {BUS_NAME} is owned by another player");
                return;
            }
            tracing::debug!("mpris: published {BUS_NAME} on the session bus");
            // Emit PropertiesChanged for real changes only. `last` starts
            // at the then-current snapshot: clients that connect later
            // read fresh values via the getters, so no initial signal.
            let mut last = lock_snapshot(&task_snapshot).clone();
            while notify_rx.recv().await.is_some() {
                let cur = lock_snapshot(&task_snapshot).clone();
                let changed = changed_properties(&last, &cur);
                if !changed.is_empty() {
                    let mut dict: StdMap<String, Value> = StdMap::new();
                    for field in &changed {
                        match *field {
                            "PlaybackStatus" => {
                                dict.insert(field.to_string(), Value::new(cur.status.as_str()));
                            }
                            "Rate" => {
                                dict.insert(field.to_string(), Value::new(cur.rate()));
                            }
                            "Metadata" => {
                                dict.insert(field.to_string(), Value::new(metadata(&cur)));
                            }
                            "Volume" => {
                                dict.insert(field.to_string(), Value::new(cur.volume));
                            }
                            "CanGoNext" => {
                                dict.insert(field.to_string(), Value::new(cur.can_go_next));
                            }
                            "CanGoPrevious" => {
                                dict.insert(field.to_string(), Value::new(cur.can_go_previous));
                            }
                            "CanPlay" => {
                                dict.insert(field.to_string(), Value::new(cur.can_play));
                            }
                            "CanPause" => {
                                dict.insert(field.to_string(), Value::new(cur.can_pause));
                            }
                            "CanSeek" => {
                                dict.insert(field.to_string(), Value::new(cur.can_seek));
                            }
                            "CanControl" => {
                                dict.insert(field.to_string(), Value::new(cur.can_control));
                            }
                            _ => {}
                        }
                    }
                    let body = (PLAYER_INTERFACE, dict, Vec::<String>::new());
                    if let Err(e) = conn
                        .emit_signal(
                            None::<&str>,
                            OBJECT_PATH,
                            "org.freedesktop.DBus.Properties",
                            "PropertiesChanged",
                            &body,
                        )
                        .await
                    {
                        tracing::debug!("mpris: PropertiesChanged emit failed: {e}");
                        break;
                    }
                    last = cur;
                }
            }
        });
        MprisService {
            snapshot,
            notify_tx: Some(notify_tx),
        }
    }

    /// Claim the well-known name, falling back to a PID-suffixed name when
    /// another tuitone instance already owns it.
    ///
    /// Flags matter here: zbus's convenience `request_name` defaults to
    /// `AllowReplacement | ReplaceExisting | DoNotQueue`, which makes a
    /// second instance *steal* the name from the first (verified live).
    /// We request `DoNotQueue` only — no replacement in either direction —
    /// so concurrent instances coexist under distinct names.
    async fn acquire_name(conn: &zbus::Connection) -> bool {
        use zbus::fdo::{RequestNameFlags, RequestNameReply};
        // zbus 6: RequestNameFlags is a bitflags! struct (SCREAMING consts)
        // and request_name_with_flags takes it directly — no wrapper.
        let flags = RequestNameFlags::DO_NOT_QUEUE;
        let owned = |r: &RequestNameReply| {
            matches!(
                r,
                RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner
            )
        };
        match conn.request_name_with_flags(BUS_NAME, flags).await {
            Ok(reply) if owned(&reply) => return true,
            Ok(_) => {}
            Err(e) => {
                tracing::debug!("mpris: request_name({BUS_NAME}) failed: {e}");
            }
        }
        let fallback = format!("{BUS_NAME}-{}", std::process::id());
        match conn.request_name_with_flags(fallback.as_str(), flags).await {
            Ok(reply) if owned(&reply) => true,
            Ok(_) => false,
            Err(e) => {
                tracing::debug!("mpris: request_name(fallback) failed: {e}");
                false
            }
        }
    }

    fn metadata(snap: &Snapshot) -> HashMap<String, Value<'static>> {
        let mut m: HashMap<String, Value<'static>> = HashMap::new();
        if let Ok(path) = ObjectPath::try_from(snap.track_id.as_str()) {
            m.insert("mpris:trackid".into(), Value::new(path.to_owned()));
        }
        if let Some(len) = snap.length_us {
            m.insert("mpris:length".into(), Value::new(len));
        }
        if !snap.title.is_empty() {
            m.insert("xesam:title".into(), Value::new(snap.title.clone()));
        }
        if !snap.artists.is_empty() {
            m.insert("xesam:artist".into(), Value::new(snap.artists.clone()));
        }
        if let Some(album) = snap.album.as_deref().filter(|a| !a.is_empty()) {
            m.insert("xesam:album".into(), Value::new(album.to_string()));
        }
        if let Some(url) = snap.url.as_deref().filter(|u| !u.is_empty()) {
            m.insert("xesam:url".into(), Value::new(url.to_string()));
        }
        if let Some(art) = snap.art_url.as_deref().filter(|u| !u.is_empty()) {
            m.insert("xesam:artUrl".into(), Value::new(art.to_string()));
        }
        m
    }

    struct Root {
        #[allow(dead_code)]
        snapshot: Arc<Mutex<Snapshot>>,
        cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>,
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2")]
    impl Root {
        /// Allow the desktop session to quit the player (`tuitone` exits
        /// cleanly: session saved, playback shut down).
        #[zbus(property)]
        async fn can_quit(&self) -> bool {
            true
        }

        /// There is no portable way to raise/focus another process's
        /// terminal window, so this stays false (honest advertisement).
        #[zbus(property)]
        async fn can_raise(&self) -> bool {
            false
        }

        /// The queue exists in the TUI but there is no TrackList
        /// interface to expose it through.
        #[zbus(property)]
        async fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        async fn identity(&self) -> &'static str {
            "tuitone"
        }

        /// Matches `packaging/tuitone.desktop` (icon lookup for shells).
        #[zbus(property)]
        async fn desktop_entry(&self) -> &'static str {
            "tuitone"
        }

        #[zbus(property)]
        async fn supported_uri_schemes(&self) -> Vec<&'static str> {
            vec!["http", "https", "file"]
        }

        #[zbus(property)]
        async fn supported_mime_types(&self) -> Vec<&'static str> {
            vec![
                "audio/mpeg",
                "audio/mp4",
                "audio/flac",
                "audio/ogg",
                "audio/opus",
                "audio/webm",
                "application/dash+xml",
                "application/vnd.apple.mpegurl",
            ]
        }

        async fn raise(&self) {
            // CanRaise is false; accept the call as a no-op.
        }

        async fn quit(&self) {
            let _ = self.cmd_tx.send(MediaCommand::Quit);
        }
    }

    struct Player {
        snapshot: Arc<Mutex<Snapshot>>,
        cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>,
    }

    impl Player {
        fn snap(&self) -> Snapshot {
            lock_snapshot(&self.snapshot).clone()
        }
        fn send(&self, cmd: MediaCommand) {
            let _ = self.cmd_tx.send(cmd);
        }
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Player {
        async fn next(&self) {
            self.send(MediaCommand::Next);
        }

        async fn previous(&self) {
            self.send(MediaCommand::Previous);
        }

        async fn pause(&self) {
            self.send(MediaCommand::Pause);
        }

        async fn play_pause(&self) {
            self.send(MediaCommand::PlayPause);
        }

        async fn play(&self) {
            self.send(MediaCommand::Play);
        }

        async fn stop(&self) {
            self.send(MediaCommand::Stop);
        }

        /// Relative seek by `offset` microseconds.
        async fn seek(&self, offset: i64) {
            self.send(MediaCommand::SeekRelativeUs(offset));
        }

        /// Absolute seek; ignored when `track_id` is not the current
        /// track (per spec: stale clients must not yank playback).
        async fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
            if track_id.as_str() == self.snap().track_id.as_str() {
                self.send(MediaCommand::SeekToUs(position.max(0)));
            }
        }

        async fn open_uri(&self, uri: String) {
            self.send(MediaCommand::OpenUri(uri));
        }

        #[zbus(property)]
        async fn playback_status(&self) -> &'static str {
            self.snap().status.as_str()
        }

        /// No loop modes are implemented; always "None" (read-only).
        #[zbus(property)]
        async fn loop_status(&self) -> &'static str {
            "None"
        }

        #[zbus(property)]
        async fn rate(&self) -> f64 {
            self.snap().rate()
        }

        /// Shuffling the queue is not implemented (read-only false).
        #[zbus(property)]
        async fn shuffle(&self) -> bool {
            false
        }

        #[zbus(property)]
        async fn metadata(&self) -> HashMap<String, Value<'static>> {
            let snap = self.snap();
            metadata(&snap)
        }

        #[zbus(property)]
        async fn volume(&self) -> f64 {
            self.snap().volume
        }

        #[zbus(property)]
        async fn set_volume(&self, volume: f64) {
            let v = volume.clamp(0.0, 1.0);
            // Optimistic local update: desktop shells read the property
            // back immediately after setting it, while the app applies
            // the real volume on its next loop iteration.
            lock_snapshot(&self.snapshot).volume = v;
            self.send(MediaCommand::SetVolume(v));
        }

        #[zbus(property, name = "Position")]
        async fn position(&self) -> i64 {
            // Microseconds since track start. Desktops extrapolate using
            // Rate, so no signal is emitted for position ticks.
            self.snap().position_us.max(0)
        }

        #[zbus(property)]
        async fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        async fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        async fn can_go_next(&self) -> bool {
            self.snap().can_go_next
        }

        #[zbus(property)]
        async fn can_go_previous(&self) -> bool {
            self.snap().can_go_previous
        }

        #[zbus(property)]
        async fn can_play(&self) -> bool {
            self.snap().can_play
        }

        #[zbus(property)]
        async fn can_pause(&self) -> bool {
            self.snap().can_pause
        }

        #[zbus(property)]
        async fn can_seek(&self) -> bool {
            self.snap().can_seek
        }

        #[zbus(property)]
        async fn can_control(&self) -> bool {
            self.snap().can_control
        }
    }

    pub async fn probe(enabled: bool) -> Vec<String> {
        let mut out = Vec::new();
        out.push(format!("enabled: {enabled} ([mpris] in config.toml)"));
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        if addr.is_empty() {
            out.push(
                "session bus: DBUS_SESSION_BUS_ADDRESS is unset — start tuitone inside a \
                 desktop session (GNOME/KDE) or run `dbus-launch` first"
                    .into(),
            );
        } else {
            out.push(format!("session bus address: {addr}"));
        }
        let conn = match zbus::Connection::session().await {
            Ok(c) => c,
            Err(e) => {
                out.push(format!("connect: FAILED ({e})"));
                return out;
            }
        };
        out.push("connect: OK".into());
        // Is a tuitone player already publishing?
        let owned = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &BUS_NAME,
            )
            .await;
        match owned {
            Ok(msg) => match msg.body().deserialize::<bool>() {
                Ok(true) => out.push(format!("player: {BUS_NAME} is running — check with `busctl --user introspect {BUS_NAME} /org/mpris/MediaPlayer2` or install playerctl")),
                Ok(false) => out.push(format!("player: {BUS_NAME} not owned — tuitone is not running (or MPRIS is disabled)")),
                Err(e) => out.push(format!("NameHasOwner reply unreadable: {e}")),
            },
            Err(e) => out.push(format!("NameHasOwner FAILED ({e})")),
        }
        out
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;

    pub fn start(_cmd_tx: tokio::sync::mpsc::UnboundedSender<MediaCommand>) -> MprisService {
        MprisService {
            snapshot: Arc::new(Mutex::new(Snapshot::default())),
            notify_tx: None,
        }
    }

    pub async fn probe(enabled: bool) -> Vec<String> {
        let _ = enabled;
        vec!["mpris: Linux/D-Bus only — this platform has no session-bus media integration".into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_paths_are_valid_dbus_object_paths() {
        // YouTube video ids pass through unchanged.
        assert_eq!(
            track_object_path("dQw4w9WgXcQ"),
            "/org/mpris/MediaPlayer2/Track/dQw4w9WgXcQ"
        );
        // Module ids with dots/slashes/colons are escaped injectively.
        let a = track_object_path("moe.rukamori.provider.tidal:1234/ab");
        let b = track_object_path("moeXrukamoriXproviderXtidalX1234Xab");
        assert_ne!(a, b);
        assert!(a
            .rsplit('/')
            .next()
            .unwrap()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        assert_eq!(track_object_path(""), no_track_path());
    }

    #[test]
    fn long_track_ids_are_truncated_with_hash() {
        let p = track_object_path(&"x".repeat(500));
        assert!(p.len() < 220, "{p}");
        let q = track_object_path(&format!("{}y", "x".repeat(499)));
        assert_ne!(p, q);
    }

    #[test]
    fn changed_properties_ignores_position_only() {
        let a = Snapshot {
            title: "T".into(),
            ..Default::default()
        };
        let mut b = a.clone();
        b.position_us = 42_000_000;
        assert!(changed_properties(&a, &b).is_empty());

        b.status = PlaybackStatus::Playing;
        let c = changed_properties(&a, &b);
        assert!(c.contains(&"PlaybackStatus") && c.contains(&"Rate"));

        let mut d = b.clone();
        d.title = "Other".into();
        assert_eq!(changed_properties(&b, &d), vec!["Metadata"]);

        let mut e = d.clone();
        e.volume = 0.5;
        assert_eq!(changed_properties(&d, &e), vec!["Volume"]);
    }
}
