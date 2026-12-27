//! Synced lyrics providers + multi-format parsing (line + word sync).
//!
//! Providers (ArchiveTune-style priority, timed first):
//! 1. lrc.red — word-timed TTML (`/s/{isrc}.ttml`, `<p>` + `<span>` timings,
//!    syllables merged into words, backing vocals kept), fallback to `.lrc`.
//! 2. lrclib.net — line-timed LRC (`syncedLyrics`).
//!
//! Parsing is dependency-free and mirrors ArchiveTune's format support:
//! - LRC `[mm:ss.xx]` (also `[mm:ss:xx]`, `[mm:ss,xx]`), repeated tags,
//!   metadata tags (`[ti:…]`) skipped, inline `<mm:ss.xx>` word tags
//!   (enhanced/syllable LRC) extracted into per-word timings.
//! - TTML (`<p begin end>` + `<span begin end>`, times as seconds,
//!   `mm:ss.mmm` or `12.34s`), syllable spans merged into words,
//!   `x-bg` backing vocals kept separately.

use crate::core::{Lyrics, Track};

pub mod parse;

pub use parse::{parse_lrc, parse_ttml, LrcLine};

use parse::strip_inline_tags;

const UA: &str = "tuitone/0.1 (lyrics; +https://github.com/lciszewski27/tuitone)";

/// Human-readable lyrics for panes that do not sync-scroll (Queue, plain
/// fallback on Now Playing): prefers parsed timed lines, otherwise strips
/// LRC `[mm:ss.xx]` / inline `<mm:ss.xx>` tags and collapses blank runs.
pub fn display_text(lyrics: &crate::core::Lyrics, lines: &[LrcLine]) -> String {
    let body = display_body(lyrics, lines);
    // Unison's required credit goes at the END of the lyrics. When the
    // synced-lines path already appended it as the last line (see
    // App::apply_lyrics), don't duplicate it here.
    match attribution_line(lyrics) {
        // Synced path already appended the credit lines (blank separator
        // included); detect by its first line to avoid duplicating.
        Some(credit)
            if credit
                .lines()
                .next()
                .is_some_and(|first| body.lines().any(|l| l.trim() == first)) =>
        {
            body
        }
        Some(credit) if body.is_empty() => credit,
        Some(credit) => format!("{body}\n\n{credit}"),
        None => body,
    }
}

/// The lyric body without attribution/credit rows. The plain lyrics
/// renderer draws those rows itself (with links) so it needs the body
/// separately.
pub fn display_body(lyrics: &crate::core::Lyrics, lines: &[LrcLine]) -> String {
    let mut out = String::new();
    if !lines.is_empty() {
        for l in lines {
            let text = l.text.trim();
            if !text.is_empty() {
                out.push_str(text);
                out.push('\n');
            }
            if let Some(b) = l.backing.as_ref() {
                let b = b.trim();
                if !b.is_empty() {
                    out.push_str("\u{266A} ");
                    out.push_str(b);
                    out.push('\n');
                }
            }
        }
    } else {
        out = strip_lrc_timestamps(&lyrics.text);
    }
    // Collapse 3+ blank lines and trim the edges.
    let mut cleaned = String::with_capacity(out.len());
    let mut blank = 0usize;
    for line in out.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        cleaned.push_str(line);
        cleaned.push('\n');
    }
    cleaned.trim().to_string()
}

/// Remove `[mm:ss.xx]` timestamps and leftover `<...>` markup from raw LRC.
fn strip_lrc_timestamps(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for raw in text.lines() {
        let mut line = String::with_capacity(raw.len());
        let mut rest = raw;
        // Drop leading [..] tags (timestamps/metadata), keep the lyric text.
        loop {
            let trimmed = rest.trim_start();
            if !trimmed.starts_with('[') {
                line.push_str(trimmed);
                break;
            }
            match trimmed.find(']') {
                Some(end) => rest = &trimmed[end + 1..],
                None => break,
            }
        }
        // Inline word tags.
        let plain = strip_inline_tags(&line);
        out.push_str(plain.trim());
        out.push('\n');
    }
    out
}

pub fn current_line(lines: &[LrcLine], pos_secs: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let mut cur = None;
    for (i, l) in lines.iter().enumerate() {
        if l.time_secs <= pos_secs + 0.15 {
            cur = Some(i);
        } else {
            break;
        }
    }
    cur.or(Some(0))
}

/// Index of the word being sung at `pos_secs` within a line.
pub fn current_word(line: &LrcLine, pos_secs: f64) -> Option<usize> {
    if line.words.is_empty() {
        return None;
    }
    let mut cur = None;
    for (i, w) in line.words.iter().enumerate() {
        if w.start <= pos_secs + 0.08 {
            cur = Some(i);
        } else {
            break;
        }
    }
    cur
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(UA)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Lyrics provider priority. Unknown names are skipped (see logs);
/// an empty list falls back to the default order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Unison,
    LrcRed,
    Lrclib,
    SimpMusic,
    KuGou,
}

