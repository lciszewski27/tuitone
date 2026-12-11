//! Playback flow: resolving/starting tracks, queue transport, spectrum restart.

use super::*;
use crate::history::fmt_dur;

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

    pub async fn play_track(&mut self, t: Track) {
        self.autoplay_guard = true;
        self.status = format!("Resolving: {} — {} …", t.title, t.artist_line());
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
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
                            self.current = Some(msg.track.clone());
                            self.current_info = Some(note.clone());
                            if let Some(pos) = self.resume_from.take() {
                                let _ = self.player.seek(pos).await;
                                self.player.position_secs = pos.max(0.0);
                                self.last_listen_pos = pos.max(0.0);
                                self.status = format!("Resumed from {} ({note})", fmt_dur(pos));
                            } else {
                                self.status = format!("Playing ({note})");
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
                            self.eof_suppressed = true;
                        }
                    }
                }
                Err(e) => {
                    self.status = format!("No stream available: {e:#}");
                    self.autoplay_guard = false;
                    self.eof_suppressed = true;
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
            if !self.queue.iter().any(|x| x.id == t.id) {
                self.queue.push(t.clone());
            }
            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
            // Keep the Queue cursor on the playing row (like Search play
            // does), so pressing `3` afterwards highlights the right track.
            if let Some(p) = self.queue_pos {
                self.queue_sel = p;
            }
            self.play_track(t).await;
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

impl App {
    pub async fn next(&mut self) {
        if self.queue.is_empty() {
            // Build a queue from the current results
            self.queue = self.results.tracks.clone();
            self.queue_pos = None;
        }
        let nxt = match self.queue_pos {
            None => 0,
            Some(i) => i + 1,
        };
        if nxt < self.queue.len() {
            self.queue_pos = Some(nxt);
            self.queue_sel = nxt;
            let t = self.queue[nxt].clone();
            self.play_track(t).await;
            return;
        }
        // Queue exhausted: Settings → Autoplay similar fetches YouTube Music
        // "Up Next" radio tracks for the current/last track, falling back to
        // "For you" picks only if no related tracks are available.
        if self.cfg.player.autoplay_similar {
            // Radio fetch runs in the background now (poll_browse applies
            // the picks, falling back to "For you" when radio is empty).
            // With no seed track there is nothing to fetch: fall straight
            // through to the in-memory home picks via an empty Similar reply.
            match self.current.clone().or_else(|| self.queue.last().cloned()) {
                Some(seed) => {
                    self.request_similar(&seed);
                    return;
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
                        return;
                    }
                }
            }
        }
        self.status = "End of queue".into();
        // Consume the EOF (if any) so the autoplay check cannot spin
        // on this end-of-queue state at every poll.
        self.eof_suppressed = true;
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
