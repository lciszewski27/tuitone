//! Search box state, suggestions, and home/discover activation.

use super::*;

impl App {
    pub fn toggle_like_current(&mut self) {
        match self.current.clone() {
            Some(t) => self.toggle_like_track(t),
            None => self.status = "Nothing playing to like".into(),
        }
    }

    /// Like/unlike an arbitrary track (e.g. the highlighted Library row,
    /// which is usually not what is currently playing).
    pub fn toggle_like_track(&mut self, t: Track) {
        if self.liked.iter().any(|x| x.id == t.id) {
            self.liked.retain(|x| x.id != t.id);
            self.status = "Removed from favorites".into();
        } else {
            self.liked.push(t);
            self.status = "Added to favorites ♥".into();
        }
        self.save_liked();
    }

    /// The highlighted track on the Library screen (either pane).
    pub fn library_selected_track(&self) -> Option<Track> {
        match self.library_pane {
            LibraryPane::Favorites => self.liked.get(self.liked_sel).cloned(),
            LibraryPane::History => self.history.get(self.history_sel).cloned(),
        }
    }

    /// Kick off a search in the background. This used to `await` the
    /// provider inline, freezing the whole TUI (not even the "Searching…"
    /// status could paint) until YouTube answered.
    pub fn do_search(&mut self) {
        let q = self.query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.status = format!("Searching: {q} …");
        self.search_gen = self.search_gen.wrapping_add(1);
        let gen = self.search_gen;
        self.more_inflight = [false; 4];
        let provider = self.provider.clone();
        let tx = self.search_tx.clone();
        tokio::spawn(async move {
            let result = provider.search(&q, 50).await;
            let _ = tx.send(SearchMsg {
                gen,
                query: q,
                result,
            });
        });
    }

    /// Apply a finished background search (stale generations dropped).
    pub(super) fn poll_search(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.search_rx.try_recv() {
            if msg.gen != self.search_gen {
                continue;
            }
            changed = true;
            let q = msg.query;
            match msg.result {
                Ok(r) => {
                    let n = r.tracks.len();
                    let na = r.albums.len();
                    let nar = r.artists.len();
                    let np = r.playlists.len();
                    self.results = r;
                    self.sel_track = 0;
                    self.sel_album = 0;
                    self.sel_artist = 0;
                    self.sel_playlist = 0;
                    self.status = format!(
                        "Found {n} tracks · {na} albums · {nar} artists · {np} playlists for “{q}”"
                    );
                    self.record_search(&q);
                    self.suggestions = Suggestions::default();
                    self.suggest_sel = None;
                    // Invalidate any in-flight autocomplete for the previous prefix.
                    self.suggest_seq = self.suggest_seq.wrapping_add(1);
                    self.kick_preview();
                }
                Err(e) => {
                    self.status = format!("Search error: {e:#}");
                }
            }
        }
        changed
    }

    pub fn selected_track(&self) -> Option<Track> {
        self.results.tracks.get(self.sel_track).cloned()
    }
}

impl App {
    /// Byte offset of char index `n` (clamped to the end).
    pub(super) fn query_byte_at(&self, n: usize) -> usize {
        self.query
            .char_indices()
            .nth(n)
            .map(|(i, _)| i)
            .unwrap_or(self.query.len())
    }

    pub(super) fn query_char_count(&self) -> usize {
        self.query.chars().count()
    }

    /// Replace the whole query (suggestion accepted, discover pick, …):
    /// cursor lands at the end, ready for more typing.
    pub(super) fn set_query(&mut self, q: String) {
        self.query_cursor = q.chars().count();
        self.query = q;
    }

