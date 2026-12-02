//! Embed a Windows mpv build into the executable when requested.
//!
//! The release workflow downloads a Windows mpv build and points
//! `TUITONE_BUNDLED_MPV` at its `mpv.exe`. We gzip it at build time so the
//! resulting single-file executable stays reasonably small; the app extracts
//! the binary into its cache directory on first launch.
//!
//! Local builds without the variable embed an empty placeholder and simply
//! use `mpv` from `PATH` (or the path configured in `[player]`).

use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=TUITONE_BUNDLED_MPV");

    let out_dir =
        PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is always set by cargo"));
    let out = out_dir.join("bundled-mpv.exe.gz");

    match std::env::var_os("TUITONE_BUNDLED_MPV") {
        Some(path) => {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            let data = std::fs::read(&path).unwrap_or_else(|e| {
                panic!(
                    "TUITONE_BUNDLED_MPV points at {}, but it cannot be read: {e}",
                    path.display()
                )
            });
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            encoder
                .write_all(&data)
                .expect("failed to compress the bundled mpv binary");
            let compressed = encoder.finish().expect("failed to finish mpv compression");
            std::fs::write(&out, &compressed).expect("failed to write bundled mpv");
            println!(
                "cargo:warning=bundled mpv: {} bytes -> {} bytes compressed",
                data.len(),
                compressed.len()
            );
        }
        None => {
            std::fs::write(&out, b"").expect("failed to write the empty bundled mpv placeholder");
        }
    }
}
