//! The [`MusicProvider`] trait every source implements.

use super::model::{
    AccountInfo, Lyrics, SearchKind, SearchResults, StreamInfo, Suggestions, Track,
};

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
