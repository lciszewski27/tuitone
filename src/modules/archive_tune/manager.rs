//! Module management: installing `.arch` files, settings, priorities.

use super::package::{load_arch, InstalledModule};
use crate::core::{Lyrics, StreamInfo, Track};
use crate::modules::runtime::{JsModule, SongContext};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

#[allow(dead_code)]
pub struct ModuleManager {
    dir: PathBuf,
    pub modules: Vec<InstalledModule>,
    /// Broken `.arch` files encountered during `load_from_disk` (`(filename, error)`).
    pub load_errors: Vec<(String, String)>,
    /// Per-module enable/disable overrides, persisted as `<id>.disabled`.
    /// `InstalledModule::enabled` stays the package default so the marker can
    /// outlive reloads without rewriting the archive settings file.
    disabled: std::sync::Mutex<HashSet<String>>,
    /// Optional catalog (registry) sha256 / URL
    pub catalog_url: Option<String>,
}

#[allow(dead_code)]
impl ModuleManager {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            modules: Vec::new(),
            load_errors: Vec::new(),
            disabled: std::sync::Mutex::new(HashSet::new()),
            catalog_url: None,
        }
    }

    pub fn load_from_disk(&mut self) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        self.modules.clear();
        self.load_errors.clear();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|e| e == "arch").unwrap_or(false))
            .collect();
        files.sort();
        for f in files {
            match load_arch(&f) {
                Ok(mut m) => {
                    // Override with user-saved setting values
                    if let Ok(saved) = self.read_settings(&m.manifest.module.id) {
                        for (k, v) in saved {
                            m.settings_values.insert(k, v);
                        }
                    }
                    self.modules.push(m);
                }
                Err(e) => {
                    let name = f
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| f.display().to_string());
                    let msg = format!("{e:#}");
                    tracing::warn!("skipping broken module {name}: {msg}");
                    self.load_errors.push((name, msg));
                }
            }
        }
        // Per-module enable/disable markers live next to the `.arch` files.
        let mut disabled = HashSet::new();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(id) = name.strip_suffix(".disabled") {
                    if !id.is_empty() {
                        disabled.insert(id.to_string());
                    }
                }
            }
        }
        if let Ok(mut set) = self.disabled.lock() {
            *set = disabled;
        }
        self.sort();
        Ok(())
    }

    fn sort(&mut self) {
        self.modules.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then(a.manifest.module.id.cmp(&b.manifest.module.id))
        });
    }

    fn settings_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.settings.json"))
    }

    fn storage_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.storage.json"))
    }

    fn disabled_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.disabled"))
    }

    fn read_settings(&self, id: &str) -> Result<HashMap<String, serde_json::Value>> {
        let p = self.settings_path(id);
        if !p.exists() {
            return Ok(HashMap::new());
        }
        let v: HashMap<String, serde_json::Value> =
            serde_json::from_str(&std::fs::read_to_string(&p)?)?;
        Ok(v)
    }

    pub fn set_setting(&mut self, id: &str, key: &str, value: serde_json::Value) -> Result<()> {
        let settings_path = self.settings_path(id);
        let m = self
            .modules
            .iter_mut()
            .find(|m| m.id() == id)
            .context("module not found")?;
        m.settings_values.insert(key.to_string(), value);
        // Settings files hold API tokens/secrets: owner-only on Unix.
        crate::config::write_private(
            &settings_path,
            &serde_json::to_string_pretty(&m.settings_values)?,
        )?;
        Ok(())
    }

    /// Whether a module participates in resolution. Combines the package default
    /// with the per-module `<id>.disabled` marker.
    pub fn is_enabled(&self, m: &InstalledModule) -> bool {
        if !m.enabled {
            return false;
        }
        self.disabled
            .lock()
            .map(|set| !set.contains(m.id()))
            .unwrap_or(true)
    }

    /// Enable/disable one module and persist the choice next to its `.arch`.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        if !self.modules.iter().any(|m| m.id() == id) {
            anyhow::bail!("module not found: {id}");
        }
        let path = self.disabled_path(id);
        if enabled {
            if path.exists() {
                std::fs::remove_file(&path)
                    .with_context(|| format!("cannot remove {}", path.display()))?;
            }
        } else {
            std::fs::write(&path, b"")
                .with_context(|| format!("cannot create {}", path.display()))?;
        }
        if let Ok(mut set) = self.disabled.lock() {
            if enabled {
                set.remove(id);
            } else {
                set.insert(id.to_string());
            }
        }
        Ok(())
    }

    pub fn install_file(&mut self, src: &std::path::Path) -> Result<String> {
        let m = load_arch(src)?;
        m.manifest.validate()?;
        // Verify JS exports vs declared capabilities
        let js = JsModule::new(m.provider_js.clone(), m.settings_values.clone());
        let exports = js.exports()?;
        verify_capabilities(&m, &exports)?;
        let dst = self.dir.join(format!("{}.arch", m.manifest.module.id));
        std::fs::copy(src, &dst)?;
        let id = m.manifest.module.id.clone();
        self.load_from_disk()?;
        Ok(id)
    }

    pub fn install_bytes(&mut self, bytes: &[u8], filename_hint: &str) -> Result<String> {
        let m = super::package::load_arch_bytes(bytes, None)?;
        m.manifest.validate()?;
        let js = JsModule::new(m.provider_js.clone(), m.settings_values.clone());
        let exports = js.exports()?;
        verify_capabilities(&m, &exports)?;
        let safe = filename_hint
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let dst = self.dir.join(format!("{}_{}", m.manifest.module.id, safe));
        std::fs::write(&dst, bytes)?;
        let id = m.manifest.module.id.clone();
        self.load_from_disk()?;
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.modules.retain(|m| m.id() != id);
        if let Ok(mut set) = self.disabled.lock() {
            set.remove(id);
        }
        for p in [
            self.dir.join(format!("{id}.arch")),
            self.settings_path(id),
            self.storage_path(id),
            self.disabled_path(id),
        ] {
            let _ = std::fs::remove_file(p);
        }
        // Also remove files installed via install_bytes
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with(&format!("{id}_")) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ModuleAttempt {
    pub module_id: String,
    pub ok: bool,
    pub detail: String,
    /// Sanitized stream URL preview (scheme + host/path, truncated).
    /// Set when resolution succeeded.
    pub url_preview: Option<String>,
}

/// Failure stage of one module resolution, with a user-facing message
/// (sanitized — never includes credentials or full URLs).
enum ResolveFailure {
    Search(String),
    NoMatch {
        candidates: usize,
        best_score: Option<i32>,
    },
    NoId,
    Stream(String),
    Parse(String),
}

impl ResolveFailure {
    fn message(self) -> String {
        match self {
            ResolveFailure::Search(e) => format!("search failed: {e}"),
            ResolveFailure::NoMatch { candidates: 0, .. } => "search returned no tracks".into(),
            ResolveFailure::NoMatch {
                candidates,
                best_score,
            } => format!(
                "no match among {candidates} candidate(s){}",
                best_score
                    .map(|s| format!(" (best score {s}/140, need 40)"))
                    .unwrap_or_default()
            ),
            ResolveFailure::NoId => "matched track has no id".into(),
            ResolveFailure::Stream(e) => format!("stream failed: {e}"),
            ResolveFailure::Parse(e) => format!("bad stream data: {e}"),
        }
    }
}

/// Scrub anything secret-looking from a message shown to the user or logs.
fn sanitize(msg: &str) -> String {
    let mut s: String = msg.chars().take(200).collect();
    s = s.replace(['\n', '\r'], " ");
    // Mask key=value / "key":"value" pairs for known-sensitive keys.
    let lower = s.to_lowercase();
    for key in [
        "access_token",
        "refresh_token",
        "api_token",
        "auth_token",
        "id_token",
        "client_secret",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "password",
        "secret",
        "token",
    ] {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(key) {
            let abs = from + rel;
            let bytes = s.as_bytes();
            // Value starts after `key`, optional quotes/colon/equals.
            let mut i = abs + key.len();
            let b = bytes;
            while i < b.len()
                && (b[i] == b'"' || b[i] == b'\'' || b[i] == b':' || b[i] == b'=' || b[i] == b' ')
            {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                i += 1; // opening quote consumed; value runs to closing quote
                let q = b[i - 1];
                let mut j = i;
                while j < b.len() && b[j] != q {
                    j += 1;
                }
                if j < b.len() {
                    j += 1; // include closing quote
                }
                s.replace_range(i - 1..j.min(s.len()), "\"***\"");
                from = abs + key.len() + 7;
            } else {
                let mut j = i;
                while j < b.len() && !b" \t\"',;&".contains(&b[j]) {
                    j += 1;
                }
                if j > i {
                    s.replace_range(i..j.min(s.len()), "***");
                    from = i + 3;
                } else {
                    from = abs + key.len();
                }
            }
            if from >= s.len() {
                break;
            }
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn missing_settings(m: &InstalledModule) -> Vec<String> {
    let eff = m.effective_settings();
    m.manifest
        .module
        .settings
        .iter()
        .filter(|(k, d)| {
            d.required
                && match eff.get(*k) {
                    None | Some(serde_json::Value::Null) => true,
                    Some(serde_json::Value::String(s)) => s.trim().is_empty(),
                    _ => false,
                }
        })
        .map(|(k, _)| k.clone())
        .collect()
}

fn has_audio_caps(m: &InstalledModule) -> bool {
    let caps = &m.manifest.module.capabilities;
    caps.contains(&"searchTracks".to_string())
        && (caps.contains(&"getTrackStreamUrl".to_string())
            || caps.contains(&"download".to_string()))
}

/// Check declared capabilities against the script's exports. ArchiveTune
/// extension packages declare `getTrackStreamUrl` but export `download`; the
/// runtime adapter supplies the former.
pub fn verify_capabilities(m: &InstalledModule, exports: &[String]) -> Result<()> {
    // Extensions may omit `runtime: extension`; detect the adapter shape from
    // the exports as well so `getTrackStreamUrl` can be satisfied by `download`.
    let extension = m.is_extension()
        || (exports.iter().any(|e| e == "download")
            && !exports.iter().any(|e| e == "getTrackStreamUrl"));
    for cap in &m.manifest.module.capabilities {
        let ok = exports.contains(cap)
            || (extension && cap == "getTrackStreamUrl" && exports.iter().any(|e| e == "download"));
        if !ok {
            anyhow::bail!(
                "provider.js does not export declared capability `{cap}` (exports: {})",
                exports.join(", ")
            );
        }
    }
    Ok(())
}

/// Resolve one module (no enabled-filter). Returns stream + failure note
/// (empty string on success).
async fn resolve_one(
    m: &InstalledModule,
    song: &SongContext,
    query: &str,
    storage_path: Option<PathBuf>,
) -> (Option<StreamInfo>, String) {
    if !has_audio_caps(m) {
        return (
            None,
            "no audio capabilities (needs searchTracks + getTrackStreamUrl/download)".into(),
        );
    }
    let missing = missing_settings(m);
    if !missing.is_empty() {
        return (
            None,
            format!("missing required settings: {}", missing.join(", ")),
        );
    }
    let js = JsModule::with_storage(m.provider_js.clone(), m.effective_settings(), storage_path);
    let quality = m.quality();
    let mid = m.id().to_string();
    let mid2 = mid.clone();
    let song_c = song.clone();
    let query_c = query.to_string();
    let res = tokio::task::spawn_blocking(move || -> Result<StreamInfo, ResolveFailure> {
        let found = js
            .search_tracks(&query_c, 10, &song_c)
            .map_err(|e| ResolveFailure::Search(sanitize(&format!("{e:#}"))))?;
        if found.is_empty() {
            return Err(ResolveFailure::NoMatch {
                candidates: 0,
                best_score: None,
            });
        }
        let (best, score) = pick_best_scored(&found, &song_c);
        let Some(best) = best else {
            return Err(ResolveFailure::NoMatch {
                candidates: found.len(),
                best_score: Some(score),
            });
        };
        let tid = best
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or(ResolveFailure::NoId)?;
        let stream = js
            .stream_url(tid, &quality, &song_c, &best)
            .map_err(|e| ResolveFailure::Stream(sanitize(&format!("{e:#}"))))?;
        parse_stream(&stream, &mid2).map_err(|e| ResolveFailure::Parse(sanitize(&format!("{e:#}"))))
    })
    .await;
    match res {
        Ok(Ok(info)) => (Some(info), String::new()),
        Ok(Err(f)) => {
            let msg = f.message();
            tracing::debug!("module {mid} could not resolve audio: {msg}");
            (None, msg)
        }
        Err(e) => {
            tracing::debug!("module {mid} task failed: {e}");
            (None, format!("internal task error: {e}"))
        }
    }
}

impl ModuleManager {
    /// Try to resolve audio through modules in priority order.
    /// Returns the winning (module_id, StreamInfo) plus a per-module attempt
    /// log so callers can explain *why* a module was skipped.
    pub async fn resolve_via_modules(
        &self,
        track: &Track,
    ) -> (Option<(String, StreamInfo)>, Vec<ModuleAttempt>) {
        let song = SongContext::from_track(track);
        let query = track.module_query();
        let mut attempts = Vec::new();
        for m in self.modules.iter().filter(|m| self.is_enabled(m)) {
            let sp = Some(self.storage_path(m.id()));
            let (opt, note) = resolve_one(m, &song, &query, sp).await;
            let mid = m.id().to_string();
            match opt {
                Some(info) => {
                    attempts.push(ModuleAttempt {
                        module_id: mid.clone(),
                        ok: true,
                        detail: "ok".into(),
                        url_preview: None,
                    });
                    return (Some((mid, info)), attempts);
                }
                None => attempts.push(ModuleAttempt {
                    module_id: mid,
                    ok: false,
                    detail: note,
                    url_preview: None,
                }),
            }
        }
        (None, attempts)
    }

    /// Diagnose every installed module for a track (ignores the enabled
    /// flag, but reports it). Used by `tuitone module-resolve`.
    pub async fn diagnose(&self, track: &Track) -> Vec<ModuleAttempt> {
        let song = SongContext::from_track(track);
        let query = track.module_query();
        let mut out = Vec::new();
        for m in self.modules.iter() {
            let sp = Some(self.storage_path(m.id()));
            let (opt, mut note) = resolve_one(m, &song, &query, sp).await;
            let url_preview = opt.as_ref().map(|info| {
                let u = sanitize(&info.url);
                if u.len() > 120 {
                    // Char-boundary-safe truncation (byte slicing panics
                    // when wchar/multibyte lands at the cut).
                    format!("{}…", u.chars().take(117).collect::<String>())
                } else {
                    u
                }
            });
            if !self.is_enabled(m) {
                note = format!("(disabled) {note}");
            }
            out.push(ModuleAttempt {
                module_id: m.id().to_string(),
                ok: opt.is_some(),
                detail: if opt.is_some() { "ok".into() } else { note },
                url_preview,
            });
        }
        out
    }

    pub async fn lyrics_via_modules(&self, track: &Track) -> Option<Lyrics> {
        let song = SongContext::from_track(track);
        for m in self.modules.iter().filter(|m| self.is_enabled(m)) {
            if !m
                .manifest
                .module
                .capabilities
                .contains(&"getLyrics".to_string())
            {
                continue;
            }
            let js = JsModule::with_storage(
                m.provider_js.clone(),
                m.effective_settings(),
                Some(self.storage_path(m.id())),
            );
            let song_c = song.clone();
            let r = tokio::task::spawn_blocking(move || js.lyrics(&song_c)).await;
            if let Ok(Ok(Some(v))) = r {
                if let Some(l) = parse_lyrics(&v) {
                    return Some(l);
                }
            }
        }
        None
    }
}

/// Simple matcher in the ArchiveTune spirit: penalize title/artist mismatch and live/remix/cover markers.
/// Returns the accepted track plus the best raw score (for diagnostics).
fn pick_best_scored(
    found: &[serde_json::Value],
    song: &SongContext,
) -> (Option<serde_json::Value>, i32) {
    let norm = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || c.is_whitespace())
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let want_t = norm(&song.title);
    let want_a = norm(&song.artist);
    let mut best: Option<(i32, serde_json::Value)> = None;
    for t in found {
        let title = t
            .get("title")
            .or_else(|| t.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let artists: String = if let Some(a) = t.get("artists") {
            if let Some(arr) = a.as_array() {
                arr.iter()
                    .map(|x| {
                        x.as_str()
                            .map(|s| s.to_string())
                            .or_else(|| {
                                x.get("name")
                                    .and_then(|n| n.as_str())
                                    .map(|s| s.to_string())
                            })
                            .unwrap_or_default()
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            } else if let Some(s) = a.as_str() {
                s.to_string()
            } else {
                String::new()
            }
        } else {
            t.get("artist")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let ht = norm(title);
        let ha = norm(&artists);
        let mut score = 0;
        if ht == want_t {
            score += 100;
        } else if ht.contains(&want_t) || want_t.contains(&ht) {
            score += 60;
        } else {
            // word overlap
            let ws: std::collections::HashSet<&str> = want_t.split(' ').collect();
            let hs: std::collections::HashSet<&str> = ht.split(' ').collect();
            let inter = ws.intersection(&hs).count();
            score += (inter as i32) * 15;
            if inter == 0 {
                score -= 50;
            }
        }
        if !want_a.is_empty() && (ha.contains(&want_a) || want_a.contains(&ha)) {
            score += 50;
        } else if !ha.is_empty() {
            score -= 10;
        }
        // Recording markers: live/remix/cover must agree
        for marker in [
            "remix",
            "live",
            "cover",
            "acoustic",
            "instrumental",
            "remaster",
        ] {
            let w = want_t.contains(marker);
            let h = ht.contains(marker);
            if w != h {
                score -= 25;
            }
        }
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, t.clone()));
        }
    }
    let top = best.as_ref().map(|(s, _)| *s).unwrap_or(i32::MIN);
    // Acceptance threshold
    (best.filter(|(s, _)| *s >= 40).map(|(_, v)| v), top)
}

#[allow(dead_code)]
fn pick_best(found: &[serde_json::Value], song: &SongContext) -> Option<serde_json::Value> {
    pick_best_scored(found, song).0
}

/// Materialize an inline DASH/HLS manifest as a local file mpv can play.
/// Returns the file path. Best-effort cleanup keeps the cache bounded.
fn write_manifest_file(module_id: &str, manifest: &str, ext: &str) -> Result<std::path::PathBuf> {
    use sha2::Digest;
    let dir = crate::config::cache_dir().join("manifests");
    std::fs::create_dir_all(&dir).context("cannot create manifest cache dir")?;
    let safe_id: String = module_id
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let hash = hex::encode(sha2::Sha256::digest(manifest.as_bytes()));
    let path = dir.join(format!("{}_{:.16}.{ext}", safe_id, hash));
    if !path.exists() {
        std::fs::write(&path, manifest.as_bytes()).context("cannot write manifest file")?;
    }
    // Best-effort bound: drop oldest files beyond 100 entries.
    if let Ok(mut entries) = std::fs::read_dir(&dir).map(|rd| rd.flatten().collect::<Vec<_>>()) {
        if entries.len() > 100 {
            entries.sort_by_key(|e| {
                e.metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
            });
            for e in entries.iter().take(entries.len() - 100) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(path)
}

fn inline_manifest_text(v: &serde_json::Value) -> Option<String> {
    if let Some(s) = v
        .get("inlineManifest")
        .or_else(|| v.get("manifest"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(s.to_string());
    }
    if let Some(b64) = v
        .get("manifestBase64")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        use base64::Engine;
        let norm = b64.trim().replace('-', "+").replace('_', "/");
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD
            .decode(&norm)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&norm))
        {
            if let Ok(s) = String::from_utf8(bytes) {
                if !s.trim().is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

fn absolutize_manifest_url(base: &str, value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let value = value.replace("&amp;", "&");
    if value.starts_with("http://")
        || value.starts_with("https://")
        || value.starts_with("data:")
        || value.starts_with("urn:")
    {
        return Some(value);
    }
    let base = url::Url::parse(base).ok()?;
    base.join(&value).ok().map(|u| u.to_string())
}

/// Rewrite relative URLs in an inline HLS manifest so a local .m3u8 file
/// remains playable (its own location is not the provider's base URL).
fn absolutize_hls_manifest(base: &str, text: &str) -> String {
    let uri_re = regex::Regex::new(r#"(?i)URI="([^"]+)""#).expect("valid regex");
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }
        if trimmed.starts_with('#') {
            let rewritten =
                uri_re.replace_all(
                    line,
                    |caps: &regex::Captures| match absolutize_manifest_url(base, &caps[1]) {
                        Some(url) => format!("URI=\"{url}\""),
                        None => caps[0].to_string(),
                    },
                );
            out.push_str(&rewritten);
        } else {
            match absolutize_manifest_url(base, trimmed) {
                Some(url) => out.push_str(&url),
                None => out.push_str(trimmed),
            }
        }
        out.push('\n');
    }
    out
}

/// Best-effort DASH rewrite for manifests delivered inline by an API endpoint
/// (where the original response URL is not itself a DASH document).
fn absolutize_dash_manifest(base: &str, text: &str) -> String {
    let attr_re = regex::Regex::new(r#"(?i)(initialization|media|sourceURL|href)\s*=\s*"([^"]+)""#)
        .expect("valid regex");
    let out = attr_re.replace_all(
        text,
        |caps: &regex::Captures| match absolutize_manifest_url(base, &caps[2]) {
            Some(url) => format!("{}=\"{url}\"", &caps[1]),
            None => caps[0].to_string(),
        },
    );
    let base_re =
        regex::Regex::new(r"(?is)<BaseURL([^>]*)>([^<]+)</BaseURL>").expect("valid regex");
    base_re
        .replace_all(
            &out,
            |caps: &regex::Captures| match absolutize_manifest_url(base, caps[2].trim()) {
                Some(url) => format!("<BaseURL{}>{}</BaseURL>", &caps[1], url),
                None => caps[0].to_string(),
            },
        )
        .to_string()
}

fn absolutize_manifest(base: &str, text: &str) -> String {
    if base.is_empty() {
        return text.to_string();
    }
    if text.trim_start().starts_with("#EXTM3U") {
        absolutize_hls_manifest(base, text)
    } else {
        absolutize_dash_manifest(base, text)
    }
}

fn mime_from_path(path: &str) -> Option<&'static str> {
    let ext = path
        .split('?')
        .next()
        .unwrap_or(path)
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "flac" => Some("audio/flac"),
        "m4a" | "mp4" | "alac" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "ogg" | "opus" => Some("audio/ogg"),
        "aac" => Some("audio/aac"),
        "wav" => Some("audio/wav"),
        "m3u8" => Some("application/x-mpegURL"),
        "mpd" => Some("application/dash+xml"),
        _ => None,
    }
}

fn segments_to_m3u8(v: &serde_json::Value) -> Option<String> {
    let arr = v.get("segments").and_then(|s| s.as_array())?;
    if arr.is_empty() {
        return None;
    }
    let mut out = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:10\n");
    if let Some(init) = v
        .get("initSegment")
        .or_else(|| v.get("initialization"))
        .and_then(|x| x.as_str().or_else(|| x.get("url").and_then(|u| u.as_str())))
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
    {
        out.push_str(&format!("#EXT-X-MAP:URI=\"{init}\"\n"));
    }
    let mut count = 0usize;
    for seg in arr {
        let u = seg
            .as_str()
            .or_else(|| seg.get("url").and_then(|x| x.as_str()))
            .unwrap_or("")
            .trim();
        if u.starts_with("http://") || u.starts_with("https://") {
            let dur = seg
                .get("duration")
                .and_then(|d| d.as_f64())
                .unwrap_or(0.0)
                .max(0.0);
            out.push_str(&format!("#EXTINF:{dur:.3},\n{u}\n"));
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    out.push_str("#EXT-X-ENDLIST\n");
    Some(out)
}

fn parse_stream(v: &serde_json::Value, module_id: &str) -> Result<StreamInfo> {
    let headers = v
        .get("headers")
        .or_else(|| v.get("streamHeaders"))
        .or_else(|| v.get("requestHeaders"))
        .and_then(|h| h.as_object())
        .map(|o| {
            o.iter()
                .map(|(k, val)| (k.clone(), val.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let path = v.get("path").and_then(|x| x.as_str());
    let mime = v
        .get("mimeType")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| path.and_then(mime_from_path).map(|s| s.to_string()));
    let mime_lc = mime.as_deref().unwrap_or("").to_lowercase();
    let stream_type = v
        .get("streamType")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_lowercase();
    let codecs = v
        .get("codecs")
        .or_else(|| v.get("codec"))
        .and_then(|x| x.as_str())
        .map(|s| s.into());
    let bitrate = v.get("bitrate").and_then(|x| x.as_u64()).map(|x| x as u32);
    let sample_rate = v.get("sampleRate").and_then(|x| x.as_u64()).map(|x| {
        let x = x as u32;
        if x < 1000 {
            x * 1000
        } else {
            x
        }
    });

    // 1) Segmented streams (`downloadSegments@1`): materialize as local .m3u8.
    if let Some(m3u8) = segments_to_m3u8(v) {
        if let Ok(path) = write_manifest_file(module_id, &m3u8, "m3u8") {
            return Ok(StreamInfo {
                url: format!("file://{}", path.display()),
                mime_type: Some("application/x-mpegURL".into()),
                codecs,
                bitrate,
                sample_rate,
                headers,
                expires_at_ms: None,
                resolved_by: format!("module:{module_id}"),
                format_hint: Some("hls".into()),
                playback_tracking: None,
                storyboard_spec: None,
            });
        }
    }

    // 2) Inline DASH/HLS manifests (`inlineManifest` / `manifest` / `manifestBase64`).
    if let Some(manifest) = inline_manifest_text(v) {
        let is_hls = mime_lc.contains("mpegurl")
            || mime_lc.contains("m3u")
            || stream_type.contains("hls")
            || manifest.trim_start().starts_with("#EXTM3U");
        let ext = if is_hls { "m3u8" } else { "mpd" };
        let kind = if is_hls { "hls" } else { "dash" };
        let direct_url = v
            .get("url")
            .or_else(|| v.get("streamUrl"))
            .and_then(|u| u.as_str());
        // When the host captured a real manifest URL (not a JSON API endpoint),
        // let mpv fetch it directly so relative URLs and redirects resolve
        // exactly as the provider intended.
        if let Some(url) = direct_url.filter(|u| {
            let clean = u.split('?').next().unwrap_or(u).to_lowercase();
            clean.ends_with(".mpd") || clean.ends_with(".m3u8")
        }) {
            if url.starts_with("http://") || url.starts_with("https://") {
                return Ok(StreamInfo {
                    url: url.to_string(),
                    mime_type: Some(if is_hls {
                        "application/x-mpegURL".into()
                    } else {
                        "application/dash+xml".into()
                    }),
                    codecs,
                    bitrate,
                    sample_rate,
                    headers,
                    expires_at_ms: None,
                    resolved_by: format!("module:{module_id}"),
                    format_hint: Some(kind.into()),
                    playback_tracking: None,
                    storyboard_spec: None,
                });
            }
        }
        let base = direct_url.unwrap_or("");
        let manifest = absolutize_manifest(base, &manifest);
        if let Ok(path) = write_manifest_file(module_id, &manifest, ext) {
            return Ok(StreamInfo {
                url: format!("file://{}", path.display()),
                mime_type: Some(if is_hls {
                    "application/x-mpegURL".into()
                } else {
                    "application/dash+xml".into()
                }),
                codecs,
                bitrate,
                sample_rate,
                headers,
                expires_at_ms: None,
                resolved_by: format!("module:{module_id}"),
                format_hint: Some(kind.into()),
                playback_tracking: None,
                storyboard_spec: None,
            });
        }
    }

    let url = v
        .get("url")
        .or_else(|| v.get("streamUrl"))
        .and_then(|u| u.as_str())
        .context("stream has no url")?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        anyhow::bail!("stream url must be http(s)");
    }
    Ok(StreamInfo {
        url: url.to_string(),
        mime_type: mime.clone(),
        codecs,
        bitrate,
        sample_rate,
        headers,
        expires_at_ms: v
            .get("expiresAtMs")
            .or_else(|| v.get("expiresAt"))
            .and_then(|x| x.as_i64()),
        resolved_by: format!("module:{module_id}"),
        format_hint: infer_format_hint(mime.as_deref(), url, v),
        playback_tracking: None,
        storyboard_spec: None,
    })
}

/// Container hint for the player: module `streamType`, MIME, or URL suffix.
fn infer_format_hint(mime: Option<&str>, url: &str, v: &serde_json::Value) -> Option<String> {
    if let Some(st) = v.get("streamType").and_then(|s| s.as_str()) {
        let s = st.to_lowercase();
        if s.contains("dash") {
            return Some("dash".into());
        }
        if s.contains("hls") {
            return Some("hls".into());
        }
    }
    let m = mime.unwrap_or("").to_lowercase();
    let u = url.to_lowercase();
    if m.contains("dash")
        || m.contains("mpd")
        || u.split('?').next().unwrap_or("").ends_with(".mpd")
    {
        Some("dash".into())
    } else if m.contains("mpegurl")
        || m.contains("m3u8")
        || u.split('?').next().unwrap_or("").ends_with(".m3u8")
    {
        Some("hls".into())
    } else {
        None
    }
}

fn parse_lyrics(v: &serde_json::Value) -> Option<Lyrics> {
    // A module may return an object or an array of alternatives — take the first.
    let o = if let Some(arr) = v.as_array() {
        arr.first()?
    } else {
        v
    };
    let format = o.get("format").and_then(|f| f.as_str())?.to_string();
    let text = o
        .get("lyrics")
        .or_else(|| o.get("text"))
        .and_then(|t| t.as_str())?
        .to_string();
    Some(Lyrics {
        format,
        text,
        author: o.get("author").and_then(|a| a.as_str()).map(|s| s.into()),
        source_url: o
            .get("sourceUrl")
            .and_then(|u| u.as_str())
            .map(|s| s.into()),
        author_url: o
            .get("authorUrl")
            .and_then(|u| u.as_str())
            .map(|s| s.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_module_disable_persists_across_reloads() {
        let dir =
            std::env::temp_dir().join(format!("tuitone_modules_enable_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let arch = dir.join("example.arch");
        super::super::package::pack_dir(std::path::Path::new("modules/example"), &arch).unwrap();
        let mut mm = ModuleManager::new(dir.clone());
        mm.load_from_disk().unwrap();
        let id = mm.modules[0].id().to_string();
        assert!(mm.is_enabled(&mm.modules[0]));
        mm.set_enabled(&id, false).unwrap();
        assert!(!mm.is_enabled(&mm.modules[0]));
        let mut reloaded = ModuleManager::new(dir.clone());
        reloaded.load_from_disk().unwrap();
        assert!(!reloaded.is_enabled(&reloaded.modules[0]));
        reloaded.set_enabled(&id, true).unwrap();
        let mut again = ModuleManager::new(dir.clone());
        again.load_from_disk().unwrap();
        assert!(again.is_enabled(&again.modules[0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hls_manifest_urls_are_absolutized() {
        let text =
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"keys/key.bin\"\n#EXTINF:4,\nseg-1.aac\n";
        let out = absolutize_manifest("https://cdn.example.com/music/list.m3u8?sig=1", text);
        assert!(out.contains("URI=\"https://cdn.example.com/music/keys/key.bin\""));
        assert!(out.contains("https://cdn.example.com/music/seg-1.aac"));
    }

    #[test]
    fn dash_manifest_templates_are_absolutized() {
        let text = "<MPD><BaseURL>audio/</BaseURL><Period><SegmentTemplate initialization=\"init.mp4\" media=\"seg-$Number$.m4s\"/></Period></MPD>";
        let out = absolutize_manifest("https://cdn.example.com/music/manifest.mpd", text);
        assert!(out.contains("initialization=\"https://cdn.example.com/music/init.mp4\""));
        assert!(out.contains("media=\"https://cdn.example.com/music/seg-$Number$.m4s\""));
    }

    #[test]
    fn inline_manifest_stream_keeps_headers() {
        let v = serde_json::json!({
            "url": "https://api.example.com/stream",
            "inlineManifest": "#EXTM3U\n#EXTINF:4,\nhttps://cdn.example.com/seg.aac\n",
            "mimeType": "application/x-mpegURL",
            "headers": {"Authorization": "Bearer token"}
        });
        let info = parse_stream(&v, "test.module").unwrap();
        assert!(info.url.starts_with("file://"));
        assert_eq!(info.headers.get("Authorization").unwrap(), "Bearer token");
        assert_eq!(info.format_hint.as_deref(), Some("hls"));
    }

    #[test]
    fn direct_manifest_url_is_preferred_over_local_copy() {
        let v = serde_json::json!({
            "url": "https://cdn.example.com/list.m3u8?token=x",
            "inlineManifest": "#EXTM3U\n#EXTINF:4,\nseg.aac\n",
            "mimeType": "application/x-mpegURL",
            "headers": {"Authorization": "Bearer token"}
        });
        let info = parse_stream(&v, "test.module").unwrap();
        assert_eq!(info.url, "https://cdn.example.com/list.m3u8?token=x");
        assert_eq!(info.headers.get("Authorization").unwrap(), "Bearer token");
    }
}
