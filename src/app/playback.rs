//! Playback flow: resolving/starting tracks, queue transport, spectrum restart.

use super::*;
use crate::core::StreamInfo;
use crate::history::fmt_dur;

/// Short `Format · NNN kbps` label for a resolved stream, from whatever
/// the provider reported: the mime type (including its `codecs="…"`
/// parameter, e.g. YouTube's `audio/webm; codecs="opus"`), falling back
/// to the `mime=` query parameter googlevideo URLs carry, plus the
/// bitrate when known. `None` when nothing usable is known (e.g. the
/// yt-dlp `-g` path reports neither) — callers then show the provider
/// alone rather than guessing.
pub(super) fn stream_label(info: &StreamInfo) -> Option<String> {
    let mime = info
        .mime_type
        .clone()
        .or_else(|| url_query_param(&info.url, "mime"));
    let mime_l = mime.as_deref().unwrap_or("").to_lowercase();
    // Codec token: prefer the mime `codecs="…"` parameter, then a real
    // codec name in `codecs` (ytmusic puts its quality label there —
    // "AUDIO_QUALITY_MEDIUM" must not be mistaken for a codec).
    let from_mime = mime
        .as_deref()
        .and_then(|m| m.split("codecs=").nth(1))
        .map(|c| c.trim().trim_matches('"').to_string());
    let from_field = info.codecs.as_deref().filter(|c| {
        let c = c.to_lowercase();
        c.contains("opus")
            || c.contains("vorbis")
            || c.contains("mp4a")
            || c.contains("aac")
            || c.contains("flac")
            || c.contains("mp3")
    });
    let codec_raw = from_mime.or_else(|| from_field.map(str::to_string));
    let format = codec_label(codec_raw.as_deref()).or_else(|| {
        if mime_l.contains("opus") {
            Some("Opus".to_string())
        } else if mime_l.contains("flac") {
            Some("FLAC".to_string())
        } else if mime_l.contains("webm") {
            Some("WebM".to_string())
        } else if mime_l.contains("mp4") || mime_l.contains("m4a") {
            Some("AAC".to_string())
        } else if mime_l.contains("mpeg") {
            Some("MP3".to_string())
        } else if mime_l.contains("ogg") {
            Some("Vorbis".to_string())
        } else if mime_l.contains("x-mpegurl") || mime_l.contains("dash") {
            Some("HLS/DASH".to_string())
        } else {
            info.format_hint
                .as_deref()
                .map(|h| h.to_uppercase())
                .filter(|h| !h.is_empty())
        }
    });
    let kbps = info
        .bitrate
        .filter(|b| *b > 0)
        .map(|b| (u64::from(b) + 500) / 1000);
    match (format, kbps) {
        (Some(f), Some(k)) => Some(format!("{f} · {k} kbps")),
        (Some(f), None) => Some(f),
        (None, Some(k)) => Some(format!("{k} kbps")),
        (None, None) => None,
    }
}

fn codec_label(codec: Option<&str>) -> Option<String> {
    let c = codec?.to_lowercase();
    if c.contains("opus") {
        Some("Opus".to_string())
    } else if c.contains("vorbis") {
        Some("Vorbis".to_string())
    } else if c.contains("flac") {
        Some("FLAC".to_string())
    } else if c.contains("mp4a") || c.contains("aac") {
        Some("AAC".to_string())
    } else if c.contains("mp3") {
        Some("MP3".to_string())
    } else if c.contains("av01") || c.contains("av1") {
        Some("AV1".to_string())
    } else {
        None
    }
}

fn url_query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split('?').nth(1)?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == name {
                return Some(
                    v.replace("%2F", "/")
                        .replace("%2f", "/")
                        .replace("%3A", ":")
                        .replace("%3a", ":"),
                );
            }
        }
    }
    None
}

