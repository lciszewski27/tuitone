//! Player-JS extraction and in-process signature/`n` deciphering
//! (NewPipe-style, evaluated in QuickJS).

use super::*;

/// Load the YouTube player JS (`base.js`) the way ArchiveTune's NewPipe
/// helper does: fetch the watch page, find the `base.js` URL, download it.
/// The script yields both the `signatureTimestamp` and the signature/`n`
/// decipher functions, so it is fetched once and cached (see
/// `YtMusic::player_js`).
pub(super) async fn fetch_player_js(http: &reqwest::Client) -> Option<String> {
    let page = http
        .get("https://music.youtube.com/")
        .header(reqwest::header::USER_AGENT, WEB_REMIX_UA)
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let js_path = find_player_js_url(&page)?;
    let js_url = if js_path.starts_with("http") {
        js_path
    } else if js_path.starts_with("//") {
        format!("https:{js_path}")
    } else {
        format!(
            "https://music.youtube.com{}",
            ensure_leading_slash(&js_path)
        )
    };
    http.get(&js_url)
        .header(reqwest::header::USER_AGENT, WEB_REMIX_UA)
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()
}

/// Pull the player JS URL out of the YouTube Music page HTML
/// (`"jsUrl":"/s/player/…/base.js"`).
pub(super) fn find_player_js_url(html: &str) -> Option<String> {
    const RE: &str = r#""jsUrl"\s*:\s*"([^"]+)""#;
    let re = regex::Regex::new(RE).ok()?;
    re.captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

pub(super) fn ensure_leading_slash(p: &str) -> String {
    if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

/// Extract `signatureTimestamp` from the player JS. `base.js` embeds it as
/// `signatureTimestamp:NNNN` (also seen with `=` and with escaped quotes).
pub(super) fn parse_signature_timestamp(js: &str) -> Option<u32> {
    const RE: &str = r#"signatureTimestamp\\?["']?\s*[:=]\s*\\?["']?(\d{4,8})"#;
    let re = regex::Regex::new(RE).ok()?;
    re.captures(js)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
}

/// Extract a balanced `{...}` / `[...]` block starting at byte `start`
/// (which must point at the opening delimiter), skipping string literals
/// and comments. Returns the block text and the index just past it.
/// This is the small parser NewPipe's `YoutubeSignatureUtils` uses to cut
/// individual functions out of the multi-megabyte player script.
pub(super) fn extract_balanced(
    s: &str,
    start: usize,
    open: u8,
    close: u8,
) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.get(start) != Some(&open) {
        return None;
    }
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut esc = false;
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' | b'\'' | b'`' => quote = Some(c),
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i += 2;
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
                continue;
            }
            _ if c == open => depth += 1,
            _ if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some((s[start..=i].to_string(), i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Is the byte before `idx` a non-identifier byte (or string start)?
pub(super) fn ident_boundary_before(s: &str, idx: usize) -> bool {
    s.as_bytes()
        .get(idx.wrapping_sub(1))
        .map(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'$'))
        .unwrap_or(true)
}

/// Slice `function(...){...}` starting at `fn_start`; when the definition
/// is anonymous, wrap it as `var name=function...;` so the snippet is
/// callable by `name` in the same eval.
pub(super) fn function_text_from(
    js: &str,
    fn_start: usize,
    name: &str,
    named: bool,
) -> Option<String> {
    let brace = js[fn_start..].find('{')? + fn_start;
    let (_, end) = extract_balanced(js, brace, b'{', b'}')?;
    let text = &js[fn_start..end];
    if named {
        Some(text.to_string())
    } else {
        Some(format!("var {name}={text};"))
    }
}

/// Find `function NAME(...) {...}` or `NAME = function(...) {...}` in the
/// player JS and return an evaluable snippet defining `name`.
pub(super) fn find_named_function(js: &str, name: &str) -> Option<String> {
    let esc = regex::escape(name);
    if let Ok(re) = regex::Regex::new(&format!(r"function\s+{esc}\s*\(")) {
        for m in re.find_iter(js) {
            if ident_boundary_before(js, m.start()) {
                return function_text_from(js, m.start(), name, true);
            }
        }
    }
    if let Ok(re) = regex::Regex::new(&format!(r"{esc}\s*=\s*function\s*\(")) {
        for m in re.find_iter(js) {
            if ident_boundary_before(js, m.start()) {
                let fpos = js[m.start()..m.end()].find("function")? + m.start();
                return function_text_from(js, fpos, name, false);
            }
        }
    }
    None
}

/// Find `var NAME = {...}` / `NAME = {...}` (or `[...]`) and return an
/// evaluable snippet defining `name`.
pub(super) fn named_block_snippet(js: &str, name: &str, open: char, close: u8) -> Option<String> {
    let esc = regex::escape(name);
    let re = regex::Regex::new(&format!(r"(?:var\s+)?{esc}\s*=\s*\{open}")).ok()?;
    for m in re.find_iter(js) {
        if !ident_boundary_before(js, m.start()) {
            continue;
        }
        let brace = m.end() - 1;
        let (_, end) = extract_balanced(js, brace, open as u8, close)?;
        let text = &js[m.start()..end];
        return Some(if text.starts_with("var") {
            format!("{text};")
        } else {
            format!("var {text};")
        });
    }
    None
}

/// Evaluate a small JS snippet in QuickJS and return its string result.
/// Used only for the extracted signature/`n` functions (pure string
/// transforms), never for whole-page execution.
pub(super) fn eval_js_string(code: &str) -> Option<String> {
    let rt = rquickjs::Runtime::new().ok()?;
    let ctx = rquickjs::Context::full(&rt).ok()?;
    ctx.with(|ctx| ctx.eval::<String, _>(code.as_bytes()).ok())
}

/// Decipher a `signatureCipher` value the way NewPipe does: locate the
/// signature function (`.sig||fn(`), its cipher helper object, evaluate
/// both in QuickJS and call the function on the ciphered signature.
pub(super) fn decipher_signature(js: &str, sig: &str) -> Option<String> {
    let re = regex::Regex::new(r"\.sig\|\|([a-zA-Z0-9_$]+)\(").ok()?;
    let Some(name) = re
        .captures(js)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
    else {
        tracing::debug!("decipher: signature function name not found in player JS");
        return None;
    };
    let Some(fn_snip) = find_named_function(js, &name) else {
        tracing::debug!("decipher: definition of signature function {name} not found");
        return None;
    };
    // First parameter name (skip `a.split(...)`-style calls on it when
    // hunting for the cipher helper object).
    let param_re =
        regex::Regex::new(r"function\s*(?:[a-zA-Z0-9_$]+)?\s*\(\s*([a-zA-Z0-9_$]+)").ok()?;
    let param = param_re
        .captures(&fn_snip)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());
    let mut code = String::new();
    if let Ok(helper_re) = regex::Regex::new(r"([a-zA-Z0-9_$]+)\.[a-zA-Z0-9_$]+\(") {
        for caps in helper_re.captures_iter(&fn_snip) {
            let helper = caps[1].to_string();
            if Some(&helper) != param.as_ref() && helper != name {
                if let Some(obj) = named_block_snippet(js, &helper, '{', b'}') {
                    code.push_str(&obj);
                    code.push('\n');
                    break;
                }
            }
        }
    }
    code.push_str(&fn_snip);
    code.push('\n');
    code.push_str(&format!("{name}({})", serde_json::to_string(sig).ok()?));
    let out = eval_js_string(&code);
    if out.is_none() {
        tracing::debug!("decipher: QuickJS eval of signature function {name} failed");
    }
    out
}

/// Transform the `n` throttling parameter the way yt-dlp/NewPipe do:
/// locate the n-function (`.get("n"))&&(b=fn(` or array form
/// `b=ARR[i](`), extract it, and evaluate it on the current value.
pub(super) fn transform_n(js: &str, n: &str) -> Option<String> {
    let re = regex::Regex::new(r#"\.get\("n"\)\)&&\(b=([a-zA-Z0-9_$]+)(?:\[(\d+)\])?\("#).ok()?;
    let Some(caps) = re.captures(js) else {
        tracing::debug!("decipher: n-function reference not found in player JS");
        return None;
    };
    let name = caps[1].to_string();
    let arg = serde_json::to_string(n).ok()?;
    let code = if let Some(idx) = caps.get(2).and_then(|m| m.as_str().parse::<usize>().ok()) {
        format!(
            "{}\n{name}[{idx}]({arg})",
            named_block_snippet(js, &name, '[', b']')?
        )
    } else {
        format!("{}\n{name}({arg})", find_named_function(js, &name)?)
    };
    let out = eval_js_string(&code);
    if out.is_none() {
        tracing::debug!("decipher: QuickJS eval of n-function {name} failed");
    }
    out
}

/// Container hint from a format MIME type (for the spectrum analyzer
/// and the lavf demuxer choice): googlevideo URLs carry no extension.
pub(super) fn mime_hint(mime: &str) -> Option<String> {
    let m = mime.to_lowercase();
    if m.contains("webm") {
        Some("webm".into())
    } else if m.contains("mp4") {
        Some("m4a".into())
    } else if m.contains("mpeg") {
        Some("mp3".into())
    } else if m.contains("ogg") {
        Some("ogg".into())
    } else if m.contains("flac") {
        Some("flac".into())
    } else if m.contains("opus") {
        Some("opus".into())
    } else {
        None
    }
}

/// Replace the `n` challenge parameter in a googlevideo URL with its
/// transformed value from the player JS. `None` when the URL has no
/// `n` or the transform is unavailable (caller keeps the original).
pub(super) fn rewrite_n(url: &str, js: &str) -> Option<String> {
    let mut u = reqwest::Url::parse(url).ok()?;
    let n_val = u
        .query_pairs()
        .find(|(k, _)| k == "n")
        .map(|(_, v)| v.into_owned())?;
    let transformed = transform_n(js, &n_val)?;
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| k != "n")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut qp = u.query_pairs_mut();
        qp.clear();
        for (k, v) in &kept {
            qp.append_pair(k, v);
        }
        qp.append_pair("n", &transformed);
    }
    Some(u.to_string())
}

