//! Windows-only bundled mpv support.
//!
//! The release build embeds a gzip-compressed `mpv.exe` (see `build.rs`) so
//! users can run a single executable without installing mpv separately. On
//! first launch the binary is extracted to the cache directory and reused on
//! later runs. If the configured `[player] mpv_binary` points at a custom
//! path, that path always wins.

#[cfg(windows)]
pub fn resolve_mpv_binary(configured: &str) -> String {
    let configured = configured.trim();
    if !configured.is_empty()
        && !configured.eq_ignore_ascii_case("mpv")
        && !configured.eq_ignore_ascii_case("mpv.exe")
    {
        return configured.to_string();
    }

    // A sidecar next to tuitone.exe is handy for power users and for local
    // builds that were not made with TUITONE_BUNDLED_MPV.
    if let Some(sidecar) = sidecar_mpv() {
        return sidecar.to_string_lossy().into_owned();
    }

    if let Some(extracted) = extract_bundled_mpv() {
        return extracted.to_string_lossy().into_owned();
    }

    "mpv".into()
}

#[cfg(not(windows))]
pub fn resolve_mpv_binary(configured: &str) -> String {
    configured.to_string()
}

#[cfg(windows)]
fn sidecar_mpv() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("mpv.exe");
    candidate.is_file().then_some(candidate)
}

#[cfg(windows)]
fn extract_bundled_mpv() -> Option<std::path::PathBuf> {
    use sha1::{Digest, Sha1};
    use std::io::Write;

    // build.rs writes an empty file when no mpv was supplied at build time.
    static BUNDLED_MPV_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bundled-mpv.exe.gz"));
    if BUNDLED_MPV_GZ.is_empty() {
        return None;
    }

    let hash = hex::encode(Sha1::digest(BUNDLED_MPV_GZ));
    let dir = crate::config::cache_dir().join("bundled");
    let exe = dir.join(format!("mpv-{}.exe", &hash[..16]));

    // Reuse a previous extraction. 1 MiB is a cheap sanity check against a
    // truncated/partially written file; the real mpv.exe is much larger.
    if let Ok(meta) = std::fs::metadata(&exe) {
        if meta.len() > 1024 * 1024 {
            return Some(exe);
        }
    }

    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }

    let tmp = dir.join(format!("mpv-{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&tmp)?;
        let mut writer = std::io::BufWriter::new(file);
        let mut decoder = flate2::read::GzDecoder::new(BUNDLED_MPV_GZ);
        std::io::copy(&mut decoder, &mut writer)?;
        writer.flush()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }

    // Windows refuses to replace an existing file with rename(), so drop a
    // stale/truncated cache entry first. If another instance won the race,
    // its freshly written file is just as good.
    if exe.exists() {
        let _ = std::fs::remove_file(&exe);
    }
    if std::fs::rename(&tmp, &exe).is_err() {
        let _ = std::fs::remove_file(&tmp);
        if exe.is_file() {
            return Some(exe);
        }
        return None;
    }
    Some(exe)
}