impl App {
    /// (Re)start the real-time spectrum analyzer for a resolved stream.
    /// DASH/HLS manifests and undecodable formats yield None (UI falls
    /// back to decorative bars). Never blocks: all work happens
    /// in the analyzer's own thread.
    pub(super) fn restart_spectrum(
        &mut self,
        url: &str,
        headers: &std::collections::HashMap<String, String>,
        format_hint: Option<&str>,
    ) {
        self.spectrum = if self.cfg.spectrum.enabled {
            crate::spectrum::SpectrumAnalyzer::start(
                url,
                headers,
                format_hint,
                &self.cfg.spectrum.ffmpeg_binary,
            )
        } else {
            None
        };
    }

    /// Ensure `t` is in the queue and mark it as the playing entry, then
    /// start it. Every non-queue playback path (search results, autocomplete
    /// picks) goes through here so repeat/next/prev always have a valid
    /// `queue_pos` for the track that is actually playing — otherwise
    /// repeat-one replayed a stale queue entry or stopped at EOF.
    pub async fn play_queued(&mut self, t: Track) {
        match self.queue.iter().position(|x| x.id == t.id) {
            Some(i) => {
                self.queue_pos = Some(i);
                self.queue_sel = i;
            }
            None => {
                self.queue.push(t.clone());
                let i = self.queue.len() - 1;
                self.queue_pos = Some(i);
                self.queue_sel = i;
            }
        }
        self.play_track(t).await;
    }

    pub async fn play_track(&mut self, t: Track) {
        self.autoplay_guard = true;
        // Starting a new play is a fresh playback lifecycle: clear any
        // stale EOF suppression left by a failed resolve/load of a
        // previous attempt (it used to stick forever when the player was
        // not at EOF, silently disabling repeat/autoplay).
        self.eof_suppressed = false;
        self.status = format!("Resolving: {} — {} …", t.title, t.artist_line());
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.broadcast_lyrics_cleared();
        self.resume_from = None;
        self.current_tracking = None;
        self.history_registered = false;
        self.last_history_attempt = None;
        self.history_listen_secs = 0.0;
        self.last_listen_pos = 0.0;
        self.kick_cover(&t);
        // Resolve the stream in the background: module JS search and YTM
        // requests can take seconds and used to freeze the whole TUI.
        self.play_seq = self.play_seq.wrapping_add(1);
        let seq = self.play_seq;
        let modules = self.modules.clone();
        let provider = self.provider.clone();
        let use_modules = self.use_modules;
        let track = t.clone();
        let tx = self.play_tx.clone();
        tokio::spawn(async move {
            let (attempts, resolved) =
                resolve_playback(&track, modules, provider, use_modules).await;
            let _ = tx.send(PlayMsg {
                seq,
                track,
                attempts,
                resolved,
            });
        });
    }

    /// Apply a finished background resolution: load into mpv (fast) and
    /// update the now-playing state.
    pub(super) async fn poll_play(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.play_rx.try_recv() {
            if msg.seq != self.play_seq {
                continue;
            }
            changed = true;
            self.module_attempts = msg.attempts;
            match msg.resolved {
                Ok((info, note)) => {
                    self.status = "Starting playback …".into();
                    match self
                        .player
                        .load(&info.url, &info.headers, info.format_hint.as_deref())
                        .await
                    {
                        Ok(()) => {
                            self.autoplay_guard = false;
                            self.eof_suppressed = false;
                            self.current = Some(msg.track.clone());
                            // Provider + format/bitrate when known, e.g.
                            // "ytmusic:VISIONOS · Opus · 160 kbps" — shown
                            // next to PLAYING in the queue rail and footer.
                            let display_note = match stream_label(&info) {
                                Some(label) => format!("{note} · {label}"),
                                None => note.clone(),
                            };
                            self.current_info = Some(display_note.clone());
                            if let Some(pos) = self.resume_from.take() {
                                let _ = self.player.seek(pos).await;
                                self.player.position_secs = pos.max(0.0);
                                self.last_listen_pos = pos.max(0.0);
                                self.status =
                                    format!("Resumed from {} ({display_note})", fmt_dur(pos));
                            } else {
                                self.status = format!("Playing ({display_note})");
                            }
                            self.restart_spectrum(
                                &info.url,
                                &info.headers,
                                info.format_hint.as_deref(),
                            );
                            self.current_storyboard_spec = info.storyboard_spec.clone();
                            self.kick_canvas(&msg.track.clone(), info.storyboard_spec.as_deref());
                            self.current_tracking = info.playback_tracking.clone();
                            self.history_registered = false;
                            self.last_history_attempt = None;
                            // Reporting the listen writes to the account
                            // history, so it needs a login; without one the
                            // lookup/retry would just fail every 30 s.
                            if self.current_tracking.is_none()
                                && self.cfg.ytmusic.save_history
                                && !self.ytmusic_session_dead
                                && self.provider.account().is_some()
                            {
                                self.request_tracking_lookup(&msg.track);
                            }
                            self.record_history(&msg.track);
                            self.request_lyrics(&msg.track);
                            self.save_session();
                            self.send_presence();
                        }
                        Err(e) => {
                            self.status = format!("Playback error: {e:#}");
                            self.autoplay_guard = false;
                            // Consume the EOF only if we were actually at
                            // one; a failed manual play mid-track must not
                            // suppress the *current* track's eventual EOF
                            // (that disabled repeat/autoplay until the next
                            // successful play).
                            self.eof_suppressed = self.player.eof_reached;
                        }
                    }
                }
                Err(e) => {
                    self.status = format!("No stream available: {e:#}");
                    self.autoplay_guard = false;
                    self.eof_suppressed = self.player.eof_reached;
                }
            }
        }
        changed
    }
}

