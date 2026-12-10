//! Animated canvas sources for Now Playing, mirroring ArchiveTune:
//! BetterLyrics artwork resolver (`artwork.boidu.dev`), Tidal
//! `videoCover` MP4s, and Apple Music editorialVideo motion artwork
//! (the same backend BetterLyrics resolves server-side). All sources
//! are anonymous; every failure just yields `None` and the caller
//! falls back to storyboard frames or the static cover.

use std::io::Cursor;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

const BETTER_LYRICS_URL: &str = "https://artwork.boidu.dev/";
const AMP_BASE: &str = "https://amp-api.music.apple.com";
const TIDAL_SEARCH_URL: &str = "https://api.tidal.com/v1/search";
/// Embed-player token, same one ArchiveTune's Tidal provider uses.
const TIDAL_EMBED_TOKEN: &str = "vNVdglQOjFJJGG2U";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

pub const MAX_FRAMES: usize = 36;
/// Playback cadence for extracted video frames (ffmpeg `fps=6`).
pub const FRAME_MS: u64 = 167;
/// Extracted frame edge in pixels. The cover pane is typically
/// ~240–320 px on screen; the old 480² frames cost ~2.3× the encode/
/// transmit work per frame for no visible gain (a major part of the
/// old canvas lag, together with building protocols on the UI thread).
pub const CANVAS_PX: u32 = 320;

pub type Frames = Vec<Arc<image::DynamicImage>>;

pub fn blocking_client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .build()
        .ok()
}

fn get_json(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: &[(&str, String)],
) -> Option<Value> {
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = req.send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().ok()
}

fn get_text(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: &[(&str, String)],
) -> Option<String> {
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = req.send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.text().ok()
}

