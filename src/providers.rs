pub mod ytmusic;

use crate::core::{Lyrics, MusicProvider, SearchResults, StreamInfo, Track};
use anyhow::Result;
use std::sync::Arc;

pub fn default_provider(cfg: &crate::config::Config) -> Result<Arc<dyn MusicProvider>> {
    let y = ytmusic::YtMusic::new(
        cfg.ytmusic.hl.clone(),
        &cfg.ytmusic.gl,
        cfg.ytmusic.cookie.clone(),
        cfg.ytmusic.auth_token.clone(),
        cfg.ytmusic.visitor_data.clone(),
        cfg.ytmusic.data_sync_id.clone(),
        cfg.ytmusic.account_index,
        cfg.ytmusic.account_name.clone(),
        cfg.ytmusic.account_email.clone(),
        if cfg.player.ytdlp_binary.is_empty() {
            "yt-dlp".into()
        } else {
            cfg.player.ytdlp_binary.clone()
        },
        cfg.network.timeout_secs,
    )?;
    Ok(Arc::new(y))
}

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
