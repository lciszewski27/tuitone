//! Preparing playback-adjacent content: lyrics (fetch/choose), cover art,
//! storyboard canvas, and playback-tracking lookups.

use super::storyboard::storyboard_frames;
use super::*;

impl App {
    /// Start fetching lyrics in the background, so starting a track never
    /// blocks the event loop. Results arrive via `poll_lyrics`.
    pub(super) fn request_lyrics(&mut self, t: &Track) {
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.lyrics_pending = true;
        self.lyrics_choices.clear();
        self.lyrics_choice_previews.clear();
        self.lyrics_choice_sel = 0;
        self.lyrics_overlay = false;
        // Tell Quickshell a new track started immediately; the ready (or
        // unavailable) message follows when the lookup settles.
        self.broadcast_lyrics_pending(t);
        let modules = self.modules.clone();
        let provider = self.provider.clone();
        let use_modules = self.use_modules;
        let order = crate::lyrics::normalize_order(&self.cfg.lyrics.providers);
        let timeout = self.cfg.lyrics.timeout_secs;
        let track = t.clone();
        let tx = self.lyrics_tx.clone();
        tokio::spawn(async move {
            let mut candidates: Vec<Lyrics> = Vec::new();
            if use_modules {
                if let Some(l) = modules.lyrics_via_modules(&track).await {
                    candidates.push(l);
                }
            }
            if candidates.is_empty() {
                candidates = crate::lyrics::fetch_all_lyrics(&track, &order, timeout).await;
                if candidates.is_empty() {
                    if let Some(l) = provider.lyrics(&track).await.unwrap_or(None) {
                        candidates.push(l);
                    }
                }
            }
            let _ = tx.send(LyricsMsg {
                track_id: track.id.clone(),
                candidates,
            });
        });
    }

    pub(super) fn poll_lyrics(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.lyrics_rx.try_recv() {
            let current_matches = self
                .current
                .as_ref()
                .map(|c| c.id == msg.track_id)
                .unwrap_or(false);
            if !current_matches {
                continue;
            }
            changed = true;
            self.lyrics_pending = false;
            self.lyrics_choices = msg.candidates.clone();
            self.lyrics_choice_previews = msg
                .candidates
                .iter()
                .map(crate::lyrics::preview_lines)
                .collect();
            // The configured provider order decides what shows first,
            // unless the user previously picked a source for this track;
            // the chooser popup opens only on demand (`L`) when the
            // default source looks wrong — never unprompted.
            let preferred = self
                .current
                .as_ref()
                .and_then(|t| self.lyrics_prefs.get(&t.id))
                .and_then(|p| crate::lyrics::match_lyrics_pick(&msg.candidates, p));
            let sel = preferred.unwrap_or(0);
            self.lyrics_choice_sel = sel;
            self.apply_lyrics(msg.candidates.get(sel).cloned());
        }
        changed
    }

    /// Switch the displayed lyrics to another fetched candidate
    /// (chooser popup selection).
    pub(super) fn lyrics_choose(&mut self, idx: usize) {
        if let Some(l) = self.lyrics_choices.get(idx).cloned() {
            let label = crate::lyrics::source_label(&l);
            let pick = crate::lyrics::lyrics_pick(&l);
            let track_id = self
                .current
                .as_ref()
                .map(|t| t.id.clone())
                .filter(|id| !id.is_empty());
            self.lyrics_choice_sel = idx;
            self.apply_lyrics(Some(l));
            self.lyrics_overlay = false;
            self.status = format!("Lyrics source: {label}");
            if let Some(id) = track_id {
                self.lyrics_prefs.insert(id, pick);
                self.save_lyrics_choices();
            }
        }
    }

    pub(super) fn lyrics_overlay_move(&mut self, d: i32) {
        let n = self.lyrics_choices.len();
        if n == 0 {
            return;
        }
        let cur = self.lyrics_choice_sel.min(n - 1) as i32;
        self.lyrics_choice_sel = (cur + d).rem_euclid(n as i32) as usize;
    }

    /// Ask the provider to find this track on YouTube Music (useful when the
    /// stream came from a module) and return its history telemetry URL.
    pub(super) fn request_tracking_lookup(&mut self, t: &Track) {
        let provider = self.provider.clone();
        let track = t.clone();
        let tx = self.tracking_tx.clone();
        tokio::spawn(async move {
            let url = provider.playback_tracking_for(&track).await.ok().flatten();
            tracing::debug!(
                "history tracking lookup for {}: {}",
                track.id,
                if url.is_some() { "found" } else { "none" }
            );
            let _ = tx.send(TrackingMsg {
                track_id: track.id,
                url,
            });
        });
    }