impl Provider {
    /// Human-readable source name for menus/labels.
    pub fn display_name(self) -> &'static str {
        match self {
            Provider::Unison => "Unison",
            Provider::LrcRed => "lrc.red",
            Provider::Lrclib => "lrclib",
            Provider::SimpMusic => "SimpMusic",
            Provider::KuGou => "KuGou",
        }
    }
}

/// First lines of a candidate's lyrics, for the source-chooser popup:
/// parsed display text, blanks dropped, at most 4 lines.
pub fn preview_lines(l: &Lyrics) -> Vec<String> {
    let lines = if l.format == "ttml" {
        let parsed = parse_ttml(&l.text);
        if parsed.is_empty() {
            parse_lrc(&l.text)
        } else {
            parsed
        }
    } else if l.format == "lrc" || l.format == "syllable" {
        parse_lrc(&l.text)
    } else {
        Vec::new()
    };
    display_text(l, &lines)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(4)
        .collect()
}

/// Short source label for the chooser popup, derived from the source
/// URL (the `author` field alone is the submitter for Unison entries).
pub fn source_label(l: &Lyrics) -> String {
    let url = l.source_url.as_deref().unwrap_or("");
    let name = if url.contains("unison.betterlyrics.org") || url.contains("api.betterlyrics.org") {
        Provider::Unison.display_name()
    } else if url.contains("lrc.red") {
        Provider::LrcRed.display_name()
    } else if url.contains("lrclib") {
        Provider::Lrclib.display_name()
    } else if url.contains("simpmusic") {
        Provider::SimpMusic.display_name()
    } else if url.contains("kugou") {
        Provider::KuGou.display_name()
    } else {
        return l
            .author
            .clone()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "provider".into());
    };
    match &l.author {
        // Unison candidates carry the submitter in `author`.
        Some(a) if name == Provider::Unison.display_name() && !a.trim().is_empty() => {
            format!("{name} · submitted by {a}")
        }
        _ => name.to_string(),
    }
}

/// Stable (FNV-1a 64) content fingerprint for a lyrics candidate.
fn text_fingerprint(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Fingerprint of a lyrics candidate for the per-track preference file.
pub fn lyrics_pick(l: &Lyrics) -> crate::history::LyricsPick {
    crate::history::LyricsPick {
        source_url: l.source_url.clone().unwrap_or_default(),
        author: l.author.clone().unwrap_or_default(),
        text_hash: text_fingerprint(&l.text),
    }
}

/// Index of the candidate matching a saved pick. Exact text matches win;
/// otherwise the same source/author is used so upstream text edits do not
/// silently drop the user's choice.
pub fn match_lyrics_pick(
    candidates: &[Lyrics],
    pick: &crate::history::LyricsPick,
) -> Option<usize> {
    let same_source = |c: &Lyrics| {
        c.source_url.as_deref().unwrap_or("") == pick.source_url
            && c.author.as_deref().unwrap_or("") == pick.author
    };
    candidates
        .iter()
        .position(|c| same_source(c) && text_fingerprint(&c.text) == pick.text_hash)
        .or_else(|| candidates.iter().position(same_source))
}

pub fn default_order() -> Vec<Provider> {
    vec![
        Provider::Unison,
        Provider::LrcRed,
        Provider::Lrclib,
        Provider::SimpMusic,
        Provider::KuGou,
    ]
}

/// Normalize user-written provider names: case/`.`/`-`/`_` insensitive,
/// deduplicated, order preserved.
pub fn normalize_order(order: &[String]) -> Vec<Provider> {
    let mut out: Vec<Provider> = Vec::new();
    for raw in order {
        let key: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        let p = match key.as_str() {
            "unison" | "betterlyrics" => Provider::Unison,
            "lrcred" => Provider::LrcRed,
            "lrclib" => Provider::Lrclib,
            "simpmusic" => Provider::SimpMusic,
            "kugou" => Provider::KuGou,
            _ => {
                tracing::debug!("unknown lyrics provider '{raw}', skipping");
                continue;
            }
        };
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        out = default_order();
    }
    out
}

async fn fetch_one(p: Provider, track: &Track) -> Option<Lyrics> {
    match p {
        Provider::Unison => better_lyrics(track).await,
        Provider::LrcRed => lrc_red(track).await,
        Provider::Lrclib => lrclib(track).await,
        Provider::SimpMusic => simpmusic(track).await,
        Provider::KuGou => kugou(track).await,
    }
}

/// Best timed lyrics for a track, in caller-specified priority order with a
/// shared time budget. Word-timed TTML (lrc.red) wins over line-timed LRC when
/// available.
pub async fn fetch_lyrics_ordered(
    track: &Track,
    order: &[Provider],
    budget_secs: u64,
) -> Option<Lyrics> {
    let budget = budget_secs.clamp(3, 120);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(budget);
    for p in order {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match tokio::time::timeout(left, fetch_one(*p, track)).await {
            Ok(Some(l)) => return Some(l),
            _ => continue,
        }
    }
    None
}

/// Drop candidates whose text is identical to an earlier one (providers
/// often mirror the same lyrics); priority order is preserved.
pub fn dedupe_candidates(candidates: Vec<Lyrics>) -> Vec<Lyrics> {
    let mut out: Vec<Lyrics> = Vec::new();
    for c in candidates {
        if !out.iter().any(|o| o.text == c.text) {
            out.push(c);
        }
    }
    out
}

/// Fetch from ALL providers in parallel (bounded by the shared budget)
/// and return every distinct result in priority order. Used by the
/// lyrics-source chooser; the first entry is the default.
pub async fn fetch_all_lyrics(track: &Track, order: &[Provider], budget_secs: u64) -> Vec<Lyrics> {
    let budget = std::time::Duration::from_secs(budget_secs.clamp(3, 120));
    let futs = order.iter().map(|p| fetch_one(*p, track));
    let results = tokio::time::timeout(budget, futures::future::join_all(futs)).await;
    let all: Vec<Option<Lyrics>> = results.unwrap_or_default();
    dedupe_candidates(all.into_iter().flatten().collect())
}

/// 11-char YouTube video id (the only track ids the by-id Unison and
/// SimpMusic lookups can use).
fn video_id_like(id: &str) -> Option<String> {
    let id = id.trim();
    if id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(id.to_string())
    } else {
        None
    }
}

