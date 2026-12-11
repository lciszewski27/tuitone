//! Login-cookie parsing and SAPISIDHASH auth helpers.

use super::*;
use anyhow::Result;

/// First non-empty value of a cookie by name (case-insensitive).
pub(super) fn cookie_value<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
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
pub(super) fn cookie_sapisid(cookie: &str) -> Option<&str> {
    const NAMES: [&str; 3] = ["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"];
    NAMES.iter().find_map(|n| cookie_value(cookie, n))
}

pub(super) fn cookie_auth_ready(cookie: &str) -> bool {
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
pub(super) fn percent_decode(s: &str) -> String {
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
pub(super) fn page_id_from_data_sync_id(data_sync_id: &str) -> Option<String> {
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
pub(super) fn sapisid_hash(sapisid: &str, ts: u64) -> String {
    let mut sha = Sha1::new();
    sha.update(format!("{ts} {sapisid} https://music.youtube.com"));
    hex::encode(sha.finalize())
}
