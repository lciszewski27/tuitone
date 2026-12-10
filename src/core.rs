//! Shared domain models + provider trait.
//! Every provider (ytmusic, .arch module, local files) returns the same types.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Track {
    /// Stable ID within the provider, e.g. videoId for YouTube.
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub duration_secs: Option<u32>,
    pub explicit: Option<bool>,
    pub isrc: Option<String>,
    pub thumbnail_url: Option<String>,
    /// Which provider this came from (ytmusic / module id / local).
    pub provider: String,
    /// Optional full stream URL (when known upfront).
    #[serde(default)]
    pub stream_url: Option<String>,
}

impl Track {
    pub fn artist_line(&self) -> String {
        if self.artists.is_empty() {
            "Unknown artist".into()
        } else {
            self.artists.join(", ")
        }
    }
    pub fn duration_str(&self) -> String {
        match self.duration_secs {
            // Long mixes/podcasts render as H:MM:SS, not a bare minute count.
            Some(s) if s >= 3600 => format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60),
            Some(s) => format!("{}:{:02}", s / 60, s % 60),
            None => "--:--".into(),
        }
    }
    /// Query sent to modules: "Title - Artist" (like ArchiveTune).
    pub fn module_query(&self) -> String {
        format!("{} - {}", self.title, self.artist_line())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub year: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub provider: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub thumbnail_url: Option<String>,
    pub provider: String,
}

/// One album/EP/single row from an artist page (Albums / EPs / Singles
/// carousel shelves). `kind` is the shelf label: "Album" | "EP" | "Single".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtistRelease {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: String,
    pub year: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub artists: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub track_count: Option<u32>,
    pub thumbnail_url: Option<String>,
    pub provider: String,
}

/// Which search result list a pagination request appends to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Tracks,
    Albums,
    Artists,
    Playlists,
}

/// Opaque provider pagination tokens, one per result kind (InnerTube
/// `continuationCommand`). `None` = that tab has no more pages.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchContinuations {
    #[serde(default)]
    pub tracks: Option<String>,
    #[serde(default)]
    pub albums: Option<String>,
    #[serde(default)]
    pub artists: Option<String>,
    #[serde(default)]
    pub playlists: Option<String>,
}

impl SearchContinuations {
    pub fn get(&self, kind: SearchKind) -> Option<&str> {
        match kind {
            SearchKind::Tracks => self.tracks.as_deref(),
            SearchKind::Albums => self.albums.as_deref(),
            SearchKind::Artists => self.artists.as_deref(),
            SearchKind::Playlists => self.playlists.as_deref(),
        }
    }

