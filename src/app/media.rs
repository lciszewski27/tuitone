//! Desktop media-controls sync and account-history registration for the app.

use super::*;

impl App {
    pub(super) fn yt_watch_url(t: &Track) -> Option<String> {
        let id = t.id.trim();
        let looks_like_video_id = id.len() == 11
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if looks_like_video_id {
            Some(format!("https://music.youtube.com/watch?v={id}"))
        } else {
            None
        }
    }

    /// Push the current playback state to Discord (best effort, never blocks).
    pub(super) fn send_presence(&mut self) {
        let Some(tx) = self.discord_tx.clone() else {
            return;
        };
        let msg = match self.current.as_ref() {
            None => crate::discord::PresenceMsg::Clear,
            Some(t) => {
                let paused = self.player.state != PlayState::Playing;
                let (start, end) = crate::discord::timestamps(
                    self.player.position_secs,
                    self.player.duration_secs,
                );
                crate::discord::PresenceMsg::NowPlaying {
                    title: t.title.clone(),
                    artist: t.artist_line(),
                    album: t.album.clone(),
                    url: Self::yt_watch_url(t),
                    cover_url: t
                        .thumbnail_url
                        .clone()
                        .map(|u| crate::cover::hq_thumb(&u))
                        .filter(|u| !u.is_empty()),
                    start_epoch: start,
                    end_epoch: end,
                    paused,
                }
            }
        };
        if tx.send(msg).is_err() {
            // Presence thread is gone; stop trying.
            self.discord_tx = None;
        }
    }

    /// Publish the current playback state to the OS media controls
    /// (no-op when disabled). Called every loop iteration; playwire
    /// suppresses redundant updates internally.
    pub(super) fn sync_media(&self) {
        let Some(svc) = &self.media else {
            return;
        };
        use crate::platform::media_controls::{PlaybackStatus, Snapshot};
        let status = match self.player.state {
            PlayState::Playing => PlaybackStatus::Playing,
            PlayState::Paused => PlaybackStatus::Paused,
            PlayState::Stopped => PlaybackStatus::Stopped,
        };
        let (title, artists, album, url, art_url, track_id, length_us) = match self.current.as_ref()
        {
            Some(t) => {
                let dur = self
                    .player
                    .duration_secs
                    .or_else(|| t.duration_secs.map(|s| s as f64));
                (
                    t.title.clone(),
                    t.artists.clone(),
                    t.album.clone().filter(|a| !a.trim().is_empty() && a != "—"),
                    Self::yt_watch_url(t).or_else(|| t.stream_url.clone()),
                    t.thumbnail_url
                        .as_deref()
                        .map(crate::cover::hq_thumb)
                        .filter(|u| !u.is_empty()),
                    if t.id.is_empty() {
                        t.title.clone()
                    } else {
                        t.id.clone()
                    },
                    dur.map(|d| (d * 1_000_000.0) as i64),
                )
            }
            None => (
                String::new(),
                Vec::new(),
                None,
                None,
                None,
                String::new(),
                None,
            ),
        };
        // "Next" exists when the queue has a following track, when the
        // results can seed one (mirrors `next()`), or when autoplay
        // similar will fetch radio picks at the end of the queue.
        let can_go_next = match self.queue_pos {
            Some(i) => i + 1 < self.queue.len(),
            None => !self.queue.is_empty() || !self.results.tracks.is_empty(),
        } || (self.cfg.player.autoplay_similar && self.current.is_some())
            // Repeat-all wraps to the first track; shuffle can always
            // pick another one — "Next" exists in both cases.
            || (self.cfg.player.repeat_mode() == RepeatMode::All && !self.queue.is_empty())
            || (self.cfg.player.shuffle && self.queue.len() > 1);
        let has_track = self.current.is_some();
        svc.publish(Snapshot {
            status,
            title,
            artists,
            album,
            url,
            art_url,
            track_id,
            length_us,
            position_us: (self.playback_position().max(0.0) * 1_000_000.0) as i64,
            volume: (self.cfg.player.volume.min(100) as f64) / 100.0,
            can_go_next,
            can_go_previous: self.queue_pos.map(|i| i > 0).unwrap_or(false),
            can_seek: has_track && length_us.is_some(),
        });
    }

    /// Resume playback for a Play command: unpause normally, but reload
    /// the (kept) current track after a media-controls Stop unloaded it.
    pub(super) async fn media_play(&mut self) {
        if self.player.state == PlayState::Stopped {
            if let Some(t) = self.current.clone() {
                if t.provider == "remote" {
                    if let Some(url) = t.stream_url.clone() {
                        self.open_uri(url).await;
                        return;
                    }
                }
                self.play_track(t).await;
            }
        } else if self.player.state == PlayState::Paused {
            let _ = self.player.set_paused(false).await;
            self.send_presence();
        }
    }

