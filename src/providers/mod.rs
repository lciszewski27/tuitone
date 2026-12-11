pub mod local;
pub mod ytmusic;

pub use local::LocalProvider;

use crate::core::MusicProvider;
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
