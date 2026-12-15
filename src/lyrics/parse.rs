//! Synced-lyrics parsing: LRC (line + inline word tags) and TTML
//! (word timings, syllables, backing vocals). Pure functions, no I/O.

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
    /// Click target for a credit line (service page / submitter profile).
    /// The label is what the user sees; the long URL stays out of the
    /// lyrics text so it cannot truncate the pane.
    pub link: Option<String>,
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
                link: None,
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
pub(super) fn strip_inline_tags(s: &str) -> String {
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
            link: None,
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
