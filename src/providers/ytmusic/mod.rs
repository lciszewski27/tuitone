//! YouTube Music provider via InnerTube — modeled on ArchiveTune `core`.
//!
//! Strategy (mirrors `moe.rukamori.archivetune.innertube` +
//! `elianiva/meiro`):
//! - Anonymous direct-URL clients first: `VISIONOS`, then `ANDROID_VR`,
//!   then `ANDROID_MUSIC` (ArchiveTune `ContentAwareFallbackStrategy`
//!   order). These return `url` formats without PO tokens or ciphering
//!   for most tracks; each candidate URL is probe-validated
//!   (`Range: bytes=0-0`, like meiro) before it is handed to mpv.
//! - `WEB_REMIX` next: it always answers (and carries the history
//!   telemetry URL), but its formats are `signatureCipher`-only — those
//!   are deciphered in-process by extracting the signature + `n`
//!   functions from the player JS and evaluating them in QuickJS
//!   (NewPipe-style), the same trick ArchiveTune does with Rhino.
//! - `yt-dlp -g` remains only as the last-resort fallback.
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
const VISITOR_ID_URL: &str =
    "https://music.youtube.com/youtubei/v1/visitor_id?alt=json&key=AIzaSyC9XL3ZjWddXya6iNfkqwsYZsVmNPSssMac";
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

pub mod auth;
pub mod client;
pub mod decipher;
pub mod parse;