    pub(super) fn poll_tracking(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.tracking_rx.try_recv() {
            let current_matches = self
                .current
                .as_ref()
                .map(|c| c.id == msg.track_id)
                .unwrap_or(false);
            if current_matches && self.current_tracking.is_none() {
                if let Some(url) = msg.url {
                    self.current_tracking = Some(url);
                    self.last_history_attempt = None;
                    changed = true;
                    tracing::debug!("history tracking found for {}", msg.track_id);
                }
            }
        }
        changed
    }

    pub(super) fn apply_lyrics(&mut self, found: Option<Lyrics>) {
        if let Some(l) = found.as_ref() {
            if l.format == "ttml" {
                self.lyrics_lines = crate::lyrics::parse_ttml(&l.text);
                if self.lyrics_lines.is_empty() {
                    self.lyrics_lines = crate::lyrics::parse_lrc(&l.text);
                }
            } else if l.format == "lrc" || l.format == "syllable" {
                self.lyrics_lines = crate::lyrics::parse_lrc(&l.text);
            } else {
                self.lyrics_lines.clear();
            }
            // Unison requires its credit at the END of the lyrics:
            // append it after a blank separator line, one synced line
            // per credit row ("submitted by …" gets its own row), all
            // flagged `credit` so they render dim gray instead of being
            // karaoke-highlighted. Each row carries its link target so
            // the UI can make it clickable without printing the URL.
            if !self.lyrics_lines.is_empty() {
                if let Some(rows) = crate::lyrics::attribution_rows(l) {
                    let t = self
                        .lyrics_lines
                        .last()
                        .map(|x| x.end_secs.unwrap_or(x.time_secs))
                        .unwrap_or(0.0);
                    let mut push_credit = |text: &str, link: Option<String>| {
                        self.lyrics_lines.push(crate::lyrics::LrcLine {
                            time_secs: t,
                            end_secs: None,
                            text: text.to_string(),
                            words: Vec::new(),
                            backing: None,
                            credit: true,
                            link,
                        });
                    };
                    push_credit("", None);
                    for row in rows {
                        push_credit(&row.text, row.url);
                    }
                }
            }
        } else {
            self.lyrics_lines.clear();
        }
        self.lyrics = found;
        self.broadcast_lyrics_current();
    }

