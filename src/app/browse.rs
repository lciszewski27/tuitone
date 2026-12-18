//! Browse screens (album/playlist/artist) and search-result pagination.

use super::persistence::{
    append_albums, append_artists, append_playlists, append_tracks, kind_index,
};
use super::*;

impl App {
    pub fn selected_album(&self) -> Option<Album> {
        self.results.albums.get(self.sel_album).cloned()
    }
    pub fn selected_artist(&self) -> Option<Artist> {
        self.results.artists.get(self.sel_artist).cloned()
    }
    pub fn selected_playlist(&self) -> Option<Playlist> {
        self.results.playlists.get(self.sel_playlist).cloned()
    }

    /// Play an album: fetch its tracks, replace the queue, play the first.
    /// Play the track highlighted on the Queue screen.
    pub async fn play_queue_selected(&mut self) {
        if self.queue.is_empty() {
            self.status = "Queue is empty — add tracks with `a` or Enter in Search".into();
            return;
        }
        let i = self.queue_sel.min(self.queue.len() - 1);
        self.queue_sel = i;
        self.queue_pos = Some(i);
        let t = self.queue[i].clone();
        self.play_track(t).await;
        self.save_session();
    }

    /// Remove the highlighted track from the queue (`x` on the Queue screen).
    pub async fn remove_queue_selected(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let i = self.queue_sel.min(self.queue.len() - 1);
        self.queue.remove(i);
        if self.queue_pos == Some(i) {
            // Removing what is playing stops playback instead of silently
            // keeping a track that is no longer in the queue.
            let _ = self.player.stop().await;
            self.play_seq = self.play_seq.wrapping_add(1);
            self.current = None;
            self.current_info = None;
            self.resume_from = None;
            self.clear_now_playing();
            self.current_tracking = None;
            self.history_registered = true;
            self.spectrum = None;
            self.queue_pos = None;
            self.autoplay_guard = false;
            self.eof_suppressed = false;
        } else if let Some(p) = self.queue_pos {
            if p > i {
                self.queue_pos = Some(p - 1);
            }
        }
        self.queue_sel = i.min(self.queue.len().saturating_sub(1));
        self.status = "Removed from queue".into();
        self.save_session();
        self.send_presence();
    }

