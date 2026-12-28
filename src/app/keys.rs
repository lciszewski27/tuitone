//! Keyboard handling: key dispatch, navigation, and settings adjustment.

use super::*;

impl App {
    pub(super) async fn on_key(&mut self, k: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        // Ctrl+C arrives as Char('c')+CONTROL in raw mode. Help promises it
        // quits; without this arm it fell through to Char('c') arms (clearing
        // the queue!) or typed "c" into the search box.
        if k.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(k.code, KeyCode::Char('c') | KeyCode::Char('q'))
        {
            self.should_quit = true;
            return;
        }
        // Emacs-style line editing while typing in the search box. These
        // must be handled here, before the generic Ctrl guard below.
        if self.input_mode && k.modifiers.contains(KeyModifiers::CONTROL) {
            match k.code {
                KeyCode::Char('w') => {
                    self.query_delete_word_back();
                    self.request_suggestions();
                }
                KeyCode::Char('u') => {
                    self.query_delete_to_start();
                    self.request_suggestions();
                }
                KeyCode::Char('k') => {
                    self.query_delete_to_end();
                    self.request_suggestions();
                }
                KeyCode::Char('a') => self.query_cursor = 0,
                KeyCode::Char('e') => self.query_cursor = self.query_char_count(),
                KeyCode::Char('b') => self.query_cursor = self.query_cursor.saturating_sub(1),
                KeyCode::Char('f') => {
                    self.query_cursor = (self.query_cursor + 1).min(self.query_char_count())
                }
                KeyCode::Char('h') => {
                    self.query_backspace();
                    self.request_suggestions();
                }
                _ => {}
            }
            return;
        }
        // Other Ctrl+<key> combos are not commands: ignore them instead of
        // letting Char('n')/Char('s')/… arms fire on the bare letter.
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        // Theme picker popup (modal, opened from Settings → Theme).
        if self.theme_overlay {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => self.theme_overlay_move(1),
                KeyCode::Up | KeyCode::Char('k') => self.theme_overlay_move(-1),
                KeyCode::PageDown => self.theme_overlay_move(10),
                KeyCode::PageUp => self.theme_overlay_move(-10),
                KeyCode::Home | KeyCode::Char('g') => self.theme_sel = 0,
                KeyCode::End | KeyCode::Char('G') => {
                    self.theme_sel = self.themes.len().saturating_sub(1);
                }
                KeyCode::Enter => self.theme_choose(self.theme_sel),
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.theme_overlay = false;
                    self.status = format!("Theme: {}", self.themes.label(&self.cfg.ui.theme));
                }
                _ => {}
            }
            return;
        }
        // Lyrics source chooser popup (modal, drawn over the screen):
        // ↑↓/j/k move, Enter applies, 1-9 quick-picks, Esc/q keeps the
        // current source and closes.
        if self.lyrics_overlay {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => self.lyrics_overlay_move(1),
                KeyCode::Up | KeyCode::Char('k') => self.lyrics_overlay_move(-1),
                KeyCode::PageDown => {
                    let last = self.lyrics_choices.len().saturating_sub(1);
                    self.lyrics_choice_sel = (self.lyrics_choice_sel + 10).min(last);
                }
                KeyCode::PageUp => {
                    self.lyrics_choice_sel = self.lyrics_choice_sel.saturating_sub(10);
                }
                KeyCode::Home | KeyCode::Char('g') => self.lyrics_choice_sel = 0,
                KeyCode::End | KeyCode::Char('G') => {
                    self.lyrics_choice_sel = self.lyrics_choices.len().saturating_sub(1);
                }
                KeyCode::Enter => {
                    let idx = self.lyrics_choice_sel;
                    self.lyrics_choose(idx);
                }
                KeyCode::Esc | KeyCode::Char('q') => self.lyrics_overlay = false,
                KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                    let idx = (c as usize) - ('1' as usize);
                    self.lyrics_choose(idx);
                }
                _ => {}
            }
            return;
        }
        // Search input mode
        if self.input_mode {
            match k.code {
                KeyCode::Esc => {
                    // First Esc closes the autocomplete list, second exits input.
                    if self.suggest_sel.is_some() {
                        self.suggest_sel = None;
                    } else {
                        self.input_mode = false;
                        self.suggestions = Suggestions::default();
                        self.suggest_seq = self.suggest_seq.wrapping_add(1);
                    }
                }
                KeyCode::Enter => {
                    self.input_mode = false;
                    if let Some(i) = self.suggest_sel.take() {
                        let query_count = self.suggestions.queries.len();
                        if i < query_count {
                            self.set_query(self.suggestions.queries[i].clone());
                            self.suggestions = Suggestions::default();
                            self.do_search();
                        } else if let Some(t) = self.suggestions.items.get(i - query_count).cloned()
                        {
                            self.suggestions = Suggestions::default();
                            self.play_queued(t).await;
                        } else {
                            self.do_search();
                        }
                    } else {
                        self.do_search();
                    }
                }
                KeyCode::Backspace => {
                    // Alt+Backspace deletes the previous word (shell habit);
                    // plain Backspace deletes one char before the cursor.
                    if k.modifiers.contains(KeyModifiers::ALT) {
                        self.query_delete_word_back();
                    } else {
                        self.query_backspace();
                    }
                    self.request_suggestions();
                }
                KeyCode::Left => {
                    self.query_cursor = self.query_cursor.saturating_sub(1);
                }
                KeyCode::Right => {
                    self.query_cursor = (self.query_cursor + 1).min(self.query_char_count());
                }
                KeyCode::Home => self.query_cursor = 0,
                KeyCode::End => self.query_cursor = self.query_char_count(),
                KeyCode::Delete => {
                    self.query_delete();
                    self.request_suggestions();
                }
                KeyCode::Char(c)
                    if !k.modifiers.contains(KeyModifiers::CONTROL)
                        && !k.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.query_insert_char(c);
                    self.request_suggestions();
                }
                KeyCode::Down | KeyCode::Tab => self.move_suggest(1),
                KeyCode::Up | KeyCode::BackTab => self.move_suggest(-1),
                _ => {}
            }
            return;
        }
        // Browse screen (opened album/artist/playlist tracklist):
        // navigate and play from here; Esc/Tab returns to the search
        // results with their selection intact. Everything else (),
        // numbers, q, Space, l) falls through to the global handlers.
        if self.screen == Screen::Browse {
            match k.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_sel(1);
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_sel(-1);
                    return;
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    self.jump_edge(false);
                    return;
                }
                KeyCode::End | KeyCode::Char('G') => {
                    self.jump_edge(true);
                    return;
                }
                KeyCode::Enter => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.play_preview_selected().await;
                    } else if self.browse_is_artist {
                        match self.browse_selectable().get(self.browse_sel) {
                            Some(BrowseRow::Top(_)) => self.play_browse_selected().await,
                            // On an album/EP row, Enter steps into the
                            // preview pane to pick a track.
                            Some(BrowseRow::Album(_)) | Some(BrowseRow::Ep(_)) => {
                                self.browse_pane_right = true;
                                self.status = format!(
                                    "Preview {} — Enter play · Tab back",
                                    self.browse_preview_title
                                );
                            }
                            None => {}
                        }
                    } else {
                        self.play_browse_selected().await;
                    }
                    return;
                }
                KeyCode::Char('a') => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.queue_preview(false);
                    } else if self.browse_is_artist {
                        self.queue_selected_release();
                    } else {
                        self.add_browse_to_queue(false);
                    }
                    return;
                }
                KeyCode::Char('A') => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.queue_preview(true);
                    } else if self.browse_is_artist {
                        match self.browse_selectable().get(self.browse_sel) {
                            Some(BrowseRow::Top(_)) => self.add_browse_to_queue(true),
                            _ => self.queue_selected_release(),
                        }
                    } else {
                        self.add_browse_to_queue(true);
                    }
                    return;
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    // Artist page: Tab switches pane focus (left list <->
                    // right preview). Everywhere else it leaves Browse.
                    let can_preview = self.browse_is_artist
                        && (!self.browse_preview_tracks.is_empty()
                            || self.browse_preview_loading
                            || self.browse_preview_track.is_some());
                    if can_preview {
                        self.browse_pane_right = !self.browse_pane_right;
                        self.status = if self.browse_pane_right {
                            "Preview pane — Enter play · Tab back".into()
                        } else {
                            "Left list · Tab preview".into()
                        };
                    } else {
                        self.screen = Screen::Search;
                    }
                    return;
                }
                KeyCode::Esc | KeyCode::Backspace => {
                    if self.browse_is_artist && self.browse_pane_right {
                        self.browse_pane_right = false;
                        self.status = "Left list · Tab preview".into();
                    } else {
                        self.screen = Screen::Search;
                    }
                    return;
                }
                _ => {}
            }
        }
        // Settings screen: navigate, toggle, adjust — then fall through for
        // global keys (q, numbers, /, ?).
        if self.screen == Screen::Settings {
            match k.code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.settings_focus = match self.settings_focus {
                        SettingsFocus::Options => SettingsFocus::Modules,
                        SettingsFocus::Modules => SettingsFocus::Options,
                    };
                    self.status = match self.settings_focus {
                        SettingsFocus::Options => {
                            "Settings: options — ↑↓ move, Enter toggle".into()
                        }
                        SettingsFocus::Modules => {
                            "Settings: modules — ↑↓ select, Enter enable/disable".into()
                        }
                    };
                    return;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_sel(1);
                    return;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_sel(-1);
                    return;
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.toggle_selected_module();
                    } else {
                        self.activate_setting();
                    }
                    return;
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('+') | KeyCode::Char('=') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.set_selected_module(true);
                    } else {
                        self.adjust_setting(1);
                    }
                    return;
                }
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('-') => {
                    if self.settings_focus == SettingsFocus::Modules {
                        self.set_selected_module(false);
                    } else {
                        self.adjust_setting(-1);
                    }
                    return;
                }
                KeyCode::Esc => {
                    self.screen = Screen::Search;
                    return;
                }
                _ => {}
            }
        }
        match k.code {
            KeyCode::Backspace if self.screen == Screen::Search => {
                // Outside input mode this clears the old query and starts
                // typing immediately, so one key replaces a search.
                self.set_query(String::new());
                self.results = SearchResults::default();
                self.suggestions = Suggestions::default();
                self.suggest_seq = self.suggest_seq.wrapping_add(1);
                self.input_mode = true;
                self.status = "Type to search — Enter searches, Esc cancels".into();
                self.kick_preview();
            }
            KeyCode::Char('q') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true
            }
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('/') => {
                // Always jump to Search first — typing into another screen
                // left the input invisible and the results unseen.
                self.screen = Screen::Search;
                self.input_mode = true;
                self.request_suggestions();
            }
            KeyCode::Char('?') | KeyCode::Char('6') => {
                self.screen = Screen::Help;
                self.help_scroll = 0;
            }
            KeyCode::Char('1') => self.screen = Screen::NowPlaying,
            KeyCode::Char('2') => self.screen = Screen::Search,
            KeyCode::Char('3') => self.screen = Screen::Queue,
            KeyCode::Char('4') => self.screen = Screen::Library,
            KeyCode::Char('5') | KeyCode::Char(',') => self.screen = Screen::Settings,
            KeyCode::Esc if self.screen == Screen::Help => self.screen = Screen::Search,
            KeyCode::Tab => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_pane = match self.discover_pane {
                        DiscoverPane::ForYou => DiscoverPane::Recent,
                        DiscoverPane::Recent => DiscoverPane::ForYou,
                    };
                    self.status = match self.discover_pane {
                        DiscoverPane::ForYou => "Discover: For you — Enter plays, a queues".into(),
                        DiscoverPane::Recent => "Discover: recent searches — Enter searches".into(),
                    };
                } else if self.screen == Screen::Library {
                    self.library_pane = match self.library_pane {
                        LibraryPane::Favorites => LibraryPane::History,
                        LibraryPane::History => LibraryPane::Favorites,
                    };
                } else if self.screen == Screen::Search {
                    // Only Search has tabs: on other screens Tab must not
                    // silently cycle the hidden Search tab selection.
                    self.search_tab = match self.search_tab {
                        SearchTab::Tracks => SearchTab::Albums,
                        SearchTab::Albums => SearchTab::Artists,
                        SearchTab::Artists => SearchTab::Playlists,
                        SearchTab::Playlists => SearchTab::Tracks,
                    };
                }
            }
            KeyCode::BackTab => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_pane = match self.discover_pane {
                        DiscoverPane::ForYou => DiscoverPane::Recent,
                        DiscoverPane::Recent => DiscoverPane::ForYou,
                    };
                } else if self.screen == Screen::Library {
                    self.library_pane = match self.library_pane {
                        LibraryPane::Favorites => LibraryPane::History,
                        LibraryPane::History => LibraryPane::Favorites,
                    };
                } else if self.screen == Screen::Search {
                    self.search_tab = match self.search_tab {
                        SearchTab::Tracks => SearchTab::Playlists,
                        SearchTab::Albums => SearchTab::Tracks,
                        SearchTab::Artists => SearchTab::Albums,
                        SearchTab::Playlists => SearchTab::Artists,
                    };
                }
            }
            KeyCode::Enter => {
                if self.screen == Screen::Search && self.query.trim().is_empty() {
                    self.discover_activate().await;
                } else if matches!(
                    self.screen,
                    Screen::Search | Screen::Queue | Screen::Library
                ) {
                    self.play_selected().await;
                }
            }
            KeyCode::Char(' ') => {
                // Resume a restored session when nothing is loaded yet.
                if self.current.is_some() && self.player.current_url.is_none() {
                    if let Some(t) = self.current.clone() {
                        let pos = self.resume_from;
                        self.play_track(t).await;
                        self.resume_from = pos;
                    }
                } else {
                    let _ = self.player.toggle().await;
                    if self.player.state == PlayState::Playing {
                        // A successful (re)start begins a fresh playback
                        // lifecycle: do not carry a consumed EOF/guard over.
                        self.autoplay_guard = false;
                        self.eof_suppressed = false;
                        self.last_player_poll = std::time::Instant::now();
                    } else if self.player.state == PlayState::Stopped
                        && self.player.current_url.is_some()
                    {
                        // Dead-state recovery: toggle could not restart
                        // playback (EOF-unloaded stream whose reload failed,
                        // backend restarted) and we are still Stopped with a
                        // current track loaded. Reload it through the
                        // provider instead of sitting stopped forever — Space
                        // must always do something while a track is current.
                        if let Some(t) = self.current.clone() {
                            self.play_track(t).await;
                        }
                    }
                }
                self.save_session();
                self.send_presence();
            }
            KeyCode::Char('n') => self.next().await,
            KeyCode::Char('p') | KeyCode::Char('N') => self.prev().await,
            KeyCode::Char('s') => {
                let _ = self.player.stop().await;
                self.current = None;
                self.resume_from = None;
                self.clear_now_playing();
                self.status = "Stopped".into();
                self.spectrum = None;
                self.current_tracking = None;
                self.history_registered = true;
                self.history_listen_secs = 0.0;
                self.last_listen_pos = 0.0;
                self.autoplay_guard = false;
                self.eof_suppressed = false;
                self.play_seq = self.play_seq.wrapping_add(1);
                self.save_session();
                self.send_presence();
            }
            KeyCode::Char('r') if self.screen == Screen::Library => {
                self.request_account_history();
            }
            // Repeat cycle (off → all → one). In Library plain `r` keeps
            // its sync-history meaning above (same contextual pattern as
            // `l`); `R` cycles repeat even there.
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.cycle_repeat(1);
            }
            // Shuffle toggle (`s` is stop, hence the capital).
            KeyCode::Char('S') => {
                self.toggle_shuffle();
            }
            KeyCode::Char('l') => {
                // On Library, `l` acts on the highlighted row (the hint
                // says so); elsewhere it toggles the playing track.
                if self.screen == Screen::Library {
                    match self.library_selected_track() {
                        Some(t) => self.toggle_like_track(t),
                        None => self.status = "Nothing highlighted to like".into(),
                    }
                } else {
                    self.toggle_like_current();
                }
            }
            KeyCode::Char('L') => {
                // Reopen the lyrics source chooser for the current track.
                if self.lyrics_choices.len() > 1 {
                    self.lyrics_overlay = true;
                    self.status =
                        "Multiple lyrics sources — ↑↓ choose · Enter select · Esc keep".into();
                } else {
                    self.status = "Only one lyrics source for this track".into();
                }
            }
            KeyCode::Char('x') | KeyCode::Delete if self.screen == Screen::Queue => {
                self.remove_queue_selected().await;
            }
            KeyCode::Char('c') if self.screen == Screen::Queue => {
                self.queue.clear();
                self.queue_pos = None;
                self.queue_sel = 0;
                self.status = "Queue cleared".into();
                self.save_session();
            }
            KeyCode::Char('m') => {
                if self.cfg.player.volume > 0 {
                    self.mute_prev_volume = Some(self.cfg.player.volume);
                    self.cfg.player.volume = 0;
                    let _ = self.player.set_volume(0).await;
                    self.status = "Muted (press m to unmute)".into();
                } else {
                    let prev = self.mute_prev_volume.take().unwrap_or(80).max(10);
                    self.cfg.player.volume = prev;
                    let _ = self.player.set_volume(prev).await;
                    self.status = format!("Unmuted ({prev}%)");
                }
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                let step = self.cfg.player.volume_step.max(1);
                let v = self.cfg.player.volume.saturating_add(step).min(130);
                self.mute_prev_volume = None;
                self.cfg.player.volume = v;
                let _ = self.player.set_volume(v).await;
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Char('-') => {
                let step = self.cfg.player.volume_step.max(1);
                let v = self.cfg.player.volume.saturating_sub(step);
                self.mute_prev_volume = None;
                self.cfg.player.volume = v;
                let _ = self.player.set_volume(v).await;
                self.config_dirty = true;
                self.save_session();
            }
            KeyCode::Right | KeyCode::Char('f') => {
                let step = self.cfg.player.seek_step_secs.max(1) as f64;
                let _ = self.player.seek(step).await;
                self.send_presence();
            }
            KeyCode::Left | KeyCode::Char('b') => {
                let step = self.cfg.player.seek_step_secs.max(1) as f64;
                let _ = self.player.seek(-step).await;
                self.send_presence();
            }
            KeyCode::Down | KeyCode::Char('j') if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_add(1).min(24);
            }
            KeyCode::Up | KeyCode::Char('k') if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            KeyCode::PageDown if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_add(10).min(24);
            }
            KeyCode::PageUp if self.screen == Screen::Help => {
                self.help_scroll = self.help_scroll.saturating_sub(10);
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_sel(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_sel(-1),
            KeyCode::PageDown => self.move_sel(10),
            KeyCode::PageUp => self.move_sel(-10),
            KeyCode::Home | KeyCode::Char('g') if self.screen == Screen::Help => {
                self.help_scroll = 0;
            }
            KeyCode::End | KeyCode::Char('G') if self.screen == Screen::Help => {
                self.help_scroll = 24;
            }
            KeyCode::Home | KeyCode::Char('g') => self.jump_edge(false),
            KeyCode::End | KeyCode::Char('G') => self.jump_edge(true),
            KeyCode::Char('a') => {
                // Add the highlighted entry (any tab) to the queue.
                // add_selected_to_queue itself guards the screen, so a
                // stray press elsewhere cannot mutate the queue.
                self.add_selected_to_queue();
            }
            KeyCode::Char('A') => {
                // Quick jump: artist page of the current track.
                match self.jump_target_track() {
                    Some(t) => self.open_artist_for_track(&t),
                    None => self.status = "Nothing playing — A opens its artist page".into(),
                }
            }
            KeyCode::Char('B') => {
                // Quick jump: album page of the current track.
                match self.jump_target_track() {
                    Some(t) => self.open_album_for_track(&t),
                    None => self.status = "Nothing playing — B opens its album".into(),
                }
            }
            _ => {}
        }
        // Keep the details pane in sync with the highlight.
        if self.screen == Screen::Search {
            self.kick_preview();
        }
    }
}