    pub fn set(&mut self, kind: SearchKind, token: Option<String>) {
        match kind {
            SearchKind::Tracks => self.tracks = token,
            SearchKind::Albums => self.albums = token,
            SearchKind::Artists => self.artists = token,
            SearchKind::Playlists => self.playlists = token,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<Playlist>,
    /// Pagination tokens for "load more while scrolling".
    #[serde(default)]
    pub continuations: SearchContinuations,
}

/// Search box autocomplete: query completions + recommended items
/// (ArchiveTune `YouTube.searchSuggestions`, InnerTube
/// `music/get_search_suggestions`).
#[derive(Debug, Clone, Default)]
pub struct Suggestions {
    pub queries: Vec<String>,
    pub items: Vec<Track>,
}

/// Signed-in account summary (from InnerTube `account/account_menu`).
#[derive(Debug, Clone, Default)]
pub struct AccountInfo {
    pub name: String,
    pub email: String,
    pub channel_handle: String,
    /// InnerTube visitor data (`responseContext.visitorData`), if returned.
    pub visitor_data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamInfo {
    pub url: String,
    pub mime_type: Option<String>,
    pub codecs: Option<String>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub headers: std::collections::HashMap<String, String>,
    /// Optional Unix-ms expiry of the URL.
    pub expires_at_ms: Option<i64>,
    /// Where it was resolved from (ytmusic / module:<id>).
    pub resolved_by: String,
    /// Container hint for the player ("dash" / "hls"), from the module's
    /// `streamType`/MIME or the URL suffix. Extensionless DASH/HLS manifests
    /// need it — ffmpeg probing alone often fails.
    #[serde(default)]
    pub format_hint: Option<String>,
    /// YouTube telemetry URL (`playbackTracking.videostatsPlaybackUrl`)
    /// used to register the listen in the account's YT Music history.
    /// Only set for authenticated InnerTube responses.
    #[serde(default)]
    pub playback_tracking: Option<String>,
    /// Storyboard sprite-sheet spec from the player response
    /// (`storyboards.playerStoryboardSpecRenderer.spec`), used to
    /// animate a canvas-style motion loop in Now Playing. InnerTube
    /// direct responses only.
    #[serde(default)]
    pub storyboard_spec: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Lyrics {
    /// "lrc" | "plain" | "ttml" | "syllable"
    pub format: String,
    pub text: String,
    pub author: Option<String>,
    pub source_url: Option<String>,
    /// Link to the author/submitter page (e.g. Unison curator profile).
    /// Unison requires crediting both the song page (`source_url`) and
    /// the submitter (`author` + this URL) at the end of the lyrics.
    #[serde(default)]
    pub author_url: Option<String>,
}

/// Minimal audio provider interface.
#[async_trait::async_trait]
pub trait MusicProvider: Send + Sync {
    #[allow(dead_code)]
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    async fn search(&self, query: &str, limit: usize) -> anyhow::Result<SearchResults>;
    async fn resolve_stream(&self, track: &Track) -> anyhow::Result<StreamInfo>;
    async fn lyrics(&self, track: &Track) -> anyhow::Result<Option<Lyrics>> {
        let _ = track;
        Ok(None)
    }
    /// Tracks of an album (browseId like MPRE...). Default: unsupported.
    async fn album_tracks(&self, _album_id: &str) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    /// Tracks of a playlist (browseId like VL.../PL...). Default: unsupported.
    async fn playlist_tracks(&self, _playlist_id: &str) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    /// Top songs of an artist (browseId like UC...). Default: unsupported.
    async fn artist_tracks(&self, _artist_id: &str) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    /// Albums/EPs/Singles listed on an artist page. Default: none.
    async fn artist_releases(
        &self,
        _artist_id: &str,
    ) -> anyhow::Result<Vec<crate::core::ArtistRelease>> {
        Ok(Vec::new())
    }
    /// Fetch the next page of a search (token from `SearchResults`).
    /// The returned results are appended to that kind's list by the caller.
    /// Default: no pagination.
    async fn search_more(
        &self,
        _kind: SearchKind,
        _continuation: &str,
    ) -> anyhow::Result<SearchResults> {
        Ok(SearchResults::default())
    }
    /// Autocomplete for the search box. Default: none.
    async fn suggestions(&self, _query: &str) -> anyhow::Result<Suggestions> {
        Ok(Suggestions::default())
    }
    /// Listening history from the account (`FEmusic_history`). Default: none.
    #[allow(dead_code)]
    async fn account_history(&self) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    /// Home feed / personalized picks shown when the search box is empty
    /// (`FEmusic_home`; anonymous responses are trending picks). Default: none.
    async fn home_suggestions(&self) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
    /// Account summary when signed in. Default: not signed in.
    fn account(&self) -> Option<AccountInfo> {
        None
    }
    /// Resolve a YouTube Music `playbackTracking` URL for a track that was
    /// streamed from another provider (e.g. an `.arch` module), so the listen
    /// still lands in the YouTube Music history. Default: unavailable.
    async fn playback_tracking_for(&self, _track: &Track) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
    /// Register a listen in the account's history (pass the stream's
    /// `playback_tracking` URL). Default: no-op.
    async fn register_playback(&self, _track: &Track, _tracking_url: &str) -> anyhow::Result<()> {
        Ok(())
    }
    /// Related / "Up Next" radio tracks for autoplay-similar. Default: none.
    async fn related_tracks(&self, _track: &Track) -> anyhow::Result<Vec<Track>> {
        Ok(Vec::new())
    }
}