/// Build a playable URL from a `signatureCipher` format: decipher `s`,
/// transform `n` (refusing throttled URLs when the transform is
/// unavailable), and append the signature under its `sp` name.
pub(super) fn decipher_format_with_js(js: &str, f: &Value) -> Option<String> {
    let cipher = f["signatureCipher"]
        .as_str()
        .or_else(|| f["cipher"].as_str())?;
    let parsed = reqwest::Url::parse(&format!("https://invalid/?{cipher}")).ok()?;
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let get = |k: &str| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone());
    let sig = decipher_signature(js, &get("s")?)?;
    let sp = get("sp").unwrap_or_else(|| "signature".to_string());
    let base = get("url")?;
    let mut url = reqwest::Url::parse(&base).ok()?;
    let mut kept: Vec<(String, String)> = Vec::new();
    let mut n_val: Option<String> = None;
    for (k, v) in url.query_pairs() {
        if k == "n" {
            n_val = Some(v.into_owned());
        } else {
            kept.push((k.into_owned(), v.into_owned()));
        }
    }
    let transformed_n = match &n_val {
        Some(n) => Some(transform_n(js, n)?),
        None => None,
    };
    {
        let mut qp = url.query_pairs_mut();
        qp.clear();
        for (k, v) in &kept {
            qp.append_pair(k, v);
        }
        if let Some(t) = &transformed_n {
            qp.append_pair("n", t);
        }
        qp.append_pair(&sp, &sig);
    }
    Some(url.to_string())
}