    /// Linux-only Quickshell lyrics IPC: announce a track start.
    #[cfg(target_os = "linux")]
    pub(super) fn broadcast_lyrics_pending(&self, track: &Track) {
        if let Some(ipc) = &self.lyrics_ipc {
            ipc.publish(&crate::platform::lyrics_ipc::Message::pending(track));
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn broadcast_lyrics_pending(&self, _track: &Track) {}

    /// Publish the current track + whatever lyrics state we have. Used on
    /// lyrics arrival, source switch, replay restart and when the setting
    /// is enabled mid-track.
    #[cfg(target_os = "linux")]
    pub(super) fn broadcast_lyrics_current(&self) {
        let Some(ipc) = &self.lyrics_ipc else {
            return;
        };
        let msg = match self.current.as_ref() {
            None => crate::platform::lyrics_ipc::Message::cleared(),
            Some(t) if self.lyrics_pending => crate::platform::lyrics_ipc::Message::pending(t),
            Some(t) => crate::platform::lyrics_ipc::Message::for_track(
                t,
                self.lyrics.as_ref(),
                &self.lyrics_lines,
            ),
        };
        ipc.publish(&msg);
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn broadcast_lyrics_current(&self) {}

    /// Clear Quickshell's lyrics view when playback stops.
    #[cfg(target_os = "linux")]
    pub(super) fn broadcast_lyrics_cleared(&self) {
        if let Some(ipc) = &self.lyrics_ipc {
            ipc.publish(&crate::platform::lyrics_ipc::Message::cleared());
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn broadcast_lyrics_cleared(&self) {}

    /// Enter on Settings → Quickshell lyrics IPC. Linux-only: on other
    /// platforms the row is not compiled into the Settings list.
    pub(super) fn toggle_quickshell_ipc(&mut self) {
        #[cfg(not(target_os = "linux"))]
        {
            self.status = "Quickshell lyrics IPC: Linux only".into();
        }
        #[cfg(target_os = "linux")]
        {
            if self.cfg.lyrics.quickshell_ipc {
                self.cfg.lyrics.quickshell_ipc = false;
                self.lyrics_ipc = None;
                self.status = "Quickshell lyrics IPC: OFF".into();
            } else if self.no_player {
                self.cfg.lyrics.quickshell_ipc = true;
                self.status =
                    "Quickshell lyrics IPC: ON (inactive in --no-player demo mode)".into();
            } else {
                let socket = configured_lyrics_socket(&self.cfg.lyrics);
                match crate::platform::lyrics_ipc::LyricsIpc::start(socket.as_deref()) {
                    Ok(ipc) => {
                        tracing::debug!("lyrics-ipc: listening on {}", ipc.path().display());
                        self.cfg.lyrics.quickshell_ipc = true;
                        self.status =
                            format!("Quickshell lyrics IPC: ON ({})", ipc.path().display());
                        self.lyrics_ipc = Some(ipc);
                        self.broadcast_lyrics_current();
                    }
                    Err(e) => {
                        self.cfg.lyrics.quickshell_ipc = false;
                        self.lyrics_ipc = None;
                        self.status = format!("Quickshell lyrics IPC: failed ({e:#})");
                    }
                }
            }
            self.config_dirty = true;
        }
    }

    /// Whether the canvas animation is live (frames decoded, toggle on).
    pub fn canvas_active(&self) -> bool {
        self.cfg.ui.show_canvas
            && self
                .canvas
                .lock()
                .map(|s| s.proto.is_some())
                .unwrap_or(false)
    }

    pub(super) fn clear_canvas(&self) {
        if let Ok(mut s) = self.canvas.lock() {
            s.key = None;
            s.frames.clear();
            s.protos.clear();
            s.proto = None;
            s.idx = 0;
        }
    }

    /// Drop per-track artwork/lyrics so a stopped player never shows the
    /// previous track's cover or karaoke lines over "Nothing playing".
    pub(super) fn clear_now_playing(&mut self) {
        self.lyrics = None;
        self.lyrics_lines.clear();
        self.lyrics_scroll = 0;
        self.lyrics_pending = false;
        self.lyrics_overlay = false;
        self.broadcast_lyrics_cleared();
        self.clear_canvas();
        if let Ok(mut slot) = self.cover.lock() {
            slot.key = None;
            slot.proto = None;
            slot.proto_small = None;
            slot.proto_queue = None;
        }
    }

    /// Advance the canvas animation one frame when due (called each
    /// loop iteration; the frame swap itself is the only work).
    pub(super) fn tick_canvas(&self) {
        if !self.cfg.ui.show_canvas || self.player.state != PlayState::Playing {
            return;
        }
        let Ok(mut slot) = self.canvas.lock() else {
            return;
        };
        if slot.frames.len() < 2
            || slot.last_swap.elapsed() < std::time::Duration::from_millis(slot.frame_ms)
        {
            return;
        }
        // Swap pre-built protocols (no image clone/encode here — that
        // happened once per frame on the fetch thread). The outgoing
        // protocol goes back into its cache slot for the next loop.
        let prev = slot.idx.min(slot.frames.len() - 1);
        let next = (prev + 1) % slot.frames.len();
        if slot.protos.len() != slot.frames.len() {
            // Frames were replaced without rebuilding the cache (should
            // not happen — kick_canvas rebuilds both); fall back to a
            // fresh protocol for this frame only.
            slot.protos = (0..slot.frames.len()).map(|_| None).collect();
        }
        if slot.protos[next].is_none() {
            slot.protos[next] = Some(crate::cover::make_protocol(&slot.frames[next]));
        }
        slot.protos[prev] = slot.proto.take();
        slot.proto = slot.protos[next].take();
        slot.idx = next;
        slot.last_swap = std::time::Instant::now();
    }

    /// Start (or keep) the canvas animation for a track: resolves a
    /// BetterLyrics / Tidal / Apple canvas video and extracts frames
    /// on a background thread, falling back to storyboard sprite
    /// frames. Failures just leave the static cover in place.
    pub(super) fn kick_canvas(&self, track: &Track, storyboard_spec: Option<&str>) {
        if !self.cfg.ui.show_canvas {
            self.clear_canvas();
            return;
        }
        let key = format!("{}|{}|{}", track.id, track.title, track.artists.join(", "));
        {
            let Ok(mut slot) = self.canvas.lock() else {
                return;
            };
            if slot.key.as_deref() == Some(key.as_str()) {
                return;
            }
            slot.key = Some(key.clone());
            slot.frames.clear();
            slot.protos.clear();
            slot.proto = None;
            slot.idx = 0;
            slot.frame_ms = 350;
        }
        let slot = self.canvas.clone();
        let title = track.title.clone();
        let artist = track.artists.join(", ");
        let sp_dc = self.cfg.canvas.spotify_sp_dc.clone();
        let sp_key = self.cfg.canvas.spotify_sp_key.clone();
        let spec_owned = storyboard_spec.map(str::to_string);
        std::thread::spawn(move || {
            let Some(client) = crate::canvas::blocking_client() else {
                return;
            };
            let mut frames: Vec<std::sync::Arc<image::DynamicImage>> = Vec::new();
            let mut frame_ms = 350u64;
            if let Some(cached) = crate::canvas::cached_frames(&key) {
                frames = cached;
                frame_ms = crate::canvas::FRAME_MS;
            } else if !title.is_empty() && !artist.is_empty() {
                if let Some(url) =
                    crate::canvas::resolve_video_url(&client, &title, &artist, &sp_dc, &sp_key)
                {
                    frames = crate::canvas::extract_frames(&client, &url);
                    if frames.len() >= 2 {
                        frame_ms = crate::canvas::FRAME_MS;
                        crate::canvas::store_frames(&key, &frames);
                    }
                }
            }
            if frames.len() < 2 {
                if let Some(spec) = &spec_owned {
                    frames = storyboard_frames(&client, spec);
                }
            }
            if frames.len() < 2 {
                return;
            }
            // Build every frame's protocol HERE (fetch thread), so the
            // UI thread never encodes an image when the animation ticks.
            let protos: Vec<Option<ratatui_image::protocol::StatefulProtocol>> = frames
                .iter()
                .map(|f| Some(crate::cover::make_protocol(f)))
                .collect();
            if let Ok(mut s) = slot.lock() {
                if s.key.as_deref() == Some(key.as_str()) {
                    s.idx = 0;
                    s.frame_ms = frame_ms;
                    s.last_swap = std::time::Instant::now();
                    let mut protos = protos;
                    s.proto = protos.first_mut().and_then(|p| p.take());
                    s.protos = protos;
                    s.frames = frames;
                }
            }
        });
    }

    /// Fetch the track thumbnail in the background and build a
    /// terminal-graphics protocol for it. Never blocks playback:
    /// failures just leave the placeholder in place.
    pub(super) fn kick_cover(&self, t: &Track) {
        let raw = match t.thumbnail_url.clone() {
            Some(u) if !u.is_empty() => crate::cover::hq_thumb(&u),
            _ => {
                // No thumbnail on the row (album tracklists, some
                // browse rows): fall back to the BetterLyrics/Apple
                // static artwork for this exact song before giving up
                // to the placeholder — keyed like a normal cover so a
                // stale result can never overwrite a newer track.
                let key = format!("bl-static:{}|{}", t.title, t.artists.join(", "));
                if let Ok(slot) = self.cover.lock() {
                    if slot.key.as_deref() == Some(key.as_str()) && slot.proto.is_some() {
                        return;
                    }
                }
                if let Ok(mut slot) = self.cover.lock() {
                    slot.key = Some(key.clone());
                    slot.proto = None;
                    slot.proto_small = None;
                    slot.proto_queue = None;
                }
                let slot_arc = self.cover.clone();
                let title = t.title.clone();
                let artist = t.artists.join(", ");
                std::thread::spawn(move || {
                    let Some(client) = crate::canvas::blocking_client() else {
                        return;
                    };
                    let Some(url) = crate::canvas::better_lyrics_static(&client, &title, &artist)
                    else {
                        return;
                    };
                    let Ok(resp) = client.get(&url).send() else {
                        return;
                    };
                    if !resp.status().is_success() {
                        return;
                    }
                    let Ok(bytes) = resp.bytes() else {
                        return;
                    };
                    let Ok(img) = image::load_from_memory(&bytes) else {
                        return;
                    };
                    let img = std::sync::Arc::new(img);
                    let proto = crate::cover::make_protocol(&img);
                    let proto_small = crate::cover::make_protocol(&img);
                    let proto_queue = crate::cover::make_protocol(&img);
                    if let Ok(mut s) = slot_arc.lock() {
                        if s.key.as_deref() == Some(key.as_str()) {
                            s.proto = Some(proto);
                            s.proto_small = Some(proto_small);
                            s.proto_queue = Some(proto_queue);
                        }
                    }
                });
                return;
            }
        };
        // Skip if this exact image is already shown.
        if let Ok(slot) = self.cover.lock() {
            if slot.key.as_deref() == Some(&raw)
                && slot.proto.is_some()
                && slot.proto_small.is_some()
                && slot.proto_queue.is_some()
            {
                return;
            }
        }
        if let Ok(mut slot) = self.cover.lock() {
            slot.key = Some(raw.clone());
            slot.proto = None;
            slot.proto_small = None;
            slot.proto_queue = None;
        }
        let cache = self.cover_cache.clone();
        let slot_arc = self.cover.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        handle.spawn(async move {
            let img = cache.fetch(&raw).await;
            let Some(img) = img else { return };
            let proto = crate::cover::make_protocol(&img);
            let proto_small = crate::cover::make_protocol(&img);
            let proto_queue = crate::cover::make_protocol(&img);
            if let Ok(mut s) = slot_arc.lock() {
                if s.key.as_deref() == Some(&raw) {
                    s.proto = Some(proto);
                    s.proto_small = Some(proto_small);
                    s.proto_queue = Some(proto_queue);
                }
            }
        });
    }

    /// Refresh the search-preview pane for the highlighted result.
    /// Meta updates synchronously; the image fetches in the background.
    pub(super) fn kick_preview(&self) {
        let (url, kind, title, lines) = match self.search_tab {
            SearchTab::Tracks => match self.results.tracks.get(self.sel_track) {
                Some(t) => (
                    t.thumbnail_url.clone(),
                    "Track".to_string(),
                    t.title.clone(),
                    vec![
                        format!("Artist: {}", t.artist_line()),
                        format!("Album: {}", t.album.clone().unwrap_or_else(|| "—".into())),
                        format!("Duration: {}", t.duration_str()),
                        format!("ID: {}", t.id),
                        format!("Source: {}", t.provider),
                    ],
                ),
                None => (None, "Track".into(), "No results".into(), vec![]),
            },
            SearchTab::Albums => match self.results.albums.get(self.sel_album) {
                Some(a) => {
                    let mut lines = vec![
                        format!(
                            "Artist: {}",
                            if a.artists.is_empty() {
                                "—".into()
                            } else {
                                a.artists.join(", ")
                            }
                        ),
                        format!("ID: {}", a.id),
                        format!("Source: {}", a.provider),
                    ];
                    if let Some(y) = a.year {
                        lines.push(format!("Year: {y}"));
                    }
                    lines.push("Enter: browse album tracks".into());
                    (
                        a.thumbnail_url.clone(),
                        "Album".to_string(),
                        a.title.clone(),
                        lines,
                    )
                }
                None => (None, "Album".into(), "No results".into(), vec![]),
            },
            SearchTab::Artists => match self.results.artists.get(self.sel_artist) {
                Some(a) => (
                    a.thumbnail_url.clone(),
                    "Artist".to_string(),
                    a.name.clone(),
                    vec![
                        format!("ID: {}", a.id),
                        format!("Source: {}", a.provider),
                        "Enter: browse top songs".into(),
                    ],
                ),
                None => (None, "Artist".into(), "No results".into(), vec![]),
            },
            SearchTab::Playlists => match self.results.playlists.get(self.sel_playlist) {
                Some(p) => {
                    let mut lines =
                        vec![format!("ID: {}", p.id), format!("Source: {}", p.provider)];
                    if let Some(author) = p.author.as_ref().filter(|s| !s.trim().is_empty()) {
                        lines.push(format!("Author: {author}"));
                    }
                    if let Some(n) = p.track_count {
                        lines.push(format!("Tracks: {n}"));
                    }
                    lines.push("Enter: browse playlist tracks".into());
                    (
                        p.thumbnail_url.clone(),
                        "Playlist".to_string(),
                        p.title.clone(),
                        lines,
                    )
                }
                None => (None, "Playlist".into(), "No results".into(), vec![]),
            },
        };
        let hq = url
            .map(|u| crate::cover::hq_thumb(&u))
            .filter(|s| !s.is_empty());
        let mut slot = match self.preview.lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        slot.kind = kind;
        slot.title = title;
        slot.lines = lines;
        if slot.key == hq && (slot.proto.is_some() || slot.pending || hq.is_none()) {
            return;
        }
        slot.key = hq.clone();
        slot.proto = None;
        slot.pending = hq.is_some();
        if let Some(u) = hq {
            let cache = self.cover_cache.clone();
            let slot_arc = self.preview.clone();
            if tokio::runtime::Handle::try_current().is_ok() {
                tokio::spawn(async move {
                    let img = cache.fetch(&u).await;
                    if let Some(img) = img {
                        let proto = crate::cover::make_protocol(&img);
                        if let Ok(mut s) = slot_arc.lock() {
                            if s.key.as_deref() == Some(&u) {
                                s.proto = Some(proto);
                                s.pending = false;
                            }
                        }
                    } else if let Ok(mut s) = slot_arc.lock() {
                        if s.key.as_deref() == Some(&u) {
                            s.pending = false;
                        }
                    }
                });
            } else {
                slot.pending = false;
            }
        }
    }
}
