//! YouTube Music provider via InnerTube — modeled on ArchiveTune `core`.
//!
//! Strategy (mirrors `moe.rukamori.archivetune.innertube`):
//! - Try `ANDROID_MUSIC` first (7.27.52): usually returns direct audio URLs,
//!   no PO token / signatureTimestamp dance needed for most tracks.
//! - Fall back to `WEB_REMIX` (1.20260707.12.00, Firefox UA).
//! - `signatureCipher`/`cipher` formats are NOT deciphered in-process
//!   (ArchiveTune uses NewPipe + Rhino JS for that); instead we fall back to
//!   `yt-dlp -g`, which is our NewPipe equivalent for cipher + `n`-throttling.
//! - Observe `playabilityStatus.status/reason` like the Kotlin client does.

use crate::core::{
    AccountInfo, Album, Artist, MusicProvider, Playlist, SearchKind, SearchResults, StreamInfo,
    Suggestions, Track,
};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::time::Duration;

const SEARCH_URL: &str =
    "https://music.youtube.com/youtubei/v1/search?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
const PLAYER_URL: &str =
    "https://music.youtube.com/youtubei/v1/player?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
const BROWSE_URL: &str =
    "https://music.youtube.com/youtubei/v1/browse?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
const SUGGESTIONS_URL: &str =
    "https://music.youtube.com/youtubei/v1/music/get_search_suggestions?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
const ACCOUNT_MENU_URL: &str =
    "https://music.youtube.com/youtubei/v1/account/account_menu?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
const NEXT_URL: &str =
    "https://music.youtube.com/youtubei/v1/next?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
/// YouTube Music account history (Library → History in the web UI).
const HISTORY_BROWSE_ID: &str = "FEmusic_history";
/// Personalized home feed (anonymous requests return trending picks).
const HOME_BROWSE_ID: &str = "FEmusic_home";

// Search filters from ArchiveTune core `SearchFilter` (type-scoped searches).
const FILTER_SONG: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
const FILTER_ALBUM: &str = "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D";
const FILTER_ARTIST: &str = "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D";
const FILTER_COMMUNITY_PLAYLIST: &str = "EgeKAQQoAEABagoQAxAEEAoQCRAF";
const FILTER_FEATURED_PLAYLIST: &str = "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D";

// Client profiles synced with ArchiveTune core `youtube_clients.json`.
const WEB_REMIX_VERSION: &str = "1.20260707.12.00";
const WEB_REMIX_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
const ANDROID_MUSIC_VERSION: &str = "7.27.52";
const ANDROID_MUSIC_UA: &str = "com.google.android.apps.youtube.music/7.27.52 (Linux; U; Android 15; en_US; Pixel 9 Pro; Build/AP4A.250205.002; Cronet/132.0.6834.79) gzip";

#[derive(Debug, Clone, Copy)]
struct InnertubeClient {
    name: &'static str,
    /// X-YouTube-Client-Name (ArchiveTune youtube_clients.json)
    client_id: &'static str,
    version: &'static str,
    user_agent: &'static str,
    /// extra client fields for the context (Android family)
    android: bool,
    /// Supports cookie / SAPISIDHASH authentication (ArchiveTune
    /// `supportsCookieAuthentication`; only WEB_* clients do).
    cookie_auth: bool,
}

const ANDROID_MUSIC: InnertubeClient = InnertubeClient {
    name: "ANDROID_MUSIC",
    client_id: "21",
    version: ANDROID_MUSIC_VERSION,
    user_agent: ANDROID_MUSIC_UA,
    android: true,
    cookie_auth: false,
};
const WEB_REMIX: InnertubeClient = InnertubeClient {
    name: "WEB_REMIX",
    client_id: "67",
    version: WEB_REMIX_VERSION,
    user_agent: WEB_REMIX_UA,
    android: false,
    cookie_auth: true,
};

