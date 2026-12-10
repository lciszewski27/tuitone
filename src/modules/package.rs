//! Loading and verifying `.arch` packages (ZIP + manifest + sha256).

use super::manifest::Manifest;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_PACKAGE: usize = 4 * 1024 * 1024;
pub const MAX_MANIFEST: usize = 128 * 1024;
pub const MAX_SCRIPT: usize = 3 * 1024 * 1024;
pub const MAX_ICON: usize = 256 * 1024;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct InstalledModule {
    pub manifest: Manifest,
    pub provider_js: String,
    pub icon_png: Option<Vec<u8>>,
    /// Typed setting values — key -> value.
    pub settings_values: HashMap<String, serde_json::Value>,
    pub enabled: bool,
    /// Ordering/priority (lower = tried earlier).
    pub priority: i32,
    /// Source .arch path (for reinstalls).
    pub source_path: Option<PathBuf>,
}

impl InstalledModule {
    pub fn id(&self) -> &str {
        &self.manifest.module.id
    }
    pub fn is_extension(&self) -> bool {
        self.manifest.is_extension()
    }
    pub fn name(&self) -> String {
        self.manifest.display_name()
    }
    pub fn get_setting(&self, key: &str) -> serde_json::Value {
        if let Some(v) = self.settings_values.get(key) {
            return v.clone();
        }
        if let Some(def) = self.manifest.module.settings.get(key) {
            return def.effective_default().unwrap_or(serde_json::Value::Null);
        }
        serde_json::Value::Null
    }
    pub fn effective_settings(&self) -> HashMap<String, serde_json::Value> {
        let mut out = HashMap::new();
        for (k, def) in &self.manifest.module.settings {
            if let Some(d) = def.effective_default() {
                out.insert(k.clone(), d);
            }
        }
        for (k, v) in &self.settings_values {
            out.insert(k.clone(), v.clone());
        }
        out
    }
    pub fn quality(&self) -> serde_json::Value {
        let q = self.get_setting("quality");
        if !q.is_null() {
            return q;
        }
        if let Some(dq) = &self.manifest.module.default_quality {
            return dq.clone();
        }
        self.manifest
            .module
            .quality_options
            .as_ref()
            .and_then(|opts| opts.first())
            .map(|o| o.id.clone())
            .unwrap_or(serde_json::Value::Null)
    }
}