// ── Identity matching (mirrors ArchiveTune's CanvasArtworkIdentity) ──

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.chars() {
        // Combining diacritical marks (NFKD leftovers).
        if ('\u{300}'..='\u{36f}').contains(&ch) {
            continue;
        }
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Drop bracketed `(feat. …)` / `[ft …]` segments, then presentation
/// qualifiers (`official music video`, `lyrics`, …) at the end.
fn strip_qualifiers(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut kept = String::with_capacity(s.len());
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' || c == '(' {
            let close = if c == '[' { ']' } else { ')' };
            let segment: String = chars.by_ref().take_while(|&x| x != close).collect();
            let seg = segment.trim_start();
            let presentation_only = !seg.is_empty()
                && seg.split_whitespace().all(|w| {
                    [
                        "official",
                        "music",
                        "lyric",
                        "lyrics",
                        "video",
                        "audio",
                        "visualizer",
                        "visualiser",
                    ]
                    .contains(&w.trim_matches(|c: char| !c.is_alphanumeric()))
                });
            if seg.starts_with("feat")
                || seg.starts_with("ft.")
                || seg.starts_with("ft ")
                || seg.starts_with("featuring")
                || seg.starts_with("with ")
                || presentation_only
            {
                continue;
            }
            kept.push(c);
            kept.push_str(&segment);
            kept.push(close);
        } else {
            kept.push(c);
        }
    }
    let mut words: Vec<String> = kept.split_whitespace().map(str::to_string).collect();
    loop {
        if words.is_empty() {
            break;
        }
        let joined = words.join(" ");
        const TRAILERS: [&str; 2] = ["official video", "music video"];
        if let Some(t) = TRAILERS.iter().find(|t| joined.ends_with(**t)).copied() {
            let cut = joined.len() - t.len();
            words = joined[..cut]
                .split_whitespace()
                .map(str::to_string)
                .collect();
            continue;
        }
        let last = words[words.len() - 1].trim_matches(|c: char| !c.is_alphanumeric());
        if [
            "video",
            "audio",
            "lyrics",
            "lyric",
            "visualizer",
            "visualiser",
            "official",
        ]
        .contains(&last)
        {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

pub fn song_identity(s: &str) -> String {
    // YTM titles often spell "gray"; Apple/Tidal use "grey".
    normalize(&strip_qualifiers(s)).replace(" gray", " grey")
}

pub fn primary_artist_identity(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut end = lower.len();
    for sep in [", ", " & ", " x ", " feat", " ft.", " featuring", " with "] {
        if let Some(p) = lower.find(sep) {
            end = end.min(p);
        }
    }
    normalize(&lower[..end])
}

pub fn matches_identity(
    req_song: &str,
    req_artist: &str,
    res_name: Option<&str>,
    res_artist: Option<&str>,
) -> bool {
    let (Some(name), Some(resolved_artist)) = (res_name, res_artist) else {
        return false;
    };
    let song = song_identity(req_song);
    let artist = primary_artist_identity(req_artist);
    !song.is_empty()
        && !artist.is_empty()
        && song_identity(name) == song
        && primary_artist_identity(resolved_artist) == artist
}

// ── BetterLyrics resolver ─────────────────────────────────────────────

/// Static artwork URL from BetterLyrics (Apple album art), used as a
/// cover fallback for tracks whose YTM row carries no thumbnail.
pub fn better_lyrics_static(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
) -> Option<String> {
    better_lyrics_full(client, title, artist).and_then(|(_, _, static_url)| static_url)
}

/// Returns `(video_url, apple_album_id, static_url)`; the video may be
/// null while the album id still lets the Apple step resolve motion
/// artwork.
fn better_lyrics(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
) -> Option<(Option<String>, Option<String>)> {
    better_lyrics_full(client, title, artist).map(|(v, a, _)| (v, a))
}

fn better_lyrics_full(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let url = format!("{BETTER_LYRICS_URL}?{}", serde_qs(title, artist));
    let v = get_json(client, &url, &[])?;
    if !matches_identity(
        title,
        artist,
        v.get("name").and_then(Value::as_str),
        v.get("artist").and_then(Value::as_str),
    ) {
        return None;
    }
    let video = v
        .get("animated")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            v.get("videoUrl")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);
    let album_id = match v.get("albumId") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    let static_url = v
        .get("static")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some((video, album_id, static_url))
}

fn serde_qs(title: &str, artist: &str) -> String {
    format!(
        "s={}&a={}&storefront=us",
        urlencode(title),
        urlencode(artist)
    )
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ── Apple Music editorialVideo ────────────────────────────────────────

static APPLE_TOKEN: OnceLock<Mutex<Option<(String, u64)>>> = OnceLock::new();

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn jwt_iss_exp(token: &str) -> Option<(String, u64)> {
    use base64::Engine;
    let payload = token.split('.').nth(1)?;
    let padded = format!("{}{}", payload, "=".repeat((4 - payload.len() % 4) % 4));
    let bytes = base64::engine::general_purpose::URL_SAFE
        .decode(padded)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .ok()
        })?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Some((v.get("iss")?.as_str()?.to_string(), v.get("exp")?.as_u64()?))
}

fn find_apple_token(text: &str) -> Option<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+")
            .expect("static regex")
    });
    re.find_iter(text).find_map(|m| {
        let (iss, exp) = jwt_iss_exp(m.as_str())?;
        (iss == "AMPWebPlay" && exp > now_secs() + 300).then(|| m.as_str().to_string())
    })
}

fn apple_web_token(client: &reqwest::blocking::Client) -> Option<String> {
    let cell = APPLE_TOKEN.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock() {
        if let Some((tok, exp)) = guard.as_ref() {
            if *exp > now_secs() + 300 {
                return Some(tok.clone());
            }
        }
    }
    let page = get_text(client, "https://music.apple.com/us/new", &[])?;
    let mut token = find_apple_token(&page);
    if token.is_none() {
        static SCRIPT_RE: OnceLock<regex::Regex> = OnceLock::new();
        let script_re = SCRIPT_RE.get_or_init(|| {
            regex::Regex::new(r#"<script[^>]*\bsrc=["']([^"']+)["']"#).expect("static regex")
        });
        for cap in script_re.captures_iter(&page).take(3) {
            let src = &cap[1];
            let url = if let Some(rest) = src.strip_prefix('/') {
                format!("https://music.apple.com/{rest}")
            } else {
                src.to_string()
            };
            if !url.starts_with("https://music.apple.com/") || !url.contains("/assets/index") {
                continue;
            }
            if let Some(js) = get_text(client, &url, &[("Cache-Control", "no-cache".into())]) {
                token = find_apple_token(&js);
                if token.is_some() {
                    break;
                }
            }
        }
    }
    let token = token?;
    let (_, exp) = jwt_iss_exp(&token)?;
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((token.clone(), exp));
    }
    Some(token)
}

