//! User-history persistence: session restore state plus the on-disk
//! search-history, listening-history, and liked-tracks files.
//!
//! The `App` methods that *write* these files (`save_session`,
//! `save_liked`, …) stay in `crate::app::persistence` next to the state
//! they serialize; this module owns the types, paths, and loaders.

use crate::core::Track;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SessionState {
    #[serde(default)]
    pub current: Option<Track>,
    #[serde(default)]
    pub current_info: Option<String>,
    #[serde(default)]
    pub queue: Vec<Track>,
    #[serde(default)]
    pub queue_pos: Option<usize>,
    #[serde(default)]
    pub position_secs: f64,
    #[serde(default = "d_session_volume")]
    pub volume: u8,
    #[serde(default = "d_session_modules")]
    pub use_modules: bool,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            current: None,
            current_info: None,
            queue: Vec::new(),
            queue_pos: None,
            position_secs: 0.0,
            volume: d_session_volume(),
            use_modules: d_session_modules(),
        }
    }
}

fn d_session_volume() -> u8 {
    80
}
fn d_session_modules() -> bool {
    true
}

pub fn session_path() -> std::path::PathBuf {
    crate::config::data_dir().join("session.json")
}

pub fn load_session() -> SessionState {
    std::fs::read_to_string(session_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn search_history_path() -> std::path::PathBuf {
    crate::config::data_dir().join("search_history.json")
}

pub fn history_path() -> std::path::PathBuf {
    crate::config::data_dir().join("history.json")
}

pub fn load_search_history() -> Vec<String> {
    std::fs::read_to_string(search_history_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn load_history() -> Vec<Track> {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn load_liked() -> Vec<Track> {
    let p = crate::config::data_dir().join("liked.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn fmt_dur(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
