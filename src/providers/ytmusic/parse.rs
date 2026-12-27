//! Pure response-parsing helpers for InnerTube JSON (search, browse,
//! suggestions, history, account).

use super::*;

/// Parse `music/get_search_suggestions`: the first section holds query
/// completions (`searchSuggestionRenderer`), the second recommended music
/// items (`musicResponsiveListItemRenderer`) — ArchiveTune
/// `YouTube.searchSuggestions`.
pub(super) fn parse_suggestions(v: &Value) -> Suggestions {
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
pub(super) fn parse_next_panel(v: &Value) -> Vec<Track> {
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
        let thumbnail_url =
            largest_thumb(&item["thumbnail"]["thumbnails"]).or_else(|| thumb(&item));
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

pub(super) fn collect_panel_videos(v: &Value, acc: &mut Vec<Value>) {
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

/// A YouTube video id if `id` already looks like one (11 URL-safe chars),
/// so history/radio lookups can skip the search+match round trip.
pub(super) fn video_id_like(id: &str) -> Option<String> {
    let id = id.trim();
    (id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then(|| id.to_string())
}

/// Extract unique playable tracks from an `FEmusic_history` browse response.
pub(super) fn parse_history(v: &Value) -> Vec<Track> {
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
pub(super) fn parse_account_info(v: &Value) -> Option<AccountInfo> {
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
pub(super) fn norm_loose(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Pick the YouTube Music search result that best matches a track played
/// through another provider. Rejects weak matches so we never report the
/// wrong listen to the account history.
pub(super) fn pick_best_track<'a>(candidates: &'a [Track], want: &Track) -> Option<&'a Track> {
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
            } else if !artist.is_empty() {
                // Wrong artist: a title-only/containment match (55) must
                // not reach the threshold and mis-attribute the listen
                // (e.g. any "*Intro*" for a wanted "Intro").
                score -= 50;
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
pub(super) fn build_register_playback_url(tracking_url: &str, cpn: &str) -> Result<reqwest::Url> {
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
        qp.append_pair("prettyPrint", "false");
    }
    Ok(url)
}

/// `playbackTracking.videostatsPlaybackUrl` (baseUrl or url) from a player
/// response — the endpoint YouTube Music uses to record a listen.
pub(super) fn playback_tracking_from(v: &Value) -> Option<String> {
    v["playbackTracking"]["videostatsPlaybackUrl"]["baseUrl"]
        .as_str()
        .or_else(|| v["playbackTracking"]["videostatsPlaybackUrl"]["url"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// First pagination token in a response (`continuationCommand.token`, plus
/// the legacy `nextContinuationData.continuation` shape).
pub(super) fn find_continuation(v: &Value) -> Option<String> {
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
pub(super) fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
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
pub(super) fn runs_text(v: &Value) -> String {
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
pub(super) fn make_cpn() -> String {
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
pub(super) fn dedupe(res: &mut SearchResults) {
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

pub(super) fn find_music_items(v: &Value) -> Vec<Value> {
    let mut acc = Vec::new();
    walk(v, &mut acc);
    acc
}

pub(super) fn walk(v: &Value, acc: &mut Vec<Value>) {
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

pub(super) fn flex_text(item: &Value, col: usize) -> Vec<(String, Option<String>)> {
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

pub(super) fn thumb(item: &Value) -> Option<String> {
    // Artist release shelves (musicTwoRowItemRenderer) put the thumbnail
    // under `thumbnailRenderer`, while search/list rows use `thumbnail`.
    for key in ["thumbnail", "thumbnailRenderer"] {
        let primary = &item[key]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"];
        if let Some(u) = largest_thumb(primary) {
            return Some(u);
        }
        if let Some(u) = largest_thumb(&item[key]["thumbnails"]) {
            return Some(u);
        }
    }
    None
}

/// Largest thumbnail by pixel area (arrays are not always ascending:
/// picking `.last()` surfaced wrong/tiny art on some shelves).
pub(super) fn largest_thumb(ts: &Value) -> Option<String> {
    let arr = ts.as_array()?;
    arr.iter()
        .max_by_key(|t| {
            t["width"]
                .as_u64()
                .unwrap_or(0)
                .saturating_mul(t["height"].as_u64().unwrap_or(0))
        })
        .and_then(|t| t["url"].as_str())
        .map(str::to_string)
}

/// Album/playlist header artwork + title from a browse response. Older
/// responses use `musicDetailHeaderRenderer`; current YTM responses wrap
/// the header in `musicResponsiveHeaderRenderer` instead (inside
/// `contents`, not under a top-level `header`). Album/playlist tracklist
/// rows carry no thumbnails of their own — this is the cover for every
/// row and the fallback for the album page's artwork header.
pub(super) fn browse_header(v: &Value) -> (Option<String>, Option<String>) {
    fn walk(v: &Value, out: &mut Option<(Option<String>, Option<String>)>) {
        if out.is_some() {
            return;
        }
        match v {
            Value::Object(m) => {
                if let Some(h) = m
                    .get("musicDetailHeaderRenderer")
                    .or_else(|| m.get("musicResponsiveHeaderRenderer"))
                {
                    let thumb = largest_thumb(
                        &h["thumbnail"]["croppedSquareThumbnailRenderer"]["thumbnail"]
                            ["thumbnails"],
                    )
                    .or_else(|| {
                        largest_thumb(
                            &h["thumbnail"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"],
                        )
                    })
                    .or_else(|| largest_thumb(&h["thumbnail"]["thumbnails"]));
                    let title = h["title"]["runs"]
                        .as_array()
                        .and_then(|runs| runs.first())
                        .and_then(|r| r["text"].as_str())
                        .map(str::to_string);
                    *out = Some((thumb, title));
                    return;
                }
                for child in m.values() {
                    walk(child, out);
                }
            }
            Value::Array(a) => {
                for child in a {
                    walk(child, out);
                }
            }
            _ => {}
        }
    }
    let mut out = None;
    walk(v, &mut out);
    out.unwrap_or((None, None))
}

pub(super) fn video_id(item: &Value) -> Option<String> {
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

pub(super) fn browse_id(item: &Value) -> Option<String> {
    item["navigationEndpoint"]["browseEndpoint"]["browseId"]
        .as_str()
        .map(|s| s.to_string())
}

pub(super) fn is_video_item(item: &Value) -> bool {
    flex_text(item, 1)
        .first()
        .map(|(t, _)| t.trim().eq_ignore_ascii_case("video"))
        .unwrap_or(false)
}

pub(super) fn parse_track(item: &Value) -> Option<Track> {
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
            artists: play_label(item)
                .and_then(|l| artist_from_label(&l, &title))
                .into_iter()
                .collect(),
            title,
            album: None,
            album_id: None,
            duration_secs: fixed_duration(item),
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
            // Album rows with an empty second column: artist/duration
            // live in the play-button label / fixed column instead.
            return Some(Track {
                id: vid,
                artists: play_label(item)
                    .and_then(|l| artist_from_label(&l, &title))
                    .into_iter()
                    .collect(),
                title,
                album: None,
                album_id: None,
                duration_secs: fixed_duration(item),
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
pub(super) fn fixed_duration(item: &Value) -> Option<u32> {
    item["fixedColumns"].as_array()?.iter().find_map(|col| {
        col["musicResponsiveListItemFixedColumnRenderer"]["text"]["runs"][0]["text"]
            .as_str()
            .and_then(parse_mmss)
    })
}

/// "Play Atlas, Rise! - Metallica" -> Some("Metallica")
pub(super) fn artist_from_label(label: &str, _title: &str) -> Option<String> {
    let l = label.strip_prefix("Play ")?;
    let idx = l.rfind(" - ")?;
    let artist = l[idx + 3..].trim();
    if artist.is_empty() {
        None
    } else {
        Some(artist.to_string())
    }
}

pub(super) fn play_label(item: &Value) -> Option<String> {
    item["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
        ["accessibilityPlayData"]["accessibilityData"]["label"]
        .as_str()
        .map(|s| s.to_string())
}

pub(super) fn parse_mmss(s: &str) -> Option<u32> {
    // Accepts M:SS and H:MM:SS (long mixes/podcasts). Every part after the
    // first must be < 60; arithmetic is checked so a hostile/broken server
    // payload cannot overflow-panic a background task in debug builds.
    let s = s.trim();
    let mut parts = s.split(':');
    let mut total: u32 = parts.next()?.trim().parse().ok()?;
    let mut seen_colon = false;
    for part in parts {
        let v: u32 = part.trim().parse().ok()?;
        if v >= 60 {
            return None;
        }
        seen_colon = true;
        total = total.checked_mul(60)?.checked_add(v)?;
    }
    if seen_colon {
        Some(total)
    } else {
        None
    }
}

/// Albums/EPs/Singles from an artist browse page: the carousel shelves
/// headed "Albums", "EPs", "Singles" hold `musicTwoRowItemRenderer`
/// entries (title runs, subtitle runs with the year, thumbnail,
/// browseEndpoint). Other shelves (Playlists, Visionaries, …) are not
/// releases and are skipped.
pub(super) fn parse_artist_releases(v: &Value) -> Vec<crate::core::ArtistRelease> {
    fn classify(header_title: &str) -> Option<&'static str> {
        let t = header_title.trim().to_lowercase();
        if t == "ep" || t == "eps" || t.starts_with("ep ") {
            Some("EP")
        } else if t.starts_with("single") {
            Some("Single")
        } else if t.starts_with("album") {
            Some("Album")
        } else {
            None
        }
    }
    fn year_of(subtitle: &str) -> Option<u32> {
        subtitle
            .split(|c: char| !c.is_ascii_digit())
            .filter(|w| w.len() == 4)
            .find_map(|w| w.parse().ok())
    }
    fn collect(v: &Value, out: &mut Vec<crate::core::ArtistRelease>) {
        match v {
            Value::Object(map) => {
                if let Some(shelf) = map.get("musicCarouselShelfRenderer") {
                    let header = runs_text(
                        &shelf["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"],
                    );
                    if let Some(kind) = classify(&header) {
                        if let Some(contents) = shelf["contents"].as_array() {
                            for item in contents {
                                let r = item.get("musicTwoRowItemRenderer").unwrap_or(item);
                                let Some(id) = browse_id(r).filter(|i| i.starts_with("MPRE"))
                                else {
                                    continue;
                                };
                                let title = runs_text(&r["title"]);
                                if title.is_empty() {
                                    continue;
                                }
                                out.push(crate::core::ArtistRelease {
                                    id,
                                    title,
                                    kind: kind.to_string(),
                                    year: year_of(&runs_text(&r["subtitle"])),
                                    thumbnail_url: thumb(r),
                                    artists: Vec::new(),
                                });
                            }
                        }
                    }
                }
                for (k, val) in map {
                    if k != "musicCarouselShelfRenderer" {
                        collect(val, out);
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    collect(v, &mut out);
    let mut seen = std::collections::HashSet::new();
    out.retain(|r| seen.insert(r.id.clone()));
    out
}

pub(super) fn parse_album(item: &Value) -> Option<Album> {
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

pub(super) fn parse_artist(item: &Value) -> Option<Artist> {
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

pub(super) fn parse_playlist(item: &Value) -> Option<Playlist> {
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