impl App {
    pub(super) fn jump_edge(&mut self, to_end: bool) {
        let edge = |len: usize| if to_end { len.saturating_sub(1) } else { 0 };
        match self.screen {
            Screen::Browse => {
                if self.browse_is_artist && self.browse_pane_right {
                    self.browse_preview_sel = edge(self.browse_preview_tracks.len());
                } else if self.browse_is_artist {
                    self.browse_sel = edge(self.browse_selectable().len());
                    self.refresh_browse_preview();
                } else {
                    self.browse_sel = edge(self.browse_tracks.len());
                }
            }
            Screen::Queue => self.queue_sel = edge(self.queue.len()),
            Screen::Settings => {
                if self.settings_focus == SettingsFocus::Modules {
                    self.module_sel = edge(self.modules.modules.len());
                } else {
                    self.settings_sel = edge(SETTINGS_ROWS);
                }
            }
            Screen::Library => match self.library_pane {
                LibraryPane::Favorites => self.liked_sel = edge(self.liked.len()),
                LibraryPane::History => self.history_sel = edge(self.history.len()),
            },
            Screen::Search if self.query.trim().is_empty() => match self.discover_pane {
                DiscoverPane::ForYou => self.home_sel = edge(self.home.len()),
                DiscoverPane::Recent => self.discover_sel = edge(self.discover_recent().len()),
            },
            Screen::Search => match self.search_tab {
                SearchTab::Tracks => self.sel_track = edge(self.results.tracks.len()),
                SearchTab::Albums => self.sel_album = edge(self.results.albums.len()),
                SearchTab::Artists => self.sel_artist = edge(self.results.artists.len()),
                SearchTab::Playlists => self.sel_playlist = edge(self.results.playlists.len()),
            },
            _ => {}
        }
    }