    /// Play a bare stream URL handed over by a desktop client
    /// (`OpenUri`, e.g. `playerctl` file/URL handoff): loaded directly,
    /// no provider resolution, no history/lyrics lookups.
    pub(super) async fn open_uri(&mut self, uri: String) {
        let uri = uri.trim().to_string();
        if !(uri.starts_with("http://")
            || uri.starts_with("https://")
            || uri.starts_with("file://"))
        {
            self.status = "media OpenUri: unsupported URI scheme".into();
            return;
        }
        // Cancel any in-flight provider resolution for the previous track.
        self.play_seq = self.play_seq.wrapping_add(1);
        self.autoplay_guard = true;
        self.eof_suppressed = false;
        let title = uri
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.split(['?', '#'])
                    .next()
                    .unwrap_or(s)
                    .trim_end_matches('/')
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| uri.clone());
        let track = Track {
            id: uri.clone(),
            title,
            artists: Vec::new(),
            album: None,
            album_id: None,
            duration_secs: None,
            explicit: None,
            isrc: None,
            thumbnail_url: None,
            provider: "remote".into(),
            stream_url: Some(uri.clone()),
        };
        if !self.queue.iter().any(|x| x.id == track.id) {
            self.queue.push(track.clone());
        }
        self.queue_pos = self.queue.iter().position(|x| x.id == track.id);
        self.queue_sel = self.queue_pos.unwrap_or(0);
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.broadcast_lyrics_cleared();
        self.resume_from = None;
        self.current_tracking = None;
        self.history_registered = true;
        let hint = uri.rsplit('.').next().filter(|ext| ext.len() <= 5);
        let headers = std::collections::HashMap::new();
        match self.player.load(&uri, &headers, hint).await {
            Ok(()) => {
                self.autoplay_guard = false;
                self.eof_suppressed = false;
                self.current = Some(track);
                self.current_info = Some("via media controls".into());
                self.restart_spectrum(&uri, &headers, hint);
                self.status = "Playing (via media controls)".into();
                self.save_session();
                self.send_presence();
                self.broadcast_lyrics_current();
            }
            Err(e) => {
                self.status = format!("media OpenUri failed: {e:#}");
                // Resolution is over: release the guard (it used to stay
                // set forever after a failure, killing autoplay until a
                // manual play happened to succeed) and consume the EOF
                // only if we were actually at one — a failed manual open
                // mid-track must not suppress that track's own EOF.
                self.autoplay_guard = false;
                self.eof_suppressed = self.player.eof_reached;
            }
        }
        self.sync_media();
    }

    /// Execute commands received from desktop media clients.
    pub(super) async fn poll_media_commands(&mut self) -> bool {
        use crate::platform::media_controls::MediaCommand as Cmd;
        let mut any = false;
        while let Ok(cmd) = self.media_cmd_rx.try_recv() {
            any = true;
            match cmd {
                Cmd::Play => self.media_play().await,
                Cmd::Pause => {
                    if self.player.state == PlayState::Playing {
                        let _ = self.player.set_paused(true).await;
                        self.send_presence();
                    }
                }
                Cmd::PlayPause => {
                    if self.player.state == PlayState::Stopped && self.current.is_some() {
                        self.media_play().await;
                    } else {
                        let _ = self.player.toggle().await;
                        self.send_presence();
                    }
                }
                Cmd::Stop => {
                    // Keep the track + queue position (unlike the `s` key,
                    // which clears them): Play reloads and resumes it.
                    let _ = self.player.stop().await;
                    self.play_seq = self.play_seq.wrapping_add(1);
                    self.resume_from = None;
                    self.clear_now_playing();
                    self.spectrum = None;
                    self.current_tracking = None;
                    self.history_registered = true;
                    self.history_listen_secs = 0.0;
                    self.last_listen_pos = 0.0;
                    self.autoplay_guard = false;
                    self.eof_suppressed = false;
                    self.status = "Stopped".into();
                    self.save_session();
                    self.send_presence();
                }
                Cmd::Next => self.next().await,
                Cmd::Previous => {
                    // Standard player behaviour: well into the track,
                    // Previous restarts it; near the start it goes back.
                    if self.playback_position() > 3.0 {
                        let _ = self.player.seek_to(0.0).await;
                    } else {
                        self.prev().await;
                    }
                }
                Cmd::SeekRelativeUs(us) => {
                    let _ = self.player.seek(us as f64 / 1_000_000.0).await;
                }
                Cmd::SeekToUs(us) => {
                    let _ = self.player.seek_to(us as f64 / 1_000_000.0).await;
                }
                Cmd::SetVolume(v) => {
                    let vol = (v.clamp(0.0, 1.0) * 100.0).round() as u8;
                    self.cfg.player.volume = vol;
                    self.mute_prev_volume = None;
                    let _ = self.player.set_volume(vol).await;
                    self.config_dirty = true;
                    self.save_session();
                }
                Cmd::Quit => {
                    self.should_quit = true;
                }
                Cmd::OpenUri(uri) => self.open_uri(uri).await,
            }
        }
        if any {
            self.sync_media();
        }
        any
    }
}

