//! On-disk persistence helpers used by the app (session, liked, history).

use super::*;
use crate::history::{history_path, search_history_path, session_path, SessionState};

impl App {
    /// Remember a search (newest first, deduped, capped).
    pub(super) fn record_search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        self.search_history.retain(|x| !x.eq_ignore_ascii_case(q));
        self.search_history.insert(0, q.to_string());
        self.search_history.truncate(20);
        self.save_search_history();
    }

    /// Remember a listen locally (newest first, deduped by track id).
    pub(super) fn record_history(&mut self, t: &Track) {
        self.history.retain(|x| x.id != t.id);
        self.history.insert(0, t.clone());
        self.history.truncate(100);
        self.save_history();
    }

    pub(super) fn save_search_history(&self) {
        let p = search_history_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.search_history).unwrap_or_default(),
        );
    }

    pub(super) fn save_history(&self) {
        let p = history_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.history).unwrap_or_default(),
        );
    }

    // ── Search-box line editing ──────────────────────────────────────
    // `query_cursor` is a char index; all splicing goes through these
    // helpers so multibyte text can never be cut mid-character.

    /// Write via a sibling temp file + rename: these JSON files are
    /// checkpointed every few seconds, and a kill/power loss mid-write
    /// must not truncate them (loaders silently fall back to empty,
    /// losing the whole session/liked list).
    pub(super) fn write_atomic(path: &std::path::Path, contents: &str) {
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp_os);
        if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, path).is_err() {
            // Windows refuses to replace a file another process has
            // open without delete sharing; fall back to a direct write so
            // the checkpoint is not silently lost.
            let _ = std::fs::write(path, contents);
            let _ = std::fs::remove_file(&tmp);
        }
    }

    pub(super) fn save_session(&self) {
        let st = SessionState {
            current: self.current.clone(),
            current_info: self.current_info.clone(),
            queue: self.queue.clone(),
            queue_pos: self.queue_pos,
            position_secs: self.player.position_secs,
            volume: self.cfg.player.volume,
            use_modules: self.use_modules,
        };
        let p = session_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self::write_atomic(&p, &serde_json::to_string_pretty(&st).unwrap_or_default());
    }

    pub(super) fn save_liked(&self) {
        let p = crate::config::data_dir().join("liked.json");
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.liked).unwrap_or_default(),
        );
    }

    pub(super) fn save_lyrics_choices(&self) {
        let p = crate::history::lyrics_choice_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self::write_atomic(
            &p,
            &serde_json::to_string_pretty(&self.lyrics_prefs).unwrap_or_default(),
        );
    }

    /// Flush a changed config to disk now. Called as soon as a setting
    /// changes (and again on exit): on Windows the process is commonly
    /// terminated without reaching the exit path (closing the console
    /// window, Ctrl+Break), which used to drop setting changes. Runs only
    /// while `config_dirty` is set; `Config::save` merges with the file on
    /// disk so hand edits and typos still survive.
    pub(super) fn persist_config(&mut self) {
        if !self.config_dirty {
            return;
        }
        match self.cfg.save() {
            Ok(()) => self.config_dirty = false,
            Err(e) => {
                tracing::warn!("config save failed: {e:#}");
                self.status = format!("Could not save settings: {e:#}");
            }
        }
    }
}

pub(super) fn kind_index(kind: SearchKind) -> usize {
    match kind {
        SearchKind::Tracks => 0,
        SearchKind::Albums => 1,
        SearchKind::Artists => 2,
        SearchKind::Playlists => 3,
    }
}

pub(super) fn append_tracks(dst: &mut Vec<Track>, src: Vec<Track>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|t| t.id.clone()).collect();
    let before = dst.len();
    for t in src {
        if seen.insert(t.id.clone()) {
            dst.push(t);
        }
    }
    dst.len() - before
}

pub(super) fn append_albums(dst: &mut Vec<Album>, src: Vec<Album>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|a| a.id.clone()).collect();
    let before = dst.len();
    for a in src {
        if seen.insert(a.id.clone()) {
            dst.push(a);
        }
    }
    dst.len() - before
}

pub(super) fn append_artists(dst: &mut Vec<Artist>, src: Vec<Artist>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|a| a.id.clone()).collect();
    let before = dst.len();
    for a in src {
        if seen.insert(a.id.clone()) {
            dst.push(a);
        }
    }
    dst.len() - before
}

pub(super) fn append_playlists(dst: &mut Vec<Playlist>, src: Vec<Playlist>) -> usize {
    let mut seen: std::collections::HashSet<String> = dst.iter().map(|p| p.id.clone()).collect();
    let before = dst.len();
    for p in src {
        if seen.insert(p.id.clone()) {
            dst.push(p);
        }
    }
    dst.len() - before
}

#[allow(dead_code)]
fn _assert_local_provider() {
    let _ = LocalProvider;
}
