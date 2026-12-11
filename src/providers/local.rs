//! Local-files provider stub (directory scan lives in the player/TUI).

use crate::core::{Lyrics, MusicProvider, SearchResults, StreamInfo, Track};
use anyhow::Result;

/// Local file search fallback — empty for now, directory scan lives in the player/TUI.
pub struct LocalProvider;
#[async_trait::async_trait]
impl MusicProvider for LocalProvider {
    fn id(&self) -> &str {
        "local"
    }
    fn name(&self) -> &str {
        "Local files"
    }
    async fn search(&self, _q: &str, _l: usize) -> Result<SearchResults> {
        Ok(SearchResults::default())
    }
    async fn resolve_stream(&self, t: &Track) -> Result<StreamInfo> {
        Ok(StreamInfo {
            url: t.id.clone(),
            mime_type: None,
            codecs: None,
            bitrate: None,
            sample_rate: None,
            headers: Default::default(),
            expires_at_ms: None,
            resolved_by: "local".into(),
            format_hint: None,
            playback_tracking: None,
            storyboard_spec: None,
        })
    }
    async fn lyrics(&self, _t: &Track) -> Result<Option<Lyrics>> {
        Ok(None)
    }
}