/// First non-empty value of a cookie by name (case-insensitive).
fn cookie_value<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
    for part in cookie.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case(name) {
            let v = v.trim();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// SAPISID-family cookie used by `SAPISIDHASH` (ArchiveTune `sapisid`).
fn cookie_sapisid(cookie: &str) -> Option<&str> {
    const NAMES: [&str; 3] = ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"];
    NAMES.iter().find_map(|n| cookie_value(cookie, n))
}

fn cookie_auth_ready(cookie: &str) -> bool {
    cookie_value(cookie, "LOGIN_INFO").is_some() && cookie_sapisid(cookie).is_some()
}

/// Validate a pasted cookie the way ArchiveTune does: it must carry both
/// `LOGIN_INFO` (the session) and a SAPISID-family value (the hash secret).
pub fn validate_login_cookie(cookie: &str) -> Result<()> {
    if cookie.trim().is_empty() {
        anyhow::bail!("cookie is empty");
    }
    if cookie_value(cookie, "LOGIN_INFO").is_none() {
        anyhow::bail!(
            "cookie is missing LOGIN_INFO — copy the whole `cookie:` request header from a signed-in music.youtube.com tab"
        );
    }
    if cookie_sapisid(cookie).is_none() {
        anyhow::bail!(
            "cookie is missing SAPISID (or __Secure-3PAPISID) — required for the SAPISIDHASH authorization"
        );
    }
    Ok(())
}

/// Brand-account id from the `DATASYNC_ID` cookie (`<page>||<session>`).
pub fn cookie_data_sync_id(cookie: &str) -> Option<&str> {
    cookie_value(cookie, "DATASYNC_ID")
}

/// Decode `%XX` escapes (cookies may URL-encode the `||` separator).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `X-Goog-PageId` / `onBehalfOfUser` part of `dataSyncId`; only delegated
/// (brand) accounts have `<page>||<session>` and therefore a page id.
fn page_id_from_data_sync_id(data_sync_id: &str) -> Option<String> {
    let v = percent_decode(data_sync_id.trim());
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    let (page, session) = v.split_once("||")?;
    let page = page.trim();
    let session = session.trim();
    if page.is_empty() || session.is_empty() {
        None
    } else {
        Some(page.to_string())
    }
}

/// `SHA1("<ts> <SAPISID> https://music.youtube.com")` (SAPISIDHASH).
fn sapisid_hash(sapisid: &str, ts: u64) -> String {
    let mut sha = Sha1::new();
    sha.update(format!("{ts} {sapisid} https://music.youtube.com"));
    hex::encode(sha.finalize())
}

fn client_context(client: InnertubeClient, hl: &str, gl: &str) -> Value {
    let mut c = json!({
        "clientName": client.name,
        "clientVersion": client.version,
        "hl": hl,
        "gl": gl,
    });
    if client.android {
        c["osName"] = json!("Android");
        c["osVersion"] = json!("15");
        c["deviceMake"] = json!("Google");
        c["deviceModel"] = json!("Pixel 9 Pro");
        c["androidSdkVersion"] = json!("35");
    }
    json!({
        "client": c,
        "user": {"lockedSafetyMode": false}
    })
}

pub struct YtMusic {
    http: reqwest::Client,
    hl: String,
    gl: String,
    cookie: String,
    auth_token: String,
    visitor_data: String,
    data_sync_id: String,
    account_index: u32,
    account_name: String,
    account_email: String,
    ytdlp: String,
}

impl YtMusic {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        hl: String,
        gl: &str,
        cookie: String,
        auth_token: String,
        visitor_data: String,
        data_sync_id: String,
        account_index: u32,
        account_name: String,
        account_email: String,
        ytdlp: String,
        timeout: u64,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout.clamp(5, 60)))
            .user_agent(WEB_REMIX_UA)
            .build()?;
        Ok(Self {
            http,
            hl,
            gl: gl.to_string(),
            cookie,
            auth_token,
            visitor_data,
            data_sync_id,
            account_index,
            account_name,
            account_email,
            ytdlp,
        })
    }

    /// Signed in via cookie (LOGIN_INFO + SAPISID) or a Bearer token.
    pub fn is_logged_in(&self) -> bool {
        !self.auth_token.trim().is_empty() || cookie_auth_ready(&self.cookie)
    }

    /// `X-Goog-PageId` for brand accounts (`dataSyncId` before `||`).
    fn page_id(&self) -> Option<String> {
        page_id_from_data_sync_id(&self.data_sync_id)
    }

    /// InnerTube context, including visitorData when known (personalization).
    fn context(&self, client: InnertubeClient) -> Value {
        let mut c = client_context(client, &self.hl, &self.gl);
        if !self.visitor_data.is_empty() {
            c["client"]["visitorData"] = json!(self.visitor_data);
        }
        // ArchiveTune sets user.onBehalfOfUser to the delegated (brand)
        // account page id for authenticated WEB clients.
        if client.cookie_auth && self.is_logged_in() {
            if let Some(page) = self.page_id() {
                c["user"]["onBehalfOfUser"] = json!(page);
            }
        }
        c
    }

    /// ArchiveTune `ytClient`: cookie + SAPISIDHASH / Bearer, auth user,
    /// delegated page id, visitor data.
    fn add_auth_headers(&self, h: &mut reqwest::header::HeaderMap) {
        if !self.cookie.is_empty() {
            if let Ok(v) = self.cookie.parse::<reqwest::header::HeaderValue>() {
                h.insert(reqwest::header::COOKIE, v);
            }
        }
        let token = self.auth_token.trim();
        if !token.is_empty() {
            if let Ok(v) = format!("Bearer {token}").parse::<reqwest::header::HeaderValue>() {
                h.insert(reqwest::header::AUTHORIZATION, v);
            }
        } else if let Some(sapisid) = cookie_sapisid(&self.cookie) {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let hash = sapisid_hash(sapisid, ts);
            if let Ok(v) =
                format!("SAPISIDHASH {ts}_{hash}").parse::<reqwest::header::HeaderValue>()
            {
                h.insert(reqwest::header::AUTHORIZATION, v);
            }
        }
        h.insert(
            "X-Goog-AuthUser",
            self.account_index.to_string().parse().unwrap(),
        );
        if let Some(page) = self.page_id() {
            if let Ok(v) = page.parse::<reqwest::header::HeaderValue>() {
                h.insert("X-Goog-PageId", v);
            }
        }
    }

    fn headers_for(&self, client: InnertubeClient) -> reqwest::header::HeaderMap {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("Content-Type", "application/json".parse().unwrap());
        h.insert("Origin", "https://music.youtube.com".parse().unwrap());
        h.insert("Referer", "https://music.youtube.com/".parse().unwrap());
        h.insert("X-Origin", "https://music.youtube.com".parse().unwrap());
        h.insert("X-Goog-Api-Format-Version", "1".parse().unwrap());
        h.insert("X-YouTube-Client-Name", client.client_id.parse().unwrap());
        h.insert("X-YouTube-Client-Version", client.version.parse().unwrap());
        h.insert("User-Agent", client.user_agent.parse().unwrap());
        if !self.visitor_data.is_empty() {
            if let Ok(v) = self.visitor_data.parse::<reqwest::header::HeaderValue>() {
                h.insert("X-Goog-Visitor-Id", v);
            }
        }
        if client.cookie_auth {
            self.add_auth_headers(&mut h);
        }
        h
    }

    /// Recursively find `contents` arrays and extract musicResponsiveListItem entries.
    fn parse_search(&self, v: &Value) -> SearchResults {
        let mut out = SearchResults::default();
        let mut video_tracks = Vec::new();
        let items = find_music_items(v);
        for it in items.into_iter().take(200) {
            if let Some(t) = parse_track(&it) {
                if is_video_item(&it) {
                    video_tracks.push(t);
                } else {
                    out.tracks.push(t);
                }
            } else if let Some(a) = parse_album(&it) {
                out.albums.push(a);
            } else if let Some(a) = parse_artist(&it) {
                out.artists.push(a);
            } else if let Some(p) = parse_playlist(&it) {
                out.playlists.push(p);
            }
        }
        out.tracks.extend(video_tracks);
        // A single-shelf (type-filtered) response has exactly one token; the
        // mixed response's first token is a best-effort fallback for all tabs.
        if let Some(token) = find_continuation(v) {
            for kind in [
                SearchKind::Tracks,
                SearchKind::Albums,
                SearchKind::Artists,
                SearchKind::Playlists,
            ] {
                out.continuations.set(kind, Some(token.clone()));
            }
        }
        out
    }

    /// Next page of the current search (`continuation` from the previous
    /// response), used by the infinite scroll on every search tab.
    async fn fetch_search_more(&self, continuation: &str) -> Result<SearchResults> {
        let body = json!({
            "context": self.context(WEB_REMIX),
            "continuation": continuation,
        });
        let r: Value = self
            .http
            .post(SEARCH_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach YouTube Music")?
            .json()
            .await
            .context("failed to parse YTM continuation")?;
        Ok(self.parse_search(&r))
    }

    /// One type-scoped (or unfiltered) search request.
    async fn search_filtered(&self, query: &str, params: Option<&str>) -> Result<SearchResults> {
        let mut body = json!({
            "context": self.context(WEB_REMIX),
            "query": query,
        });
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        let r: Value = self
            .http
            .post(SEARCH_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach YouTube Music")?
            .json()
            .await
            .context("failed to parse YTM response")?;
        Ok(self.parse_search(&r))
    }

    /// Fetch an album/playlist/artist page and extract its song list.
    /// Works generically: walk the whole browse response for
    /// `musicResponsiveListItemRenderer` entries with a watchEndpoint videoId.
    async fn browse_tracks(&self, browse_id: &str) -> Result<Vec<Track>> {
        let body = json!({
            "context": self.context(WEB_REMIX),
            "browseId": browse_id,
        });
        let r: Value = self
            .http
            .post(BROWSE_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("browse {browse_id} request failed"))?
            .json()
            .await
            .context("failed to parse browse response")?;
        let items = find_music_items(&r);
        let mut tracks = Vec::new();
        for it in items {
            if let Some(t) = parse_track(&it) {
                tracks.push(t);
            }
        }
        if tracks.is_empty() {
            anyhow::bail!("browse {browse_id}: no playable tracks found");
        }
        Ok(tracks)
    }

    /// Search-box autocomplete: InnerTube `music/get_search_suggestions`
    /// (ArchiveTune `YouTube.searchSuggestions`). Returns query completions
    /// plus recommended tracks; empty input returns nothing.
    pub async fn fetch_suggestions(&self, query: &str) -> Result<Suggestions> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Suggestions::default());
        }
        let body = json!({
            "context": self.context(WEB_REMIX),
            "input": q,
        });
        let r: Value = self
            .http
            .post(SUGGESTIONS_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach YouTube Music suggestions")?
            .json()
            .await
            .context("failed to parse suggestions response")?;
        Ok(parse_suggestions(&r))
    }

    /// Signed-in account summary from InnerTube `account/account_menu`.
    /// Also used by `tuitone login` to verify a pasted cookie/token.
    pub async fn fetch_account_info(&self) -> Result<AccountInfo> {
        if !self.is_logged_in() {
            anyhow::bail!("not signed in (set a cookie or auth_token)");
        }
        let body = json!({
            "context": self.context(WEB_REMIX),
        });
        let r: Value = self
            .http
            .post(ACCOUNT_MENU_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach the account menu")?
            .json()
            .await
            .context("failed to parse the account menu")?;
        parse_account_info(&r).context(
            "YouTube Music did not accept these credentials (no account header) — the cookie/token may be expired",
        )
    }

    /// Related / "Up Next" radio tracks for a seed track (`RDAMVM<videoId>`
    /// via InnerTube `/youtubei/v1/next`, ArchiveTune `YouTube.next`).
    pub async fn fetch_related(&self, track: &Track) -> Result<Vec<Track>> {
        let id = track.id.trim();
        let is_video_id = id.len() == 11
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let video_id = if is_video_id {
            id.to_string()
        } else {
            let query = track.module_query();
            if query.trim().is_empty() {
                return Ok(Vec::new());
            }
            let found = self.search_filtered(&query, Some(FILTER_SONG)).await?;
            let Some(best) = pick_best_track(&found.tracks, track) else {
                return Ok(Vec::new());
            };
            best.id.clone()
        };
        let body = json!({
            "context": self.context(WEB_REMIX),
            "videoId": video_id,
            "playlistId": format!("RDAMVM{video_id}"),
            "isAudioOnly": true,
            "enablePersistentPlaylistPanel": true,
            "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
        });
        let r: Value = self
            .http
            .post(NEXT_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach YouTube Music next/radio")?
            .json()
            .await
            .context("failed to parse next/radio response")?;
        let mut tracks = parse_next_panel(&r);
        tracks.retain(|t| t.id != video_id);
        Ok(tracks)
    }

    /// The account's YouTube Music history (`FEmusic_history`), newest first.
    pub async fn fetch_history(&self) -> Result<Vec<Track>> {
        if !self.is_logged_in() {
            anyhow::bail!("sign in first, e.g. `tuitone login`");
        }
        let body = json!({
            "context": self.context(WEB_REMIX),
            "browseId": HISTORY_BROWSE_ID,
        });
        let r: Value = self
            .http
            .post(BROWSE_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .context("failed to reach YouTube Music history")?
            .json()
            .await
            .context("failed to parse history response")?;
        Ok(parse_history(&r))
    }

    /// Register a listen with YouTube's telemetry endpoint so it appears in
    /// the account history (`playbackTracking.videostatsPlaybackUrl`,
    /// ArchiveTune `YouTube.registerPlayback`).
    async fn fetch_register_playback(&self, tracking_url: &str) -> Result<()> {
        if !self.is_logged_in() {
            anyhow::bail!("not signed in");
        }
        let url = build_register_playback_url(tracking_url, &make_cpn())?;
        let mut h = self.headers_for(WEB_REMIX);
        h.remove(reqwest::header::CONTENT_TYPE);
        h.insert("Accept", "*/*".parse().unwrap());
        h.insert("Cache-Control", "no-cache".parse().unwrap());
        let resp = self
            .http
            .get(url)
            .headers(h)
            .send()
            .await
            .context("history telemetry request failed")?;
        if !resp.status().is_success() {
            anyhow::bail!("history telemetry HTTP {}", resp.status());
        }
        let _ = resp.bytes().await;
        Ok(())
    }

    /// ArchiveTune-core-style resolution: ANDROID_MUSIC, then WEB_REMIX, then yt-dlp.
    async fn player_stream(&self, video_id: &str) -> Result<StreamInfo> {
        let mut last_err = String::new();
        // Signed in: WEB_REMIX first, because it returns playbackTracking
        // (history sync). Anonymous: ANDROID_MUSIC is the most reliable for
        // direct audio URLs.
        let clients: [InnertubeClient; 2] = if self.is_logged_in() {
            [WEB_REMIX, ANDROID_MUSIC]
        } else {
            [ANDROID_MUSIC, WEB_REMIX]
        };
        for client in clients {
            match self.player_stream_with(video_id, client).await {
                Ok(mut info) => {
                    if info.playback_tracking.is_none() && self.is_logged_in() {
                        info.playback_tracking = self.fetch_playback_tracking(video_id).await;
                    }
                    return Ok(info);
                }
                Err(e) => {
                    last_err = format!("{e:#}");
                    tracing::debug!("InnerTube {} failed for {video_id}: {e:#}", client.name);
                }
            }
        }
        // Cipher-only / throttled / PO-token-gated → yt-dlp (our NewPipe equivalent).
        let mut info = self.ytdlp_stream(video_id).await.with_context(|| {
            format!("all InnerTube clients failed ({last_err}); yt-dlp fallback also failed")
        })?;
        if info.playback_tracking.is_none() && self.is_logged_in() {
            info.playback_tracking = self.fetch_playback_tracking(video_id).await;
        }
        Ok(info)
    }

    /// Look the track up on YouTube Music and return its telemetry URL.
    /// Used when the stream came from a module/other provider but the listen
    /// should still be recorded in the signed-in YouTube Music history.
    pub async fn playback_tracking_for(&self, track: &Track) -> Result<Option<String>> {
        if !self.is_logged_in() {
            return Ok(None);
        }
        let query = track.module_query();
        if query.trim().is_empty() {
            return Ok(None);
        }
        let found = self.search_filtered(&query, Some(FILTER_SONG)).await?;
        let Some(best) = pick_best_track(&found.tracks, track) else {
            return Ok(None);
        };
        Ok(self.fetch_playback_tracking(&best.id).await)
    }

    /// Authenticated WEB_REMIX player request used only to grab the
    /// `playbackTracking.videostatsPlaybackUrl` for history sync. This is
    /// needed when the actual stream came from ANDROID_MUSIC or yt-dlp.
    async fn fetch_playback_tracking(&self, video_id: &str) -> Option<String> {
        if !self.is_logged_in() {
            return None;
        }
        let body = json!({
            "context": self.context(WEB_REMIX),
            "videoId": video_id,
            "racyCheckOk": true,
            "contentCheckOk": true,
            "playbackContext": {"contentPlaybackContext": {"html5Preference": "HTML5_PREF_WANTS"}},
        });
        let r: Value = self
            .http
            .post(PLAYER_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        playback_tracking_from(&r)
    }

    async fn player_stream_with(
        &self,
        video_id: &str,
        client: InnertubeClient,
    ) -> Result<StreamInfo> {
        let body = json!({
            "context": self.context(client),
            "videoId": video_id,
            "racyCheckOk": true,
            "contentCheckOk": true,
            "playbackContext": {"contentPlaybackContext": {"html5Preference": "HTML5_PREF_WANTS"}},
        });
        let r: Value = self
            .http
            .post(PLAYER_URL)
            .headers(self.headers_for(client))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("InnerTube {} request failed", client.name))?
            .json()
            .await
            .with_context(|| format!("InnerTube {} bad JSON", client.name))?;

        // playabilityStatus check (like PlayerResponse.playabilityStatus in core)
        let status = r["playabilityStatus"]["status"].as_str().unwrap_or("");
        if !status.eq_ignore_ascii_case("OK") {
            let reason = r["playabilityStatus"]["reason"]
                .as_str()
                .unwrap_or("unplayable");
            anyhow::bail!("{}: {status} ({reason})", client.name);
        }

        let sd = &r["streamingData"];
        if sd.is_null() {
            anyhow::bail!("{}: no streamingData", client.name);
        }
        let mut direct_best: Option<(u64, &Value)> = None;
        let mut ciphered = 0usize;
        for key in ["adaptiveFormats", "formats"] {
            if let Some(arr) = sd[key].as_array() {
                for f in arr {
                    let mime = f["mimeType"].as_str().unwrap_or("");
                    // Audio only: ArchiveTune checks `width == null`; mime check is equivalent here.
                    let is_audio = mime.contains("audio/");
                    if !is_audio {
                        continue;
                    }
                    if let Some(url) = f["url"].as_str() {
                        if url.is_empty() {
                            continue;
                        }
                        let br = f["bitrate"].as_u64().unwrap_or(0);
                        if direct_best.map(|(b, _)| br >= b).unwrap_or(true) {
                            direct_best = Some((br, f));
                        }
                    } else if f["signatureCipher"].as_str().is_some()
                        || f["cipher"].as_str().is_some()
                    {
                        ciphered += 1;
                    }
                }
            }
        }
        if let Some((_, b)) = direct_best {
            let url = b["url"].as_str().unwrap_or_default().to_string();
            let expires_secs = sd["expiresInSeconds"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| sd["expiresInSeconds"].as_i64())
                .unwrap_or(300);
            let expires_at_ms = chrono::Utc::now().timestamp_millis() + expires_secs.max(60) * 1000;
            let playback_tracking = playback_tracking_from(&r);
            return Ok(StreamInfo {
                url,
                mime_type: b["mimeType"].as_str().map(|s| s.to_string()),
                codecs: b["audioQuality"]
                    .as_str()
                    .or_else(|| b["quality"].as_str())
                    .map(|s| s.to_string()),
                bitrate: b["bitrate"].as_u64().map(|x| x as u32),
                sample_rate: b["audioSampleRate"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| b["audioSampleRate"].as_u64().map(|x| x as u32)),
                headers: Default::default(),
                expires_at_ms: Some(expires_at_ms),
                resolved_by: format!("ytmusic:{}", client.name),
                format_hint: None,
                playback_tracking,
            });
        }
        if ciphered > 0 {
            // Like NewPipeUtils.getStreamUrl: would decipher `s` + `n` here.
            // tuitone delegates that to yt-dlp instead of embedding player JS.
            anyhow::bail!(
                "{}: only ciphered formats ({ciphered}), needs decipher",
                client.name
            );
        }
        anyhow::bail!("{}: no audio formats", client.name)
    }

    /// Fallback: `yt-dlp -f bestaudio/best -g "https://music.youtube.com/watch?v=ID"`.
    /// This is our NewPipe equivalent: handles signatureCipher + `n` throttling.
    /// Hard timeout — yt-dlp must never freeze the TUI.
    async fn ytdlp_stream(&self, video_id: &str) -> Result<StreamInfo> {
        use std::process::Stdio;
        let url = format!("https://music.youtube.com/watch?v={video_id}");
        let child = tokio::process::Command::new(&self.ytdlp)
            .args([
                "-f",
                "bestaudio/best",
                "-g",
                "--no-playlist",
                "--no-update",
                &url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("failed to start yt-dlp")?;
        let out =
            tokio::time::timeout(std::time::Duration::from_secs(25), child.wait_with_output())
                .await
                .context("yt-dlp timed out after 25s")?
                .context("failed to read yt-dlp output")?;
        if !out.status.success() {
            anyhow::bail!(
                "yt-dlp could not resolve a stream URL: {}",
                String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(300)
                    .collect::<String>()
            );
        }
        let first = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if first.is_empty() {
            anyhow::bail!("yt-dlp returned an empty URL");
        }
        Ok(StreamInfo {
            url: first,
            mime_type: None,
            codecs: None,
            bitrate: None,
            sample_rate: None,
            headers: Default::default(),
            expires_at_ms: None,
            resolved_by: "ytmusic:yt-dlp".into(),
            format_hint: None,
            playback_tracking: None,
        })
    }
}

#[async_trait::async_trait]
impl MusicProvider for YtMusic {
    fn id(&self) -> &str {
        "ytmusic"
    }
    fn name(&self) -> &str {
        "YouTube Music"
    }
    async fn search(&self, query: &str, limit: usize) -> Result<SearchResults> {
        // Like ArchiveTune's SearchPage: run the unfiltered search plus one
        // type-scoped search per tab (songs/albums/artists/playlists) in
        // parallel, then merge. The mixed response alone only carries ~8-11
        // playable songs; the song filter returns a full shelf of tracks.
        let (mixed, songs, albums, artists, playlists) = tokio::join!(
            self.search_filtered(query, None),
            self.search_filtered(query, Some(FILTER_SONG)),
            self.search_filtered(query, Some(FILTER_ALBUM)),
            self.search_filtered(query, Some(FILTER_ARTIST)),
            self.search_filtered(query, Some(FILTER_COMMUNITY_PLAYLIST)),
        );
        let mut out = SearchResults::default();
        // Per-tab continuation tokens come from the matching filtered search,
        // so "scroll down" loads more of the right kind. The mixed response is
        // a fallback when a filtered search failed.
        let mut fallback_token = None;
        if let Ok(r) = songs.as_ref() {
            out.continuations.tracks = r.continuations.tracks.clone();
        }
        // Filtered results FIRST on every tab (Songs, Albums, Artists, Playlists),
        // then mixed leftovers — otherwise unfiltered Videos / Top Result items
        // bury the official studio songs.
        if let Ok(r) = songs {
            out.tracks.extend(r.tracks);
        }
        if let Ok(r) = albums {
            out.continuations.albums = r.continuations.albums.clone();
            out.albums.extend(r.albums);
        }
        if let Ok(r) = artists {
            out.continuations.artists = r.continuations.artists.clone();
            out.artists.extend(r.artists);
        }
        if let Ok(r) = playlists {
            out.continuations.playlists = r.continuations.playlists.clone();
            out.playlists.extend(r.playlists);
        }
        if let Ok(r) = mixed {
            if let Some(t) = r.continuations.tracks.clone() {
                fallback_token = Some(t);
            }
            out.tracks.extend(r.tracks);
            out.albums.extend(r.albums);
            out.artists.extend(r.artists);
            out.playlists.extend(r.playlists);
        }
        // Featured playlists as a second playlist source (best effort).
        if out.playlists.len() < 8 {
            if let Ok(r) = self
                .search_filtered(query, Some(FILTER_FEATURED_PLAYLIST))
                .await
            {
                out.playlists.extend(r.playlists);
                if let Some(t) = r.continuations.playlists {
                    out.continuations.playlists = Some(t);
                }
            }
        }
        // Fill any tab whose filtered search errored with the mixed token.
        for kind in [
            SearchKind::Tracks,
            SearchKind::Albums,
            SearchKind::Artists,
            SearchKind::Playlists,
        ] {
            if out.continuations.get(kind).is_none() {
                out.continuations.set(kind, fallback_token.clone());
            }
        }
        dedupe(&mut out);
        let track_limit = limit.max(50);
        out.tracks.truncate(track_limit);
        out.albums.truncate(20);
        out.artists.truncate(20);
        out.playlists.truncate(20);
        Ok(out)
    }
    async fn resolve_stream(&self, track: &Track) -> Result<StreamInfo> {
        self.player_stream(&track.id).await
    }
    async fn album_tracks(&self, album_id: &str) -> Result<Vec<Track>> {
        self.browse_tracks(album_id).await
    }
    async fn playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>> {
        // Playlist browseIds come as VL... — InnerTube wants the PL... form.
        let id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        // Try both raw and VL-prefixed forms; first non-empty wins.
        if let Ok(t) = self.browse_tracks(id).await {
            if !t.is_empty() {
                return Ok(t);
            }
        }
        self.browse_tracks(playlist_id).await
    }
    async fn artist_tracks(&self, artist_id: &str) -> Result<Vec<Track>> {
        self.browse_tracks(artist_id).await
    }
    async fn search_more(&self, _kind: SearchKind, continuation: &str) -> Result<SearchResults> {
        self.fetch_search_more(continuation).await
    }
    async fn suggestions(&self, query: &str) -> Result<Suggestions> {
        self.fetch_suggestions(query).await
    }
    async fn account_history(&self) -> Result<Vec<Track>> {
        self.fetch_history().await
    }
    async fn home_suggestions(&self) -> Result<Vec<Track>> {
        let mut tracks = self.browse_tracks(HOME_BROWSE_ID).await?;
        tracks.truncate(24);
        Ok(tracks)
    }
    fn account(&self) -> Option<AccountInfo> {
        if !self.is_logged_in() {
            return None;
        }
        Some(AccountInfo {
            name: self.account_name.clone(),
            email: self.account_email.clone(),
            channel_handle: String::new(),
            visitor_data: self.visitor_data.clone(),
        })
    }
    async fn playback_tracking_for(&self, track: &Track) -> Result<Option<String>> {
        YtMusic::playback_tracking_for(self, track).await
    }
    async fn register_playback(&self, _track: &Track, tracking_url: &str) -> Result<()> {
        self.fetch_register_playback(tracking_url).await
    }
    async fn related_tracks(&self, track: &Track) -> Result<Vec<Track>> {
        self.fetch_related(track).await
    }
}

/// Parse `music/get_search_suggestions`: the first section holds query
/// completions (`searchSuggestionRenderer`), the second recommended music
/// items (`musicResponsiveListItemRenderer`) — ArchiveTune
/// `YouTube.searchSuggestions`.
fn parse_suggestions(v: &Value) -> Suggestions {
    let mut out = Suggestions::default();
    if let Some(contents) = v["contents"].as_array() {
        for section in contents {
            let Some(items) = section["searchSuggestionsSectionRenderer"]["contents"].as_array()
            else {
                continue;
            };
            for item in items {
                if let Some(runs) =
                    item["searchSuggestionRenderer"]["suggestion"]["runs"].as_array()
                {
                    let q: String = runs.iter().filter_map(|r| r["text"].as_str()).collect();
                    let q = q.trim().to_string();
                    if !q.is_empty() && !out.queries.iter().any(|x| x.eq_ignore_ascii_case(&q)) {
                        out.queries.push(q);
                    }
                }
                let renderer = item.get("musicResponsiveListItemRenderer").unwrap_or(item);
                if let Some(t) = parse_track(renderer) {
                    if !out.items.iter().any(|x| x.id == t.id) {
                        out.items.push(t);
                    }
                }
            }
        }
    }
    out.queries.truncate(8);
    out.items.truncate(6);
    out
}

/// Extract unique tracks from `playlistPanelVideoRenderer` items in a
/// `/youtubei/v1/next` radio/up-next response.
fn parse_next_panel(v: &Value) -> Vec<Track> {
    let mut raw = Vec::new();
    collect_panel_videos(v, &mut raw);
    let mut tracks = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in raw {
        let Some(vid) = item["videoId"]
            .as_str()
            .or_else(|| item["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        if !seen.insert(vid.clone()) {
            continue;
        }
        let title = runs_text(&item["title"]).trim().to_string();
        if title.is_empty() {
            continue;
        }
        let mut artists = Vec::new();
        let mut album = None;
        let mut album_id = None;
        let byline_runs = item["longBylineText"]["runs"]
            .as_array()
            .or_else(|| item["shortBylineText"]["runs"].as_array());
        if let Some(runs) = byline_runs {
            for r in runs {
                let text = r["text"].as_str().unwrap_or("").trim();
                if text.is_empty() || text == "•" || text == "," || text == "&" {
                    continue;
                }
                if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if let Some(bid) = r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str() {
                    if bid.starts_with("UC") {
                        if !artists.iter().any(|a| a == text) {
                            artists.push(text.to_string());
                        }
                        continue;
                    }
                    if bid.starts_with("MPRE") {
                        album = Some(text.to_string());
                        album_id = Some(bid.to_string());
                        continue;
                    }
                }
            }
            if artists.is_empty() {
                if let Some(first) = runs
                    .first()
                    .and_then(|r| r["text"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "•")
                {
                    artists.push(first.to_string());
                }
            }
        }
        let duration_secs = parse_mmss(runs_text(&item["lengthText"]).trim());
        let thumbnail_url = item["thumbnail"]["thumbnails"]
            .as_array()
            .and_then(|ts| ts.last())
            .and_then(|t| t["url"].as_str())
            .map(str::to_string);
        tracks.push(Track {
            id: vid,
            title,
            artists,
            album,
            album_id,
            duration_secs,
            explicit: None,
            isrc: None,
            thumbnail_url,
            provider: "ytmusic".into(),
            stream_url: None,
        });
    }
    tracks
}

fn collect_panel_videos(v: &Value, acc: &mut Vec<Value>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Object(pvr)) = m.get("playlistPanelVideoRenderer") {
                acc.push(Value::Object(pvr.clone()));
            }
            for child in m.values() {
                collect_panel_videos(child, acc);
            }
        }
        Value::Array(a) => {
            for child in a {
                collect_panel_videos(child, acc);
            }
        }
        _ => {}
    }
}

/// Extract unique playable tracks from an `FEmusic_history` browse response.
fn parse_history(v: &Value) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    for it in find_music_items(v) {
        if let Some(t) = parse_track(&it) {
            if !tracks.iter().any(|x| x.id == t.id) {
                tracks.push(t);
            }
        }
    }
    tracks
}

/// Parse `account/account_menu` (`activeAccountHeaderRenderer`).
fn parse_account_info(v: &Value) -> Option<AccountInfo> {
    let header = find_key(v, "activeAccountHeaderRenderer")?;
    Some(AccountInfo {
        name: runs_text(&header["accountName"]),
        email: runs_text(&header["email"]),
        channel_handle: runs_text(&header["channelHandle"]),
        visitor_data: v["responseContext"]["visitorData"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    })
}

/// Loose normalized form for title/artist matching.
fn norm_loose(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Pick the YouTube Music search result that best matches a track played
/// through another provider. Rejects weak matches so we never report the
/// wrong listen to the account history.
fn pick_best_track<'a>(candidates: &'a [Track], want: &Track) -> Option<&'a Track> {
    let want_title = norm_loose(&want.title);
    if want_title.is_empty() {
        return None;
    }
    let want_artist = want
        .artists
        .first()
        .map(|a| norm_loose(a))
        .unwrap_or_default();
    let mut best: Option<(&Track, i32)> = None;
    for c in candidates {
        let title = norm_loose(&c.title);
        if title.is_empty() {
            continue;
        }
        let mut score = 0i32;
        if title == want_title {
            score += 100;
        } else if title.contains(&want_title) || want_title.contains(&title) {
            score += 55;
        }
        if !want_artist.is_empty() {
            let artist = c.artists.first().map(|a| norm_loose(a)).unwrap_or_default();
            if artist == want_artist {
                score += 60;
            } else if !artist.is_empty()
                && (artist.contains(&want_artist) || want_artist.contains(&artist))
            {
                score += 30;
            }
        }
        if let (Some(w), Some(got)) = (want.duration_secs, c.duration_secs) {
            let diff = w.abs_diff(got);
            if diff <= 3 {
                score += 25;
            } else if diff <= 10 {
                score += 10;
            }
        }
        if score >= 55 && best.map(|(_, b)| score > b).unwrap_or(true) {
            best = Some((c, score));
        }
    }
    best.map(|(t, _)| t)
}

/// Rewrite `s.youtube.com` -> `music.youtube.com` (ArchiveTune
/// `YouTube.registerPlayback`) and set `ver`, `c`, `cpn` without duplicates.
fn build_register_playback_url(tracking_url: &str, cpn: &str) -> Result<reqwest::Url> {
    let rewritten = tracking_url
        .replacen("https://s.youtube.com", "https://music.youtube.com", 1)
        .replacen("http://s.youtube.com", "https://music.youtube.com", 1);
    let mut url = reqwest::Url::parse(&rewritten).context("invalid playbackTracking URL")?;
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "ver" && k != "c" && k != "cpn")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut qp = url.query_pairs_mut();
        qp.clear();
        for (k, v) in kept {
            qp.append_pair(&k, &v);
        }
        qp.append_pair("ver", "2");
        qp.append_pair("c", WEB_REMIX.name);
        qp.append_pair("cpn", cpn);
    }
    Ok(url)
}

