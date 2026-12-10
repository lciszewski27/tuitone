//! Cover art: terminal graphics with automatic fallback.
//!
//! Like spotatui (`src/tui/cover_art.rs`): probe the terminal once via
//! `ratatui-image`'s `Picker` (Kitty / Sixel / iTerm2), fall back to
//! halfblocks when the terminal cannot draw pixels. Thumbnails come from
//! YouTube Music (`track.thumbnail_url`, upgraded to ~500px) and are cached
//! in memory + on disk.

use std::collections::HashMap;
use std::sync::Mutex;

use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;

/// Upgrade a YTM thumbnail (`=w60-h60-l90-rj`) to a larger one for cover art.
pub fn hq_thumb(url: &str) -> String {
    // YTM/Google thumbs honor w/h params: w60 -> w500 gives a sharper image.
    let mut s = url.to_string();
    for small in ["w60-h60", "w120-h120", "w90-h90", "w180-h180"] {
        if s.contains(small) {
            s = s.replace(small, "w500-h500");
            break;
        }
    }
    // Some thumbs have no size suffix but end with =rj etc.
    s
}

/// In-memory + on-disk cache of decoded cover images (keyed by URL).
pub struct CoverCache {
    mem: Mutex<HashMap<String, std::sync::Arc<image::DynamicImage>>>,
    http: reqwest::Client,
}

impl CoverCache {
    pub fn new() -> Self {
        Self {
            mem: Mutex::new(HashMap::new()),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .user_agent("tuitone/0.1 (cover art)")
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    pub fn get(&self, url: &str) -> Option<std::sync::Arc<image::DynamicImage>> {
        self.mem.lock().ok()?.get(url).cloned()
    }

    /// Fetch + decode (cached). Returns None on any failure — the UI then
    /// keeps its placeholder instead of breaking.
    pub async fn fetch(&self, url: &str) -> Option<std::sync::Arc<image::DynamicImage>> {
        if let Some(img) = self.get(url) {
            return Some(img);
        }
        // Stream with an 8 MiB cap (checked against Content-Length first):
        // buffering the whole body before the size check let a hostile or
        // broken thumbnail URL OOM the process despite the intended cap.
        const MAX_BYTES: u64 = 8 * 1024 * 1024;
        let resp = self.http.get(url).send().await.ok()?;
        if resp.content_length().is_some_and(|n| n > MAX_BYTES) {
            return None;
        }
        use futures::StreamExt as _;
        let mut bytes = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if bytes.len() as u64 + chunk.len() as u64 > MAX_BYTES {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        // Dimension/allocation limits guard against decompression bombs
        // (a tiny PNG can declare gigapixel dimensions).
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().ok()?;
        let arc = std::sync::Arc::new(img);
        if let Ok(mut m) = self.mem.lock() {
            if m.len() > 32 {
                m.clear();
            }
            m.insert(url.to_string(), arc.clone());
        }
        Some(arc)
    }
}

impl Default for CoverCache {
    fn default() -> Self {
        Self::new()
    }
}

/// One picker per process (like spotatui's `RENDERER`): probing is a stdio
/// round-trip and must run once after the TUI takes over the terminal.
static PICKER: std::sync::OnceLock<Picker> = std::sync::OnceLock::new();

/// Probe the terminal for its graphics protocol. Call once after
/// `ratatui::init()` / entering the alternate screen.
pub fn init_picker() {
    PICKER.get_or_init(|| {
        match Picker::from_query_stdio() {
            Ok(p) => {
                tracing::info!("cover art: {:?} protocol", p.protocol_type());
                p
            }
            Err(e) => {
                tracing::debug!("cover art: probe failed ({e:?}), halfblocks fallback");
                // v8 has no Picker::halfblocks(): a fontsize-only picker
                // renders with the halfblocks protocol.
                Picker::from_fontsize((8, 16))
            }
        }
    });
}

fn picker() -> Picker {
    PICKER
        .get()
        .cloned()
        .unwrap_or_else(|| Picker::from_fontsize((8, 16)))
}

/// Terminal cell size in pixels, as measured at startup.
/// Used to size cover frames so the art renders 1:1 (square).
pub fn cell_size() -> Option<(u16, u16)> {
    PICKER.get().map(|p| {
        let fs = p.font_size();
        (fs.0, fs.1)
    })
}

/// Whether the terminal draws real pixels (Kitty/Sixel/iTerm2).
pub fn full_image_support() -> bool {
    use ratatui_image::picker::ProtocolType;
    matches!(
        picker().protocol_type(),
        ProtocolType::Kitty | ProtocolType::Sixel | ProtocolType::Iterm2
    )
}

/// Build a stateful resize protocol for an image.
pub fn make_protocol(img: &std::sync::Arc<image::DynamicImage>) -> StatefulProtocol {
    picker().new_resize_protocol((**img).clone())
}

/// Largest centered square (in pixels) that fits the `area`. Art is always
/// square, so this avoids the letterboxed top-left look on wide panes.
pub fn square_area(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    if area.width == 0 || area.height == 0 {
        return area;
    }
    let (fw, fh) = cell_size().unwrap_or((8, 16));
    let side_px = (area.width as u32 * fw as u32).min(area.height as u32 * fh as u32);
    let w = ((side_px / fw.max(1) as u32) as u16).max(1).min(area.width);
    let h = ((side_px / fh.max(1) as u32) as u16)
        .max(1)
        .min(area.height);
    ratatui::layout::Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w,
        height: h,
    }
}

/// Convenience: render cover (or nothing) into `area`.
///
/// `Resize::Scale` is important: `Fit` refuses to upscale an image smaller
/// than the pane (500 px thumbnails are tiny on high-DPI terminals and used
/// to occupy only a corner of the card). The square is centered as well.
pub fn render_cover(
    f: &mut ratatui::Frame,
    area: ratatui::layout::Rect,
    proto: Option<&mut StatefulProtocol>,
) {
    if let Some(p) = proto {
        let target = square_area(area);
        if target.width == 0 || target.height == 0 {
            return;
        }
        let widget =
            ratatui_image::StatefulImage::default().resize(ratatui_image::Resize::Scale(None));
        f.render_stateful_widget(widget, target, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_area_is_centered_and_pixel_square() {
        // Fallback cell size is 8x16 px: 40x10 cells = 320x160 px.
        let area = ratatui::layout::Rect::new(0, 0, 40, 10);
        let sq = square_area(area);
        assert_eq!(sq.height, 10);
        assert_eq!(sq.width, 20);
        assert_eq!(sq.x, 10);
        assert_eq!(sq.y, 0);

        // Small areas stay inside the frame.
        let tiny = square_area(ratatui::layout::Rect::new(5, 5, 3, 2));
        assert!(tiny.width <= 3 && tiny.height <= 2);
        assert_eq!(tiny.x, 5);
        assert_eq!(tiny.y, 5);
    }
}