    pub fn play_selected_album(&mut self) {
        let Some(a) = self.selected_album() else {
            return;
        };
        self.status = format!("Loading album: {} …", a.title);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Album,
            mode: BrowseMode::View,
            id: &a.id,
            label: &a.title,
            subtitle: &a.artists.join(", "),
            seed_id: "",
            image_url: a.thumbnail_url.clone(),
        });
    }

    /// Play a playlist the same way.
    pub fn play_selected_playlist(&mut self) {
        let Some(p) = self.selected_playlist() else {
            return;
        };
        self.status = format!("Loading playlist: {} …", p.title);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Playlist,
            mode: BrowseMode::View,
            id: &p.id,
            label: &p.title,
            subtitle: p.author.as_deref().unwrap_or(""),
            seed_id: "",
            image_url: p.thumbnail_url.clone(),
        });
    }

    /// Play an artist: fetch top songs, replace the queue, play the first.
    pub fn play_selected_artist(&mut self) {
        let Some(a) = self.selected_artist() else {
            return;
        };
        self.status = format!("Loading top songs: {} …", a.name);
        self.request_browse(BrowseRequest {
            kind: BrowseKind::Artist,
            mode: BrowseMode::View,
            id: &a.id,
            label: &a.name,
            subtitle: "Top songs",
            seed_id: "",
            image_url: a.thumbnail_url.clone(),
        });
    }

    /// Selectable rows of the artist page's left list, in display order.
    pub(super) fn browse_selectable(&self) -> Vec<BrowseRow> {
        let mut rows: Vec<BrowseRow> = (0..self.browse_tracks.len()).map(BrowseRow::Top).collect();
        rows.extend((0..self.browse_albums.len()).map(BrowseRow::Album));
        rows.extend((0..self.browse_eps.len()).map(BrowseRow::Ep));
        rows
    }

    /// Clear a browse image slot (selection moved to an item without
    /// artwork — without this the previous item's cover stays drawn
    /// next to the new item's details: the "wrong cover" bug).
    pub(super) fn clear_browse_image(&self, slot: &Arc<std::sync::Mutex<BrowseImageSlot>>) {
        if let Ok(mut s) = slot.lock() {
            s.key = None;
            s.proto = None;
            s.pending = false;
        }
    }

    /// Fetch one browse image (logo or preview cover) into its slot.
    pub(super) fn kick_browse_image(
        &self,
        slot: &Arc<std::sync::Mutex<BrowseImageSlot>>,
        url: &str,
    ) {
        let raw = crate::cover::hq_thumb(url);
        if let Ok(s) = slot.lock() {
            if s.key.as_deref() == Some(&raw) && (s.proto.is_some() || s.pending) {
                return;
            }
        }
        if let Ok(mut s) = slot.lock() {
            s.key = Some(raw.clone());
            s.proto = None;
            s.pending = true;
        }
        let cache = self.cover_cache.clone();
        let slot_arc = slot.clone();
        tokio::spawn(async move {
            let img = cache.fetch(&raw).await;
            let proto = img.as_ref().map(crate::cover::make_protocol);
            if let Ok(mut s) = slot_arc.lock() {
                if s.key.as_deref() == Some(&raw) {
                    s.proto = proto;
                    s.pending = false;
                }
            }
        });
    }

    /// Sync the artist-page preview (right pane) with the left selection:
    /// a top track shows its own details; an album/EP shows its artwork
    /// and tracklist (fetched in the background, cached by release id).
    pub(super) fn refresh_browse_preview(&mut self) {
        if !self.browse_is_artist {
            return;
        }
        let Some(row) = self.browse_selectable().get(self.browse_sel).copied() else {
            return;
        };
        match row {
            BrowseRow::Top(i) => {
                self.browse_preview_id.clear();
                self.browse_preview_title.clear();
                self.browse_preview_kind.clear();
                self.browse_preview_year = None;
                self.browse_preview_tracks.clear();
                self.browse_preview_loading = false;
                self.browse_preview_sel = 0;
                self.browse_preview_track = self.browse_tracks.get(i).cloned();
                match self
                    .browse_preview_track
                    .as_ref()
                    .and_then(|t| t.thumbnail_url.as_deref())
                {
                    Some(url) => {
                        let url = url.to_string();
                        self.kick_browse_image(&self.browse_cover.clone(), &url);
                    }
                    None => self.clear_browse_image(&self.browse_cover.clone()),
                }
            }
            BrowseRow::Album(i) | BrowseRow::Ep(i) => {
                let rel = if matches!(row, BrowseRow::Album(_)) {
                    self.browse_albums.get(i).cloned()
                } else {
                    self.browse_eps.get(i).cloned()
                };
                let Some(rel) = rel else { return };
                if self.browse_preview_id == rel.id {
                    return;
                }
                self.browse_preview_id = rel.id.clone();
                self.browse_preview_title = rel.title.clone();
                self.browse_preview_kind = rel.kind.clone();
                self.browse_preview_year = rel.year;
                self.browse_preview_track = None;
                self.browse_preview_sel = 0;
                match rel.thumbnail_url.as_deref() {
                    Some(url) => {
                        let url = url.to_string();
                        self.kick_browse_image(&self.browse_cover.clone(), &url);
                    }
                    None => self.clear_browse_image(&self.browse_cover.clone()),
                }
                if let Some(cached) = self.browse_release_cache.get(&rel.id) {
                    self.browse_preview_tracks = cached.clone();
                    self.browse_preview_loading = false;
                } else {
                    self.browse_preview_tracks.clear();
                    self.browse_preview_loading = true;
                    self.browse_seq = self.browse_seq.wrapping_add(1);
                    let seq = self.browse_seq;
                    let provider = self.provider.clone();
                    let tx = self.browse_tx.clone();
                    let id = rel.id.clone();
                    let title = rel.title.clone();
                    tokio::spawn(async move {
                        let result = provider.album_tracks(&id).await;
                        let _ = tx.send(BrowseMsg {
                            seq,
                            kind: BrowseKind::Album,
                            mode: BrowseMode::Preview,
                            label: id,
                            subtitle: title,
                            seed_id: String::new(),
                            releases: Vec::new(),
                            image_url: None,
                            result,
                        });
                    });
                }
            }
        }
    }

    /// Enter inside the Browse screen: play the highlighted track with
    /// the whole opened tracklist as the queue (starting there).
    pub async fn play_browse_selected(&mut self) {
        if let Some(t) = self.browse_tracks.get(self.browse_sel).cloned() {
            self.queue = self.browse_tracks.clone();
            self.queue_pos = Some(self.browse_sel);
            self.queue_sel = self.browse_sel;
            self.play_track(t).await;
        }
    }

    /// `a` inside Browse queues the highlighted track; `A` queues the
    /// whole opened tracklist.
    pub(super) fn add_browse_to_queue(&mut self, all: bool) {
        if all {
            let n = self.browse_tracks.len();
            if n == 0 {
                return;
            }
            self.queue.extend(self.browse_tracks.iter().cloned());
            self.status = format!("Added {n} tracks to queue ({} total)", self.queue.len());
        } else if let Some(t) = self.browse_tracks.get(self.browse_sel).cloned() {
            self.queue.push(t);
            self.queue_sel = self.queue.len() - 1;
            self.status = format!("Added to queue ({} tracks)", self.queue.len());
        }
    }

    /// Track that `A`/`B` quick-jumps operate on: the highlighted top
    /// track when browsing an artist page, otherwise what is playing.
    pub(super) fn jump_target_track(&self) -> Option<Track> {
        if self.screen == Screen::Browse && self.browse_is_artist && !self.browse_pane_right {
            if let Some(BrowseRow::Top(i)) = self.browse_selectable().get(self.browse_sel) {
                if let Some(t) = self.browse_tracks.get(*i) {
                    return Some(t.clone());
                }
            }
        }
        self.current.clone()
    }

    /// `A`: open the artist page for a track. Artist browse ids are not
    /// stored on tracks, so the artist is found by name in the
    /// background (search -> pick -> fetch page data in one task).
    pub(super) fn open_artist_for_track(&mut self, t: &Track) {
        let name = t
            .artists
            .first()
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| t.artist_line());
        self.open_release_by_name(BrowseKind::Artist, &name, &name);
    }

    /// `B`: open the album page for a track, directly when the track
    /// carries an album browse id, else via a background name search.
    pub(super) fn open_album_for_track(&mut self, t: &Track) {
        if let Some(album_id) = t.album_id.as_deref().filter(|s| !s.is_empty()) {
            let label = t
                .album
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Album".to_string());
            self.status = format!("Loading album: {label} …");
            let subtitle = t.artist_line();
            self.request_browse(BrowseRequest {
                kind: BrowseKind::Album,
                mode: BrowseMode::View,
                id: album_id,
                label: &label,
                subtitle: &subtitle,
                seed_id: "",
                image_url: t.thumbnail_url.clone(),
            });
            return;
        }
        let Some(album) = t.album.clone().filter(|s| !s.trim().is_empty()) else {
            self.status = "Current track has no album info".into();
            return;
        };
        let query = format!("{album} {}", t.artist_line());
        self.open_release_by_name(BrowseKind::Album, &query, &album);
    }

    /// Background name->id resolution for `A`/`B`: search, pick the
    /// title/name match, fetch the page data, deliver it through the
    /// normal browse channel as a View message. `match_name` is the
    /// exact title/name to prefer when picking from search results.
    pub(super) fn open_release_by_name(&mut self, kind: BrowseKind, query: &str, match_name: &str) {
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        self.status = format!(
            "Loading {}: {} …",
            match kind {
                BrowseKind::Artist => "artist",
                _ => "album",
            },
            match_name
        );
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let query = query.to_string();
        let match_name = match_name.to_string();
        tokio::spawn(async move {
            let fail = |tx: &tokio::sync::mpsc::UnboundedSender<BrowseMsg>| {
                let _ = tx.send(BrowseMsg {
                    seq,
                    kind,
                    mode: BrowseMode::View,
                    label: match_name.clone(),
                    subtitle: String::new(),
                    seed_id: String::new(),
                    releases: Vec::new(),
                    image_url: None,
                    result: Err(anyhow::anyhow!("no match for '{match_name}'")),
                });
            };
            let Ok(found) = provider.search(&query, 30).await else {
                fail(&tx);
                return;
            };
            match kind {
                BrowseKind::Artist => {
                    let artists = found.artists;
                    let picked = artists
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(match_name.trim()))
                        .cloned()
                        .or_else(|| artists.into_iter().next());
                    let Some(a) = picked else {
                        fail(&tx);
                        return;
                    };
                    let result = provider.artist_tracks(&a.id).await;
                    let releases = provider.artist_releases(&a.id).await.unwrap_or_default();
                    let _ = tx.send(BrowseMsg {
                        seq,
                        kind,
                        mode: BrowseMode::View,
                        label: a.name.clone(),
                        subtitle: "Top songs".to_string(),
                        seed_id: String::new(),
                        releases,
                        image_url: a.thumbnail_url.clone(),
                        result,
                    });
                }
                BrowseKind::Album => {
                    let albums = found.albums;
                    let picked = albums
                        .iter()
                        .find(|a| a.title.eq_ignore_ascii_case(match_name.trim()))
                        .cloned()
                        .or_else(|| albums.into_iter().next());
                    let Some(a) = picked else {
                        fail(&tx);
                        return;
                    };
                    let result = provider.album_tracks(&a.id).await;
                    let _ = tx.send(BrowseMsg {
                        seq,
                        kind,
                        mode: BrowseMode::View,
                        label: a.title.clone(),
                        subtitle: a.artists.join(", "),
                        seed_id: String::new(),
                        releases: Vec::new(),
                        image_url: a.thumbnail_url.clone(),
                        result,
                    });
                }
                BrowseKind::Playlist => {}
            }
        });
    }
}