/// `playbackTracking.videostatsPlaybackUrl` (baseUrl or url) from a player
/// response — the endpoint YouTube Music uses to record a listen.
fn playback_tracking_from(v: &Value) -> Option<String> {
    v["playbackTracking"]["videostatsPlaybackUrl"]["baseUrl"]
        .as_str()
        .or_else(|| v["playbackTracking"]["videostatsPlaybackUrl"]["url"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// First pagination token in a response (`continuationCommand.token`, plus
/// the legacy `nextContinuationData.continuation` shape).
fn find_continuation(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(t) = map
                .get("continuationCommand")
                .and_then(|cc| cc.get("token"))
                .and_then(Value::as_str)
            {
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
            if let Some(t) = map
                .get("nextContinuationData")
                .and_then(|nc| nc.get("continuation"))
                .and_then(Value::as_str)
            {
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
            map.values().find_map(find_continuation)
        }
        Value::Array(arr) => arr.iter().find_map(find_continuation),
        _ => None,
    }
}

/// Depth-first search for the first non-null value under `key`.
fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                if !found.is_null() {
                    return Some(found);
                }
            }
            map.values().find_map(|x| find_key(x, key))
        }
        Value::Array(arr) => arr.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// Text of `{"runs":[{"text":"…"}]}` or a plain string.
fn runs_text(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    v["runs"]
        .as_array()
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r["text"].as_str())
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Client playback nonce (16 chars, ArchiveTune `registerPlayback` alphabet).
fn make_cpn() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut seed = now ^ ((std::process::id() as u64) << 32);
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.push(ALPHABET[(seed % ALPHABET.len() as u64) as usize] as char);
    }
    out
}