/// Build a `Lyrics` from one Unison API `data` entry. Carries the
/// submitter (author + curator URL) and the song page so the required
/// end-of-lyrics credit can be rendered (`attribution_line`).
fn unison_from_data(d: &serde_json::Value) -> Option<Lyrics> {
    let text = d.get("lyrics").and_then(|s| s.as_str())?.trim();
    if text.is_empty() {
        return None;
    }
    let format = match d.get("format").and_then(|s| s.as_str()).unwrap_or("ttml") {
        "lrc" => {
            if parse_lrc(text).is_empty() {
                return None;
            }
            "lrc"
        }
        "plain" => "plain",
        _ => {
            if parse_ttml(text).is_empty() {
                return None;
            }
            "ttml"
        }
    };
    let submitter = d.get("submitter");
    let author = submitter
        .and_then(|s| s.get("displayName"))
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());
    let author_url = submitter
        .and_then(|s| s.get("keyId"))
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|k| format!("https://unison.betterlyrics.org/curator/{k}"));
    let source_url = d
        .get("videoId")
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|v| format!("https://unison.betterlyrics.org/song/{v}"))
        .unwrap_or_else(|| "https://unison.betterlyrics.org".into());
    Some(Lyrics {
        format: format.into(),
        text: text.to_string(),
        author,
        source_url: Some(source_url),
        author_url,
    })
}

async fn unison_get(params: &[(&str, String)]) -> Option<Lyrics> {
    let r = client()
        .get("https://unison.betterlyrics.org/lyrics")
        .query(params)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    if v.get("success").and_then(|b| b.as_bool()) != Some(true) {
        return None;
    }
    unison_from_data(v.get("data")?)
}

/// Unison (Better Lyrics): richest word-timed TTML. Primary API is
/// `unison.betterlyrics.org/lyrics` (by videoId, then song+artist);
/// the legacy BetterLyrics compat endpoints are fallbacks (no submitter
/// metadata there — the credit then links Unison only). Keyless.
pub async fn better_lyrics(track: &Track) -> Option<Lyrics> {
    if track.title.is_empty() {
        return None;
    }
    if let Some(vid) = video_id_like(&track.id) {
        if let Some(l) = unison_get(&[("v", vid)]).await {
            return Some(l);
        }
    }
    if !track.artists.is_empty() {
        let mut q = vec![
            ("song", track.title.clone()),
            ("artist", track.artist_line()),
        ];
        if let Some(a) = track.album.clone().filter(|a| !a.is_empty()) {
            q.push(("album", a));
        }
        if let Some(d) = track.duration_secs {
            q.push(("duration", d.to_string()));
        }
        if let Some(l) = unison_get(&q).await {
            return Some(l);
        }
    }
    // Legacy compat hosts: {lyrics} on the Unison host, {ttml} on the
    // main Better Lyrics API. Neither carries submitter info.
    let mut q = vec![("s", track.title.clone())];
    if !track.artists.is_empty() {
        q.push(("a", track.artist_line()));
    }
    if let Some(a) = track.album.clone().filter(|a| !a.is_empty()) {
        q.push(("al", a));
    }
    if let Some(d) = track.duration_secs {
        q.push(("d", d.to_string()));
    }
    if let Ok(r) = client()
        .get("https://unison.betterlyrics.org/getLyrics")
        .query(&q)
        .send()
        .await
    {
        if r.status().is_success() {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                if let Some(ttml) = v.get("lyrics").and_then(|s| s.as_str()) {
                    if !parse_ttml(ttml).is_empty() {
                        return Some(Lyrics {
                            format: "ttml".into(),
                            text: ttml.to_string(),
                            author: None,
                            source_url: Some("https://unison.betterlyrics.org".into()),
                            author_url: None,
                        });
                    }
                }
            }
        }
    }
    let r = client()
        .get("https://api.betterlyrics.org/getLyrics")
        .query(&q)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    let ttml = v.get("ttml").and_then(|s| s.as_str())?;
    if parse_ttml(ttml).is_empty() {
        return None;
    }
    Some(Lyrics {
        format: "ttml".into(),
        text: ttml.to_string(),
        author: None,
        source_url: Some("https://unison.betterlyrics.org".into()),
        author_url: None,
    })
}