impl App {
    /// When the cursor approaches the end, fetch the next page in the
    /// background (infinite scroll). One request per tab at a time.
    pub(super) fn maybe_load_more(&mut self) {
        if self.screen != Screen::Search || self.query.trim().is_empty() {
            return;
        }
        let len = self.selected_len();
        if len == 0 || self.selected_index() + 3 < len {
            return;
        }
        let kind = match self.search_tab {
            SearchTab::Tracks => SearchKind::Tracks,
            SearchTab::Albums => SearchKind::Albums,
            SearchTab::Artists => SearchKind::Artists,
            SearchTab::Playlists => SearchKind::Playlists,
        };
        let idx = kind_index(kind);
        if self.more_inflight[idx] {
            return;
        }
        let Some(token) = self.results.continuations.get(kind).map(str::to_string) else {
            return;
        };
        // Consume the token now: if this request fails, retry only after the
        // user moves again.
        self.results.continuations.set(kind, None);
        self.more_inflight[idx] = true;
        let gen = self.search_gen;
        let provider = self.provider.clone();
        let tx = self.more_tx.clone();
        tokio::spawn(async move {
            let result = provider.search_more(kind, &token).await;
            let _ = tx.send(MoreMsg {
                gen,
                kind,
                token,
                result,
            });
        });
    }