    pub(super) fn move_sel(&mut self, d: i32) {
        if self.screen == Screen::Browse {
            if self.browse_is_artist && self.browse_pane_right {
                let n = self.browse_preview_tracks.len();
                if n == 0 {
                    self.browse_preview_sel = 0;
                } else {
                    self.browse_preview_sel =
                        ((self.browse_preview_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
            } else if self.browse_is_artist {
                let n = self.browse_selectable().len();
                if n == 0 {
                    self.browse_sel = 0;
                } else {
                    self.browse_sel = ((self.browse_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    self.refresh_browse_preview();
                }
            } else {
                let n = self.browse_tracks.len();
                if n == 0 {
                    self.browse_sel = 0;
                } else {
                    self.browse_sel = ((self.browse_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
            }
            return;
        }
        if self.screen == Screen::Queue {
            let n = self.queue.len();
            if n == 0 {
                self.queue_sel = 0;
            } else {
                self.queue_sel = ((self.queue_sel as i32 + d).rem_euclid(n as i32)) as usize;
            }
            return;
        }
        if self.screen == Screen::Settings {
            if self.settings_focus == SettingsFocus::Modules {
                let n = self.modules.modules.len();
                if n == 0 {
                    self.module_sel = 0;
                } else {
                    self.module_sel = ((self.module_sel as i32 + d).rem_euclid(n as i32)) as usize;
                }
                return;
            }
            let n = SETTINGS_ROWS;
            self.settings_sel = ((self.settings_sel as i32 + d).rem_euclid(n as i32)) as usize;
            return;
        }
        if self.screen == Screen::Library {
            match self.library_pane {
                LibraryPane::Favorites => {
                    let n = self.liked.len();
                    self.liked_sel = if n == 0 {
                        0
                    } else {
                        ((self.liked_sel as i32 + d).rem_euclid(n as i32)) as usize
                    };
                }
                LibraryPane::History => {
                    let n = self.history.len();
                    self.history_sel = if n == 0 {
                        0
                    } else {
                        ((self.history_sel as i32 + d).rem_euclid(n as i32)) as usize
                    };
                }
            }
            return;
        }
        // Empty search box → Discover (Tab switches Recent / For you).
        if self.screen == Screen::Search && self.query.trim().is_empty() {
            match self.discover_pane {
                DiscoverPane::ForYou => {
                    let n = self.home.len();
                    if n > 0 {
                        self.home_sel = ((self.home_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    }
                }
                DiscoverPane::Recent => {
                    let n = self.discover_recent().len();
                    if n > 0 {
                        self.discover_sel =
                            ((self.discover_sel as i32 + d).rem_euclid(n as i32)) as usize;
                    }
                }
            }
            return;
        }
        match self.search_tab {
            SearchTab::Tracks => {
                let n = self.results.tracks.len();
                if n == 0 {
                    return;
                }
                self.sel_track = ((self.sel_track as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Albums => {
                let n = self.results.albums.len().max(1);
                self.sel_album = ((self.sel_album as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Artists => {
                let n = self.results.artists.len().max(1);
                self.sel_artist = ((self.sel_artist as i32 + d).rem_euclid(n as i32)) as usize;
            }
            SearchTab::Playlists => {
                let n = self.results.playlists.len().max(1);
                self.sel_playlist = ((self.sel_playlist as i32 + d).rem_euclid(n as i32)) as usize;
            }
        }
        self.maybe_load_more();
    }

    /// Selected row of the active search tab.
    pub(super) fn selected_index(&self) -> usize {
        match self.search_tab {
            SearchTab::Tracks => self.sel_track,
            SearchTab::Albums => self.sel_album,
            SearchTab::Artists => self.sel_artist,
            SearchTab::Playlists => self.sel_playlist,
        }
    }

    pub(super) fn selected_len(&self) -> usize {
        match self.search_tab {
            SearchTab::Tracks => self.results.tracks.len(),
            SearchTab::Albums => self.results.albums.len(),
            SearchTab::Artists => self.results.artists.len(),
            SearchTab::Playlists => self.results.playlists.len(),
        }
    }
}

impl App {
    /// Enter/Space on the Settings → Modules pane: enable/disable one module.
    pub(super) fn toggle_selected_module(&mut self) {
        let Some((_, _, enabled)) = self.selected_module_info() else {
            self.status = "No modules installed".into();
            return;
        };
        self.set_selected_module(!enabled);
    }

    pub(super) fn set_selected_module(&mut self, enabled: bool) {
        let Some((id, name, current)) = self.selected_module_info() else {
            self.status = "No modules installed".into();
            return;
        };
        if current == enabled {
            self.status = format!(
                "Module {name}: already {}",
                if enabled { "enabled" } else { "disabled" }
            );
            return;
        }
        match self.modules.set_enabled(&id, enabled) {
            Ok(()) => {
                self.status = format!(
                    "Module {name}: {} — applies to the next playback",
                    if enabled { "ENABLED" } else { "DISABLED" }
                );
            }
            Err(e) => {
                self.status = format!("Module {name}: cannot update state — {e:#}");
            }
        }
    }

    pub(super) fn selected_module_info(&self) -> Option<(String, String, bool)> {
        let n = self.modules.modules.len();
        if n == 0 {
            return None;
        }
        let m = &self.modules.modules[self.module_sel.min(n - 1)];
        Some((m.id().to_string(), m.name(), self.modules.is_enabled(m)))
    }

    /// Enter/Space on the Settings screen: toggle bools, bump steppers.
    pub(super) fn activate_setting(&mut self) {
        match self.settings_sel {
            0 => {
                self.cfg.player.autoplay_next = !self.cfg.player.autoplay_next;
                self.status = format!(
                    "Autoplay next: {}",
                    if self.cfg.player.autoplay_next {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            1 => {
                self.cfg.player.autoplay_similar = !self.cfg.player.autoplay_similar;
                self.status = format!(
                    "Autoplay similar when the queue ends: {}",
                    if self.cfg.player.autoplay_similar {
                        "ON (YouTube Music Radio)"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            2 => self.cycle_repeat(1),
            3 => self.toggle_shuffle(),
            4 => {
                self.use_modules = !self.use_modules;
                self.status = if self.use_modules {
                    "Modules: ENABLED".into()
                } else {
                    "Modules: DISABLED (YouTube Music only)".into()
                };
                self.save_session();
            }
            5 => {
                self.cfg.ytmusic.save_history = !self.cfg.ytmusic.save_history;
                let logged_in = !self.cfg.ytmusic.cookie.trim().is_empty()
                    || !self.cfg.ytmusic.auth_token.trim().is_empty();
                self.status = if self.cfg.ytmusic.save_history && !logged_in {
                    "History saving: ON — sign in with `tuitone login` to sync".into()
                } else {
                    format!(
                        "History saving: {}",
                        if self.cfg.ytmusic.save_history {
                            "ON"
                        } else {
                            "OFF"
                        }
                    )
                };
                self.config_dirty = true;
            }
            6 => self.adjust_setting(1),
            7 => self.adjust_setting(1),
            8 => self.adjust_setting(1),
            9 => {
                self.cfg.spectrum.enabled = !self.cfg.spectrum.enabled;
                if !self.cfg.spectrum.enabled {
                    self.spectrum = None;
                }
                self.status = format!(
                    "Spectrum: {} (applies to the next track)",
                    if self.cfg.spectrum.enabled {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            10 => {
                self.cfg.ui.show_lyrics_pane = !self.cfg.ui.show_lyrics_pane;
                self.status = format!(
                    "Lyrics pane: {}",
                    if self.cfg.ui.show_lyrics_pane {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            11 => {
                self.cfg.media.enabled = !self.cfg.media.enabled;
                if self.cfg.media.enabled {
                    if self.no_player {
                        self.status =
                            "media controls: ON (inactive in --no-player demo mode)".into();
                    } else {
                        if self.media.is_none() {
                            self.media = Some(crate::platform::media_controls::start(
                                self.media_cmd_tx.clone(),
                            ));
                        }
                        self.status = "media controls: ON".into();
                    }
                } else {
                    // Dropping the service detaches from the OS media
                    // service (releases the D-Bus name / SMTC registration).
                    self.media = None;
                    self.status = "media controls: OFF".into();
                }
                self.config_dirty = true;
            }
            12 => {
                self.cfg.ui.show_canvas = !self.cfg.ui.show_canvas;
                if !self.cfg.ui.show_canvas {
                    self.clear_canvas();
                } else if let Some(track) = self.current.clone() {
                    let spec = self.current_storyboard_spec.clone();
                    self.kick_canvas(&track, spec.as_deref());
                }
                self.status = format!(
                    "Canvas animation: {}",
                    if self.cfg.ui.show_canvas { "ON" } else { "OFF" }
                );
                self.config_dirty = true;
            }
            13 => self.open_theme_picker(),
            14 => {
                self.cfg.ui.transparent_background = !self.cfg.ui.transparent_background;
                self.status = format!(
                    "Transparent background: {}",
                    if self.cfg.ui.transparent_background {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                self.config_dirty = true;
            }
            15 => self.toggle_quickshell_ipc(),
            _ => {}
        }
    }

    /// Open the Settings → Theme picker (Enter on the Theme row).
    pub(super) fn open_theme_picker(&mut self) {
        if self.themes.len() == 0 {
            return;
        }
        self.theme_sel = self.themes.index_of(&self.cfg.ui.theme).unwrap_or(0);
        self.theme_overlay = true;
        self.status = "Themes — ↑↓ choose · Enter apply · Esc cancel".into();
    }

    pub(super) fn theme_overlay_move(&mut self, d: i32) {
        let n = self.themes.len();
        if n == 0 {
            self.theme_sel = 0;
            return;
        }
        self.theme_sel = ((self.theme_sel as i32 + d).rem_euclid(n as i32)) as usize;
    }

    /// Apply the theme highlighted in the picker (Enter); draw() picks the
    /// new palette up on the next frame.
    pub(super) fn theme_choose(&mut self, idx: usize) {
        let Some(entry) = self.themes.entries().get(idx) else {
            self.theme_overlay = false;
            return;
        };
        let key = entry.key.clone();
        let label = entry.label.clone();
        self.cfg.ui.theme = key;
        self.config_dirty = true;
        self.theme_overlay = false;
        self.status = format!("Theme: {label}");
    }

    /// Apply a hot-reloaded theme book from the background watcher. Keeps
    /// the last good book if the active theme's file is mid-write/invalid;
    /// falls back to the default if the active theme was deleted.
    pub(super) fn poll_theme_reload(
        &mut self,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::ui::theme::ThemeReload>,
    ) -> bool {
        let mut changed = false;
        while let Ok(msg) = rx.try_recv() {
            if let Some(warning) = &msg.warning {
                tracing::warn!("themes reload warning ({warning})");
            }
            let selected = self.cfg.ui.theme.clone();
            let found = msg.book.find(&selected).is_some();
            if !found && self.themes.find(&selected).is_some() && msg.warning.is_some() {
                // The active theme's file failed to parse (likely a partial
                // write). Keep the previous palette until the next change.
                continue;
            }
            if msg.book == self.themes {
                continue;
            }
            if !found {
                let fallback = msg.book.default_entry();
                let (key, label) = (fallback.key.clone(), fallback.label.clone());
                self.status = format!("Theme '{selected}' removed — using {label}");
                self.cfg.ui.theme = key;
                self.config_dirty = true;
            }
            self.themes = msg.book;
            changed = true;
        }
        changed
    }

    /// Cycle to the next/previous theme (Settings ←/→). The choice
    /// persists as `[ui] theme` in config.toml.
    pub(super) fn cycle_theme(&mut self, delta: i32) {
        let next = self.themes.next_key(&self.cfg.ui.theme, delta);
        let label = self.themes.label(&next);
        self.cfg.ui.theme = next;
        self.config_dirty = true;
        self.status = format!("Theme: {label}");
    }

    /// ←/→ on the Settings screen: change numeric steps (and cycle the
    /// repeat mode on its row).
    pub(super) fn adjust_setting(&mut self, delta: i32) {
        match self.settings_sel {
            2 => self.cycle_repeat(delta),
            6 => {
                let v = self.cfg.ytmusic.history_threshold_secs as i64 + delta as i64 * 5;
                self.cfg.ytmusic.history_threshold_secs = v.clamp(1, 60) as u64;
                self.status = format!(
                    "History threshold: {} s",
                    self.cfg.ytmusic.history_threshold_secs
                );
                self.config_dirty = true;
            }
            7 => {
                let v = self.cfg.player.seek_step_secs as i64 + delta as i64 * 5;
                self.cfg.player.seek_step_secs = v.clamp(1, 60) as u64;
                self.status = format!("Seek step: {} s", self.cfg.player.seek_step_secs);
                self.config_dirty = true;
            }
            8 => {
                let v = self.cfg.player.volume_step as i64 + delta as i64 * 5;
                self.cfg.player.volume_step = v.clamp(1, 30) as u8;
                self.status = format!("Volume step: {}", self.cfg.player.volume_step);
                self.config_dirty = true;
            }
            13 => self.cycle_theme(delta),
            _ => {}
        }
    }
}