/// One attribution/credit row for the UI: the visible label and its link
/// target. Long URLs stay out of the text (terminal panes truncate them
/// mid-key); the label is what the user sees and clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credit {
    pub text: String,
    pub url: Option<String>,
}

/// Required Unison credit rows (docs.betterlyrics.org/unison): apps
/// showing Unison lyrics must credit Unison (song page link) and the
/// submitter (curator link) at the end of the lyrics, e.g.
/// "Lyrics from Unison" / "submitted by Ciszek". `None` for other sources.
pub fn attribution_rows(l: &Lyrics) -> Option<Vec<Credit>> {
    let source = l.source_url.as_deref()?;
    if !source.starts_with("https://unison.betterlyrics.org") {
        return None;
    }
    let mut rows = vec![Credit {
        text: "Lyrics from Unison".to_string(),
        url: Some(source.to_string()),
    }];
    if let Some(author) = l.author.as_deref().filter(|a| !a.trim().is_empty()) {
        rows.push(Credit {
            text: format!("submitted by {}", author.trim()),
            url: l
                .author_url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(ToString::to_string),
        });
    }
    Some(rows)
}

/// Plain-text form of [`attribution_rows`] (labels only; URLs are links,
/// not text). Used by [`display_text`] and tests.
pub fn attribution_line(l: &Lyrics) -> Option<String> {
    attribution_rows(l).map(|rows| {
        rows.into_iter()
            .map(|r| r.text)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub async fn lrclib(track: &Track) -> Option<Lyrics> {
    let artist = track.artist_line();
    if track.title.is_empty() || track.artists.is_empty() {
        return None;
    }
    let mut q = vec![("track_name", track.title.clone()), ("artist_name", artist)];
    if let Some(a) = track.album.clone() {
        q.push(("album_name", a));
    }
    if let Some(d) = track.duration_secs {
        q.push(("duration", d.to_string()));
    }
    let r = client()
        .get("https://lrclib.net/api/get")
        .query(&q)
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    if v.get("instrumental")
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return Some(Lyrics {
            format: "plain".into(),
            text: "[instrumental]".into(),
            author: Some("lrclib".into()),
            source_url: Some("https://lrclib.net".into()),
            author_url: None,
        });
    }
    if let Some(synced) = v.get("syncedLyrics").and_then(|s| s.as_str()) {
        if !synced.trim().is_empty() {
            return Some(Lyrics {
                format: "lrc".into(),
                text: synced.to_string(),
                author: Some("lrclib".into()),
                source_url: Some("https://lrclib.net".into()),
                author_url: None,
            });
        }
    }
    if let Some(plain) = v.get("plainLyrics").and_then(|s| s.as_str()) {
        if !plain.trim().is_empty() {
            return Some(Lyrics {
                format: "plain".into(),
                text: plain.to_string(),
                author: Some("lrclib".into()),
                source_url: Some("https://lrclib.net".into()),
                author_url: None,
            });
        }
    }
    None
}

pub async fn lrc_red(track: &Track) -> Option<Lyrics> {
    if track.title.is_empty() || track.artists.is_empty() {
        return None;
    }
    // 1) search.json?q=title artist
    let q = format!("{} {}", track.title, track.artist_line());
    let r = client()
        .get("https://lrc.red/search.json")
        .query(&[("q", q)])
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    let hits = v.get("hits")?.as_array()?;
    let want_dur = track.duration_secs.map(|d| d as f64);
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || c.is_whitespace())
            .collect::<String>()
    };
    let want_t = norm(&track.title);
    let want_a = norm(&track.artist_line());
    let mut best: Option<(i32, &serde_json::Value)> = None;
    for h in hits {
        let ht = norm(h.get("title").and_then(|s| s.as_str()).unwrap_or(""));
        let ha = norm(h.get("artist").and_then(|s| s.as_str()).unwrap_or(""));
        let mut score = 0;
        if ht == want_t {
            score += 60;
        } else if ht.contains(&want_t) || want_t.contains(&ht) {
            score += 30;
        }
        if ha.contains(&want_a) || want_a.contains(&ha) {
            score += 40;
        }
        if let (Some(w), Some(hd)) = (want_dur, h.get("duration").and_then(|d| d.as_f64())) {
            if (w - hd).abs() <= 3.0 {
                score += 25;
            } else if (w - hd).abs() > 15.0 {
                score -= 30;
            }
        }
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, h));
        }
    }
    let (_, hit) = best.filter(|(s, _)| *s >= 50)?;
    let isrc = hit.get("isrc")?.as_str()?;
    // 2) Prefer word-timed TTML, fall back to line-timed LRC.
    let ttml_url = format!("https://lrc.red/s/{isrc}.ttml");
    if let Ok(r) = client().get(&ttml_url).send().await {
        if r.status().is_success() {
            if let Ok(text) = r.text().await {
                let lines = parse_ttml(&text);
                if !lines.is_empty() && lines.iter().any(|l| !l.words.is_empty()) {
                    return Some(Lyrics {
                        format: "ttml".into(),
                        text,
                        author: Some("lrc.red".into()),
                        source_url: Some(format!("https://lrc.red/s/{isrc}")),
                        author_url: None,
                    });
                }
            }
        }
    }
    let lrc_url = format!("https://lrc.red/s/{isrc}.lrc");
    let r = client().get(&lrc_url).send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let text = r.text().await.ok()?;
    if text.trim().is_empty() || !text.contains('[') {
        return None;
    }
    Some(Lyrics {
        format: "lrc".into(),
        text,
        author: Some("lrc.red".into()),
        source_url: Some(format!("https://lrc.red/s/{isrc}")),
        author_url: None,
    })
}