    pub(super) fn poll_more(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.more_rx.try_recv() {
            let idx = kind_index(msg.kind);
            self.more_inflight[idx] = false;
            if msg.gen != self.search_gen {
                continue;
            }
            changed = true;
            match msg.result {
                Ok(mut more) => {
                    let next = more.continuations.get(msg.kind).map(str::to_string);
                    let added = match msg.kind {
                        SearchKind::Tracks => append_tracks(
                            &mut self.results.tracks,
                            std::mem::take(&mut more.tracks),
                        ),
                        SearchKind::Albums => append_albums(
                            &mut self.results.albums,
                            std::mem::take(&mut more.albums),
                        ),
                        SearchKind::Artists => append_artists(
                            &mut self.results.artists,
                            std::mem::take(&mut more.artists),
                        ),
                        SearchKind::Playlists => append_playlists(
                            &mut self.results.playlists,
                            std::mem::take(&mut more.playlists),
                        ),
                    };
                    // No new items or no token → this tab is exhausted.
                    self.results
                        .continuations
                        .set(msg.kind, if added > 0 { next } else { None });
                    if added > 0 {
                        self.status = format!(
                            "Loaded {added} more {} ({} total)",
                            match msg.kind {
                                SearchKind::Tracks => "songs",
                                SearchKind::Albums => "albums",
                                SearchKind::Artists => "artists",
                                SearchKind::Playlists => "playlists",
                            },
                            self.len_of(msg.kind)
                        );
                    }
                }
                Err(e) => {
                    // Keep the token so moving again retries this page.
                    self.results.continuations.set(msg.kind, Some(msg.token));
                    tracing::debug!("load more failed: {e:#}");
                }
            }
        }
        changed
    }

    /// Fetch album/playlist/artist tracks (or radio tracks for Similar)
    /// in the background. These used to await the provider inline and
    /// froze the TUI for the whole browse round-trip.
    pub(super) fn request_browse(&mut self, req: BrowseRequest<'_>) {
        let BrowseRequest {
            kind,
            mode,
            id,
            label,
            subtitle,
            seed_id,
            image_url,
        } = req;
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let id = id.to_string();
        let label = label.to_string();
        let subtitle = subtitle.to_string();
        let seed_id = seed_id.to_string();
        tokio::spawn(async move {
            // BrowseMode::Similar/Preview never come through here (see
            // request_similar / refresh_browse_preview); View/Queue
            // both browse by id. An artist View also fetches the
            // Albums/EPs shelves for the left pane.
            let result = match kind {
                BrowseKind::Album => provider.album_tracks(&id).await,
                BrowseKind::Playlist => provider.playlist_tracks(&id).await,
                BrowseKind::Artist => provider.artist_tracks(&id).await,
            };
            let releases = if kind == BrowseKind::Artist && mode == BrowseMode::View {
                provider.artist_releases(&id).await.unwrap_or_default()
            } else {
                Vec::new()
            };
            let _ = tx.send(BrowseMsg {
                seq,
                kind,
                mode,
                label,
                subtitle,
                seed_id,
                releases,
                image_url,
                result,
            });
        });
    }