fn sha_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn load_arch(path: &Path) -> Result<InstalledModule> {
    // Reject oversized files from metadata before reading them into RAM.
    let len = std::fs::metadata(path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .len();
    if len > MAX_PACKAGE as u64 {
        bail!("package exceeds 4 MiB");
    }
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    load_arch_bytes(&bytes, Some(path.to_path_buf()))
}

pub fn load_arch_bytes(bytes: &[u8], source: Option<PathBuf>) -> Result<InstalledModule> {
    if bytes.len() > MAX_PACKAGE {
        bail!("package exceeds 4 MiB");
    }
    let cursor = std::io::Cursor::new(bytes);
    let mut zip = zip::ZipArchive::new(cursor).context("not a valid ZIP (.arch)")?;

    if zip.len() > 8 {
        bail!("package has too many entries");
    }
    let mut manifest_raw: Option<Vec<u8>> = None;
    let mut script_raw: Option<Vec<u8>> = None;
    let mut icon_raw: Option<Vec<u8>> = None;

    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        // zip 9: name() is fallible (invalid UTF-8/encoding in a hostile
        // archive is an error, not a lossy string).
        let name = f
            .name()
            .context("invalid entry name in package")?
            .into_owned();
        // Reject directories, nested paths, duplicates
        if f.is_dir() || name.contains('/') || name.contains('\\') {
            bail!("forbidden entry in package: {name}");
        }
        // Size-cap BEFORE decompressing: a small ZIP of zeros otherwise
        // expands to gigabytes in RAM (zip bomb), and load_from_disk runs
        // this at every startup — one bad .arch would crash-loop the app.
        // The declared uncompressed size is checked first, then the read
        // itself is capped at limit+1 in case the header understates it.
        let limit = match name.as_str() {
            "manifest.json" => MAX_MANIFEST,
            "provider.js" => MAX_SCRIPT,
            "icon.png" => MAX_ICON,
            other => bail!("forbidden file in package: {other}"),
        };
        if f.size() > limit as u64 {
            bail!("{name} exceeds its size limit ({} bytes)", limit);
        }
        let mut buf = Vec::new();
        f.by_ref().take(limit as u64 + 1).read_to_end(&mut buf)?;
        if buf.len() > limit {
            bail!("{name} exceeds its size limit ({} bytes)", limit);
        }
        match name.as_str() {
            "manifest.json" => {
                if manifest_raw.is_some() {
                    bail!("duplicate manifest.json");
                }
                manifest_raw = Some(buf);
            }
            "provider.js" => {
                if script_raw.is_some() {
                    bail!("duplicate provider.js");
                }
                script_raw = Some(buf);
            }
            "icon.png" => {
                if icon_raw.is_some() {
                    bail!("duplicate icon.png");
                }
                icon_raw = Some(buf);
            }
            _ => unreachable!("name checked against the whitelist above"),
        }
    }

    let mbytes = manifest_raw.context("package is missing manifest.json")?;
    let sbytes = script_raw.context("package is missing provider.js")?;
    // BOM tolerance
    let mstr = String::from_utf8_lossy(strip_bom(&mbytes)).to_string();
    let manifest: Manifest =
        serde_json::from_str(&mstr).context("manifest.json is not valid JSON")?;
    manifest.validate()?;

    // Verify the script sha256
    let actual = sha_hex(&sbytes);
    match &manifest.sha256 {
        Some(expected) => {
            if expected.to_lowercase() != actual {
                bail!(
                    "provider.js sha256 mismatch (manifest {}, actual {})",
                    expected,
                    actual
                );
            }
        }
        None => bail!("manifest is missing the required sha256 field (pack with package_module.py or tuitone)"),
    }
    // The script must be UTF-8
    let provider_js = String::from_utf8(sbytes.clone())
        .context("provider.js must be UTF-8")?
        .trim_start_matches('\u{FEFF}')
        .to_string();

    if let Some(icon) = &icon_raw {
        // Quick PNG header check
        if icon.len() < 8 || &icon[0..8] != b"\x89PNG\r\n\x1a\n" {
            bail!("icon.png is not a valid PNG");
        }
        if manifest.module.icon.as_deref() != Some("icon.png") {
            bail!(
                "package contains icon.png but the manifest does not declare module.icon=icon.png"
            );
        }
        match &manifest.icon_sha256 {
            Some(e) if e.to_lowercase() == sha_hex(icon) => {}
            Some(e) => bail!("iconSha256 mismatch ({e})"),
            None => bail!("missing iconSha256 for icon.png"),
        }
    } else if manifest.module.icon.is_some() {
        bail!("manifest declares an icon but the package does not contain it");
    }

    // Default setting values
    let mut settings_values = HashMap::new();
    for (k, def) in &manifest.module.settings {
        if let Some(d) = def.effective_default() {
            settings_values.insert(k.clone(), d);
        } else {
            settings_values.insert(k.clone(), serde_json::Value::Null);
        }
    }

    Ok(InstalledModule {
        manifest,
        provider_js,
        icon_png: icon_raw,
        settings_values,
        enabled: true,
        priority: 100,
        source_path: source,
    })
}

fn strip_bom(b: &[u8]) -> &[u8] {
    if b.len() >= 3 && b[0] == 0xEF && b[1] == 0xBB && b[2] == 0xBF {
        &b[3..]
    } else {
        b
    }
}

/// Pack a source directory (manifest.json + provider.js + icon.png) into .arch.
/// Used by `tuitone package` and tests.
pub fn pack_dir(src: &Path, dst: &Path) -> Result<String> {
    let mbytes = std::fs::read(src.join("manifest.json")).context("missing manifest.json")?;
    let sbytes = std::fs::read(src.join("provider.js")).context("missing provider.js")?;
    let icon = std::fs::read(src.join("icon.png")).ok();

    let mut manifest: serde_json::Value =
        serde_json::from_slice(strip_bom(&mbytes)).context("bad manifest.json")?;
    manifest["sha256"] = serde_json::Value::String(sha_hex(&sbytes));
    if let Some(ref ic) = icon {
        manifest["iconSha256"] = serde_json::Value::String(sha_hex(ic));
    }
    let mfinal = serde_json::to_string_pretty(&manifest)?;

    let file = std::fs::File::create(dst)?;
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    w.start_file("manifest.json", opts)?;
    w.write_all(mfinal.as_bytes())?;
    w.start_file("provider.js", opts)?;
    w.write_all(&sbytes)?;
    if let Some(ic) = icon {
        w.start_file("icon.png", opts)?;
        w.write_all(&ic)?;
    }
    w.finish()?;
    Ok(sha_hex(&sbytes))
}

use std::io::Write;