/// Remove duplicate entries (same provider id), keeping first occurrence.
fn dedupe(res: &mut SearchResults) {
    let mut seen = std::collections::HashSet::new();
    res.tracks.retain(|t| seen.insert(t.id.clone()));
    seen.clear();
    res.albums.retain(|a| seen.insert(a.id.clone()));
    seen.clear();
    res.artists.retain(|a| seen.insert(a.id.clone()));
    seen.clear();
    res.playlists.retain(|p| seen.insert(p.id.clone()));
}

// ---------- shelf parsing ----------

fn find_music_items(v: &Value) -> Vec<Value> {
    let mut acc = Vec::new();
    walk(v, &mut acc);
    acc
}

fn walk(v: &Value, acc: &mut Vec<Value>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Object(mrl)) = m.get("musicResponsiveListItemRenderer") {
                acc.push(Value::Object(mrl.clone()));
            }
            for child in m.values() {
                walk(child, acc);
            }
        }
        Value::Array(a) => {
            for child in a {
                walk(child, acc);
            }
        }
        _ => {}
    }
}

fn flex_text(item: &Value, col: usize) -> Vec<(String, Option<String>)> {
    // Returns (text, browseId?) from flexColumns[col]
    let mut out = Vec::new();
    let runs =
        &item["flexColumns"][col]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"];
    if let Some(arr) = runs.as_array() {
        for r in arr {
            let t = r["text"].as_str().unwrap_or("").to_string();
            let bid = r["navigationEndpoint"]["browseEndpoint"]["browseId"]
                .as_str()
                .map(|s| s.to_string());
            out.push((t, bid));
        }
    }
    out
}