    pub(super) fn query_insert_char(&mut self, c: char) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.insert(b, c);
        self.query_cursor += 1;
    }

    pub(super) fn query_backspace(&mut self) {
        if self.query_cursor > 0 {
            self.query_cursor -= 1;
            let b = self.query_byte_at(self.query_cursor);
            self.query.remove(b);
        }
    }

    pub(super) fn query_delete(&mut self) {
        if self.query_cursor < self.query_char_count() {
            let b = self.query_byte_at(self.query_cursor);
            self.query.remove(b);
        }
    }

    /// Delete the word before the cursor: trailing whitespace first,
    /// then the word itself (shell Ctrl+W semantics).
    pub(super) fn query_delete_word_back(&mut self) {
        let chars: Vec<char> = self.query.chars().collect();
        let mut start = self.query_cursor.min(chars.len());
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let (b0, b1) = (
            self.query_byte_at(start),
            self.query_byte_at(self.query_cursor),
        );
        self.query.drain(b0..b1);
        self.query_cursor = start;
    }

    /// Ctrl+U: delete everything before the cursor.
    pub(super) fn query_delete_to_start(&mut self) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.drain(..b);
        self.query_cursor = 0;
    }

    /// Ctrl+K: delete everything after the cursor.
    pub(super) fn query_delete_to_end(&mut self) {
        let b = self.query_byte_at(self.query_cursor);
        self.query.truncate(b);
    }

    /// Ask the provider for autocomplete (debounced). Stale replies are
    /// dropped by sequence number, so typing fast stays responsive.
    pub(super) fn request_suggestions(&mut self) {
        let q = self.query.trim().to_string();
        self.suggest_seq = self.suggest_seq.wrapping_add(1);
        self.suggest_sel = None;
        if q.chars().count() < 2 {
            self.suggestions = Suggestions::default();
            return;
        }
        let seq = self.suggest_seq;
        let provider = self.provider.clone();
        let tx = self.suggest_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(180)).await;
            let result = provider.suggestions(&q).await;
            let _ = tx.send(SuggestMsg { seq, result });
        });
    }

    pub(super) fn poll_suggestions(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.suggest_rx.try_recv() {
            if msg.seq != self.suggest_seq {
                continue;
            }
            changed = true;
            match msg.result {
                Ok(s) => {
                    self.suggestions = s;
                    let total = self.suggestions.queries.len() + self.suggestions.items.len();
                    if total == 0 {
                        self.suggest_sel = None;
                    } else if let Some(i) = self.suggest_sel {
                        self.suggest_sel = Some(i.min(total - 1));
                    }
                }
                Err(e) => {
                    tracing::debug!("suggestions failed: {e:#}");
                    self.suggestions = Suggestions::default();
                }
            }
        }
        changed
    }

    pub(super) fn poll_home(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.home_rx.try_recv() {
            changed = true;
            self.home_loading = false;
            match result {
                Ok(tracks) => {
                    self.home = tracks;
                    if self.home.is_empty() {
                        self.home_sel = 0;
                    } else {
                        self.home_sel = self.home_sel.min(self.home.len() - 1);
                    }
                }
                Err(e) => tracing::debug!("home feed failed: {e:#}"),
            }
        }
        changed
    }

    pub(super) fn move_suggest(&mut self, d: i32) {
        let total = self.suggestions.queries.len() + self.suggestions.items.len();
        if total == 0 {
            self.suggest_sel = None;
            return;
        }
        self.suggest_sel = Some(match self.suggest_sel {
            None if d >= 0 => 0,
            None => total - 1,
            Some(i) => ((i as i32 + d).rem_euclid(total as i32)) as usize,
        });
    }
}

impl App {
    /// Search-history items for the Discover screen; starter queries when the
    /// user has no history yet.
    pub fn discover_recent(&self) -> Vec<String> {
        if self.search_history.is_empty() {
            starter_queries().iter().map(|s| s.to_string()).collect()
        } else {
            self.search_history.iter().take(12).cloned().collect()
        }
    }

    /// Enter on the Discover screen: play a For-you pick or run the
    /// highlighted recent/starter search.
    pub async fn discover_activate(&mut self) {
        match self.discover_pane {
            DiscoverPane::ForYou => self.play_home_selected().await,
            DiscoverPane::Recent => {
                let items = self.discover_recent();
                if let Some(q) = items.get(self.discover_sel).cloned() {
                    self.set_query(q);
                    self.input_mode = false;
                    self.suggestions = Suggestions::default();
                    self.do_search();
                }
            }
        }
    }

    /// Play the highlighted "For you" pick (empty search box).
    pub async fn play_home_selected(&mut self) {
        let Some(t) = self.home.get(self.home_sel).cloned() else {
            return;
        };
        if !self.queue.iter().any(|x| x.id == t.id) {
            self.queue.push(t.clone());
            self.queue_pos = Some(self.queue.len() - 1);
        } else {
            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
        }
        self.queue_sel = self.queue_pos.unwrap_or(0);
        self.play_track(t).await;
    }

    pub async fn play_selected(&mut self) {
        // Every tab is playable: tracks play directly, albums/playlists/
        // artists resolve to their track list via browse and replace the queue.
        match self.screen {
            Screen::Search => match self.search_tab {
                SearchTab::Tracks => {
                    if let Some(t) = self.selected_track() {
                        if !self.queue.iter().any(|x| x.id == t.id) {
                            self.queue.push(t.clone());
                            self.queue_pos = Some(self.queue.len() - 1);
                        } else {
                            self.queue_pos = self.queue.iter().position(|x| x.id == t.id);
                        }
                        self.queue_sel = self.queue_pos.unwrap_or(0);
                        self.play_track(t).await;
                    }
                }
                SearchTab::Albums => self.play_selected_album(),
                SearchTab::Artists => self.play_selected_artist(),
                SearchTab::Playlists => self.play_selected_playlist(),
            },
            Screen::Browse => self.play_browse_selected().await,
            Screen::Queue => self.play_queue_selected().await,
            Screen::Library => self.play_selected_liked().await,
            _ => {
                // Queue/Modules/Help: fall back to the highlighted track.
                if let Some(t) = self.selected_track() {
                    self.play_track(t).await;
                }
            }
        }
    }
}
