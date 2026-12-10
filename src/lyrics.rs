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

const UA: &str = "tuitone/0.1 (lyrics; +https://github.com/lciszewski27/tuitone)";

#[derive(Debug, Clone)]
pub struct SynWord {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct LrcLine {
    pub time_secs: f64,
    pub end_secs: Option<f64>,
    pub text: String,
    pub words: Vec<SynWord>,
    /// Backing vocals (`x-bg` in TTML), shown dimmed under the main line.
    pub backing: Option<String>,
    /// Attribution/credit line appended after the sung lyrics (e.g.
    /// Unison's required end credit): rendered dim/gray, never karaoke-
    /// highlighted like a sung line.
    pub credit: bool,
}

impl LrcLine {}

/// Parse LRC / syllable text into timed lines.
/// Supports `[mm:ss.xx]`, `[mm:ss:xx]`, `[mm:ss,xx]`, repeated line tags,
/// metadata tags (`[ti:...]` skipped), and inline `<mm:ss.xx>` word tags
/// (enhanced LRC) which become per-word timings.
pub fn parse_lrc(text: &str) -> Vec<LrcLine> {
    let mut out: Vec<LrcLine> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        // Split the line at every [..] tag; each segment is ( Option<tag>, text ).
        let mut segs: Vec<(Option<String>, String)> = Vec::new();
        let mut rest = line;
        let mut pending: Option<String> = None;
        loop {
            if let Some(open) = rest.find('[') {
                let before = &rest[..open];
                if !before.is_empty() {
                    segs.push((pending.take(), before.to_string()));
                }
                let after_open = &rest[open + 1..];
                if let Some(close) = after_open.find(']') {
                    pending = Some(after_open[..close].to_string());
                    rest = &after_open[close + 1..];
                    continue;
                }
                // Unbalanced bracket: treat the rest as text.
                segs.push((pending.take(), rest.to_string()));
                break;
            } else {
                segs.push((pending.take(), rest.to_string()));
                break;
            }
        }
        // Leading [mm:ss.xx] tags are line timestamps (repeated tags share
        // the same line). The lyric text rides along after the last one.
        let mut line_times: Vec<f64> = Vec::new();
        let mut idx = 0;
        while idx < segs.len() {
            match &segs[idx].0 {
                Some(tag) => match parse_lrc_tag(tag) {
                    Some(t) => {
                        line_times.push(t);
                        idx += 1;
                    }
                    // Metadata tag (`[ti:…]` etc.): not a lyric line.
                    None => break,
                },
                None => break,
            }
        }
        if line_times.is_empty() {
            continue;
        }
        // Metadata / unknown tags (e.g. [ti:title]) carry no lyrics text.
        let mut text_all = segs[idx - 1].1.clone();
        for (_, txt) in segs.iter().skip(idx) {
            text_all.push_str(txt);
        }
        // Word-level tags: inline <mm:ss.xx> inside the lyric text.
        let words = parse_inline_word_tags(&text_all, line_times[0]);
        let text = if words.is_empty() {
            strip_inline_tags(&text_all).trim().to_string()
        } else {
            words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        if text.is_empty() {
            continue;
        }
        for t in line_times {
            out.push(LrcLine {
                time_secs: t,
                end_secs: None,
                text: text.clone(),
                words: words.clone(),
                backing: None,
                credit: false,
            });
        }
    }
    out.sort_by(|a, b| {
        a.time_secs
            .partial_cmp(&b.time_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Word ends + line ends: next start wins, last resort +4 s.
    for i in 0..out.len() {
        let next_start = out.get(i + 1).map(|l| l.time_secs);
        let line = &mut out[i];
        if !line.words.is_empty() {
            for j in 0..line.words.len() {
                let wnext = line.words.get(j + 1).map(|w| w.start);
                line.words[j].end = wnext.or(next_start).unwrap_or(line.words[j].start + 4.0);
            }
            line.end_secs = next_start;
        } else {
            line.end_secs = next_start;
        }
    }
    out
}

/// `[mm:ss.xx]` / `[mm:ss:xx]` / `[mm:ss,xx]` / `[m:ss.xx]` → seconds.
/// Returns None for metadata tags like `ti:title`.
fn parse_lrc_tag(tag: &str) -> Option<f64> {
    let t = tag.trim();
    // Metadata / word-sync / garbage tags.
    if t.is_empty() {
        return None;
    }
    let head = t.chars().take(3).collect::<String>();
    if head.starts_with(|c: char| c.is_ascii_alphabetic())
        && t.contains(':')
        && !t.starts_with(|c: char| c.is_ascii_digit())
    {
        // e.g. `ti:title` — but `12ab` nonsense also lands here; the parse below rejects it.
    }
    // Split mm:ss[.xx]
    let mut parts = t.split(':');
    let min_part = parts.next()?.trim();
    // Reject non-numeric heads (`ti`, `ar`, ...).
    if !min_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let minutes: f64 = min_part.parse().ok()?;
    let sec_part = parts.next()?.trim().replace(',', ".");
    if parts.next().is_some() {
        return None;
    }
    let seconds: f64 = sec_part.parse().ok()?;
    if !seconds.is_finite() || seconds >= 3600.0 {
        return None;
    }
    Some(minutes * 60.0 + seconds)
}

/// Extract `(start, text)` word pairs from inline `<mm:ss.xx>` tags.
/// Returns an empty vec when there are no usable word tags.
fn parse_inline_word_tags(text: &str, line_start: f64) -> Vec<SynWord> {
    // Quick check to avoid work on plain lines.
    if !text.contains('<') {
        return Vec::new();
    }
    let mut pairs: Vec<(f64, String)> = Vec::new();
    let mut rest = text;
    let mut pending: Option<f64> = None;
    let mut buf = String::new();
    // Flush helper inlined via closure-like manual code below.
    loop {
        if let Some(open) = rest.find('<') {
            buf.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            if let Some(close) = after.find('>') {
                let inner = after[..close].trim();
                if let Some(t) = parse_lrc_tag(inner) {
                    // New word starts here: flush previous.
                    if let Some(p) = pending.take() {
                        let w = strip_inline_tags(&buf).trim().to_string();
                        if !w.is_empty() {
                            pairs.push((p, w));
                        }
                    } else if !buf.trim().is_empty() {
                        // Text before the first tag belongs to the line start.
                        let w = strip_inline_tags(&buf).trim().to_string();
                        if !w.is_empty() {
                            pairs.push((line_start, w));
                        }
                    }
                    pending = Some(t);
                    buf.clear();
                    rest = &after[close + 1..];
                    continue;
                }
                // Not a timestamp (e.g. `<b>`): keep literally.
                buf.push('<');
                rest = after;
                continue;
            }
            buf.push_str(rest);
            break;
        } else {
            buf.push_str(rest);
            break;
        }
    }
    if let Some(p) = pending {
        let w = strip_inline_tags(&buf).trim().to_string();
        if !w.is_empty() {
            pairs.push((p, w));
        }
    }
    if pairs.len() < 2 {
        // A single tag is just the line timestamp, not word sync.
        return Vec::new();
    }
    pairs
        .into_iter()
        .map(|(start, text)| SynWord {
            start,
            end: start,
            text,
        })
        .collect()
}

/// Remove any `<...>` markup leftovers from lyric text.
fn strip_inline_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            for c2 in chars.by_ref() {
                if c2 == '>' {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Decode the five XML entities + numeric character references.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    loop {
        if let Some(open) = rest.find('&') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            if let Some(close) = after.find(';') {
                let ent = &after[..close];
                let decoded = match ent {
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" => Some("'".to_string()),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if ent.starts_with('#') => ent[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                if let Some(d) = decoded {
                    out.push_str(&d);
                } else {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
                rest = &after[close + 1..];
                continue;
            }
            out.push_str(rest);
            break;
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

/// Parse a TTML time expression: seconds (`12.34`, `12.34s`),
/// `mm:ss.mmm` and `hh:mm:ss.mmm`.
fn parse_ttml_time(s: &str) -> Option<f64> {
    let mut t = s.trim();
    if t.is_empty() {
        return None;
    }
    // Tick format needs a tick rate we don't know — skip.
    if t.ends_with('t') && !t.ends_with("st") {
        return None;
    }
    t = t.strip_suffix('s').unwrap_or(t).trim();
    if let Some(colon) = t.rfind(':') {
        let (head, tail) = t.split_at(colon);
        let tail = tail[1..].trim();
        let secs: f64 = tail.parse().ok()?;
        if !secs.is_finite() {
            return None;
        }
        if let Some(colon2) = head.rfind(':') {
            let (hh, mm) = head.split_at(colon2);
            let h: f64 = hh.trim().parse().ok()?;
            let m: f64 = mm[1..].trim().parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + secs)
        } else {
            let m: f64 = head.trim().parse().ok()?;
            Some(m * 60.0 + secs)
        }
    } else {
        let v: f64 = t.parse().ok()?;
        if v.is_finite() && v >= 0.0 {
            Some(v)
        } else {
            None
        }
    }
}

fn parse_attr(tag: &str, name: &str) -> Option<String> {
    // Matches name="..." or name='...' with a word boundary before the name
    // (namespaces allowed: `ttm:role` matches `role`).
    let mut search = tag;
    loop {
        let pos = search.find(name)?;
        let ok_before = pos == 0
            || !matches!(
                search.as_bytes()[pos - 1],
                b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'_' | b'.'
            );
        let after = search[pos + name.len()..].trim_start();
        search = &search[pos + name.len()..];
        if !ok_before || !after.starts_with('=') {
            continue;
        }
        let rest = after[1..].trim_start();
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let inner = &rest[1..];
        return inner.find(quote).map(|e| inner[..e].to_string());
    }
}

/// One timed syllable part of a `<p>`, with its separator info.
struct TtmlPart {
    start: Option<f64>,
    end: Option<f64>,
    text: String,
    bg: bool,
}

/// ASCII case-insensitive search returning an offset into `haystack`.
/// Unlike searching a `to_lowercase()` copy (whose byte indices shift
/// for characters like `İ` whose lowercase form is longer), the offset
/// is always valid for the original string: matches start/end at ASCII
/// bytes, which are char boundaries in UTF-8.
fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn rfind_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).rposition(|w| w.eq_ignore_ascii_case(n))
}

/// Collect timed parts of a `<p>` body, recursing one level for
/// backing-vocal spans (`x-bg` role).
fn collect_ttml_parts(body: &str, bg: bool, out: &mut Vec<TtmlPart>, depth: usize) {
    // Deeply nested spans in hostile TTML must not overflow the stack
    // (this runs on the UI thread; a stack overflow aborts the process).
    if depth > 64 {
        return;
    }
    let mut rest = body;
    loop {
        let Some(open) = rest.find('<') else {
            if !rest.trim().is_empty() {
                out.push(TtmlPart {
                    start: None,
                    end: None,
                    text: rest.to_string(),
                    bg,
                });
            }
            break;
        };
        let before = &rest[..open];
        // Whitespace-only text still matters: it separates sung words.
        if !before.is_empty() {
            out.push(TtmlPart {
                start: None,
                end: None,
                text: before.to_string(),
                bg,
            });
        }
        let after = &rest[open + 1..];
        // Skip comments / processing instructions.
        if after.starts_with("!--") {
            if let Some(end) = after.find("-->") {
                rest = &after[end + 3..];
                continue;
            }
            break;
        }
        if after.starts_with('?') {
            if let Some(end) = after.find("?>") {
                rest = &after[end + 2..];
                continue;
            }
            break;
        }
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let tag = &after[..tag_end];
        let is_close = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split([' ', '\t', '\n', '\r', '/'])
            .next()
            .unwrap_or("")
            .to_lowercase();
        let self_closing = tag.trim_end().ends_with('/');
        rest = &after[tag_end + 1..];
        if name == "br" {
            out.push(TtmlPart {
                start: None,
                end: None,
                text: " ".into(),
                bg,
            });
            continue;
        }
        if is_close {
            // End of our nesting level (handled by the caller via depth).
            out.push(TtmlPart {
                start: None,
                end: None,
                text: String::new(),
                bg,
            });
            // Signal close with an empty marker the caller interprets.
            out.last_mut().unwrap().text = "\u{0}POP\u{0}".to_string();
            continue;
        }
        if name == "span" {
            let role = parse_attr(tag, "role").unwrap_or_default();
            let is_bg = bg || role.contains("x-bg") || role.contains("bg");
            let begin = parse_attr(tag, "begin")
                .as_deref()
                .and_then(parse_ttml_time);
            let end = parse_attr(tag, "end").as_deref().and_then(parse_ttml_time);
            if self_closing {
                continue;
            }
            // Gather inner content up to the matching </span> (depth-aware,
            // so nested backing-vocal spans are handled).
            let mut depth = 1usize;
            let mut idx = 0usize;
            let mut inner_end: Option<usize> = None;
            while idx < rest.len() {
                let rel = match rest[idx..].find('<') {
                    Some(r) => r,
                    None => break,
                };
                let o = idx + rel;
                let after = &rest[o + 1..];
                let te = match after.find('>') {
                    Some(t) => t,
                    None => break,
                };
                let tg = &after[..te];
                let nm = tg
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_lowercase();
                let is_close = tg.starts_with('/');
                let is_self = tg.trim_end().ends_with('/') && !is_close;
                idx = o + 1 + te + 1;
                if nm == "span" && !is_self {
                    if is_close {
                        depth -= 1;
                        if depth == 0 {
                            inner_end = Some(o);
                            break;
                        }
                    } else {
                        depth += 1;
                    }
                }
            }
            let (inner, rest_after) = match inner_end {
                Some(e) => (rest[..e].to_string(), &rest[idx..]),
                None => (rest.to_string(), ""),
            };
            rest = rest_after;
            if inner.contains('<') {
                // Nested spans (e.g. backing vocals wrapping timed spans).
                collect_ttml_parts(&inner, is_bg, out, depth + 1);
            } else {
                let text = decode_entities(&inner);
                if !text.is_empty() || begin.is_some() {
                    out.push(TtmlPart {
                        start: begin,
                        end,
                        text,
                        bg: is_bg,
                    });
                }
            }
            continue;
        }
        // Unknown element: descend into it (covers div/p nesting if reused).
        if !self_closing {
            // Find matching close tag roughly: scan for </name>.
            let close_tag = format!("</{name}");
            if let Some(pos) = find_ascii_ci(rest, &close_tag) {
                if let Some(end) = rest[pos..].find('>') {
                    let inner = rest[..pos].to_string();
                    collect_ttml_parts(&inner, bg, out, depth + 1);
                    rest = &rest[pos + end + 1..];
                    continue;
                }
            }
        }
    }
}

/// Parse Apple/lrc.red-style timed TTML into lines with word timings.
/// Syllable `<span>`s glued without whitespace merge into one word
/// (`fan`+`ta`+`sy?` → `fantasy?`); `x-bg` spans become backing vocals.
pub fn parse_ttml(xml: &str) -> Vec<LrcLine> {
    // Remote/module-supplied TTML is unbounded by construction; real
    // lyric files are far below this. Reject absurd inputs up front.
    if xml.len() > 4 * 1024 * 1024 {
        return Vec::new();
    }
    let Some(body_open) = xml.find("<body") else {
        return Vec::new();
    };
    let Some(tag_end) = xml[body_open..].find('>') else {
        return Vec::new();
    };
    let mut rest = &xml[body_open + tag_end + 1..];
    if let Some(end) = rfind_ascii_ci(rest, "</body>") {
        rest = &rest[..end];
    }
    let mut out = Vec::new();
    // Iterate top-level <p> elements.
    let mut scan = rest;
    while let Some(p_open) = find_ascii_ci(scan, "<p") {
        // Make sure it is really a <p> tag (not e.g. <param>).
        let after_p = &scan[p_open + 2..];
        let next_ch = after_p.chars().next().unwrap_or(' ');
        if next_ch != ' '
            && next_ch != '\t'
            && next_ch != '\n'
            && next_ch != '\r'
            && next_ch != '>'
            && next_ch != '/'
        {
            scan = after_p;
            continue;
        }
        let Some(tag_end_rel) = after_p.find('>') else {
            break;
        };
        let tag = &after_p[..tag_end_rel];
        let p_begin = parse_attr(&format!("<p{tag}>"), "begin")
            .as_deref()
            .and_then(parse_ttml_time);
        let p_end = parse_attr(&format!("<p{tag}>"), "end")
            .as_deref()
            .and_then(parse_ttml_time);
        let mut inner = &after_p[tag_end_rel + 1..];
        // Find matching </p> (no nested <p> in practice).
        let Some(p_close) = find_ascii_ci(inner, "</p>") else {
            break;
        };
        let p_body = &inner[..p_close];
        inner = &inner[p_close + 4..];
        scan = inner;

        // Collect parts (POP markers delimit one nesting level — here unused).
        let mut parts: Vec<TtmlPart> = Vec::new();
        collect_ttml_parts(p_body, false, &mut parts, 0);

        let mut words: Vec<SynWord> = Vec::new();
        let mut backing_bits: Vec<String> = Vec::new();
        let mut cur_text = String::new();
        let mut cur_start: Option<f64> = None;
        let mut cur_end: Option<f64> = None;
        let mut pending_space = true; // start of line behaves like a boundary
        let mut line_text = String::new();

        let flush_word = |cur_text: &mut String,
                          cur_start: &mut Option<f64>,
                          cur_end: &mut Option<f64>,
                          words: &mut Vec<SynWord>| {
            let t = decode_entities(cur_text).trim().to_string();
            if !t.is_empty() {
                if let Some(s) = *cur_start {
                    words.push(SynWord {
                        start: s,
                        end: cur_end.unwrap_or(s),
                        text: t.clone(),
                    });
                }
            }
            cur_text.clear();
            *cur_start = None;
            *cur_end = None;
        };

        for part in &parts {
            if part.text.contains('\u{0}') {
                continue; // nesting marker, no text contribution
            }
            if part.bg {
                let b = decode_entities(&part.text)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !b.is_empty() {
                    backing_bits.push(b);
                }
                continue;
            }
            match (part.start, part.text.trim().is_empty()) {
                (Some(_), true) => {
                    // Whitespace-only timed span: separator.
                    flush_word(&mut cur_text, &mut cur_start, &mut cur_end, &mut words);
                    pending_space = true;
                    line_text.push(' ');
                }
                (Some(s), false) => {
                    if pending_space && !cur_text.trim().is_empty() {
                        flush_word(&mut cur_text, &mut cur_start, &mut cur_end, &mut words);
                    }
                    if cur_start.is_none() {
                        cur_start = Some(s);
                    }
                    cur_end = part.end.or(cur_end);
                    cur_text.push_str(&part.text);
                    pending_space = false;
                    line_text.push_str(&part.text);
                }
                (None, false) => {
                    // Untimed text: separator if blank, else glue.
                    if part.text.trim().is_empty() {
                        flush_word(&mut cur_text, &mut cur_start, &mut cur_end, &mut words);
                        pending_space = true;
                        line_text.push(' ');
                    } else {
                        if cur_start.is_none() {
                            cur_start = p_begin;
                        }
                        cur_text.push_str(&part.text);
                        line_text.push_str(&part.text);
                    }
                }
                (None, true) => {
                    flush_word(&mut cur_text, &mut cur_start, &mut cur_end, &mut words);
                    pending_space = true;
                    line_text.push(' ');
                }
            }
        }
        flush_word(&mut cur_text, &mut cur_start, &mut cur_end, &mut words);

        let text = line_text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        let start = words.first().map(|w| w.start).or(p_begin).unwrap_or(0.0);
        let end = words.last().map(|w| w.end).or(p_end);
        // Repair word ends: each word lasts until the next starts.
        for j in 0..words.len() {
            let nxt = words.get(j + 1).map(|w| w.start);
            if let Some(end) = nxt {
                words[j].end = end;
            } else if let Some(e) = end {
                words[j].end = e.max(words[j].start);
            }
        }
        let backing = if backing_bits.is_empty() {
            None
        } else {
            Some(backing_bits.join(" "))
        };
        out.push(LrcLine {
            time_secs: start,
            end_secs: end,
            text,
            words,
            backing,
            credit: false,
        });
    }
    out.sort_by(|a, b| {
        a.time_secs
            .partial_cmp(&b.time_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.retain(|l| !l.text.is_empty());
    out
}

/// Index of the line that should be highlighted at `pos_secs`.
/// Human-readable lyrics for panes that do not sync-scroll (Queue, plain
/// fallback on Now Playing): prefers parsed timed lines, otherwise strips
/// LRC `[mm:ss.xx]` / inline `<mm:ss.xx>` tags and collapses blank runs.
pub fn display_text(lyrics: &crate::core::Lyrics, lines: &[LrcLine]) -> String {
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
    let body = cleaned.trim().to_string();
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

/// Required Unison credit line (docs.betterlyrics.org/unison): apps
/// showing Unison lyrics must credit Unison (song page link) and the
/// submitter (curator link) at the end of the lyrics, e.g.
/// "Lyrics from Unison · submitted by boidu". `None` for other sources.
pub fn attribution_line(l: &Lyrics) -> Option<String> {
    let source = l.source_url.as_deref()?;
    if !source.starts_with("https://unison.betterlyrics.org") {
        return None;
    }
    // Two lines: the combined credit does not fit terminal widths, and
    // the submitter line deserves its own row.
    let mut credit = format!("Lyrics from Unison — {source}");
    if let Some(author) = l.author.as_deref().filter(|a| !a.trim().is_empty()) {
        credit.push_str(&format!("\nsubmitted by {author}"));
        if let Some(url) = l.author_url.as_deref().filter(|u| !u.trim().is_empty()) {
            credit.push_str(&format!(" ({url})"));
        }
    }
    Some(credit)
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
        assert_eq!(
            attribution_line(&l).as_deref(),
            Some(
                "Lyrics from Unison — https://unison.betterlyrics.org/song/Ugr4KKK_SqY\n\
                 submitted by boidu (https://unison.betterlyrics.org/curator/abc123)"
            )
        );
        // Legacy response (no submitter): credit links Unison only.
        let legacy = Lyrics {
            author: None,
            author_url: None,
            ..l.clone()
        };
        assert_eq!(
            attribution_line(&legacy).as_deref(),
            Some("Lyrics from Unison — https://unison.betterlyrics.org/song/Ugr4KKK_SqY")
        );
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