fn thumb(item: &Value) -> Option<String> {
    let ts = item["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"].as_array()?;
    ts.last()
        .and_then(|t| t["url"].as_str())
        .map(|s| s.to_string())
}

fn video_id(item: &Value) -> Option<String> {
    item["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
        ["playNavigationEndpoint"]["watchEndpoint"]["videoId"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| {
            item["playlistItemData"]["videoId"]
                .as_str()
                .map(|s| s.to_string())
        })
        .or_else(|| {
            item["navigationEndpoint"]["watchEndpoint"]["videoId"]
                .as_str()
                .map(|s| s.to_string())
        })
        .or_else(|| {
            // Album/playlist rows carry the watchEndpoint in the title run.
            item["flexColumns"][0]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"]
                .as_array()
                .and_then(|runs| {
                    runs.iter().find_map(|r| {
                        r["navigationEndpoint"]["watchEndpoint"]["videoId"]
                            .as_str()
                            .map(|s| s.to_string())
                    })
                })
        })
}

fn browse_id(item: &Value) -> Option<String> {
    item["navigationEndpoint"]["browseEndpoint"]["browseId"]
        .as_str()
        .map(|s| s.to_string())
}

fn is_video_item(item: &Value) -> bool {
    flex_text(item, 1)
        .first()
        .map(|(t, _)| t.trim().eq_ignore_ascii_case("video"))
        .unwrap_or(false)
}

fn parse_track(item: &Value) -> Option<Track> {
    let vid = video_id(item)?;
    let title_runs = flex_text(item, 0);
    let title = title_runs
        .first()
        .map(|(t, _)| t.clone())
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    // Column 1 runs come in three layouts:
    // - Mixed search: [type, sep, artist?, sep, album?, sep, duration/views...]
    // - Type-filtered search (songs): [artist, sep, album, sep, duration] (no type prefix)
    // - Album/playlist pages: [] or [plays] — per-track artist lives on the page,
    //   accept the row with empty artists (shows as "Unknown artist").
    let sub = flex_text(item, 1);
    let first = sub
        .first()
        .map(|(t, _)| t.to_lowercase())
        .unwrap_or_default();
    let has_type_prefix = ["song", "video", "single"].contains(&first.as_str());
    if sub.is_empty() {
        return Some(Track {
            id: vid,
            title,
            artists: Vec::new(),
            album: None,
            album_id: None,
            duration_secs: None,
            explicit: None,
            isrc: None,
            thumbnail_url: thumb(item),
            provider: "ytmusic".into(),
            stream_url: None,
        });
    }
    if !has_type_prefix {
        // Filtered layout: first run must be artist-like, not a section label.
        // Reject album/artist/playlist/podcast/profile/episode rows.
        if [
            "album", "artist", "playlist", "episode", "podcast", "profile", "single",
        ]
        .contains(&first.as_str())
        {
            return None;
        }
        if first.is_empty() {
            // e.g. album rows with an empty second column — accept, artist unknown.
            return Some(Track {
                id: vid,
                title,
                artists: Vec::new(),
                album: None,
                album_id: None,
                duration_secs: None,
                explicit: None,
                isrc: None,
                thumbnail_url: thumb(item),
                provider: "ytmusic".into(),
                stream_url: None,
            });
        }
    }
    let mut artists: Vec<String> = Vec::new();
    let mut album: Option<String> = None;
    let mut album_id: Option<String> = None;
    let mut duration_secs: Option<u32> = None;
    let data_runs: Vec<&(String, Option<String>)> = if has_type_prefix {
        sub.iter().skip(1).collect()
    } else {
        sub.iter().collect()
    };
    for (t, bid) in data_runs {
        let tt = t.trim();
        if tt.is_empty() || tt == "•" || tt == "," || tt == ", " {
            continue;
        }
        if parse_mmss(tt).is_some() {
            duration_secs = parse_mmss(tt);
            continue;
        }
        let low = tt.to_lowercase();
        if low.contains("plays")
            || low.contains("views")
            || low.contains("subscriber")
            || low.contains("monthly")
            || low.contains("audience")
        {
            continue;
        }
        // Year (album) — 4 digits
        if tt.len() == 4 && tt.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        // A run with a UC browseId is almost certainly an artist/channel
        if let Some(b) = bid {
            if b.starts_with("UC") {
                for a in tt.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    if !artists.iter().any(|x| x == a) {
                        artists.push(a.to_string());
                    }
                }
                continue;
            }
            if b.starts_with("MPRE") {
                album = Some(tt.to_string());
                album_id = Some(b.clone());
                continue;
            }
        }
        // Plain-text artist (no browse endpoint in some shelves)
        if artists.is_empty() && album.is_none() {
            let mut is_counter = false;
            for kw in [
                "plays",
                "views",
                "subscriber",
                "monthly",
                "episode",
                "podcast",
                "profile",
            ] {
                if low.contains(kw) {
                    is_counter = true;
                    break;
                }
            }
            if !is_counter && parse_mmss(tt).is_none() {
                for a in tt.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    artists.push(a.to_string());
                }
            }
        } else if album.is_none() && parse_mmss(tt).is_none() {
            album = Some(tt.to_string());
        }
    }
    // History rows put the album in flexColumns[2]/[3] (ArchiveTune
    // `albumColumnIndex = 3`) and the duration in fixedColumns.
    if album.is_none() {
        'album: for col in 2..4 {
            for (text, bid) in flex_text(item, col) {
                if let Some(b) = bid {
                    if b.starts_with("MPRE") {
                        album = Some(text);
                        album_id = Some(b);
                        break 'album;
                    }
                }
            }
        }
    }
    if duration_secs.is_none() {
        duration_secs = fixed_duration(item);
    }
    // Fallback: artist from the accessibility play label "Play {title} - {artist}"
    if artists.is_empty() {
        if let Some(label) = play_label(item) {
            if let Some(art) = artist_from_label(&label, &title) {
                artists.push(art);
            }
        }
    }
    Some(Track {
        id: vid,
        title,
        artists,
        album,
        album_id,
        duration_secs,
        explicit: None,
        isrc: None,
        thumbnail_url: thumb(item),
        provider: "ytmusic".into(),
        stream_url: None,
    })
}