/// SimpMusic (ArchiveTune): keyless lyrics by YouTube videoId.
/// `GET api-lyrics.simpmusic.org/v1/<videoId>` → `{data: [{syncedLyrics,
/// plainLyric, durationSeconds, …}]}`; the entry closest in duration to
/// the track wins, synced (LRC) preferred over plain.
pub async fn simpmusic(track: &Track) -> Option<Lyrics> {
    let vid = video_id_like(&track.id)?;
    let r = client()
        .get(format!("https://api-lyrics.simpmusic.org/v1/{vid}"))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    let data = v.get("data").and_then(|d| d.as_array())?;
    if data.is_empty() {
        return None;
    }
    let mut entries: Vec<&serde_json::Value> = data.iter().collect();
    if let Some(want) = track.duration_secs {
        entries.sort_by_key(|e| {
            let d = e
                .get("durationSeconds")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            d.abs_diff(want as u64)
        });
    }
    for e in entries {
        if let Some(synced) = e.get("syncedLyrics").and_then(|s| s.as_str()) {
            if !synced.trim().is_empty() && !parse_lrc(synced).is_empty() {
                return Some(Lyrics {
                    format: "lrc".into(),
                    text: synced.to_string(),
                    author: Some("SimpMusic".into()),
                    source_url: Some("https://api-lyrics.simpmusic.org".into()),
                    author_url: None,
                });
            }
        }
    }
    for e in data.iter() {
        if let Some(plain) = e.get("plainLyric").and_then(|s| s.as_str()) {
            if !plain.trim().is_empty() {
                return Some(Lyrics {
                    format: "plain".into(),
                    text: plain.to_string(),
                    author: Some("SimpMusic".into()),
                    source_url: Some("https://api-lyrics.simpmusic.org".into()),
                    author_url: None,
                });
            }
        }
    }
    None
}

