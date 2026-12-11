//! Build-time libmpv linking for Windows/MSVC.
//!
//! Linux, macOS and the BSDs link the system `libmpv` (`-lmpv`, emitted by
//! libmpv2-sys) and need nothing from this script. Windows has no system
//! libmpv, and the widely used mpv-winbuild `mpv-dev` archives ship only a
//! MinGW import library (`libmpv.dll.a`), which MSVC's `link.exe` will not
//! consume. So when `TUITONE_LIBMPV_DIR` points at an mpv-dev tree (headers
//! under `include/mpv/`, `libmpv-2.dll` beside them), this script:
//!
//! 1. derives the export list from the mpv headers,
//! 2. generates an MSVC import library (`mpv.lib`) with `lib.exe /def:`,
//! 3. adds the output directory to the link search path.
//!
//! `lib.exe` must be on `PATH` (build from a Visual Studio developer
//! prompt, or let CI run `vcvarsall.bat` first). If the tree already
//! contains `mpv.lib` (an MSVC-built SDK), it is used as-is.
//!
//! Without `TUITONE_LIBMPV_DIR` the script only warns: `cargo check` (the
//! Windows CI job) still passes, and a real link fails with the usual
//! "cannot find library mpv" from the linker instead of a cryptic error
//! here. The release workflow always sets the variable and ships
//! `libmpv-2.dll` next to `tuitone.exe`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=TUITONE_LIBMPV_DIR");
    // Gated on the *target* at runtime (not #[cfg(windows)], which would
    // describe the build host) so this code type-checks on every build.
    if std::env::var("TARGET").is_ok_and(|t| t.contains("windows")) {
        windows();
    }
}

fn windows() {
    let target = std::env::var("TARGET").unwrap_or_default();
    let Some(dir) = std::env::var_os("TUITONE_LIBMPV_DIR").map(PathBuf::from) else {
        println!(
            "cargo:warning=TUITONE_LIBMPV_DIR not set: linking libmpv on Windows needs an \
             mpv-dev tree (libmpv-2.dll + include/mpv headers); see build.rs"
        );
        return;
    };
    let include = dir.join("include").join("mpv");
    for header in ["client.h", "render.h", "render_gl.h", "stream_cb.h"] {
        println!("cargo:rerun-if-changed={}", include.join(header).display());
    }
    println!("cargo:rustc-link-search=native={}", dir.display());

    // MinGW targets link libmpv.dll.a directly; only MSVC needs the
    // generated import library.
    if !target.contains("msvc") {
        return;
    }
    let existing = dir.join("mpv.lib");
    if existing.is_file() {
        return;
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is always set"));
    let def_path = out_dir.join("mpv.def");
    let exports = collect_exports(&include);
    assert!(
        !exports.is_empty(),
        "no mpv_* exports found under {} — is TUITONE_LIBMPV_DIR an mpv-dev tree?",
        include.display()
    );
    let mut def = String::from("LIBRARY \"libmpv-2.dll\"\nEXPORTS\n");
    for name in &exports {
        def.push_str(name);
        def.push('\n');
    }
    std::fs::write(&def_path, def).expect("failed to write generated mpv.def");

    let machine = if target.contains("aarch64") {
        "ARM64"
    } else {
        "X64"
    };
    let lib_path = out_dir.join("mpv.lib");
    let status = std::process::Command::new("lib.exe")
        .arg(format!("/def:{}", def_path.display()))
        .arg(format!("/out:{}", lib_path.display()))
        .arg(format!("/machine:{machine}"))
        .status()
        .expect(
            "failed to run lib.exe — build from a Visual Studio developer prompt \
             (vcvarsall.bat) so lib.exe is on PATH",
        );
    assert!(
        status.success() && lib_path.is_file(),
        "lib.exe failed to generate {} from {}",
        lib_path.display(),
        def_path.display()
    );
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!(
        "cargo:warning=generated mpv.lib ({} exports) from {}",
        exports.len(),
        include.display()
    );
}

/// Collect `mpv_*` function names from the public headers: an identifier
/// starting with `mpv_` immediately (modulo whitespace) followed by `(`.
/// Function-pointer typedefs (`(*mpv_foo)(...)`) are excluded because the
/// identifier there is followed by `)`, and over-inclusion from comments is
/// harmless — lib.exe only warns about exports the DLL lacks, and the
/// linker only fails if generated code actually references one.
fn collect_exports(include: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for header in ["client.h", "render.h", "render_gl.h", "stream_cb.h"] {
        let text = std::fs::read_to_string(include.join(header)).unwrap_or_default();
        let bytes = text.as_bytes();
        let mut i = 0;
        while i + 4 <= bytes.len() {
            if &bytes[i..i + 4] == b"mpv_" {
                let start = i;
                let mut j = i + 4;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                let mut k = j;
                while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b'(' {
                    names.insert(text[start..j].to_string());
                }
                i = j;
            } else {
                i += 1;
            }
        }
    }
    names
}