impl App {
    /// Enter in the artist page's right pane: play the previewed track
    /// with the previewed release's tracklist as the queue.
    pub async fn play_preview_selected(&mut self) {
        if let Some(t) = self
            .browse_preview_tracks
            .get(self.browse_preview_sel)
            .cloned()
        {
            self.queue = self.browse_preview_tracks.clone();
            self.queue_pos = Some(self.browse_preview_sel);
            self.queue_sel = self.browse_preview_sel;
            self.play_track(t).await;
        }
    }

    /// `a`/`A` in the right pane: queue the previewed track / the whole
    /// previewed release tracklist.
    pub(super) fn queue_preview(&mut self, all: bool) {
        if all {
            let n = self.browse_preview_tracks.len();
            if n == 0 {
                return;
            }
            self.queue
                .extend(self.browse_preview_tracks.iter().cloned());
            self.status = format!("Added {n} tracks to queue ({} total)", self.queue.len());
        } else if let Some(t) = self
            .browse_preview_tracks
            .get(self.browse_preview_sel)
            .cloned()
        {
            self.queue.push(t);
            self.queue_sel = self.queue.len() - 1;
            self.status = format!("Added to queue ({} tracks)", self.queue.len());
        }
    }

    /// `a` in the artist page's left pane: on a top track, queue it; on
    /// an album/EP row, queue the whole release (background fetch).
    pub(super) fn queue_selected_release(&mut self) {
        let Some(row) = self.browse_selectable().get(self.browse_sel).copied() else {
            return;
        };
        match row {
            BrowseRow::Top(_) => self.add_browse_to_queue(false),
            BrowseRow::Album(i) | BrowseRow::Ep(i) => {
                let rel = if matches!(row, BrowseRow::Album(_)) {
                    self.browse_albums.get(i).cloned()
                } else {
                    self.browse_eps.get(i).cloned()
                };
                if let Some(rel) = rel {
                    self.status = format!("Loading album: {} …", rel.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Album,
                        mode: BrowseMode::Queue,
                        id: &rel.id,
                        label: &rel.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
        }
    }

    pub(super) async fn play_selected_liked(&mut self) {
        let track = match self.library_pane {
            LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
            LibraryPane::History => self.history.get(self.history_sel).cloned(),
        };
        if let Some(t) = track {
            self.play_queued(t).await;
        }
    }

    /// Add the highlighted entry (any tab) to the queue.
    ///
    /// Guarded to Search/Library: from any other screen there is no
    /// visible selection to add, and a stray `a` press (e.g. while in
    /// Settings or on Now Playing) must not silently mutate the queue
    /// with whatever search result happens to be highlighted.
    pub fn add_selected_to_queue(&mut self) {
        if !matches!(self.screen, Screen::Search | Screen::Library) {
            return;
        }
        if self.screen == Screen::Library {
            let track = match self.library_pane {
                LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
                LibraryPane::History => self.history.get(self.history_sel).cloned(),
            };
            if let Some(t) = track {
                self.queue.push(t);
                self.queue_sel = self.queue.len() - 1;
                self.status = format!("Added to queue ({} tracks)", self.queue.len());
            }
            return;
        }
        // Discover: `a` queues the highlighted For-you pick.
        if self.screen == Screen::Search && self.query.trim().is_empty() {
            if self.discover_pane == DiscoverPane::ForYou {
                if let Some(t) = self.home.get(self.home_sel).cloned() {
                    self.queue.push(t);
                    self.queue_sel = self.queue.len() - 1;
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            return;
        }
        match self.search_tab {
            SearchTab::Tracks => {
                if let Some(t) = self.selected_track() {
                    self.queue.push(t);
                    self.queue_sel = self.queue.len() - 1;
                    self.status = format!("Added to queue ({} tracks)", self.queue.len());
                }
            }
            SearchTab::Albums => {
                if let Some(a) = self.selected_album() {
                    self.status = format!("Loading album: {} …", a.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Album,
                        mode: BrowseMode::Queue,
                        id: &a.id,
                        label: &a.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
            SearchTab::Artists => {
                if let Some(a) = self.selected_artist() {
                    self.status = format!("Loading top songs: {} …", a.name);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Artist,
                        mode: BrowseMode::Queue,
                        id: &a.id,
                        label: &a.name,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
            SearchTab::Playlists => {
                if let Some(p) = self.selected_playlist() {
                    self.status = format!("Loading playlist: {} …", p.title);
                    self.request_browse(BrowseRequest {
                        kind: BrowseKind::Playlist,
                        mode: BrowseMode::Queue,
                        id: &p.id,
                        label: &p.title,
                        subtitle: "",
                        seed_id: "",
                        image_url: None,
                    });
                }
            }
        }
    }
}

/// What an advance (manual `n` / media Next, or the automatic
/// end-of-track advance) should do. Decided by
/// [`App::advance_plan`] so the repeat/shuffle rules are testable
/// without starting playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Advance {
    /// Play the queue track at this index.
    Play(usize),
    /// Replay the queue track at this index (repeat-one at EOF).
    ReplayAt(usize),
    /// Queue exhausted: fetch "similar" radio picks (autoplay-similar).
    Similar,
    /// Queue exhausted and nothing to fetch: stop at the end.
    End,
}

/// Random index in `0..len` other than `current` (shuffle's "next
/// track" must never be the one already playing). No `rand` dependency:
/// a xorshift64* seeded from the wall clock and pid is plenty here.
pub(super) fn shuffle_index(current: usize, len: usize) -> usize {
    debug_assert!(len > 1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut x = now ^ ((std::process::id() as u64) << 32) ^ 0x2545_5A5A_1234_9876;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    let mut pick = (r % (len - 1) as u64) as usize;
    if pick >= current {
        pick += 1;
    }
    pick
}

impl App {
    /// Whether playback should move on when a track ends on its own:
    /// either autoplay-next is on, or a repeat mode is (looping implies
    /// the music continues, even with autoplay-next off). Shuffle alone
    /// does not imply continuation — it only changes the order.
    pub(super) fn want_eof_advance(&self) -> bool {
        self.cfg.player.autoplay_next || self.cfg.player.repeat_mode() != RepeatMode::Off
    }

    /// Cycle the repeat mode (`r`): off → all → one. `delta < 0` steps
    /// backwards (Settings ←). Persisted via config on exit like the
    /// other playback toggles; the status line says the new mode.
    pub(super) fn cycle_repeat(&mut self, delta: i32) {
        let mode = self.cfg.player.repeat_mode();
        let next = if delta < 0 {
            mode.cycle_back()
        } else {
            mode.cycle()
        };
        self.cfg.player.set_repeat_mode(next);
        self.config_dirty = true;
        self.status = match next {
            RepeatMode::Off => "Repeat: off".into(),
            RepeatMode::All => "Repeat: all (whole queue loops)".into(),
            RepeatMode::One => "Repeat: one (this track loops)".into(),
        };
    }

    /// Toggle shuffle (`S`): the next track becomes a random pick.
    pub(super) fn toggle_shuffle(&mut self) {
        self.cfg.player.shuffle = !self.cfg.player.shuffle;
        self.config_dirty = true;
        self.status = if self.cfg.player.shuffle {
            "Shuffle: ON (next track is random)".into()
        } else {
            "Shuffle: OFF".into()
        };
    }

    /// Queue index of the track that is actually playing: prefers
    /// `queue_pos` when it still names `current`, otherwise locates
    /// `current` in the queue by id. `queue_pos` can lag behind `current`
    /// (legacy sessions, tracks played outside the queue), and repeat-one
    /// must follow the playing track, not a stale index.
    pub(super) fn current_queue_pos(&self) -> Option<usize> {
        let cur = self.current.as_ref()?;
        self.queue_pos
            .filter(|&i| self.queue.get(i).is_some_and(|t| t.id == cur.id))
            .or_else(|| self.queue.iter().position(|t| t.id == cur.id))
    }

    /// Decide the next advance. Assumes an empty queue was already
    /// rebuilt from the search results by the caller.
    ///
    /// Precedence: repeat-one (automatic EOF only) replays the current
    /// track; shuffle picks any other track; otherwise the next index,
    /// wrapping to 0 at the end under repeat-all; at the very end,
    /// autoplay-similar fetches radio picks — repeat-all wins over
    /// similar because the user explicitly asked to loop the queue.
    /// Manual `n` under repeat-one advances normally (it is a skip,
    /// not an ending).
    pub(super) fn advance_plan(&self, at_eof: bool) -> Advance {
        if self.queue.is_empty() {
            return if self.cfg.player.autoplay_similar && self.current.is_some() {
                Advance::Similar
            } else {
                Advance::End
            };
        }
        let pos = self.queue_pos.filter(|&i| i < self.queue.len());
        let repeat = self.cfg.player.repeat_mode();
        if at_eof && repeat == RepeatMode::One {
            let replay_pos = if self.current.is_some() {
                self.current_queue_pos().or(pos)
            } else {
                pos
            };
            if let Some(i) = replay_pos {
                return Advance::ReplayAt(i);
            }
        }
        if self.cfg.player.shuffle && self.queue.len() > 1 {
            if let Some(i) = pos {
                return Advance::Play(shuffle_index(i, self.queue.len()));
            }
        }
        match pos {
            None => Advance::Play(0),
            Some(i) if i + 1 < self.queue.len() => Advance::Play(i + 1),
            Some(_) => {
                if repeat == RepeatMode::All {
                    Advance::Play(0)
                } else if self.cfg.player.autoplay_similar {
                    Advance::Similar
                } else {
                    Advance::End
                }
            }
        }
    }

    /// Manual skip (`n`, media Next): honours shuffle and repeat-all
    /// wrapping, but repeat-one does not trap the skip.
    pub async fn next(&mut self) {
        self.advance(false).await;
    }

    /// Automatic advance when a track ends: this is where repeat-one
    /// replays and repeat-all wraps (see `advance_plan`).
    pub(super) async fn next_at_eof(&mut self) {
        self.advance(true).await;
    }

    async fn advance(&mut self, at_eof: bool) {
        // Repeat-one loops the track that is playing, even if the queue
        // was cleared or never listed it: keep `queue_pos` pointing at
        // it so `ReplayAt` has a queue entry for duration/fallback.
        if at_eof && self.cfg.player.repeat_mode() == RepeatMode::One {
            if let Some(cur) = self.current.clone() {
                match self.current_queue_pos() {
                    Some(i) => {
                        self.queue_pos = Some(i);
                        self.queue_sel = i;
                    }
                    None => {
                        self.queue.push(cur);
                        let i = self.queue.len() - 1;
                        self.queue_pos = Some(i);
                        self.queue_sel = i;
                    }
                }
            }
        }
        if self.queue.is_empty() && !at_eof {
            // Manual skip with no queue yet: build one from the current
            // search results. At EOF this must not happen — a cleared
            // queue would otherwise start playing the first search result.
            self.queue = self.results.tracks.clone();
            self.queue_pos = None;
        }
        match self.advance_plan(at_eof) {
            Advance::Play(nxt) => {
                self.queue_pos = Some(nxt);
                self.queue_sel = nxt;
                let t = self.queue[nxt].clone();
                self.play_track(t).await;
            }
            Advance::ReplayAt(i) => {
                self.replay_at(i).await;
            }
            Advance::Similar => {
                // Queue exhausted: Settings → Autoplay similar fetches
                // YouTube Music "Up Next" radio tracks for the
                // current/last track, falling back to "For you" picks
                // only if no related tracks are available.
                // Radio fetch runs in the background now (poll_browse
                // applies the picks, falling back to "For you" when
                // radio is empty). With no seed track there is nothing
                // to fetch: fall straight through to the in-memory home
                // picks via an empty Similar reply.
                match self.current.clone().or_else(|| self.queue.last().cloned()) {
                    Some(seed) => {
                        self.request_similar(&seed);
                    }
                    None => {
                        let picks: Vec<Track> = self
                            .home
                            .iter()
                            .filter(|t| !self.queue.iter().any(|q| q.id == t.id))
                            .take(10)
                            .cloned()
                            .collect();
                        if !picks.is_empty() {
                            let n = picks.len();
                            self.queue.extend(picks);
                            self.queue_pos = Some(self.queue.len() - n);
                            self.queue_sel = self.queue.len() - n;
                            let t = self.queue[self.queue.len() - n].clone();
                            self.status = format!("Autoplay: {n} For you picks");
                            self.play_track(t).await;
                        }
                    }
                }
            }
            Advance::End => {
                self.status = "End of queue".into();
                // Consume the EOF (if any) so the autoplay check cannot
                // spin on this end-of-queue state at every poll. A manual
                // skip past the last track is not an EOF though — setting
                // the flag there used to disable repeat/autoplay for the
                // still-playing track's eventual end.
                if at_eof {
                    self.eof_suppressed = true;
                }
            }
        }
    }

    /// Repeat-one restart, in place: the track ended, so `toggle` is
    /// mpv's seek-to-0-and-play EOF restart (see `backend_toggle`) —
    /// same stream, no re-resolve, and lyrics/cover/spectrum (all
    /// position-indexed) stay put instead of being fetched again
    /// every loop. Falls back to a full `play_track` reload only if
    /// the in-place restart did not take (file somehow unloaded).
    async fn replay_at(&mut self, i: usize) {
        let restarted = if self.player.eof_reached {
            let _ = self.player.toggle().await;
            self.player.state == PlayState::Playing
        } else {
            false
        };
        if restarted {
            // A successful restart is a fresh playback lifecycle; clear
            // the consumed-EOF state so the *next* track end advances.
            self.autoplay_guard = false;
            self.eof_suppressed = false;
            self.last_player_poll = std::time::Instant::now();
            self.player.position_secs = 0.0;
            // The run loop cleared duration before advancing; restore
            // the track's own so the progress bar does not go blank
            // until the next player poll re-observes it.
            if self.player.duration_secs.is_none() {
                self.player.duration_secs = self
                    .current
                    .as_ref()
                    .or_else(|| self.queue.get(i))
                    .and_then(|t| t.duration_secs)
                    .map(|s| s as f64);
            }
            self.lyrics_scroll = 0;
            // Listen accounting starts fresh for this loop, like a new
            // play; an already-synced listen stays synced.
            self.history_listen_secs = 0.0;
            self.last_listen_pos = 0.0;
            self.status = "Repeat one — playing again".into();
            self.send_presence();
            // Re-send the lyrics at the top of the repeated song so the
            // Quickshell timesync view starts from the beginning again.
            self.broadcast_lyrics_current();
        } else if let Some(t) = self.current.clone().or_else(|| self.queue.get(i).cloned()) {
            // Full reload fallback: keep the truthful "Resolving…" status
            // from play_track instead of overwriting it with success.
            self.play_track(t).await;
        }
    }

    pub async fn prev(&mut self) {
        if let Some(i) = self.queue_pos {
            if i > 0 {
                self.queue_pos = Some(i - 1);
                self.queue_sel = i - 1;
                let t = self.queue[self.queue_pos.unwrap()].clone();
                self.play_track(t).await;
            }
        }
    }
}

impl App {
    /// Playback position with a short local extrapolation since the last mpv
    /// poll (capped so a stalled backend cannot run away). Used by the
    /// progress bar and the spectrum — both update at the redraw rate.
    pub fn playback_position(&self) -> f64 {
        if self.player.state == PlayState::Playing {
            let extra = self
                .last_player_poll
                .elapsed()
                .as_secs_f64()
                .clamp(0.0, 0.3);
            let est = self.player.position_secs + extra;
            match self.player.duration_secs {
                Some(d) if d > 0.0 => est.min(d),
                _ => est,
            }
        } else {
            self.player.position_secs
        }
    }

    pub fn progress(&self) -> (f64, Option<f64>) {
        (self.playback_position(), self.player.duration_secs)
    }

    /// Whether the visualizer is fed by decoded audio right now. The UI uses
    /// this one source of truth for both the card label and which bars to
    /// draw, so "live FFT" can never be shown over fake bars (or vice versa).
    pub fn spectrum_is_live(&self) -> bool {
        // AGENTS.md rule 3: paused/stopped must render flat silence, not
        // frozen bars labelled "live FFT". The decoded bands stay cached
        // across a pause, so the play state has to gate them here — this
        // predicate drives both the label and which bars are drawn.
        self.player.state == PlayState::Playing
            && self
                .spectrum
                .as_ref()
                .map(|s| s.spectrum_at(self.playback_position()).is_some())
                .unwrap_or(false)
    }

    /// Real spectral bands at the current position, if decoded yet.
    pub fn live_spectrum(&self) -> Option<crate::spectrum::BandLevels> {
        if self.player.state != PlayState::Playing {
            return None;
        }
        self.spectrum
            .as_ref()
            .and_then(|s| s.spectrum_at(self.playback_position()))
    }

    #[allow(dead_code)]
    pub fn is_demo(&self) -> bool {
        self.no_player
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(
        mime: Option<&str>,
        codecs: Option<&str>,
        bitrate: Option<u32>,
        url: &str,
    ) -> StreamInfo {
        StreamInfo {
            url: url.to_string(),
            mime_type: mime.map(str::to_string),
            codecs: codecs.map(str::to_string),
            bitrate,
            sample_rate: None,
            headers: Default::default(),
            expires_at_ms: None,
            resolved_by: "ytmusic:VISIONOS".into(),
            format_hint: None,
            playback_tracking: None,
            storyboard_spec: None,
        }
    }

    #[test]
    fn stream_label_reads_codec_param_and_bitrate() {
        // YouTube adaptive format as stream_info_from records it:
        // mime carries codecs="opus", `codecs` holds the quality label.
        let i = info(
            Some("audio/webm; codecs=\"opus\""),
            Some("AUDIO_QUALITY_MEDIUM"),
            Some(159_900),
            "https://rr.example/videoplayback?itag=251",
        );
        assert_eq!(stream_label(&i).as_deref(), Some("Opus · 160 kbps"));
    }

    #[test]
    fn stream_label_falls_back_to_url_mime_param() {
        // yt-dlp -g style: no mime/bitrate fields, URL carries mime=.
        let i = info(
            None,
            None,
            None,
            "https://rr.example/videoplayback?itag=140&mime=audio%2Fmp4&clen=42",
        );
        assert_eq!(stream_label(&i).as_deref(), Some("AAC"));
    }

    #[test]
    fn stream_label_none_when_nothing_known() {
        let i = info(None, None, None, "file:///tone.flac");
        assert_eq!(stream_label(&i), None);
        let i = info(
            None,
            Some("AUDIO_QUALITY_HIGH"),
            Some(128_000),
            "https://x/y",
        );
        assert_eq!(stream_label(&i).as_deref(), Some("128 kbps"));
    }
}