/// KuGou (ArchiveTune/ViMusic lineage): keyless, three hops — song search
/// (mobileservice), lyrics search by hash/keyword (lyrics.kugou.com),
/// then a base64 LRC download. We mirror the Kotlin flow, including the
/// 8 s duration tolerance and credit-line stripping.
pub async fn kugou(track: &Track) -> Option<Lyrics> {
    if track.title.is_empty() || track.artists.is_empty() {
        return None;
    }
    let artist = track.artists.first().cloned().unwrap_or_default();
    let keyword = format!("{} - {}", track.title, artist);
    let want = track.duration_secs;

    // 1) Candidate lyrics id/accesskey: by song hash when a duration-
    //    matching song exists, else by keyword search.
    let mut candidate: Option<(serde_json::Value, String)> = None;
    if let Ok(r) = client()
        .get("https://mobileservice.kugou.com/api/v3/search/song")
        .query(&[
            ("version", "9108"),
            ("plat", "0"),
            ("pagesize", "8"),
            ("showtype", "0"),
            ("keyword", &keyword),
        ])
        .send()
        .await
    {
        if r.status().is_success() {
            if let Ok(v) = r.json::<serde_json::Value>().await {
                if let Some(infos) = v.pointer("/data/info").and_then(|i| i.as_array()) {
                    for info in infos {
                        let dur_ok = match want {
                            None => true,
                            Some(w) => info
                                .get("duration")
                                .and_then(|d| d.as_u64())
                                .map(|d| d.abs_diff(w as u64) <= 8)
                                .unwrap_or(false),
                        };
                        if !dur_ok {
                            continue;
                        }
                        if let Some(hash) = info.get("hash").and_then(|h| h.as_str()) {
                            if let Some(c) = kugou_candidate_by_hash(hash).await {
                                candidate = Some(c);
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    let (id, accesskey) = match candidate {
        Some((idv, key)) => (idv, key),
        None => kugou_candidate_by_keyword(&keyword, want).await?,
    };
    // 2) Download (base64 LRC) and normalize credit lines away.
    let r = client()
        .get("https://lyrics.kugou.com/download")
        .query(&[
            ("fmt", "lrc"),
            ("charset", "utf8"),
            ("client", "pc"),
            ("ver", "1"),
            ("id", &id.to_string()),
            ("accesskey", &accesskey),
        ])
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    let content = v.get("content").and_then(|s| s.as_str())?;
    use base64::Engine as _;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(content)
        .ok()?;
    let text = kugou_normalize(&String::from_utf8_lossy(&decoded));
    if parse_lrc(&text).is_empty() {
        return None;
    }
    Some(Lyrics {
        format: "lrc".into(),
        text,
        author: Some("KuGou".into()),
        source_url: Some("https://lyrics.kugou.com".into()),
        author_url: None,
    })
}

async fn kugou_search(req: reqwest::RequestBuilder) -> Option<(serde_json::Value, String)> {
    let r = req.send().await.ok()?;
    if !r.status().is_success() {
        return None;
    }
    let v: serde_json::Value = r.json().await.ok()?;
    let first = v.get("candidates").and_then(|c| c.as_array())?.first()?;
    Some((
        first.get("id")?.clone(),
        first.get("accesskey")?.as_str()?.to_string(),
    ))
}

async fn kugou_candidate_by_hash(hash: &str) -> Option<(serde_json::Value, String)> {
    kugou_search(client().get("https://lyrics.kugou.com/search").query(&[
        ("ver", "1"),
        ("man", "yes"),
        ("client", "pc"),
        ("hash", hash),
    ]))
    .await
}

async fn kugou_candidate_by_keyword(
    keyword: &str,
    duration: Option<u32>,
) -> Option<(serde_json::Value, String)> {
    let mut req = client().get("https://lyrics.kugou.com/search").query(&[
        ("ver", "1"),
        ("man", "yes"),
        ("client", "pc"),
        ("keyword", keyword),
    ]);
    if let Some(d) = duration {
        req = req.query(&[("duration", (d as u64 * 1000).to_string())]);
    }
    kugou_search(req).await
}

/// Keep only timestamped lines; drop leading/trailing credit lines
/// (`[00:00.00]作词：…` style) like the Kotlin `normalize()`.
fn kugou_normalize(raw: &str) -> String {
    let is_timed = |l: &str| {
        l.starts_with('[') && l.contains(':') && l.split(']').next().is_some_and(|h| h.len() > 1)
    };
    let is_credit = |l: &str| match l.split_once(']') {
        Some((_, rest)) => rest.contains(':') || rest.contains('：'),
        None => false,
    };
    let lines: Vec<&str> = raw.lines().filter(|l| is_timed(l)).collect();
    if lines.is_empty() {
        return String::new();
    }
    let mut lo = 0;
    let tail_limit = lines.len().saturating_sub(31);
    while lo < lines.len() && lo <= tail_limit && is_credit(lines[lo]) {
        lo += 1;
    }
    let mut hi = lines.len();
    while hi > lo && hi > lines.len().saturating_sub(31) && is_credit(lines[hi - 1]) {
        hi -= 1;
    }
    lines[lo..hi].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_plain_line() {
        let lines = parse_lrc("[00:12.00]Hello world\n[00:15.30]Second line");
        assert_eq!(lines.len(), 2);
        assert!((lines[0].time_secs - 12.0).abs() < 0.01);
        assert_eq!(lines[0].text, "Hello world");
        assert!(lines[0].words.is_empty());
    }

    #[test]
    fn lrc_enhanced_word_tags() {
        let lines = parse_lrc("[00:12.00]Hello <00:12.40>beautiful <00:12.90>world");
        assert_eq!(lines.len(), 1);
        let w: Vec<&str> = lines[0].words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(w, vec!["Hello", "beautiful", "world"]);
        assert!((lines[0].words[1].start - 12.40).abs() < 0.01);
        assert!((lines[0].words[0].end - 12.40).abs() < 0.01);
    }

    #[test]
    fn ttml_word_sync_and_backing() {
        let xml = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div>
<p begin="0.000" end="2.906"><span begin="0.000" end="0.458">Is</span> <span begin="0.458" end="0.806">this</span> <span begin="0.806" end="1.224">the</span></p>
<p begin="3.725" end="6.373"><span begin="3.725" end="4.140">Fan</span><span begin="4.140" end="4.800">ta</span><span begin="4.800" end="6.373">sy?</span></p>
<p begin="24.961" end="28.418"><span begin="24.961" end="25.394">I</span> <span begin="25.394" end="25.812">am</span> <span ttm:role="x-bg"><span begin="25.052" end="27.549">(Ooh,</span> <span begin="27.549" end="28.314">poor)</span></span></p>
</div></body></tt>"#;
        let lines = parse_ttml(xml);
        assert_eq!(lines.len(), 3);
        let w: Vec<&str> = lines[0].words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(w, vec!["Is", "this", "the"]);
        // Syllables glued without whitespace merge into one sung word.
        let w2: Vec<&str> = lines[1].words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(w2, vec!["Fantasy?"]);
        assert!((lines[1].words[0].start - 3.725).abs() < 0.01);
        // Backing vocals extracted separately, not in the main line.
        assert_eq!(lines[2].text, "I am");
        assert!(lines[2].backing.as_deref().unwrap().contains("Ooh"));
        // current_word helper.
        assert_eq!(current_word(&lines[0], 0.5).unwrap(), 1);
        assert_eq!(current_word(&lines[0], 0.0).unwrap(), 0);
    }

    #[test]
    fn ttml_turkish_dotted_capital_survives() {
        // 'İ' lowercases to a longer byte sequence; offsets taken from a
        // to_lowercase() copy used to slice the original mid-character
        // (panic) or at the wrong place. Must parse cleanly.
        let xml = "<tt><body><div>\u{130}stanbul <p begin=\"0.000\" end=\"1.000\"><span begin=\"0.000\" end=\"1.000\">merhaba</span></p></div></body></tt>";
        let lines = parse_ttml(xml);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.contains("merhaba"));
    }

    #[test]
    fn ttml_mmss_times() {
        let xml = r#"<tt><body><div><p begin="5:23.075" end="5:24.109"><span begin="5:23.075" end="5:23.458">real</span><span begin="5:23.458" end="5:24.109">ly</span></p></div></body></tt>"#;
        let lines = parse_ttml(xml);
        assert_eq!(lines.len(), 1);
        assert!((lines[0].time_secs - (5.0 * 60.0 + 23.075)).abs() < 0.01);
        assert_eq!(lines[0].words.len(), 1);
        assert_eq!(lines[0].words[0].text, "really");
    }

    #[test]
    fn provider_order_normalization() {
        use super::{normalize_order, Provider};
        // Default priority: unison > lrcred > lrclib > simpmusic > kugou.
        assert_eq!(
            normalize_order(&[]),
            vec![
                Provider::Unison,
                Provider::LrcRed,
                Provider::Lrclib,
                Provider::SimpMusic,
                Provider::KuGou
            ]
        );
        assert_eq!(
            normalize_order(&["SimpMusic".to_string(), "KUGOU".to_string()]),
            vec![Provider::SimpMusic, Provider::KuGou]
        );
        // Case/punctuation insensitive + aliases, deduped, order kept.
        assert_eq!(
            normalize_order(&[
                "LRC.RED".to_string(),
                "lrclib".to_string(),
                "lrclib".to_string(),
                "Unison".to_string(),
                "Better-Lyrics".to_string(),
            ]),
            vec![Provider::LrcRed, Provider::Lrclib, Provider::Unison]
        );
        // Unknown names are skipped; all-unknown falls back to default.
        assert_eq!(
            normalize_order(&["nope".to_string()]),
            vec![
                Provider::Unison,
                Provider::LrcRed,
                Provider::Lrclib,
                Provider::SimpMusic,
                Provider::KuGou
            ]
        );
        assert_eq!(
            normalize_order(&["lrclib".to_string(), "bogus".to_string()]),
            vec![Provider::Lrclib]
        );
    }

    #[test]
    fn unison_credit_line_links_song_and_submitter() {
        // Full Unison API shape: submitter credit is mandatory and must
        // link both the song page and the curator profile.
        let l = Lyrics {
            format: "ttml".into(),
            text: "<tt/>".into(),
            author: Some("boidu".into()),
            source_url: Some("https://unison.betterlyrics.org/song/Ugr4KKK_SqY".into()),
            author_url: Some("https://unison.betterlyrics.org/curator/abc123".into()),
        };
        // Labels are short so a terminal pane never truncates them; the
        // long URL lives on the Credit row as the click target instead.
        assert_eq!(
            attribution_line(&l).as_deref(),
            Some("Lyrics from Unison\nsubmitted by boidu")
        );
        let rows = attribution_rows(&l).expect("Unison attribution rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].text, "Lyrics from Unison");
        assert_eq!(
            rows[0].url.as_deref(),
            Some("https://unison.betterlyrics.org/song/Ugr4KKK_SqY")
        );
        assert_eq!(rows[1].text, "submitted by boidu");
        assert_eq!(
            rows[1].url.as_deref(),
            Some("https://unison.betterlyrics.org/curator/abc123")
        );
        // Legacy response (no submitter): credit links Unison only.
        let legacy = Lyrics {
            author: None,
            author_url: None,
            ..l.clone()
        };
        assert_eq!(
            attribution_line(&legacy).as_deref(),
            Some("Lyrics from Unison")
        );
        let legacy_rows = attribution_rows(&legacy).expect("legacy Unison credit");
        assert_eq!(legacy_rows.len(), 1);
        assert_eq!(legacy_rows[0].text, "Lyrics from Unison");
        // Other sources get no Unison credit.
        let other = Lyrics {
            source_url: Some("https://lrclib.net".into()),
            author_url: None,
            ..l
        };
        assert_eq!(attribution_line(&other), None);
    }

    #[test]
    fn unison_from_data_extracts_submitter_and_format() {
        let ttml = r#"<tt><body><div><p begin="0.000" end="1.000"><span begin="0.000" end="1.000">hi</span></p></div></body></tt>"#;
        let v = serde_json::json!({
            "id": 13529,
            "videoId": "Ugr4KKK_SqY",
            "lyrics": ttml,
            "format": "ttml",
            "submitter": {"displayName": "boidu", "keyId": "abc123"}
        });
        let l = unison_from_data(&v).expect("valid TTML entry");
        assert_eq!(l.format, "ttml");
        assert_eq!(l.author.as_deref(), Some("boidu"));
        assert_eq!(
            l.author_url.as_deref(),
            Some("https://unison.betterlyrics.org/curator/abc123")
        );
        assert_eq!(
            l.source_url.as_deref(),
            Some("https://unison.betterlyrics.org/song/Ugr4KKK_SqY")
        );
        // Garbage entries are rejected, LRC entries pass through as lrc.
        assert!(unison_from_data(&serde_json::json!({"lyrics": "  ", "format": "ttml"})).is_none());
        let lrc = unison_from_data(&serde_json::json!({
            "lyrics": "[00:01.00]hello", "format": "lrc"
        }))
        .expect("valid LRC entry");
        assert_eq!(lrc.format, "lrc");
    }

    #[test]
    fn dedupe_and_preview_and_kugou_normalize() {
        let mk = |text: &str, author: &str| Lyrics {
            format: "plain".into(),
            text: text.into(),
            author: Some(author.into()),
            source_url: None,
            author_url: None,
        };
        let out = dedupe_candidates(vec![mk("a", "x"), mk("a", "y"), mk("b", "z")]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].author.as_deref(), Some("x"));

        let many = mk("l1\n\nl2\nl3\nl4\nl5\nl6", "x");
        let preview = preview_lines(&many);
        assert_eq!(preview, vec!["l1", "l2", "l3", "l4"]);

        let raw = "[00:00.00]作词：Someone\n[00:01.00]first line\n[00:02.00]second line\nnot a timed line\n[00:03.00]编曲：Arranger";
        let cleaned = kugou_normalize(raw);
        assert!(!cleaned.contains("作词") && !cleaned.contains("编曲"));
        assert!(cleaned.contains("first line") && cleaned.contains("second line"));
        assert!(!cleaned.contains("not a timed"));
    }

    #[test]
    fn source_labels() {
        let unison = Lyrics {
            format: "ttml".into(),
            text: "x".into(),
            author: Some("boidu".into()),
            source_url: Some("https://unison.betterlyrics.org/song/v".into()),
            author_url: None,
        };
        assert_eq!(source_label(&unison), "Unison · submitted by boidu");
        let simp = Lyrics {
            source_url: Some("https://api-lyrics.simpmusic.org".into()),
            ..unison.clone()
        };
        assert_eq!(source_label(&simp), "SimpMusic");
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    fn line(text: &str) -> LrcLine {
        LrcLine {
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn display_text_prefers_parsed_lines() {
        let lyrics = crate::core::Lyrics {
            format: "lrc".into(),
            text: "[00:12.00]Hello\n[00:15.00]World".into(),
            ..Default::default()
        };
        let lines = vec![line("Hello"), line("World")];
        assert_eq!(display_text(&lyrics, &lines), "Hello\nWorld");
    }

    #[test]
    fn display_text_strips_raw_lrc_timestamps() {
        let lyrics = crate::core::Lyrics {
            format: "lrc".into(),
            text: "[ar:Artist]\n[00:12.00]Hello <00:12.50>world\n\n\n[00:15.00]Bye".into(),
            ..Default::default()
        };
        let out = display_text(&lyrics, &[]);
        assert_eq!(out, "Hello world\n\nBye");
    }
}
