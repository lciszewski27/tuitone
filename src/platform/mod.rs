//! Platform integrations: OS services that differ per operating system.
//!
//! Currently: [`media_controls`] (MPRIS on Linux, SMTC on Windows, Now
//! Playing on macOS, all via playwire) and [`open_url`] (clicking a
//! lyrics credit opens the system browser).

pub mod media_controls;

/// Linux-only Quickshell lyrics IPC (Unix socket, newline-delimited JSON).
#[cfg(target_os = "linux")]
pub mod lyrics_ipc;

use std::process::{Command, Stdio};

/// Open an http(s) URL in the default browser. Only web links are
/// accepted: lyric/module metadata can supply arbitrary strings, and
/// handing a `file://` or custom-scheme URL to the OS opener would be
/// unsafe.
pub fn open_url(url: &str) -> anyhow::Result<()> {
    let parsed = url::Url::parse(url.trim())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        anyhow::bail!("refusing to open non-web link");
    }
    let url = parsed.as_str();

    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };

    // Detach the opener: no inherited stdio (xdg-open errors would smear
    // over the TUI), and reap the child off the event loop.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_rejects_non_web_schemes() {
        // Never spawn a browser/opener for metadata-supplied local files
        // or custom schemes.
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
            "ssh://host",
            "",
        ] {
            assert!(open_url(bad).is_err(), "must reject {bad:?}");
        }
    }
}