/// Duration from the right-hand fixed column (history/album rows).
fn fixed_duration(item: &Value) -> Option<u32> {
    item["fixedColumns"].as_array()?.iter().find_map(|col| {
        col["musicResponsiveListItemFixedColumnRenderer"]["text"]["runs"][0]["text"]
            .as_str()
            .and_then(parse_mmss)
    })
}

/// "Play Atlas, Rise! - Metallica" -> Some("Metallica")
fn artist_from_label(label: &str, _title: &str) -> Option<String> {
    let l = label.strip_prefix("Play ")?;
    let idx = l.rfind(" - ")?;
    let artist = l[idx + 3..].trim();
    if artist.is_empty() {
        None
    } else {
        Some(artist.to_string())
    }
}

fn play_label(item: &Value) -> Option<String> {
    item["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
        ["accessibilityPlayData"]["accessibilityData"]["label"]
        .as_str()
        .map(|s| s.to_string())
}

fn parse_mmss(s: &str) -> Option<u32> {
    let s = s.trim();
    let mut it = s.split(':');
    let a: u32 = it.next()?.trim().parse().ok()?;
    let b: u32 = it.next()?.trim().parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    if b >= 60 {
        return None;
    }
    Some(a * 60 + b)
}

fn parse_album(item: &Value) -> Option<Album> {
    let bid = browse_id(item)?;
    if !bid.starts_with("MPRE") {
        return None;
    }
    let title = flex_text(item, 0).first().map(|(t, _)| t.clone())?;
    Some(Album {
        id: bid,
        title,
        artists: vec![],
        year: None,
        thumbnail_url: thumb(item),
        provider: "ytmusic".into(),
    })
}

fn parse_artist(item: &Value) -> Option<Artist> {
    let bid = browse_id(item)?;
    if !bid.starts_with("UC") {
        return None;
    }
    let name = flex_text(item, 0).first().map(|(t, _)| t.clone())?;
    if video_id(item).is_some() {
        let joined: String = flex_text(item, 1).iter().map(|(t, _)| t.as_str()).collect();
        if joined.to_lowercase().contains("song") || joined.to_lowercase().contains("video") {
            return None;
        }
    }
    Some(Artist {
        id: bid,
        name,
        thumbnail_url: thumb(item),
        provider: "ytmusic".into(),
    })
}

fn parse_playlist(item: &Value) -> Option<Playlist> {
    let bid = browse_id(item)?;
    if !(bid.starts_with("VL") || bid.starts_with("PL")) {
        return None;
    }
    let title = flex_text(item, 0).first().map(|(t, _)| t.clone())?;
    Some(Playlist {
        id: bid,
        title,
        author: None,
        track_count: None,
        thumbnail_url: thumb(item),
        provider: "ytmusic".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track_item(id: &str, title: &str, artist: &str) -> Value {
        json!({
            "overlay": {
                "musicItemThumbnailOverlayRenderer": {
                    "content": {
                        "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": {
                                "watchEndpoint": { "videoId": id }
                            }
                        }
                    }
                }
            },
            "flexColumns": [
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": title }] }
                    }
                },
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": {
                            "runs": [
                                { "text": "Song" },
                                { "text": " • " },
                                { "text": artist },
                                { "text": " • " },
                                { "text": "3:45" }
                            ]
                        }
                    }
                }
            ]
        })
    }

    #[test]
    fn cookie_parsing_and_auth_readiness() {
        let cookie = "PREF=hl=en; LOGIN_INFO=abc=def==; SAPISID=secret123; \
                      DATASYNC_ID=page-1||session-2; __Secure-3PSID=x";
        assert_eq!(cookie_value(cookie, "login_info"), Some("abc=def=="));
        assert_eq!(cookie_sapisid(cookie), Some("secret123"));
        assert!(cookie_auth_ready(cookie));
        assert_eq!(cookie_sapisid(cookie), Some("secret123"));
        assert_eq!(cookie_data_sync_id(cookie), Some("page-1||session-2"));

        assert!(!cookie_auth_ready("SAPISID=secret123"));
        assert!(!cookie_auth_ready("LOGIN_INFO=abc; PREF=en"));
        assert!(cookie_auth_ready("LOGIN_INFO=abc; __Secure-3PAPISID=other"));
        assert!(validate_login_cookie(cookie).is_ok());
        assert!(validate_login_cookie("LOGIN_INFO=abc").is_err());
        assert!(validate_login_cookie("SAPISID=abc").is_err());
    }

    #[test]
    fn sapisidhash_matches_known_value() {
        // echo -n '1700000000 SAPISIDVALUE https://music.youtube.com' | sha1sum
        assert_eq!(
            sapisid_hash("SAPISIDVALUE", 1_700_000_000),
            "7ef7126262ab644136fc1ceef792ef2dac969ed5"
        );
    }

    #[test]
    fn page_id_only_for_delegated_accounts() {
        assert_eq!(
            page_id_from_data_sync_id("page||session"),
            Some("page".to_string())
        );
        assert_eq!(
            page_id_from_data_sync_id("page%7C%7Csession"),
            Some("page".to_string())
        );
        assert_eq!(page_id_from_data_sync_id("page||"), None);
        assert_eq!(page_id_from_data_sync_id("plain-session"), None);
        assert_eq!(page_id_from_data_sync_id("  "), None);
    }

    #[test]
    fn best_track_match_prefers_title_artist_duration() {
        let want = Track {
            id: "tidal:123".into(),
            title: "Nothing Else Matters".into(),
            artists: vec!["Metallica".into()],
            duration_secs: Some(388),
            ..Default::default()
        };
        let candidates = vec![
            Track {
                id: "wrong1".into(),
                title: "Nothing Else Matters (Karaoke)".into(),
                artists: vec!["Some Band".into()],
                duration_secs: Some(390),
                ..Default::default()
            },
            Track {
                id: "good".into(),
                title: "Nothing Else Matters".into(),
                artists: vec!["Metallica".into()],
                duration_secs: Some(387),
                ..Default::default()
            },
        ];
        assert_eq!(
            pick_best_track(&candidates, &want).map(|t| t.id.as_str()),
            Some("good")
        );

        // Too different: no match instead of reporting a wrong listen.
        let unrelated = vec![Track {
            id: "nope".into(),
            title: "Completely Different Song".into(),
            artists: vec!["Other".into()],
            ..Default::default()
        }];
        assert!(pick_best_track(&unrelated, &want).is_none());
    }

    #[test]
    fn playback_tracking_url_is_read_from_player_response() {
        let base = json!({
            "playbackTracking": {
                "videostatsPlaybackUrl": { "baseUrl": "https://s.youtube.com/api/stats/playback?ns=yt&ver=2" }
            }
        });
        assert_eq!(
            playback_tracking_from(&base).as_deref(),
            Some("https://s.youtube.com/api/stats/playback?ns=yt&ver=2")
        );
        let url = json!({
            "playbackTracking": { "videostatsPlaybackUrl": { "url": "https://example/track" } }
        });
        assert_eq!(
            playback_tracking_from(&url).as_deref(),
            Some("https://example/track")
        );
        assert_eq!(playback_tracking_from(&json!({})), None);
    }

    #[test]
    fn register_playback_url_rewrites_host_and_dedupes_params() {
        let raw = "https://s.youtube.com/api/stats/playback?ns=yt&el=detailpage&ver=2&docid=abc";
        let built = build_register_playback_url(raw, "AbCdEfGhIjKlMnOp").unwrap();
        assert_eq!(built.host_str(), Some("music.youtube.com"));
        assert_eq!(built.scheme(), "https");
        let pairs: Vec<(String, String)> = built
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(pairs.iter().filter(|(k, _)| k == "ver").count(), 1);
        assert!(pairs.contains(&("c".into(), "WEB_REMIX".into())));
        assert!(pairs.contains(&("cpn".into(), "AbCdEfGhIjKlMnOp".into())));
        assert!(pairs.contains(&("docid".into(), "abc".into())));
    }

    #[test]
    fn mixed_search_puts_songs_before_videos() {
        let yt = YtMusic::new(
            "en".into(),
            "US",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            0,
            String::new(),
            String::new(),
            String::new(),
            10,
        )
        .unwrap();
        let resp = json!({
            "contents": [
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "vid12345678" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Titanium (Official Video)" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Video" }, { "text": " • " }, { "text": "Random Channel" }, { "text": " • " }, { "text": "4:05" }
                            ] } } }
                        ]
                    }
                },
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "sng12345678" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Titanium (feat. Sia)" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                                { "text": "Song" }, { "text": " • " }, { "text": "David Guetta" }, { "text": " • " }, { "text": "4:05" }
                            ] } } }
                        ]
                    }
                }
            ]
        });
        let res = yt.parse_search(&resp);
        assert_eq!(res.tracks.len(), 2);
        assert_eq!(res.tracks[0].id, "sng12345678");
        assert_eq!(res.tracks[1].id, "vid12345678");
    }

    #[test]
    fn next_panel_parses_related_tracks() {
        let resp = json!({
            "contents": {
                "singleColumnMusicWatchNextResultsRenderer": {
                    "tabbedRenderer": {
                        "watchNextTabbedResultsRenderer": {
                            "tabs": [{
                                "tabRenderer": {
                                    "content": {
                                        "musicQueueRenderer": {
                                            "content": {
                                                "playlistPanelRenderer": {
                                                    "contents": [
                                                        {
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "seed1234567",
                                                                "title": { "runs": [{ "text": "Titanium (feat. Sia)" }] },
                                                                "longBylineText": { "runs": [
                                                                    { "text": "David Guetta", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC123" } } },
                                                                    { "text": " • " },
                                                                    { "text": "Nothing but the Beat", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPRE123" } } }
                                                                ] },
                                                                "lengthText": { "runs": [{ "text": "4:05" }] }
                                                            }
                                                        },
                                                        {
                                                            "playlistPanelVideoRenderer": {
                                                                "videoId": "rel12345678",
                                                                "title": { "runs": [{ "text": "Without You (feat. Usher)" }] },
                                                                "longBylineText": { "runs": [
                                                                    { "text": "David Guetta", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC123" } } },
                                                                    { "text": " • " },
                                                                    { "text": "Nothing but the Beat", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPRE123" } } },
                                                                    { "text": " • " },
                                                                    { "text": "2011" }
                                                                ] },
                                                                "lengthText": { "runs": [{ "text": "3:28" }] }
                                                            }
                                                        }
                                                    ]
                                                }
                                            }
                                        }
                                    }
                                }
                            }]
                        }
                    }
                }
            }
        });
        let tracks = parse_next_panel(&resp);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1].id, "rel12345678");
        assert_eq!(tracks[1].title, "Without You (feat. Usher)");
        assert_eq!(tracks[1].artists, vec!["David Guetta"]);
        assert_eq!(tracks[1].album.as_deref(), Some("Nothing but the Beat"));
        assert_eq!(tracks[1].duration_secs, Some(208));
    }

    #[test]
    fn continuation_tokens_are_extracted() {
        let modern = json!({
            "contents": [{ "musicShelfRenderer": { "contents": [
                { "continuationItemRenderer": { "continuationEndpoint": {
                    "continuationCommand": { "token": "TOKEN123", "request": "CONTINUATION_REQUEST_TYPE_BROWSE" }
                } } }
            ] } }]
        });
        assert_eq!(find_continuation(&modern).as_deref(), Some("TOKEN123"));
        let legacy = json!({ "continuations": [{ "nextContinuationData": {
            "continuation": "LEGACY456"
        } }] });
        assert_eq!(find_continuation(&legacy).as_deref(), Some("LEGACY456"));
        assert_eq!(find_continuation(&json!({ "contents": [] })), None);
    }

    #[test]
    fn search_continuations_survive_serde_roundtrip() {
        let mut results = SearchResults::default();
        results
            .continuations
            .set(SearchKind::Tracks, Some("tok".into()));
        let json = serde_json::to_string(&results).unwrap();
        let back: SearchResults = serde_json::from_str(&json).unwrap();
        assert_eq!(back.continuations.get(SearchKind::Tracks), Some("tok"));
        assert_eq!(back.continuations.get(SearchKind::Albums), None);
    }

    #[tokio::test]
    #[ignore = "network test; run manually with --ignored"]
    async fn live_paginates_albums_and_tracks() {
        let y = YtMusic::new(
            "en".into(),
            "US",
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            0,
            String::new(),
            String::new(),
            "yt-dlp".into(),
            20,
        )
        .unwrap();
        let first = y.search("metallica", 50).await.expect("search");
        assert!(!first.tracks.is_empty());
        let token = first
            .continuations
            .tracks
            .clone()
            .expect("tracks continuation token");
        let more = y
            .search_more(SearchKind::Tracks, &token)
            .await
            .expect("more tracks");
        assert!(!more.tracks.is_empty());

        let album_token = first
            .continuations
            .albums
            .clone()
            .expect("albums continuation token");
        let more_albums = y
            .search_more(SearchKind::Albums, &album_token)
            .await
            .expect("more albums");
        assert!(!more_albums.albums.is_empty());
    }

    #[test]
    fn account_menu_parses_text_runs() {
        let response = json!({
            "responseContext": { "visitorData": "visitor-123" },
            "actions": [{ "openPopupAction": { "popup": { "multiPageMenuRenderer": {
                "header": { "activeAccountHeaderRenderer": {
                    "accountName": { "runs": [{ "text": "Jan Kowalski" }] },
                    "email": { "runs": [{ "text": "jan@example.com" }] },
                    "channelHandle": { "runs": [{ "text": "@jan" }] }
                } }
            } } } }]
        });
        let info = parse_account_info(&response).expect("account info");
        assert_eq!(info.name, "Jan Kowalski");
        assert_eq!(info.email, "jan@example.com");
        assert_eq!(info.channel_handle, "@jan");
        assert_eq!(info.visitor_data, "visitor-123");
        assert!(parse_account_info(&json!({ "actions": [] })).is_none());
    }

    #[test]
    fn suggestions_parse_queries_and_recommended_tracks() {
        let response = json!({
            "contents": [
                { "searchSuggestionsSectionRenderer": { "contents": [
                    { "searchSuggestionRenderer": { "suggestion": { "runs": [
                        { "text": "metal" }, { "text": "lica" }
                    ] } } },
                    { "searchSuggestionRenderer": { "suggestion": { "runs": [
                        { "text": "metallica one" }
                    ] } } }
                ] } },
                { "searchSuggestionsSectionRenderer": { "contents": [
                    { "musicResponsiveListItemRenderer": track_item("vid-1", "Nothing Else Matters", "Metallica") }
                ] } }
            ]
        });
        let s = parse_suggestions(&response);
        assert_eq!(s.queries, vec!["metallica", "metallica one"]);
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].id, "vid-1");
        assert_eq!(s.items[0].title, "Nothing Else Matters");
        assert_eq!(s.items[0].artists, vec!["Metallica"]);
        assert_eq!(s.items[0].duration_secs, Some(225));
    }

    #[test]
    fn history_reads_album_column_and_fixed_duration() {
        let item = json!({
            "overlay": {
                "musicItemThumbnailOverlayRenderer": {
                    "content": {
                        "musicPlayButtonRenderer": {
                            "playNavigationEndpoint": {
                                "watchEndpoint": { "videoId": "hist-1" }
                            }
                        }
                    }
                }
            },
            "flexColumns": [
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [{ "text": "Mazu Wa Image" }] }
                    }
                },
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [
                            { "text": "Yuki Chiba", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCartist" } } }
                        ] }
                    }
                },
                {
                    "musicResponsiveListItemFlexColumnRenderer": {
                        "text": { "runs": [
                            { "text": "Okuman Choja", "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_album" } } }
                        ] }
                    }
                }
            ],
            "fixedColumns": [
                {
                    "musicResponsiveListItemFixedColumnRenderer": {
                        "text": { "runs": [{ "text": "2:48" }] }
                    }
                }
            ]
        });
        let track = parse_track(&item).expect("track");
        assert_eq!(track.artists, vec!["Yuki Chiba"]);
        assert_eq!(track.album.as_deref(), Some("Okuman Choja"));
        assert_eq!(track.album_id.as_deref(), Some("MPREb_album"));
        assert_eq!(track.duration_secs, Some(168));
    }

    #[test]
    fn history_parses_and_dedupes_tracks() {
        let response = json!({
            "contents": [
                { "musicShelfRenderer": { "contents": [
                    { "musicResponsiveListItemRenderer": track_item("vid-1", "One", "Metallica") },
                    { "musicResponsiveListItemRenderer": track_item("vid-2", "Song 2", "Blur") },
                    { "musicResponsiveListItemRenderer": track_item("vid-1", "One", "Metallica") }
                ] } }
            ]
        });
        let tracks = parse_history(&response);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].id, "vid-1");
        assert_eq!(tracks[1].artists, vec!["Blur"]);
    }

    #[test]
    fn playback_nonce_is_16_url_safe_chars() {
        let cpn = make_cpn();
        assert_eq!(cpn.len(), 16);
        assert!(cpn
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