    /// "Autoplay similar": fetch Up Next radio tracks for the seed track
    /// in the background (previously an inline await inside `next()`).
    pub(super) fn request_similar(&mut self, seed: &Track) {
        self.browse_seq = self.browse_seq.wrapping_add(1);
        let seq = self.browse_seq;
        let provider = self.provider.clone();
        let tx = self.browse_tx.clone();
        let seed = seed.clone();
        self.status = format!("Finding tracks similar to {} …", seed.title);
        tokio::spawn(async move {
            let result = provider.related_tracks(&seed).await;
            let _ = tx.send(BrowseMsg {
                seq,
                kind: BrowseKind::Album,
                mode: BrowseMode::Similar,
                label: seed.title.clone(),
                subtitle: String::new(),
                seed_id: seed.id.clone(),
                releases: Vec::new(),
                image_url: None,
                result,
            });
        });
    }

    /// Apply a finished background browse. Returns whether anything
    /// visible changed (for the redraw decision).
    pub(super) async fn poll_browse(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.browse_rx.try_recv() {
            if msg.seq != self.browse_seq {
                continue;
            }
            changed = true;
            match msg.mode {
                BrowseMode::View => match msg.result {
                    Ok(tracks) if !tracks.is_empty() => {
                        // Open the tracklist screen; playback waits for an
                        // explicit Enter inside it (play_selected_* used
                        // to blast the first track immediately).
                        let n = tracks.len();
                        self.browse_kind_label = match msg.kind {
                            BrowseKind::Album => "Album".to_string(),
                            BrowseKind::Playlist => "Playlist".to_string(),
                            BrowseKind::Artist => "Artist".to_string(),
                        };
                        self.browse_title = msg.label.clone();
                        self.browse_subtitle = msg.subtitle.clone();
                        self.browse_sel = 0;
                        self.browse_pane_right = false;
                        self.browse_preview_id.clear();
                        self.browse_preview_title.clear();
                        self.browse_preview_kind.clear();
                        self.browse_preview_year = None;
                        self.browse_preview_tracks.clear();
                        self.browse_preview_sel = 0;
                        self.browse_preview_loading = false;
                        self.browse_preview_track = None;
                        if msg.kind == BrowseKind::Artist {
                            // Artist page: Top 5 (left list head) plus the
                            // Albums/EPs shelves; Singles join Albums.
                            self.browse_is_artist = true;
                            self.browse_albums = msg
                                .releases
                                .iter()
                                .filter(|r| r.kind != "EP")
                                .cloned()
                                .collect();
                            self.browse_eps = msg
                                .releases
                                .iter()
                                .filter(|r| r.kind == "EP")
                                .cloned()
                                .collect();
                            self.browse_tracks = tracks.into_iter().take(5).collect();
                            match msg.image_url.as_deref() {
                                Some(url) => {
                                    self.kick_browse_image(&self.browse_logo.clone(), url);
                                }
                                None => self.clear_browse_image(&self.browse_logo.clone()),
                            }
                            self.refresh_browse_preview();
                            self.status = format!(
                                "Artist {} — {} top tracks · {} albums · {} EPs · Enter play · Tab preview",
                                msg.label,
                                self.browse_tracks.len(),
                                self.browse_albums.len(),
                                self.browse_eps.len()
                            );
                        } else {
                            self.browse_is_artist = false;
                            self.browse_albums.clear();
                            self.browse_eps.clear();
                            // Album/playlist page cover: the requested
                            // image, else the first track's thumbnail.
                            let cover_url = msg
                                .image_url
                                .clone()
                                .or_else(|| tracks.first().and_then(|t| t.thumbnail_url.clone()));
                            match cover_url.as_deref() {
                                Some(url) => {
                                    self.kick_browse_image(&self.browse_cover.clone(), url);
                                }
                                None => {
                                    self.clear_browse_image(&self.browse_cover.clone());
                                }
                            }
                            self.browse_tracks = tracks;
                            self.status = format!(
                                "{} {} — {n} tracks · Enter play · a queue · Esc back",
                                self.browse_kind_label, msg.label
                            );
                        }
                        self.screen = Screen::Browse;
                    }
                    Ok(_) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => {
                                format!("Album {} has no playable tracks", msg.label)
                            }
                            BrowseKind::Playlist => {
                                format!("Playlist {} has no playable tracks", msg.label)
                            }
                            BrowseKind::Artist => {
                                format!("No playable songs found for {}", msg.label)
                            }
                        };
                    }
                    Err(e) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => format!("Cannot open album: {e:#}"),
                            BrowseKind::Playlist => format!("Cannot open playlist: {e:#}"),
                            BrowseKind::Artist => format!("Cannot open artist: {e:#}"),
                        };
                    }
                },
                BrowseMode::Preview => match msg.result {
                    Ok(tracks) => {
                        // Cache by release id even if the selection has
                        // already moved on (re-selecting then is instant).
                        self.browse_release_cache
                            .insert(msg.label.clone(), tracks.clone());
                        if msg.label == self.browse_preview_id {
                            self.browse_preview_tracks = tracks;
                            self.browse_preview_loading = false;
                            if self.browse_preview_sel >= self.browse_preview_tracks.len() {
                                self.browse_preview_sel = 0;
                            }
                        }
                    }
                    Err(e) => {
                        if msg.label == self.browse_preview_id {
                            self.browse_preview_loading = false;
                            self.status = format!("Cannot load {}: {e:#}", msg.subtitle);
                        }
                    }
                },
                BrowseMode::Queue => match msg.result {
                    Ok(ts) => {
                        let n = ts.len();
                        self.queue.extend(ts);
                        self.status = match msg.kind {
                            BrowseKind::Album => format!(
                                "Added album {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                            BrowseKind::Playlist => format!(
                                "Added playlist {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                            BrowseKind::Artist => format!(
                                "Added top songs of {} ({n} tracks, queue: {})",
                                msg.label,
                                self.queue.len()
                            ),
                        };
                    }
                    Err(e) => {
                        self.status = match msg.kind {
                            BrowseKind::Album => format!("Cannot open album: {e:#}"),
                            BrowseKind::Playlist => format!("Cannot open playlist: {e:#}"),
                            BrowseKind::Artist => format!("Cannot open artist: {e:#}"),
                        };
                    }
                },
                BrowseMode::Similar => {
                    let seed_id = msg.seed_id.clone();
                    // Radio picks belong to the track that just ended. If
                    // playback moved on while the fetch was in flight
                    // (manual Play/Stop), discard the reply — applying it
                    // used to hijack the new track mid-song.
                    if self.current.as_ref().map(|t| t.id.as_str()) != Some(seed_id.as_str()) {
                        continue;
                    }
                    let mut picks: Vec<Track> = msg
                        .result
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|t| t.id != seed_id && !self.queue.iter().any(|q| q.id == t.id))
                        .take(15)
                        .collect();
                    let from_radio = !picks.is_empty();
                    if picks.is_empty() {
                        picks = self
                            .home
                            .iter()
                            .filter(|t| !self.queue.iter().any(|q| q.id == t.id))
                            .take(10)
                            .cloned()
                            .collect();
                    }
                    if picks.is_empty() {
                        self.status = "End of queue".into();
                        // Nothing is resolving any more. Release the
                        // guard, but keep this EOF suppressed so the
                        // autoplay check cannot re-fire on it forever.
                        self.autoplay_guard = false;
                        self.eof_suppressed = true;
                    } else {
                        let n = picks.len();
                        self.queue.extend(picks);
                        let first = self.queue.len() - n;
                        self.queue_pos = Some(first);
                        self.queue_sel = first;
                        self.status = if from_radio {
                            format!("Autoplay: {n} similar tracks (via {})", msg.label)
                        } else {
                            format!("Autoplay: {n} For you picks")
                        };
                        let t = self.queue[first].clone();
                        self.play_track(t).await;
                    }
                }
            }
        }
        changed
    }

    pub(super) fn len_of(&self, kind: SearchKind) -> usize {
        match kind {
            SearchKind::Tracks => self.results.tracks.len(),
            SearchKind::Albums => self.results.albums.len(),
            SearchKind::Artists => self.results.artists.len(),
            SearchKind::Playlists => self.results.playlists.len(),
        }
    }
}