use self::{auth::*, client::*, decipher::*, parse::*};
pub use auth::{cookie_data_sync_id, validate_login_cookie};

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
    /// Player JS `signatureTimestamp`, resolved lazily and cached.
    /// ArchiveTune (`NewPipe.signatureTimestamp`) always sends this on
    /// WEB_REMIX player requests; without it YouTube replies `UNPLAYABLE`
    /// with no `playbackTracking`, so history sync could never fire.
    signature_timestamp: tokio::sync::OnceCell<Option<u32>>,
    /// Cached player JS text (source of both the timestamp above and the
    /// signature/`n` decipher functions). Only successful fetches stick.
    player_js: tokio::sync::OnceCell<String>,
    /// Anonymous visitorData from the `visitor_id` endpoint, fetched once
    /// when no saved visitorData exists. Sending it (context + header) is
    /// what keeps anonymous clients (VISIONOS/ANDROID_VR) from being
    /// bot-checked — meiro does exactly this before resolving audio.
    anon_visitor_data: tokio::sync::OnceCell<String>,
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
            signature_timestamp: tokio::sync::OnceCell::new(),
            player_js: tokio::sync::OnceCell::new(),
            anon_visitor_data: tokio::sync::OnceCell::new(),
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

    /// `signatureTimestamp` of the current YouTube player JS, resolved once
    /// and cached. ArchiveTune gets the same value from
    /// `YoutubeJavaScriptPlayerManager.getSignatureTimestamp` (NewPipe); it is
    /// required by WEB_REMIX, and omitting it yields `UNPLAYABLE` responses
    /// with no `playbackTracking` (i.e. no way to report history).
    async fn signature_timestamp(&self) -> Option<u32> {
        if let Some(sts) = self.signature_timestamp.get() {
            return *sts;
        }
        // Never cache a transient failure; a later call retries the lookup.
        // Racing initializations are harmless (the value is the same player).
        let js = self.player_js().await?;
        let sts = parse_signature_timestamp(&js)?;
        let _ = self.signature_timestamp.set(Some(sts));
        Some(sts)
    }

    /// Anonymous visitorData via the `visitor_id` endpoint (meiro fetches
    /// one before resolving audio anonymously; without it the anonymous
    /// clients get bot-checked LOGIN_REQUIRED from most IPs). Cached on
    /// success only.
    async fn anon_visitor_data(&self) -> Option<String> {
        if let Some(vd) = self.anon_visitor_data.get() {
            return Some(vd.clone());
        }
        let mut h = self.headers_for(WEB_REMIX);
        // Stay anonymous even when a login cookie exists (meiro resolves
        // audio anonymously, period) — including the saved visitorData:
        // tokens issued under the signed-in session's visitor id are
        // rejected by googlevideo (403) when streamed, while anonymous
        // ones play. ArchiveTune's MWEB session likewise never mixes the
        // account visitorData into its anonymous client.
        h.remove(reqwest::header::AUTHORIZATION);
        h.remove(reqwest::header::COOKIE);
        h.remove("X-Goog-Visitor-Id");
        let mut body = json!({"context": self.context(WEB_REMIX)});
        if let Some(client) = body["context"]["client"].as_object_mut() {
            client.remove("visitorData");
        }
        let r: Value = self
            .http
            .post(VISITOR_ID_URL)
            .headers(h)
            .json(&body)
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let vd = r["responseContext"]["visitorData"].as_str()?;
        if vd.is_empty() {
            return None;
        }
        let vd = vd.to_string();
        let _ = self.anon_visitor_data.set(vd.clone());
        Some(vd)
    }

    /// Player JS text, fetched once and cached (failures are retried on
    /// the next call). Used for the signature timestamp and for
    /// extracting the signature/`n` decipher functions.
    async fn player_js(&self) -> Option<String> {
        if let Some(js) = self.player_js.get() {
            return Some(js.clone());
        }
        let js = fetch_player_js(&self.http).await?;
        let _ = self.player_js.set(js.clone());
        Some(js)
    }

    /// InnerTube player request body for `client` (ArchiveTune `PlayerBody`).
    /// WEB clients additionally need the player-JS `signatureTimestamp`; the
    /// Android client ignores it.
    fn player_body(
        &self,
        video_id: &str,
        client: InnertubeClient,
        signature_timestamp: Option<u32>,
    ) -> Value {
        let mut cpc = json!({"html5Preference": "HTML5_PREF_WANTS"});
        if client.use_signature_timestamp {
            if let Some(sts) = signature_timestamp {
                cpc["signatureTimestamp"] = json!(sts);
            }
        }
        json!({
            "context": self.context(client),
            "videoId": video_id,
            "racyCheckOk": true,
            "contentCheckOk": true,
            "playbackContext": {"contentPlaybackContext": cpc},
        })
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
    /// `kind` scopes the continuation token: a filtered response's token
    /// belongs to that tab only. Sharing one token across all tabs (the old
    /// behaviour) let e.g. the Songs token advance — and then exhaust —
    /// the Albums tab with the wrong kind of page.
    fn parse_search(&self, v: &Value, kind: Option<SearchKind>) -> SearchResults {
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
        // The continuation belongs to the tab this request was for (the
        // unfiltered/mixed response counts as Tracks). Never copy it to
        // other tabs: their next pages need their own tokens.
        if let Some(token) = find_continuation(v) {
            out.continuations
                .set(kind.unwrap_or(SearchKind::Tracks), Some(token));
        }
        out
    }

    /// Next page of the current search (`continuation` from the previous
    /// response), used by the infinite scroll on every search tab.
    async fn fetch_search_more(
        &self,
        continuation: &str,
        kind: SearchKind,
    ) -> Result<SearchResults> {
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
        Ok(self.parse_search(&r, Some(kind)))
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
        let kind = match params {
            Some(FILTER_ALBUM) => SearchKind::Albums,
            Some(FILTER_ARTIST) => SearchKind::Artists,
            Some(FILTER_COMMUNITY_PLAYLIST) | Some(FILTER_FEATURED_PLAYLIST) => {
                SearchKind::Playlists
            }
            _ => SearchKind::Tracks,
        };
        Ok(self.parse_search(&r, Some(kind)))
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
        // Album/playlist pages: rows have no thumbnails — stamp the
        // header artwork (and album identity) onto every track so
        // Now Playing/preview never fall back to a stale cover.
        let (header_thumb, header_title) = browse_header(&r);
        let is_album = browse_id.starts_with("MPRE");
        let stamp_thumb = is_album || browse_id.starts_with("VL") || browse_id.starts_with("PL");
        let mut tracks = Vec::new();
        for it in items {
            if let Some(mut t) = parse_track(&it) {
                if stamp_thumb && t.thumbnail_url.is_none() {
                    t.thumbnail_url = header_thumb.clone();
                }
                if is_album {
                    if t.album_id.is_none() {
                        t.album_id = Some(browse_id.to_string());
                    }
                    if t.album.is_none() {
                        t.album = header_title.clone();
                    }
                }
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
        let video_id = if let Some(vid) = video_id_like(&track.id) {
            vid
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
        // A dead/expired cookie still gets HTTP 200 from browse — with
        // empty contents that looks exactly like an empty history. Verify
        // the session is recognized first so the failure is actionable
        // instead of silently showing nothing to sync/check.
        self.fetch_account_info().await.context(
            "YouTube Music session expired or invalid (run `tuitone login` for a fresh cookie)",
        )?;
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
        // ArchiveTune `ytPlaybackTrackingClient`: Accept json, the telemetry
        // Accept-Language/Cache-Control pair, and `prettyPrint=false`.
        h.insert(reqwest::header::ACCEPT, "application/json".parse().unwrap());
        h.insert("Accept-Language", "en-US,en;q=0.9".parse().unwrap());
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

    /// ArchiveTune/meiro-style resolution: anonymous direct-URL clients
    /// (VISIONOS, ANDROID_VR, ANDROID_MUSIC), then WEB_REMIX with
    /// in-process decipher, then TVHTML5_SIMPLY, then yt-dlp. Every
    /// response's playbackTracking is kept along the way, so history
    /// sync works no matter which client produced the audio.
    async fn player_stream(&self, video_id: &str) -> Result<StreamInfo> {
        let mut last_err = String::new();
        let clients: [InnertubeClient; 5] = [
            VISIONOS,
            ANDROID_VR,
            ANDROID_MUSIC,
            WEB_REMIX,
            TVHTML5_SIMPLY,
        ];
        // ArchiveTune resolves the telemetry URL from the player response even
        // when the playable format has to come from NewPipe/yt-dlp (Web
        // clients return ciphered-only formats). Keep it across the fallback
        // instead of dropping the listen just because the stream path differs.
        let mut playback_tracking: Option<String> = None;
        // The chained retry matters: whether a player response's
        // googlevideo tokens accept mpv's open-ended streaming requests
        // varies per response (a whole response can come back with
        // tokens that 403 beyond a bounded first chunk). A second draw
        // of VISIONOS/ANDROID_VR — fresh response, fresh tokens — lands
        // a playable set far more often than falling through to the
        // multi-second yt-dlp subprocess.
        for client in clients.into_iter().chain([VISIONOS, ANDROID_VR]) {
            match self.player_response_with(video_id, client).await {
                Ok((Some(mut info), tracking)) => {
                    playback_tracking = playback_tracking.or(tracking);
                    // History is an account feature: only attach the telemetry
                    // URL when signed in, otherwise the report would just fail
                    // with "not signed in" on every retry.
                    if info.playback_tracking.is_none() && self.is_logged_in() {
                        info.playback_tracking = match playback_tracking.take() {
                            Some(url) => Some(url),
                            None => self.fetch_playback_tracking(video_id).await,
                        };
                    }
                    return Ok(info);
                }
                Ok((None, tracking)) => {
                    playback_tracking = playback_tracking.or(tracking);
                    last_err = format!("{}: no playable format", client.name);
                    tracing::debug!(
                        "InnerTube {} for {video_id}: no playable format (direct probe failed / decipher failed)",
                        client.name
                    );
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
            info.playback_tracking = match playback_tracking {
                Some(url) => Some(url),
                None => self.fetch_playback_tracking(video_id).await,
            };
        }
        Ok(info)
    }

    /// Look the track up on YouTube Music and return its telemetry URL.
    /// Used when the stream came from a module/other provider but the listen
    /// should still be recorded in the signed-in YouTube Music history.
    ///
    /// ArchiveTune reports history for any source "keyed off the YouTube
    /// video id", so a track that already carries an 11-char video id (e.g. a
    /// reused YouTube id) is asked for directly; everything else goes through
    /// a title/artist/duration search+match to find the equivalent video.
    pub async fn playback_tracking_for(&self, track: &Track) -> Result<Option<String>> {
        if !self.is_logged_in() {
            return Ok(None);
        }
        if let Some(vid) = video_id_like(&track.id) {
            if let Some(url) = self.fetch_playback_tracking(&vid).await {
                return Ok(Some(url));
            }
        }
        let query = track.module_query();
        if query.trim().is_empty() {
            return Ok(None);
        }
        // Song-filtered first; if that misses, retry unfiltered, exactly like
        // ArchiveTune's `playerResponseForMetadata` fallback in practice.
        let mut best = None;
        for params in [Some(FILTER_SONG), None] {
            let found = match self.search_filtered(&query, params).await {
                Ok(f) => f,
                Err(e) => {
                    tracing::debug!("history lookup search failed: {e:#}");
                    continue;
                }
            };
            if let Some(m) = pick_best_track(&found.tracks, track) {
                best = Some(m.id.clone());
                break;
            }
        }
        let Some(video_id) = best else {
            return Ok(None);
        };
        Ok(self.fetch_playback_tracking(&video_id).await)
    }

    /// Authenticated WEB_REMIX player request used only to grab the
    /// `playbackTracking.videostatsPlaybackUrl` for history sync. This is
    /// needed when the actual stream came from ANDROID_MUSIC or yt-dlp.
    async fn fetch_playback_tracking(&self, video_id: &str) -> Option<String> {
        if !self.is_logged_in() {
            return None;
        }
        let sts = self.signature_timestamp().await;
        // Same invariant as player_response_with: never send a WEB player
        // request without signatureTimestamp (guaranteed UNPLAYABLE).
        sts?;
        let body = self.player_body(video_id, WEB_REMIX, sts);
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

    fn stream_info_from(
        &self,
        f: &Value,
        url: String,
        resolved_by: String,
        expires_at_ms: i64,
        storyboard_spec: Option<String>,
    ) -> StreamInfo {
        let mime_type = f["mimeType"].as_str().map(|s| s.to_string());
        StreamInfo {
            url,
            mime_type: mime_type.clone(),
            codecs: f["audioQuality"]
                .as_str()
                .or_else(|| f["quality"].as_str())
                .map(|s| s.to_string()),
            bitrate: f["bitrate"].as_u64().map(|x| x as u32),
            sample_rate: f["audioSampleRate"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| f["audioSampleRate"].as_u64().map(|x| x as u32)),
            headers: Default::default(),
            expires_at_ms: Some(expires_at_ms),
            resolved_by,
            // Hint for the spectrum analyzer + lavf: googlevideo URLs
            // are extensionless, mime is the only container signal.
            format_hint: mime_type.as_deref().and_then(mime_hint),
            playback_tracking: None,
            storyboard_spec,
        }
    }

    /// De-throttle a direct googlevideo URL: replace its `n` challenge
    /// parameter with the transformed value (same transform yt-dlp
    /// applies to every format). Untransformed `n` URLs trickle at
    /// ~50 KB/s, which starves both mpv buffering and the spectrum
    /// analyzer's download, so a URL with `n` that cannot be rewritten
    /// returns `None` and the caller tries the next candidate instead
    /// of accepting the throttled stream. No `n` (e.g. VISIONOS) =
    /// untouched.
    async fn transform_n_url(&self, url: &str) -> Option<String> {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return Some(url.to_string());
        };
        if !parsed.query_pairs().any(|(k, _)| k == "n") {
            return Some(url.to_string());
        }
        let js = self.player_js().await?;
        rewrite_n(url, &js)
    }

    /// Validate a candidate stream URL the way mpv will ask for it: an
    /// open-ended range request (meiro's probe shape, but without the
    /// bounded end). Some googlevideo tokens (issued intermittently by
    /// VISIONOS) answer a bounded `bytes=0-N` or full GET with 403 while
    /// accepting tiny probes — those can never play in mpv, whose first
    /// streaming request is open-ended. Probing with the exact request
    /// shape playback will use rejects them here so resolution falls
    /// through to the next client instead of failing inside the player.
    async fn probe_url(&self, url: &str, user_agent: &str) -> bool {
        match self
            .http
            .get(url)
            .header(reqwest::header::USER_AGENT, user_agent)
            .header("Range", "bytes=0-")
            .timeout(Duration::from_secs(8))
            .send()
            .await
        {
            Ok(resp) => {
                let ok = matches!(resp.status().as_u16(), 200 | 206);
                tracing::debug!(
                    "probe {} -> {} (http {:?}) host={}",
                    if ok { "accepted" } else { "rejected" },
                    resp.status(),
                    resp.version(),
                    url.split('/').nth(2).unwrap_or("?")
                );
                ok
            }
            Err(e) => {
                tracing::debug!("probe rejected (request error: {e})");
                false
            }
        }
    }

    /// POST a player request for `client` and parse it into
    /// `(playable direct format?, playbackTracking URL)`. The tracking URL is
    /// returned independently of whether a direct format exists, because
    /// history sync only needs the id (the stream itself may come from
    /// yt-dlp).
    async fn player_response_with(
        &self,
        video_id: &str,
        client: InnertubeClient,
    ) -> Result<(Option<StreamInfo>, Option<String>)> {
        let sts = if client.use_signature_timestamp {
            self.signature_timestamp().await
        } else {
            None
        };
        // AGENTS.md invariant: WEB clients must send signatureTimestamp.
        // Without it YouTube answers UNPLAYABLE with no playbackTracking,
        // so skip this client instead of sending a doomed request; the
        // caller falls through to the next client / yt-dlp.
        if client.use_signature_timestamp && sts.is_none() {
            anyhow::bail!(
                "{}: signatureTimestamp unavailable (player JS lookup failed)",
                client.name
            );
        }
        let mut body = self.player_body(video_id, client, sts);
        let mut headers = self.headers_for(client);
        // Anonymous clients need visitorData continuity or YouTube
        // bot-checks them (LOGIN_REQUIRED "confirm you're not a bot") —
        // and it must be *anonymous* visitorData: the saved value from a
        // signed-in config makes googlevideo 403 the issued tokens on
        // open-range streaming requests, so every anonymous resolution
        // fell through to yt-dlp. Override whatever context()/
        // headers_for put in, in both directions.
        if !client.cookie_auth {
            match self.anon_visitor_data().await {
                Some(vd) => {
                    body["context"]["client"]["visitorData"] = json!(vd);
                    if let Ok(v) = vd.parse::<reqwest::header::HeaderValue>() {
                        headers.insert("X-Goog-Visitor-Id", v);
                    }
                }
                None => {
                    if let Some(c) = body["context"]["client"].as_object_mut() {
                        c.remove("visitorData");
                    }
                    headers.remove("X-Goog-Visitor-Id");
                }
            }
        }
        let r: Value = self
            .http
            .post(PLAYER_URL)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("InnerTube {} request failed", client.name))?
            .json()
            .await
            .with_context(|| format!("InnerTube {} bad JSON", client.name))?;

        // Extract the history telemetry URL before any bail below: it is
        // valid independently of playability/formats, and must survive to
        // the yt-dlp/module fallback or the listen is silently lost.
        let tracking = playback_tracking_from(&r);

        // playabilityStatus check (like PlayerResponse.playabilityStatus in core)
        let status = r["playabilityStatus"]["status"].as_str().unwrap_or("");
        if !status.eq_ignore_ascii_case("OK") {
            let reason = r["playabilityStatus"]["reason"]
                .as_str()
                .unwrap_or("unplayable");
            if tracking.is_some() {
                tracing::debug!(
                    "{}: {status} ({reason}); keeping playbackTracking",
                    client.name
                );
                return Ok((None, tracking));
            }
            anyhow::bail!("{}: {status} ({reason})", client.name);
        }

        let sd = &r["streamingData"];
        if sd.is_null() {
            if tracking.is_some() {
                return Ok((None, tracking));
            }
            anyhow::bail!("{}: no streamingData", client.name);
        }
        let expires_secs = sd["expiresInSeconds"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| sd["expiresInSeconds"].as_i64())
            .unwrap_or(300)
            .clamp(60, 86_400);
        let expires_at_ms =
            chrono::Utc::now().timestamp_millis() + expires_secs.saturating_mul(1000);
        // Storyboard sprite spec for the animated canvas in Now Playing.
        let storyboard_spec = r["storyboards"]["playerStoryboardSpecRenderer"]["spec"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // Audio candidates, best bitrate first. DRC renders and
        // non-default-language dubs are skipped (meiro does the same);
        // the default-language track is what a music player wants.
        let mut direct: Vec<(u64, &Value)> = Vec::new();
        let mut ciphered: Vec<(u64, &Value)> = Vec::new();
        for key in ["adaptiveFormats", "formats"] {
            if let Some(arr) = sd[key].as_array() {
                for f in arr {
                    let mime = f["mimeType"].as_str().unwrap_or("");
                    if !mime.contains("audio/") {
                        continue;
                    }
                    if f["isDrc"].as_bool() == Some(true) {
                        continue;
                    }
                    if f["audioTrack"]["audioIsDefault"].as_bool() == Some(false) {
                        continue;
                    }
                    let br = f["bitrate"].as_u64().unwrap_or(0);
                    if f["url"].as_str().is_some_and(|u| !u.is_empty()) {
                        direct.push((br, f));
                    } else if f["signatureCipher"].as_str().is_some()
                        || f["cipher"].as_str().is_some()
                    {
                        ciphered.push((br, f));
                    }
                }
            }
        }
        direct.sort_by_key(|a| std::cmp::Reverse(a.0));
        ciphered.sort_by_key(|a| std::cmp::Reverse(a.0));

        // Direct URLs first, each probe-validated before mpv ever sees it.
        // A format whose `n` could not be rewritten is skipped: the probe
        // would pass but playback would crawl at throttled speed.
        for (_, f) in direct.iter().take(3) {
            let Some(url) = self
                .transform_n_url(f["url"].as_str().unwrap_or_default())
                .await
            else {
                tracing::debug!(
                    "skipping untransformed-`n` URL from {} for {video_id}",
                    client.name
                );
                continue;
            };
            if self.probe_url(&url, client.user_agent).await {
                let info = self.stream_info_from(
                    f,
                    url,
                    format!("ytmusic:{}", client.name),
                    expires_at_ms,
                    storyboard_spec.clone(),
                );
                return Ok((Some(info), tracking));
            }
            tracing::debug!(
                "probe rejected direct URL from {} for {video_id}",
                client.name
            );
        }
        // Ciphered formats (WEB_REMIX): decipher in-process with QuickJS
        // (NewPipe-style) instead of shelling out to yt-dlp.
        if !ciphered.is_empty() {
            if let Some(js) = self.player_js().await {
                for (_, f) in ciphered.iter().take(2) {
                    if let Some(url) = decipher_format_with_js(&js, f) {
                        if self.probe_url(&url, client.user_agent).await {
                            let info = self.stream_info_from(
                                f,
                                url,
                                format!("ytmusic:{}+decipher", client.name),
                                expires_at_ms,
                                storyboard_spec.clone(),
                            );
                            return Ok((Some(info), tracking));
                        }
                        tracing::debug!(
                            "deciphered URL from {} rejected by probe (PO token?)",
                            client.name
                        );
                    }
                }
                tracing::debug!(
                    "in-process decipher failed/probe-rejected for {video_id} via {}",
                    client.name
                );
            }
        }
        // No usable format from this client. Return the tracking URL anyway —
        // ArchiveTune reports the listen from the player response regardless of
        // which path actually produced the audio. (Bailing here used to
        // discard `tracking`, silently breaking history sync.)
        Ok((None, tracking))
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
            storyboard_spec: None,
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
        // If every parallel request failed (offline, 429, …) surface the
        // error instead of an empty-but-Ok result the UI cannot tell from
        // "no matches".
        if mixed.is_err()
            && songs.is_err()
            && albums.is_err()
            && artists.is_err()
            && playlists.is_err()
        {
            let first = [&mixed, &songs, &albums, &artists, &playlists]
                .into_iter()
                .find_map(|r| r.as_ref().err().map(|e| format!("{e:#}")))
                .unwrap_or_default();
            anyhow::bail!("YouTube Music search failed: {first}");
        }
        let mut out = SearchResults::default();
        // Per-tab continuation tokens come from the matching filtered search,
        // so "scroll down" loads more of the right kind.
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
            // Mixed token is a Tracks token only; never lend it to other
            // tabs (their filtered token is absent when that search failed,
            // and a wrong-kind page would exhaust the tab).
            if out.continuations.tracks.is_none() {
                out.continuations.tracks = r.continuations.tracks.clone();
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
    async fn artist_releases(&self, artist_id: &str) -> Result<Vec<crate::core::ArtistRelease>> {
        let body = json!({
            "context": self.context(WEB_REMIX),
            "browseId": artist_id,
        });
        let r: Value = self
            .http
            .post(BROWSE_URL)
            .headers(self.headers_for(WEB_REMIX))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("browse artist {artist_id} request failed"))?
            .json()
            .await
            .context("failed to parse artist page response")?;
        Ok(parse_artist_releases(&r))
    }
    async fn search_more(&self, kind: SearchKind, continuation: &str) -> Result<SearchResults> {
        self.fetch_search_more(continuation, kind).await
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
        assert!(pairs.contains(&("prettyPrint".into(), "false".into())));
    }

    #[test]
    fn signature_timestamp_parses_from_player_js() {
        // Shapes seen in base.js across player builds.
        assert_eq!(
            parse_signature_timestamp("signatureTimestamp:20788"),
            Some(20788)
        );
        assert_eq!(
            parse_signature_timestamp(r#"signatureTimestamp\:20788"#),
            Some(20788)
        );
        assert_eq!(
            parse_signature_timestamp(r#""signatureTimestamp":20788"#),
            Some(20788)
        );
        assert_eq!(
            parse_signature_timestamp(r#"signatureTimestamp="20788""#),
            Some(20788)
        );
        assert_eq!(parse_signature_timestamp("no marker here"), None);
        assert_eq!(parse_signature_timestamp("signatureTimestamp:12"), None);
    }

    /// Synthetic player JS in the shapes base.js actually uses: cipher
    /// helper object + signature function, and an `n` function. The
    /// decipher pipeline (extract → QuickJS eval) must reproduce the
    /// transforms without any network.
    const FAKE_PLAYER_JS: &str = r#"
        var ZZ={reverse:function(a){a.reverse()},splice:function(a,b){a.splice(0,b)}};
        var sigFn=function(a){a=a.split("");ZZ.reverse(a);ZZ.splice(a,2);return a.join("")};
        function nFn(a){var b=a.split("");b.reverse();return b.join("")}
        x=c.sig||sigFn(a);
        y=d.get("n"))&&(b=nFn(a));
    "#;

    #[test]
    fn decipher_extracts_signature_and_n_transforms() {
        // "abcdef" -> reverse -> "fedcba" -> splice(0,2) -> "dcba".
        assert_eq!(
            decipher_signature(FAKE_PLAYER_JS, "abcdef").as_deref(),
            Some("dcba")
        );
        assert_eq!(
            transform_n(FAKE_PLAYER_JS, "xyz123").as_deref(),
            Some("321zyx")
        );
        // Array-form n function (b=ARR[i](a)).
        let array_js = r#"
            var NF=[function(a){return a+"1"},function(a){return a+"2"}];
            z=e.get("n"))&&(b=NF[1](a));
        "#;
        assert_eq!(transform_n(array_js, "x").as_deref(), Some("x2"));
        // Unknown shapes degrade to None (caller falls back cleanly).
        assert_eq!(decipher_signature("nothing to see here", "abc"), None);
        assert_eq!(transform_n("nothing to see here", "abc"), None);
    }

    #[test]
    fn rewrite_n_replaces_challenge_param() {
        let out = rewrite_n(
            "https://example.com/videoplayback?n=xyz123&id=1",
            FAKE_PLAYER_JS,
        )
        .expect("rewritten URL");
        let parsed = reqwest::Url::parse(&out).unwrap();
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(pairs.contains(&("n".into(), "321zyx".into())), "{pairs:?}");
        assert!(pairs.contains(&("id".into(), "1".into())), "{pairs:?}");
        // No n param -> None (caller keeps the original URL untouched).
        assert_eq!(
            rewrite_n("https://example.com/videoplayback?id=1", FAKE_PLAYER_JS),
            None
        );
        assert_eq!(
            mime_hint("audio/webm; codecs=\"opus\"").as_deref(),
            Some("webm")
        );
        assert_eq!(mime_hint("audio/mp4").as_deref(), Some("m4a"));
        assert_eq!(mime_hint("application/xml"), None);
    }

    #[test]
    fn decipher_format_builds_playable_url() {
        let f = json!({
            "signatureCipher": "s=abcdef&sp=sig&url=https%3A%2F%2Fexample.com%2Fvideoplayback%3Fn%3Dxyz123%26id%3D1"
        });
        let url = decipher_format_with_js(FAKE_PLAYER_JS, &f).expect("deciphered URL");
        let parsed = reqwest::Url::parse(&url).unwrap();
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(pairs.contains(&("sig".into(), "dcba".into())), "{pairs:?}");
        assert!(pairs.contains(&("n".into(), "321zyx".into())), "{pairs:?}");
        assert!(pairs.contains(&("id".into(), "1".into())), "{pairs:?}");
    }

    #[test]
    fn player_js_url_is_extracted_from_page() {
        let html = r#"{"jsUrl":"/s/player/05692067/player_es6.vflset/en_US/base.js"}"#;
        assert_eq!(
            find_player_js_url(html).as_deref(),
            Some("/s/player/05692067/player_es6.vflset/en_US/base.js")
        );
        assert_eq!(find_player_js_url("<html></html>"), None);
        assert_eq!(ensure_leading_slash("s/player/x.js"), "/s/player/x.js");
        assert_eq!(ensure_leading_slash("/s/player/x.js"), "/s/player/x.js");
    }

    #[test]
    fn video_id_like_accepts_only_playable_ids() {
        assert_eq!(video_id_like("pTYIf2pkxzQ").as_deref(), Some("pTYIf2pkxzQ"));
        assert_eq!(video_id_like("dQw4w9WgXcQ"), Some("dQw4w9WgXcQ".into()));
        assert_eq!(video_id_like("123456789012"), None);
        assert_eq!(video_id_like("tidal:12345"), None);
        assert_eq!(video_id_like("short"), None);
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
        let res = yt.parse_search(&resp, None);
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
    fn parse_search_scopes_continuation_to_one_kind() {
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
            "contents": [{ "musicShelfRenderer": { "contents": [
                { "continuationItemRenderer": { "continuationEndpoint": {
                    "continuationCommand": { "token": "ALBUMTOK", "request": "CONTINUATION_REQUEST_TYPE_BROWSE" }
                } } }
            ] } }]
        });
        let res = yt.parse_search(&resp, Some(SearchKind::Albums));
        assert_eq!(res.continuations.get(SearchKind::Albums), Some("ALBUMTOK"));
        // No other tab may borrow the albums token.
        assert_eq!(res.continuations.get(SearchKind::Tracks), None);
        assert_eq!(res.continuations.get(SearchKind::Artists), None);
        assert_eq!(res.continuations.get(SearchKind::Playlists), None);
    }

    #[test]
    fn parse_mmss_accepts_hours_and_rejects_overflow() {
        assert_eq!(parse_mmss("4:05"), Some(245));
        assert_eq!(parse_mmss("1:02:03"), Some(3723));
        assert_eq!(parse_mmss(" 2:00:00 "), Some(7200));
        assert_eq!(parse_mmss("1:60"), None);
        assert_eq!(parse_mmss("1:99:00"), None);
        assert_eq!(parse_mmss("71582789:00"), None);
        assert_eq!(parse_mmss("42"), None);
        assert_eq!(parse_mmss(""), None);
    }

    #[test]
    fn pick_best_track_rejects_wrong_artist_title_match() {
        let want = Track {
            title: "Intro".into(),
            artists: vec!["Metallica".into()],
            ..Default::default()
        };
        let candidates = vec![Track {
            id: "other".into(),
            title: "Intro".into(),
            artists: vec!["Some Other Band".into()],
            ..Default::default()
        }];
        assert!(pick_best_track(&candidates, &want).is_none());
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

    #[tokio::test]
    #[ignore = "network test; run manually with --ignored (needs yt-dlp)"]
    async fn live_stream_fallback_keeps_history_tracking() {
        // The real playback resolution: WEB_REMIX player responses are
        // ciphered-only here, so the audio URL comes from yt-dlp — but the
        // history-tracking URL from the player response must survive.
        //
        // Anonymous accounts have no history to write to, so the tracking URL
        // is intentionally only attached when signed in; this test asserts the
        // URL itself is present in the player response (independent of auth)
        // and that the playback resolution carries it through when it is.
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
        let tracks = y
            .search_filtered("Nothing Else Matters - Metallica", Some(FILTER_SONG))
            .await
            .expect("search")
            .tracks;
        let video_id = tracks.first().expect("a song result").id.clone();
        let info = y.player_stream(&video_id).await.expect("stream");
        assert!(info.url.starts_with("http"), "playable URL: {}", info.url);
        assert_eq!(
            info.playback_tracking, None,
            "anonymous playback must not attach a history URL"
        );
        let (_, tracking) = y
            .player_response_with(&video_id, WEB_REMIX)
            .await
            .expect("WEB_REMIX response");
        assert!(
            tracking.is_some(),
            "player response still carries the telemetry URL"
        );
    }

    #[tokio::test]
    #[ignore = "network test; run manually with --ignored"]
    async fn live_direct_stream_avoids_ytdlp() {
        // At least one of the first search hits should resolve through an
        // InnerTube client (direct URL or in-process decipher) rather
        // than the yt-dlp subprocess. Environment-dependent: a
        // bot-flagged IP can fail every anonymous client — that is
        // exactly what this manual test is for surfacing.
        let _ = tracing_subscriber::fmt::try_init();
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
        let tracks = y
            .search_filtered("Queen - Bohemian Rhapsody", Some(FILTER_SONG))
            .await
            .expect("search")
            .tracks;
        assert!(!tracks.is_empty(), "search returned no tracks");
        let mut tried: Vec<String> = Vec::new();
        for t in tracks.iter().take(3) {
            match y.player_stream(&t.id).await {
                Ok(info) => {
                    eprintln!("{} resolved via {}", t.id, info.resolved_by);
                    tried.push(format!("{} via {}", t.id, info.resolved_by));
                    if info.resolved_by != "ytmusic:yt-dlp" {
                        return;
                    }
                }
                Err(e) => tried.push(format!("{} ERROR {e:#}", t.id)),
            }
        }
        panic!("all resolutions fell back to yt-dlp or failed: {tried:?}");
    }

    #[tokio::test]
    #[ignore = "network + libmpv test; run manually with --ignored. Override the track with TUITONE_LIVE_VIDEO_ID"]
    async fn live_player_loads_resolved_stream() {
        // End-to-end: provider resolution (probe included) must yield a
        // URL the embedded libmpv backend can actually open — a URL can
        // pass the reqwest probe (bounded Range) yet be rejected by
        // mpv's streaming requests (open Range).
        let _ = tracing_subscriber::fmt::try_init();
        let video_id =
            std::env::var("TUITONE_LIVE_VIDEO_ID").unwrap_or_else(|_| "dQw4w9WgXcQ".into());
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
        let info = y.player_stream(&video_id).await.expect("resolve stream");
        eprintln!(
            "resolved {} via {} (hint={:?}, headers={:?})\nurl: {}",
            video_id, info.resolved_by, info.format_hint, info.headers, info.url
        );
        let mut p = crate::player::Player::new("mpv".into(), 80, false);
        p.load(&info.url, &info.headers, info.format_hint.as_deref())
            .await
            .expect("libmpv loads the resolved stream");
        assert!(
            p.duration_secs.is_some_and(|d| d > 1.0),
            "duration after load: {:?}",
            p.duration_secs
        );
        p.quit_daemon().await;
    }

    #[tokio::test]
    #[ignore = "network test; run manually with --ignored (ArchiveTune history sync)"]
    async fn live_player_returns_history_tracking_url() {
        // The whole ArchiveTune history-sync chain with the real provider:
        // player JS signatureTimestamp → WEB_REMIX player request → a
        // playbackTracking.videostatsPlaybackUrl to report the listen with.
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
        let sts = y
            .signature_timestamp()
            .await
            .expect("player JS signatureTimestamp");
        assert!((1000..=999_999).contains(&sts));

        let tracks = y
            .search_filtered("Nothing Else Matters - Metallica", Some(FILTER_SONG))
            .await
            .expect("search")
            .tracks;
        let video_id = tracks.first().expect("a song result").id.clone();
        // WEB_REMIX usually returns ciphered-only formats (the stream falls
        // back to yt-dlp), but its player response must still carry the
        // playbackTracking URL — that is what history sync is keyed on.
        let (stream, tracking) = y
            .player_response_with(&video_id, WEB_REMIX)
            .await
            .expect("WEB_REMIX player response");
        let tracking = tracking.expect("player response must carry playbackTracking");
        if let Some(info) = stream {
            assert_eq!(
                info.playback_tracking, None,
                "tracking is returned separately"
            );
        }
        let url = build_register_playback_url(&tracking, "AbCdEfGhIjKlMnOp").expect("tracking URL");
        assert_eq!(url.host_str(), Some("music.youtube.com"));
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(pairs.contains(&("c".into(), "WEB_REMIX".into())));
        assert!(pairs.contains(&("cpn".into(), "AbCdEfGhIjKlMnOp".into())));
        assert!(pairs.contains(&("prettyPrint".into(), "false".into())));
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
    fn thumb_picks_largest_not_last() {
        // Descending sizes: `.last()` used to surface the 60px thumb
        // (and on some shelves the wrong image entirely).
        let item = json!({
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "https://img/big.jpg", "width": 500, "height": 500 },
                { "url": "https://img/small.jpg", "width": 60, "height": 60 }
            ] } } }
        });
        assert_eq!(thumb(&item).as_deref(), Some("https://img/big.jpg"));
        // Panel-style path as fallback.
        let panel = json!({
            "thumbnail": { "thumbnails": [
                { "url": "https://img/panel.jpg", "width": 168, "height": 94 }
            ] }
        });
        assert_eq!(thumb(&panel).as_deref(), Some("https://img/panel.jpg"));
    }

    #[test]
    fn browse_header_extracts_album_cover_and_title() {
        let v = json!({
            "header": { "musicDetailHeaderRenderer": {
                "thumbnail": { "croppedSquareThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "https://img/cover60.jpg", "width": 60, "height": 60 },
                    { "url": "https://img/cover500.jpg", "width": 500, "height": 500 }
                ] } } },
                "title": { "runs": [{ "text": "BITCHES ON MY SHIT - Single" }] }
            } }
        });
        let (thumb_url, title) = browse_header(&v);
        assert_eq!(thumb_url.as_deref(), Some("https://img/cover500.jpg"));
        assert_eq!(title.as_deref(), Some("BITCHES ON MY SHIT - Single"));
    }

    #[test]
    fn browse_header_handles_modern_responsive_header() {
        // Current YTM album/playlist pages have no top-level `header`;
        // the artwork lives in `contents` under musicResponsiveHeaderRenderer.
        let v = json!({
            "contents": [{ "musicResponsiveHeaderRenderer": {
                "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                    { "url": "https://img/c60.jpg", "width": 60, "height": 60 },
                    { "url": "https://img/c544.jpg", "width": 544, "height": 544 }
                ] } } },
                "title": { "runs": [{ "text": "...And Justice for All" }] },
                "subtitle": { "runs": [
                    { "text": "Album" }, { "text": " • " }, { "text": "1988" }
                ] }
            } }]
        });
        let (thumb_url, title) = browse_header(&v);
        assert_eq!(thumb_url.as_deref(), Some("https://img/c544.jpg"));
        assert_eq!(title.as_deref(), Some("...And Justice for All"));
    }

    #[test]
    fn artist_releases_parse_carousel_shelves() {
        let item = |id: &str, title: &str, sub: &str| {
            // Real artist release shelves use `thumbnailRenderer`; keep the
            // `thumbnail` form on one item to cover both shapes.
            let mut v = json!({
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": title }] },
                    "subtitle": { "runs": [{ "text": sub }] },
                    "navigationEndpoint": { "browseEndpoint": { "browseId": id } }
                }
            });
            let thumb = json!({
                "musicThumbnailRenderer": { "thumbnail": {
                    "thumbnails": [{ "url": "https://img.example/x.jpg" }]
                } }
            });
            let key = if title.starts_with("Master") {
                "thumbnailRenderer"
            } else {
                "thumbnail"
            };
            v["musicTwoRowItemRenderer"][key] = thumb;
            v
        };
        let shelf = |title: &str, items: Vec<Value>| {
            json!({
                "musicCarouselShelfRenderer": {
                    "header": { "musicCarouselShelfBasicHeaderRenderer": {
                        "title": { "runs": [{ "text": title }] }
                    } },
                    "contents": items
                }
            })
        };
        let page = json!({
            "contents": [
                shelf("Albums", vec![
                    item("MPREb_alb1", "Master of Puppets", "Album • 1986"),
                    item("MPREb_alb1", "Master of Puppets", "Album • 1986"),
                ]),
                shelf("EPs", vec![item("MPREb_ep1", "Garage Days", "EP • 1987")]),
                shelf("Singles", vec![item("MPREb_sgl1", "One", "Single • 1989")]),
                shelf("Playlists", vec![item("VLpl1", "Metallica Radio", "Playlist")]),
            ]
        });
        let rels = parse_artist_releases(&page);
        assert_eq!(rels.len(), 3, "{rels:?}"); // deduped, playlist shelf skipped
        assert_eq!(rels[0].title, "Master of Puppets");
        assert_eq!(rels[0].kind, "Album");
        assert_eq!(rels[0].year, Some(1986));
        assert!(rels[0].thumbnail_url.is_some());
        assert!(rels.iter().all(|r| r.thumbnail_url.is_some()), "{rels:?}");
        assert_eq!(rels[1].kind, "EP");
        assert_eq!(rels[2].kind, "Single");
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