fn amp_headers(token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {token}")),
        ("Origin", "https://music.apple.com".into()),
        ("Referer", "https://music.apple.com/".into()),
        (
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36".into(),
        ),
    ]
}

fn editorial_square_url(ev: &Value) -> Option<String> {
    let pick = |key: &str| -> Option<String> {
        let obj = ev.get(key)?;
        ["video", "videoUrl", "hlsUrl", "url"]
            .iter()
            .find_map(|f| obj.get(*f).and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    pick("motionDetailSquare")
        .or_else(|| pick("motionSquareVideo1x1"))
        .or_else(|| pick("motionDetailRaw"))
        .or_else(|| pick("motionDetailTall"))
}

fn apple_album_video(
    client: &reqwest::blocking::Client,
    token: &str,
    album_id: &str,
) -> Option<String> {
    if album_id.starts_with("pl.") || album_id.is_empty() {
        return None;
    }
    let url =
        format!("{AMP_BASE}/v1/catalog/us/albums/{album_id}?extend=editorialVideo&include=tracks");
    let v = get_json(client, &url, &amp_headers(token))?;
    let attrs = v.pointer("/data/0/attributes")?;
    editorial_square_url(attrs.get("editorialVideo")?)
}

fn apple_canvas(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
    album_hint: Option<&str>,
) -> Option<String> {
    let token = apple_web_token(client)?;
    if let Some(id) = album_hint {
        if let Some(u) = apple_album_video(client, &token, id) {
            return Some(u);
        }
    }
    let term = urlencode(&format!("{artist} {title}"));
    let url = format!(
        "{AMP_BASE}/v1/catalog/us/search?term={term}&types=songs&limit=10&extend=editorialVideo&include=albums"
    );
    let v = get_json(client, &url, &amp_headers(&token))?;
    let items = v.pointer("/results/songs/data")?.as_array()?;
    let req_song = song_identity(title);
    let req_artist = primary_artist_identity(artist);
    let mut scored: Vec<(i32, &Value)> = Vec::new();
    for item in items {
        let Some(attrs) = item.get("attributes") else {
            continue;
        };
        let name = attrs.get("name").and_then(Value::as_str).unwrap_or("");
        let artist_name = attrs
            .get("artistName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let coll = attrs
            .get("collectionName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let name_l = name.to_lowercase();
        if [
            "playlist",
            "essentials",
            "dj mix",
            "mixed",
            "apple music",
            "today's hits",
            "session",
        ]
        .iter()
        .any(|b| name_l.contains(b) || coll.to_lowercase().contains(b))
        {
            continue;
        }
        let res_artist = primary_artist_identity(artist_name);
        let mut score = 0i32;
        if res_artist == req_artist {
            score += 10;
        } else if !req_artist.is_empty()
            && (artist_name.to_lowercase().contains(&req_artist)
                || req_artist.contains(&res_artist))
        {
            score += 5;
        } else {
            continue;
        }
        let res_song = song_identity(name);
        if res_song == req_song {
            score += 15;
        } else if res_song.contains(&req_song) || req_song.contains(&res_song) {
            score += 7;
        } else {
            score -= 10;
        }
        scored.push((score, item));
    }
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    for (score, item) in scored.iter().take(5) {
        if *score < 12 {
            continue;
        }
        let attrs = item.get("attributes")?;
        if let Some(ev) = attrs.get("editorialVideo") {
            if let Some(u) = editorial_square_url(ev) {
                return Some(u);
            }
        }
        let album_id = item
            .pointer("/relationships/albums/data/0/id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                attrs
                    .get("collectionId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                attrs.get("url").and_then(Value::as_str).and_then(|u| {
                    let id = u.split("/album/").nth(1)?;
                    let id = id.split('/').nth(1)?;
                    let id = id.split('?').next()?;
                    id.chars()
                        .all(|c| c.is_ascii_digit())
                        .then(|| id.to_string())
                })
            });
        if let Some(id) = album_id {
            if let Some(u) = apple_album_video(client, &token, &id) {
                return Some(u);
            }
        }
    }
    None
}

// ── Tidal videoCover ──────────────────────────────────────────────────

fn is_uuid(s: &str) -> bool {
    // ASCII first: a 36-byte string with a multibyte char would make the
    // byte-range slicing below panic on a non-boundary.
    if !s.is_ascii() {
        return false;
    }
    let ranges = [(0, 8), (9, 13), (14, 18), (19, 23), (24, 36)];
    s.len() == 36
        && ranges
            .iter()
            .all(|(a, b)| s[*a..*b].chars().all(|c| c.is_ascii_hexdigit()))
        && [8, 13, 18, 23].iter().all(|&i| s.as_bytes()[i] == b'-')
}

fn tidal_video_url(cover_id: &str) -> Option<String> {
    is_uuid(cover_id).then(|| {
        format!(
            "https://resources.tidal.com/videos/{}/1280x1280.mp4",
            cover_id.replace('-', "/")
        )
    })
}

fn tidal_canvas(client: &reqwest::blocking::Client, title: &str, artist: &str) -> Option<String> {
    let query = urlencode(&format!("{artist} {title}"));
    let url = format!("{TIDAL_SEARCH_URL}?query={query}&types=TRACKS&countryCode=US&limit=10");
    let v = get_json(
        client,
        &url,
        &[("X-Tidal-Token", TIDAL_EMBED_TOKEN.to_string())],
    )?;
    let items = v.pointer("/tracks/items")?.as_array()?;
    for item in items {
        let Some(cover) = item.pointer("/album/videoCover").and_then(Value::as_str) else {
            continue;
        };
        let Some(url) = tidal_video_url(cover) else {
            continue;
        };
        let artists = item
            .get("artists")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        if matches_identity(
            title,
            artist,
            item.get("title").and_then(Value::as_str),
            Some(&artists),
        ) {
            return Some(url);
        }
    }
    None
}

/// Resolve an animated canvas URL for a song. Source order follows
/// ArchiveTune's defaults: BetterLyrics, then Apple editorialVideo
/// directly (BetterLyrics' backend), Tidal, and Spotify canvaz (only
/// with a configured `sp_dc`). Spotify runs right after BetterLyrics
/// when a cookie is set — it is fast to fail without one and avoids
/// the Apple token scrape on tracks Apple has no motion art for.
pub fn resolve_video_url(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
    sp_dc: &str,
    sp_key: &str,
) -> Option<String> {
    let key = cache_key(title, artist);
    if let Some(u) = cached_url(&key) {
        return Some(u);
    }
    let mut album_hint: Option<String> = None;
    let mut found: Option<String> = None;
    if let Some((video, album)) = better_lyrics(client, title, artist) {
        if let Some(u) = video {
            found = Some(u);
        }
        album_hint = album;
    }
    if found.is_none() && !sp_dc.is_empty() {
        found = spotify_canvas(client, title, artist, sp_dc, sp_key);
    }
    if found.is_none() {
        found = tidal_canvas(client, title, artist);
    }
    if found.is_none() {
        found = apple_canvas(client, title, artist, album_hint.as_deref());
    }
    if let Some(u) = &found {
        store_url(&key, u);
    }
    found
}

// ── Spotify canvaz (optional, needs sp_dc cookie) ─────────────────────
//
// ArchiveTune parity: with a user-supplied Spotify session cookie
// (`sp_dc`, optionally `sp_key`) we mint a web-player token via the
// community TOTP dance and ask `canvaz-cache` for the track's canvas.
// Without a cookie this source is skipped entirely.

const SPOTIFY_TOKEN_URL: &str = "https://open.spotify.com/api/token";
const SPOTIFY_SERVER_TIME_URL: &str = "https://open.spotify.com/api/server-time";
const SPOTIFY_NUANCE_URL: &str =
    "https://gist.githubusercontent.com/sonic-liberation/22ed9c6ba463899e933427f7de1f0eef/raw/nuances.json";
const SPOTIFY_CANVAZ_URL: &str = "https://spclient.wg.spotify.com/canvaz-cache/v0/canvases";
const SPOTIFY_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bitlen = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, wi) in w.iter_mut().take(16).enumerate() {
            *wi = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha1(key);
        block[..20].copy_from_slice(&hashed);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let inner_hash = sha1(&inner);
    let mut outer: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&inner_hash);
    sha1(&outer)
}

fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits_left: u32 = 0;
    for ch in input.chars() {
        if ch == '=' {
            continue;
        }
        let up = ch.to_ascii_uppercase();
        let value = alphabet.iter().position(|&a| a as char == up)? as u32;
        buffer = (buffer << 5) | value;
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xFF) as u8);
        }
    }
    Some(out)
}

fn spotify_totp(secret_b32: &str, server_time_secs: u64) -> Option<String> {
    let key = base32_decode(secret_b32)?;
    let timestep = server_time_secs / 30;
    let hash = hmac_sha1(&key, &timestep.to_be_bytes());
    let offset = (hash[19] & 0x0F) as usize;
    let code = ((hash[offset] as u32 & 0x7F) << 24)
        | ((hash[offset + 1] as u32) << 16)
        | ((hash[offset + 2] as u32) << 8)
        | (hash[offset + 3] as u32);
    Some(format!("{:06}", code % 1_000_000))
}

fn pb_write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v > 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
}

fn pb_write_len(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    pb_write_varint(out, ((field << 3) | 2) as u64);
    pb_write_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn canvaz_encode_request(uri: &str) -> Vec<u8> {
    let mut entity = Vec::new();
    pb_write_len(&mut entity, 1, uri.as_bytes());
    let mut out = Vec::new();
    pb_write_len(&mut out, 1, &entity);
    out
}

fn pb_read_varint(buf: &[u8], i: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    let mut shift = 0u32;
    loop {
        let b = *buf.get(*i)?;
        *i += 1;
        v |= ((b & 0x7F) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// Length-delimited fields of a protobuf message (other wire types are
/// skipped). Malformed input simply truncates the result.
fn pb_fields(buf: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < buf.len() {
        let Some(tag) = pb_read_varint(buf, &mut i) else {
            break;
        };
        let (field, wire) = ((tag >> 3) as u32, tag & 7);
        match wire {
            0 => {
                if pb_read_varint(buf, &mut i).is_none() {
                    break;
                }
            }
            1 => i = i.saturating_add(8),
            2 => {
                let Some(len) = pb_read_varint(buf, &mut i) else {
                    break;
                };
                let len = len as usize;
                // checked_add: a crafted varint near usize::MAX would
                // overflow `i + len` (debug panic / release wrap).
                let Some(end) = i.checked_add(len) else {
                    break;
                };
                if end > buf.len() {
                    break;
                }
                out.push((field, buf[i..end].to_vec()));
                i = end;
            }
            5 => i = i.saturating_add(4),
            _ => break,
        }
    }
    out
}

fn canvaz_decode_response(bytes: &[u8], uri: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    for (field, payload) in pb_fields(bytes) {
        if field != 1 {
            continue;
        }
        let mut url: Option<String> = None;
        let mut entity: Option<String> = None;
        for (sf, sp) in pb_fields(&payload) {
            match sf {
                2 => url = Some(String::from_utf8_lossy(&sp).into_owned()),
                5 => entity = Some(String::from_utf8_lossy(&sp).into_owned()),
                _ => {}
            }
        }
        if let Some(u) = url.filter(|s| !s.is_empty()) {
            if entity.as_deref() == Some(uri) {
                return Some(u);
            }
            if fallback.is_none() {
                fallback = Some(u);
            }
        }
    }
    fallback
}

static SPOTIFY_TOKEN_CACHE: OnceLock<Mutex<Option<(String, u64)>>> = OnceLock::new();

fn spotify_access_token(
    client: &reqwest::blocking::Client,
    sp_dc: &str,
    sp_key: &str,
) -> Option<String> {
    let cell = SPOTIFY_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if let Ok(guard) = cell.lock() {
        if let Some((tok, exp_ms)) = guard.as_ref() {
            if *exp_ms > now_ms + 60_000 {
                return Some(tok.clone());
            }
        }
    }
    // 1) TOTP secret (latest valid nuance version).
    let nuances: Value = client
        .get(SPOTIFY_NUANCE_URL)
        .header("User-Agent", SPOTIFY_UA)
        .send()
        .ok()?
        .json()
        .ok()?;
    let nuance = nuances
        .as_array()?
        .iter()
        .filter_map(|n| {
            let s = n.get("s")?.as_str()?;
            let v = n.get("v")?.as_u64()?;
            let valid = !s.is_empty()
                && s.chars().all(|c| {
                    c == '='
                        || c.to_ascii_uppercase().is_ascii_alphabetic()
                        || ('2'..='7').contains(&c)
                });
            valid.then(|| (v, s.to_string()))
        })
        .max_by_key(|(v, _)| *v)?;
    // 2) Server time + TOTP code.
    let server_time: Value = client
        .get(SPOTIFY_SERVER_TIME_URL)
        .header("User-Agent", SPOTIFY_UA)
        .send()
        .ok()?
        .json()
        .ok()?;
    let server_secs = server_time.get("serverTime")?.as_u64()?;
    let totp = spotify_totp(&nuance.1, server_secs)?;
    // 3) Mint the token with the session cookie.
    let cookie = if sp_key.is_empty() {
        format!("sp_dc={sp_dc}")
    } else {
        format!("sp_dc={sp_dc}; sp_key={sp_key}")
    };
    let url = format!(
        "{SPOTIFY_TOKEN_URL}?reason=transport&productType=web-player&totp={totp}&totpServer={totp}&totpVer={}",
        nuance.0
    );
    let v: Value = client
        .get(&url)
        .header("User-Agent", SPOTIFY_UA)
        .header("Cookie", cookie)
        .send()
        .ok()?
        .json()
        .ok()?;
    if v.get("isAnonymous").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let token = v.get("accessToken")?.as_str()?.to_string();
    if token.is_empty() {
        return None;
    }
    let exp_ms = v
        .get("accessTokenExpirationTimestampMs")
        .and_then(Value::as_u64)
        .unwrap_or(now_ms + 3_600_000);
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((token.clone(), exp_ms));
    }
    Some(token)
}

fn spotify_canvas(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
    sp_dc: &str,
    sp_key: &str,
) -> Option<String> {
    if sp_dc.is_empty() {
        return None;
    }
    let token = spotify_access_token(client, sp_dc, sp_key)?;
    let q = urlencode(&format!("{artist} {title}"));
    let search_url = format!("https://api.spotify.com/v1/search?q={q}&type=track&limit=10");
    let v = get_json(
        client,
        &search_url,
        &[("Authorization", format!("Bearer {token}"))],
    )?;
    let items = v.pointer("/tracks/items")?.as_array()?;
    let mut track_id: Option<String> = None;
    for item in items {
        let name = item.get("name").and_then(Value::as_str).unwrap_or("");
        let artists = item
            .get("artists")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        if matches_identity(title, artist, Some(name), Some(&artists)) {
            track_id = item.get("id").and_then(Value::as_str).map(str::to_string);
            break;
        }
    }
    let uri = format!("spotify:track:{}", track_id?);
    let resp = client
        .post(SPOTIFY_CANVAZ_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/x-protobuf")
        .header("Content-Type", "application/x-protobuf")
        .header("User-Agent", "ArchiveTune-Android")
        .body(canvaz_encode_request(&uri))
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().ok()?;
    canvaz_decode_response(&bytes, &uri)
}

// ── Frame extraction ──────────────────────────────────────────────────

fn is_gif_url(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".gif")
}

fn gif_frames(bytes: &[u8]) -> Frames {
    use image::AnimationDecoder;
    let decoder = match image::codecs::gif::GifDecoder::new(Cursor::new(bytes)) {
        Ok(d) => d,
        Err(_) => return Vec::new(),
    };
    decoder
        .into_frames()
        .take(MAX_FRAMES)
        .filter_map(|f| f.ok())
        .map(|frame| {
            Arc::new(
                image::DynamicImage::ImageRgba8(frame.buffer().clone())
                    .thumbnail(CANVAS_PX, CANVAS_PX),
            )
        })
        .collect()
}

fn ffmpeg_frames(url: &str) -> Frames {
    let dir = std::env::temp_dir().join(format!(
        "tuitone-canvas-{}-{}",
        std::process::id(),
        now_secs()
    ));
    if std::fs::create_dir_all(&dir).is_err() {
        return Vec::new();
    }
    let pattern = dir.join("f%03d.png");
    let ok = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-i",
            url,
            "-vf",
            &format!(
                "fps=6,scale={CANVAS_PX}:{CANVAS_PX}:force_original_aspect_ratio=decrease,pad={CANVAS_PX}:{CANVAS_PX}:(ow-iw)/2:(oh-ih)/2"
            ),
            "-frames:v",
            &MAX_FRAMES.to_string(),
        ])
        .arg(&pattern)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        let _ = std::fs::remove_dir_all(&dir);
        return Vec::new();
    }
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "png"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    paths.sort();
    let frames: Frames = paths
        .iter()
        .filter_map(|p| image::ImageReader::open(p).ok()?.decode().ok())
        .map(|img| Arc::new(img.thumbnail(CANVAS_PX, CANVAS_PX)))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    frames
}