impl App {
    /// Send the listen to YouTube Music once enough of the track played
    /// (ArchiveTune registers history after 30 s by default).
    pub(super) async fn maybe_register_history(&mut self) -> bool {
        // Count real playback time: seeking or resuming a saved position must
        // not instantly satisfy the threshold.
        let pos = self.player.position_secs;
        if self.player.state == PlayState::Playing {
            let delta = (pos - self.last_listen_pos).clamp(0.0, 2.0);
            self.history_listen_secs += delta;
        }
        self.last_listen_pos = pos;
        // A session the server no longer recognizes will never register a
        // listen; skip instead of retrying every 30 s forever. The status
        // line already told the user to run `tuitone login`.
        if self.history_registered || !self.cfg.ytmusic.save_history || self.ytmusic_session_dead {
            return false;
        }
        let Some(url) = self.current_tracking.clone() else {
            return false;
        };
        // ArchiveTune HISTORY_DURATION_MIN/MAX: 1..=60 s.
        let threshold = self.cfg.ytmusic.history_threshold_secs.clamp(1, 60) as f64;
        if self.history_listen_secs < threshold {
            return false;
        }
        // Retry failed reports, but at most once every 30 s.
        if let Some(at) = self.last_history_attempt {
            if at.elapsed() < std::time::Duration::from_secs(30) {
                return false;
            }
        }
        let Some(t) = self.current.clone() else {
            return false;
        };
        self.last_history_attempt = Some(std::time::Instant::now());
        let provider = self.provider.clone();
        match provider.register_playback(&t, &url).await {
            Ok(()) => {
                self.history_registered = true;
                self.status = "History synced to YouTube Music".into();
            }
            Err(e) => {
                tracing::debug!("history registration failed (will retry): {e:#}");
                self.status = format!("History sync failed (retrying): {e:#}");
            }
        }
        true
    }

    /// Fetch YouTube Music account history (`FEmusic_history`) in the background.
    pub fn request_account_history(&mut self) {
        if self.provider.account().is_none() {
            self.status = "Sign in first (`tuitone login`) to sync YouTube Music history".into();
            return;
        }
        if self.history_syncing {
            return;
        }
        self.history_syncing = true;
        self.history_sync_manual = true;
        self.status = "Syncing history from YouTube Music …".into();
        let p = self.provider.clone();
        let tx = self.history_tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(p.account_history().await);
        });
    }

    pub(super) fn poll_account_history(&mut self) -> bool {
        let mut changed = false;
        while let Ok(res) = self.history_rx.try_recv() {
            self.history_syncing = false;
            changed = true;
            // A manual sync (`r`) owns the status line for its result;
            // the automatic startup sync only speaks up when the saved
            // session turned out to be dead (see Err arm).
            let manual = std::mem::take(&mut self.history_sync_manual);
            match res {
                Ok(remote) => {
                    let remote_n = remote.len();
                    if manual {
                        self.status =
                            format!("Synced {remote_n} tracks from your YouTube Music history");
                    }
                    if !remote.is_empty() {
                        // Merge remote history (newest first) with local history,
                        // keeping local-only tracks while avoiding duplicates.
                        let mut merged: Vec<Track> = Vec::with_capacity(100);
                        let mut seen = std::collections::HashSet::new();
                        for t in remote.into_iter().chain(self.history.iter().cloned()) {
                            if seen.insert(t.id.clone()) {
                                merged.push(t);
                                if merged.len() >= 100 {
                                    break;
                                }
                            }
                        }
                        self.history = merged;
                        self.history_sel =
                            self.history_sel.min(self.history.len().saturating_sub(1));
                        self.save_history();
                    }
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    let session_dead = msg.contains("session expired");
                    if session_dead {
                        self.ytmusic_session_dead = true;
                    }
                    if session_dead || manual {
                        self.status = format!("YT Music history sync failed: {msg}");
                    }
                    tracing::debug!("account history sync failed: {msg}");
                }
            }
        }
        changed
    }
}