static URL_CACHE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();
static FRAME_CACHE: OnceLock<Mutex<std::collections::HashMap<String, Frames>>> = OnceLock::new();

fn cache_key(title: &str, artist: &str) -> String {
    format!("{}|{}", title.to_lowercase(), artist.to_lowercase())
}

fn cached_url(key: &str) -> Option<String> {
    URL_CACHE
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .ok()?
        .get(key)
        .cloned()
}

fn store_url(key: &str, url: &str) {
    if let Ok(mut map) = URL_CACHE
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
    {
        if map.len() >= 32 {
            map.clear();
        }
        map.insert(key.to_string(), url.to_string());
    }
}

/// Frames for a previously extracted canvas URL (replays are instant;
/// the resolver + ffmpeg extraction only runs once per track).
pub fn cached_frames(key: &str) -> Option<Frames> {
    FRAME_CACHE
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .ok()?
        .get(key)
        .cloned()
}

pub fn store_frames(key: &str, frames: &Frames) {
    if let Ok(mut map) = FRAME_CACHE
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
    {
        if map.len() >= 4 {
            map.clear();
        }
        map.insert(key.to_string(), frames.clone());
    }
}

/// Extract up to [`MAX_FRAMES`] inbox frames from a canvas URL (GIF,
/// MP4/WebM file, or HLS playlist). Runs on the caller's background
/// thread; failures yield an empty vec.
pub fn extract_frames(client: &reqwest::blocking::Client, url: &str) -> Frames {
    if is_gif_url(url) {
        if let Ok(resp) = client.get(url).send() {
            if resp.status().is_success() {
                const MAX_BYTES: u64 = 25 * 1024 * 1024;
                let mut reader = resp;
                use std::io::Read;
                let mut bytes = Vec::new();
                if reader
                    .by_ref()
                    .take(MAX_BYTES)
                    .read_to_end(&mut bytes)
                    .is_ok()
                {
                    let frames = gif_frames(&bytes);
                    if frames.len() >= 2 {
                        return frames;
                    }
                }
            }
        }
    }
    ffmpeg_frames(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_matches_gray_grey_and_strips_qualifiers() {
        assert!(matches_identity(
            "the thin gray line",
            "$uicideboy$",
            Some("The Thin Grey Line"),
            Some("$uicideboy$"),
        ));
        assert!(matches_identity(
            "misery. (Official Music Video)",
            "pupsies & Someone (feat. X)",
            Some("Misery."),
            Some("pupsies"),
        ));
        assert!(!matches_identity(
            "misery.",
            "pupsies",
            Some("Misery. (sped up)"),
            Some("pupsies"),
        ));
        assert!(!matches_identity("a", "b", None, Some("b")));
        assert_eq!(
            primary_artist_identity("$uicideboy$ feat. Getter"),
            "uicideboy"
        );
    }

    #[test]
    fn editorial_square_url_prefers_motion_square() {
        let ev = serde_json::json!({
            "motionDetailTall": {"video": "https://example/tall.m3u8"},
            "motionDetailSquare": {"video": "https://example/square.m3u8"}
        });
        assert_eq!(
            editorial_square_url(&ev).as_deref(),
            Some("https://example/square.m3u8")
        );
        let ev2 =
            serde_json::json!({"motionSquareVideo1x1": {"hlsUrl": "https://example/sq.m3u8"}});
        assert_eq!(
            editorial_square_url(&ev2).as_deref(),
            Some("https://example/sq.m3u8")
        );
        assert!(editorial_square_url(&serde_json::json!({})).is_none());
    }

    #[test]
    fn tidal_video_url_validates_uuid() {
        assert_eq!(
            tidal_video_url("12345678-1234-1234-1234-123456789abc").as_deref(),
            Some("https://resources.tidal.com/videos/12345678/1234/1234/1234/123456789abc/1280x1280.mp4")
        );
        assert!(tidal_video_url("not-a-uuid").is_none());
        assert!(tidal_video_url("12345678-1234-1234-1234-123456789abg").is_none());
    }

    #[test]
    fn sha1_and_hmac_match_rfc_vectors() {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        // RFC 2202 case 1: key = 0x0b * 20, data = "Hi There".
        assert_eq!(
            hex(&hmac_sha1(&[0x0bu8; 20], b"Hi There")),
            "b617318655057264e28bc0b6fb378c8ef146be00"
        );
    }

    #[test]
    fn totp_matches_rfc6238_sha1_vector() {
        // RFC 6238: seed "12345678901234567890" (base32 below),
        // T = 59s → 8-digit 94287082, so 6-digit is 287082.
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(spotify_totp(secret, 59).as_deref(), Some("287082"));
        assert_eq!(base32_decode(secret).unwrap().len(), 20);
    }

    #[test]
    fn canvaz_roundtrip_prefers_matching_entity() {
        let uri = "spotify:track:abc123";
        // Build a response: two canvases; the matching one is second.
        let mk = |entity: &str, url: &str| {
            let mut inner = Vec::new();
            pb_write_len(&mut inner, 2, url.as_bytes());
            pb_write_len(&mut inner, 5, entity.as_bytes());
            let mut out = Vec::new();
            pb_write_len(&mut out, 1, &inner);
            out
        };
        let mut resp = mk("spotify:track:other", "https://cdn/other.mp4");
        resp.extend(mk(uri, "https://cdn/match.mp4"));
        assert_eq!(
            canvaz_decode_response(&resp, uri).as_deref(),
            Some("https://cdn/match.mp4")
        );
        // Request encoding: field 1 wrapping entity{field 1 = uri}.
        let req = canvaz_encode_request(uri);
        let fields = pb_fields(&req);
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].0, 1);
        let inner = pb_fields(&fields[0].1);
        assert_eq!(inner[0].0, 1);
        assert_eq!(String::from_utf8(inner[0].1.clone()).unwrap(), uri);
        // Garbage in, None out (never panic).
        assert!(canvaz_decode_response(&[0xFF, 0xFF, 0x03], uri).is_none());
    }

    #[test]
    #[ignore = "needs network: live-resolves a canvas for a known track"]
    fn live_resolve_thin_grey_line_canvas() {
        let client = blocking_client().expect("client");
        let url = resolve_video_url(&client, "The Thin Grey Line", "$uicideboy$", "", "")
            .expect("canvas url resolved");
        eprintln!("canvas url: {url}");
        let frames = extract_frames(&client, &url);
        eprintln!("frames: {}", frames.len());
        assert!(frames.len() >= 2, "expected animated frames");
    }

    #[test]
    #[ignore = "needs network: BetterLyrics static artwork fallback"]
    fn live_better_lyrics_static_for_thumb_less_track() {
        let client = blocking_client().expect("client");
        let url = better_lyrics_static(&client, "BITCHES ON MY SHIT", "Zak Conner")
            .expect("static artwork url");
        eprintln!("static: {url}");
        assert!(url.contains("mzstatic.com"), "unexpected url: {url}");
    }

    #[test]
    fn gif_url_detection_ignores_query() {
        assert!(is_gif_url("https://x/y.GIF?token=1"));
        assert!(!is_gif_url("https://x/y.m3u8"));
    }
}
