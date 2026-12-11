//! tuitone — a modern, fast music TUI in Rust (multi-platform).
//! YouTube Music by default + `.arch` (QuickJS) modules in the ArchiveTune style.

mod app;
mod canvas;
mod config;
mod core;
mod cover;
mod discord;
mod history;
mod lyrics;
mod modules;
mod platform;
mod player;
mod providers;
mod spectrum;
mod ui;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Parser, Debug)]
#[command(
    name = "tuitone",
    version,
    about = "Fast music TUI: YouTube Music + QuickJS modules"
)]
struct Cli {
    /// Path to the TOML config file
    #[arg(short, long, global = true)]
    config: Option<String>,
    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, global = true, default_value = "warn")]
    log: String,
    /// Run in demo mode without libmpv (useful for UI testing)
    #[arg(long, global = true, default_value_t = false)]
    no_player: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Launch the TUI (default)
    Tui,
    /// Pack a module directory (manifest.json + provider.js [+ icon.png]) into .arch
    Package {
        /// Module source directory
        src: String,
        /// Destination .arch file
        out: String,
    },
    /// Validate an .arch package (limits, sha256, manifest, JS exports)
    Check {
        /// .arch file
        file: String,
    },
    /// Print an .arch package (manifest + capabilities + settings)
    Inspect {
        /// .arch file
        file: String,
    },
    /// Quick YouTube Music search from the CLI (debugging)
    Search {
        /// Query string
        query: String,
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
        /// Fetch N total pages of songs (1 = no pagination); debug for
        /// the TUI's infinite scroll
        #[arg(long, default_value_t = 1)]
        pages: usize,
    },
    /// List installed modules
    Modules,
    /// Diagnose Discord Rich Presence (socket, client, test activity)
    Discord,
    /// Diagnose OS media-controls integration (playwire backend)
    #[command(alias = "mpris")]
    Media,
    /// Sign in with a YouTube Music cookie (ArchiveTune-style) or Google token
    Login {
        /// Google OAuth access token (starts with "ya29."), alternative to a cookie
        #[arg(long)]
        token: Option<String>,
        /// Full YouTube Music cookie ("LOGIN_INFO=…; SAPISID=…")
        #[arg(long)]
        cookie: Option<String>,
        /// Google account slot (X-Goog-AuthUser), 0 = the default account
        #[arg(long, default_value_t = 0)]
        index: u32,
    },
    /// Forget the saved YouTube Music login
    Logout,
    /// Show the signed-in account (verifies the session live)
    Account,
    /// List listening history (local by default, --remote = YT Music account)
    History {
        /// Fetch the account's YouTube Music history instead of the local one
        #[arg(long)]
        remote: bool,
        #[arg(short = 'n', long, default_value_t = 50)]
        limit: usize,
    },
    /// Print search-box autocomplete for a query (debugging)
    Suggest {
        /// Query prefix, e.g. "metall"
        query: String,
    },
    /// Run a module end-to-end (search + stream + lyrics) for debugging
    ModuleTest {
        /// .arch file
        file: String,
        /// Query, e.g. "Demo Song - Demo Artist"
        #[arg(default_value = "Demo Song - Demo Artist")]
        query: String,
    },
    /// Diagnose module audio resolution for a real track (search → match → stream)
    ModuleResolve {
        /// Module ID to test (tests all installed modules if omitted)
        #[arg(short, long)]
        module: Option<String>,
        /// Track query, e.g. "Never Gonna Give You Up - Rick Astley"
        query: String,
    },
    /// Fetch an album/playlist/artist page and list its tracks (browseId)
    Browse {
        /// Browse ID, e.g. MPREb_... (album), VL.../PL... (playlist), UC... (artist)
        id: String,
    },
    /// Show or set a module's settings/secrets (stored as typed JSON).
    /// No KEY prints all settings; KEY alone prints one value;
    /// KEY VALUE saves it (VALUE parsed as JSON, otherwise plain string).
    ModuleConfig {
        /// Module ID, e.g. pl.tuitone.example (see `modules` list)
        id: String,
        /// Setting key, e.g. apiToken
        key: Option<String>,
        /// New value, e.g. '"lossless"' / 'true' / 'my-secret-token'
        value: Option<String>,
    },
    /// Fetch synced lyrics (lrclib → lrc.red) for a track
    Lyrics {
        /// Artist name
        artist: String,
        /// Track title
        title: String,
        /// Album name (optional, improves lrclib matching)
        #[arg(short, long)]
        album: Option<String>,
        /// Duration in seconds (optional, improves matching)
        #[arg(short, long)]
        duration: Option<u32>,
    },
    /// Analyze a direct audio URL and print spectrum bands (debugging)
    Spectrum {
        /// Direct audio URL (not a DASH/HLS manifest)
        url: String,
        /// Format hint, e.g. mp3, m4a, ogg, opus, webm
        #[arg(short, long)]
        format: Option<String>,
    },
}

/// Build a YtMusic client from the current config (used by auth/history CLIs).
fn ytmusic_for(cfg: &config::Config) -> Result<providers::ytmusic::YtMusic> {
    let ytdlp = if cfg.player.ytdlp_binary.is_empty() {
        "yt-dlp".to_string()
    } else {
        cfg.player.ytdlp_binary.clone()
    };
    providers::ytmusic::YtMusic::new(
        cfg.ytmusic.hl.clone(),
        &cfg.ytmusic.gl,
        cfg.ytmusic.cookie.clone(),
        cfg.ytmusic.auth_token.clone(),
        cfg.ytmusic.visitor_data.clone(),
        cfg.ytmusic.data_sync_id.clone(),
        cfg.ytmusic.account_index,
        cfg.ytmusic.account_name.clone(),
        cfg.ytmusic.account_email.clone(),
        ytdlp,
        cfg.network.timeout_secs,
    )
}

/// Restrict the config file to the owner after storing credentials
/// (Unix). `Config::save` already writes 0600 via `config::write_private`;
/// this also fixes the mode of a pre-existing file created by older
/// versions, at the path `--config` actually selected.
fn protect_config(cfg: &config::Config) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(p) = &cfg.config_path {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cfg;
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // At warn/error levels, keep symphonia's decode warnings out of the
    // TUI (they print to stderr and corrupt the alt-screen mid-frame);
    // explicit filters (`--log tuitone=debug,…`) pass through untouched.
    let log_filter = if matches!(cli.log.trim(), "warn" | "error") {
        format!("{},symphonia=error", cli.log.trim())
    } else {
        cli.log.clone()
    };
    let filter =
        tracing_subscriber::EnvFilter::try_new(&log_filter).unwrap_or_else(|_| "warn".into());
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .try_init();

    match cli.command {
        Some(Commands::Package { src, out }) => {
            let sha = modules::archive_tune::package::pack_dir(
                std::path::Path::new(&src),
                std::path::Path::new(&out),
            )?;
            println!("OK: {out} (provider.js sha256: {sha})");
            Ok(())
        }
        Some(Commands::Check { file }) | Some(Commands::Inspect { file }) => {
            let m = modules::archive_tune::package::load_arch(std::path::Path::new(&file))?;
            println!("id:       {}", m.manifest.module.id);
            println!("name:     {}", m.name());
            println!("version:  {}", m.manifest.module.version);
            println!("caps:     {}", m.manifest.module.capabilities.join(", "));
            println!(
                "features: {}",
                m.manifest.module.required_runtime_features.join(", ")
            );
            println!(
                "settings: {}",
                m.manifest
                    .module
                    .settings
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            // Verify JS exports against declared capabilities
            let js =
                modules::runtime::JsModule::new(m.provider_js.clone(), m.settings_values.clone());
            let exports = js.exports()?;
            println!("exports:  {}", exports.join(", "));
            match modules::archive_tune::manager::verify_capabilities(&m, &exports) {
                Ok(()) => {}
                Err(e) => println!("ERROR: {e:#}"),
            }
            println!("OK: {}", file);
            Ok(())
        }
        Some(Commands::Search {
            query,
            limit,
            pages,
        }) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let p = providers::default_provider(&cfg)?;
            let mut r = p.search(&query, limit).await?;
            println!("Tracks ({}):", r.tracks.len());
            for (i, t) in r.tracks.iter().enumerate() {
                println!(
                    "{}. {} — {} [{}] ({})",
                    i + 1,
                    t.title,
                    t.artist_line(),
                    t.duration_str(),
                    t.id
                );
            }
            let mut page = 1;
            while page < pages {
                let Some(token) = r.continuations.tracks.clone() else {
                    println!("\n(no more pages)");
                    break;
                };
                r.continuations.tracks = None;
                match p.search_more(core::SearchKind::Tracks, &token).await {
                    Ok(more) => {
                        page += 1;
                        r.continuations.tracks = more.continuations.tracks.clone();
                        if more.tracks.is_empty() {
                            println!("\n(page {} empty — end of results)", page);
                            break;
                        }
                        println!("\nPage {} ({} more tracks):", page, more.tracks.len());
                        for t in &more.tracks {
                            println!(
                                "  {} — {} [{}] ({})",
                                t.title,
                                t.artist_line(),
                                t.duration_str(),
                                t.id
                            );
                        }
                        r.tracks.extend(more.tracks);
                    }
                    Err(e) => {
                        println!("\nmore failed: {e:#}");
                        break;
                    }
                }
            }
            println!("\nAlbums ({}):", r.albums.len());
            for (i, a) in r.albums.iter().enumerate() {
                println!("{}. {} ({})", i + 1, a.title, a.id);
            }
            println!("\nArtists ({}):", r.artists.len());
            for (i, a) in r.artists.iter().enumerate() {
                println!("{}. {} ({})", i + 1, a.name, a.id);
            }
            println!("\nPlaylists ({}):", r.playlists.len());
            for (i, p) in r.playlists.iter().enumerate() {
                println!("{}. {} ({})", i + 1, p.title, p.id);
            }
            Ok(())
        }
        Some(Commands::Modules) => {
            let mut mm = modules::archive_tune::manager::ModuleManager::new(config::modules_dir());
            let _ = mm.load_from_disk();
            if mm.modules.is_empty() {
                println!("No modules in {}", config::modules_dir().display());
            }
            for m in &mm.modules {
                println!(
                    "{} v{} [{}] caps={}",
                    m.id(),
                    m.manifest.module.version,
                    if mm.is_enabled(m) { "on" } else { "off" },
                    m.manifest.module.capabilities.join(",")
                );
            }
            Ok(())
        }
        Some(Commands::ModuleTest { file, query }) => {
            let m = modules::archive_tune::package::load_arch(std::path::Path::new(&file))?;
            let storage = config::modules_dir().join(format!("{}.storage.json", m.id()));
            let js = modules::runtime::JsModule::with_storage(
                m.provider_js.clone(),
                m.effective_settings(),
                Some(storage),
            );
            let song = modules::runtime::SongContext {
                id: "test".into(),
                title: query.clone(),
                artists: vec![],
                artist: String::new(),
                album: None,
                duration: None,
                query: query.clone(),
            };
            println!("searchTracks({query:?}) …");
            let found = js.search_tracks(&query, 10, &song)?;
            println!("found {} tracks:", found.len());
            for t in found.iter().take(5) {
                println!("  - {}", serde_json::to_string(t).unwrap_or_default());
            }
            if let Some(first) = found.first() {
                let tid = first.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let quality = m.quality();
                println!("getTrackStreamUrl({tid:?}) …");
                match js.stream_url(tid, &quality, &song, first) {
                    Ok(s) => println!(
                        "stream: {}",
                        serde_json::to_string_pretty(&s).unwrap_or_default()
                    ),
                    Err(e) => println!("stream error: {e:#}"),
                }
            }
            println!("getLyrics …");
            match js.lyrics(&song)? {
                Some(l) => println!(
                    "lyrics: {}",
                    serde_json::to_string_pretty(&l).unwrap_or_default()
                ),
                None => println!("lyrics: none"),
            }
            Ok(())
        }
        Some(Commands::ModuleResolve { module, query }) => {
            let mut mm = modules::archive_tune::manager::ModuleManager::new(config::modules_dir());
            mm.load_from_disk()?;
            if mm.modules.is_empty() {
                println!(
                    "No modules installed in {}",
                    config::modules_dir().display()
                );
                return Ok(());
            }
            let q = query.trim();
            let (title, artist) = match q.rfind(" - ") {
                Some(i) => (q[..i].trim().to_string(), q[i + 3..].trim().to_string()),
                None => (q.to_string(), String::new()),
            };
            if title.is_empty() {
                anyhow::bail!("empty title (expected \"Title - Artist\")");
            }
            let track = crate::core::Track {
                id: "diag".into(),
                title,
                artists: if artist.is_empty() {
                    vec![]
                } else {
                    vec![artist]
                },
                album: None,
                album_id: None,
                duration_secs: None,
                explicit: None,
                isrc: None,
                thumbnail_url: None,
                provider: "diag".into(),
                stream_url: None,
            };
            let mut any = false;
            let attempts = mm.diagnose(&track).await;
            for m in mm.modules.iter() {
                if let Some(only) = module.as_deref() {
                    if m.id() != only {
                        continue;
                    }
                }
                any = true;
                println!(
                    "== {} v{} [{}]",
                    m.id(),
                    m.manifest.module.version,
                    if mm.is_enabled(m) {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
                match attempts.iter().find(|a| a.module_id == m.id()) {
                    Some(a) if a.ok => println!(
                        "  OK — {}",
                        a.url_preview
                            .clone()
                            .unwrap_or_else(|| "stream resolved".into())
                    ),
                    Some(a) => println!("  FAIL — {}", a.detail),
                    None => println!("  (not tested)"),
                }
            }
            if !any {
                anyhow::bail!("no such module (see `tuitone modules`)");
            }
            Ok(())
        }
        Some(Commands::Browse { id }) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let p = providers::default_provider(&cfg)?;
            let tracks = if id.starts_with("MPRE") {
                p.album_tracks(&id).await?
            } else if id.starts_with("VL") || id.starts_with("PL") {
                p.playlist_tracks(&id).await?
            } else {
                p.artist_tracks(&id).await?
            };
            println!("{} tracks:", tracks.len());
            for (i, t) in tracks.iter().enumerate() {
                println!(
                    "{}. {} — {} [{}] ({})",
                    i + 1,
                    t.title,
                    t.artist_line(),
                    t.duration_str(),
                    t.id
                );
            }
            if id.starts_with("UC") {
                match p.artist_releases(&id).await {
                    Ok(rels) => {
                        println!("\n{} releases:", rels.len());
                        for r in &rels {
                            println!(
                                "[{kind}] {title} ({year}) ({id})",
                                kind = r.kind,
                                title = r.title,
                                year = r.year.map(|y| y.to_string()).unwrap_or_else(|| "?".into()),
                                id = r.id
                            );
                        }
                    }
                    Err(e) => println!("\nreleases failed: {e:#}"),
                }
            }
            Ok(())
        }
        Some(Commands::ModuleConfig { id, key, value }) => {
            let mut mm = modules::archive_tune::manager::ModuleManager::new(config::modules_dir());
            mm.load_from_disk()?;
            let m = mm.modules.iter().find(|m| m.id() == id).context(format!(
                "module '{id}' is not installed (see `tuitone modules`; dir: {})",
                config::modules_dir().display()
            ))?;
            let show_secret = |v: &serde_json::Value| -> String {
                if v.is_null() {
                    "(not set)".into()
                } else {
                    v.to_string()
                }
            };
            match (key, value) {
                (None, _) => {
                    println!("Module {} v{}", m.id(), m.manifest.module.version);
                    println!(
                        "settings file: {}",
                        config::modules_dir()
                            .join(format!("{id}.settings.json"))
                            .display()
                    );
                    for (k, def) in &m.manifest.module.settings {
                        let cur = m.settings_values.get(k).unwrap_or(&serde_json::Value::Null);
                        // Never print secret values, only whether they are set.
                        let shown = if def.secret || def.stype == "password" {
                            if cur.is_null() {
                                "(not set)".into()
                            } else {
                                "(set, hidden)".into()
                            }
                        } else {
                            show_secret(cur)
                        };
                        println!(
                            "- {k} [{}]{}{}: {} (default: {})",
                            def.canonical_type(),
                            if def.required { " required" } else { "" },
                            if def.secret { " secret" } else { "" },
                            def.label.clone().unwrap_or_default(),
                            def.effective_default()
                                .map(|d| d.to_string())
                                .unwrap_or_else(|| "null".into()),
                        );
                        println!("    current: {shown}");
                    }
                    Ok(())
                }
                (Some(k), None) => {
                    let def = m
                        .manifest
                        .module
                        .settings
                        .get(&k)
                        .context(format!("unknown setting '{k}'"))?;
                    let cur = m
                        .settings_values
                        .get(&k)
                        .unwrap_or(&serde_json::Value::Null);
                    if def.secret || def.stype == "password" {
                        println!(
                            "{k}: {}",
                            if cur.is_null() {
                                "(not set)"
                            } else {
                                "(set, hidden)"
                            }
                        );
                    } else {
                        println!("{k}: {cur}");
                    }
                    Ok(())
                }
                (Some(k), Some(v)) => {
                    if !m.manifest.module.settings.contains_key(&k) {
                        anyhow::bail!("unknown setting '{k}' for module '{id}'");
                    }
                    let parsed: serde_json::Value =
                        serde_json::from_str(&v).unwrap_or(serde_json::Value::String(v.clone()));
                    mm.set_setting(&id, &k, parsed)?;
                    println!("OK: {id}.{k} saved (passwords/secrets are never printed back).");
                    Ok(())
                }
            }
        }
        Some(Commands::Lyrics {
            artist,
            title,
            album,
            duration,
        }) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let track = crate::core::Track {
                id: String::new(),
                title,
                artists: vec![artist],
                album,
                album_id: None,
                duration_secs: duration,
                explicit: None,
                isrc: None,
                thumbnail_url: None,
                provider: "cli".into(),
                stream_url: None,
            };
            let order = crate::lyrics::normalize_order(&cfg.lyrics.providers);
            println!(
                "providers: {}",
                order
                    .iter()
                    .map(|p| format!("{p:?}"))
                    .collect::<Vec<_>>()
                    .join(" > ")
            );
            match crate::lyrics::fetch_lyrics_ordered(&track, &order, cfg.lyrics.timeout_secs).await
            {
                Some(l) => {
                    println!("format: {}", l.format);
                    println!("author: {}", l.author.unwrap_or_default());
                    println!("source: {}", l.source_url.unwrap_or_default());
                    let lines = if l.format == "ttml" {
                        crate::lyrics::parse_ttml(&l.text)
                    } else {
                        crate::lyrics::parse_lrc(&l.text)
                    };
                    let worded = lines.iter().filter(|l| l.words.len() > 1).count();
                    println!("synced lines: {} (word-timed: {worded})", lines.len());
                    for line in lines.iter().take(8) {
                        println!("[{:06.2}] {}", line.time_secs, line.text);
                    }
                }
                None => println!("no lyrics found"),
            }
            Ok(())
        }
        Some(Commands::Discord) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            println!("enabled: {}", cfg.discord.enabled);
            let id = cfg.discord.client_id.trim();
            if id.is_empty() {
                println!("client_id: (missing — paste the Application ID from https://discord.com/developers → Applications)");
            } else {
                println!(
                    "client_id: set ({} chars, …{})",
                    id.len(),
                    &id[id.len().saturating_sub(4)..]
                );
            }
            for line in crate::discord::probe(id) {
                println!("{line}");
            }
            // Catch the classic trap: the ID is written *somewhere* in the
            // file but wasn't picked up (wrong header/key spelling).
            if let Ok(raw) = std::fs::read_to_string(config::config_dir().join("config.toml")) {
                let low = raw.to_lowercase();
                let mentions_id = [
                    "client_id",
                    "client-id",
                    "clientid",
                    "appid",
                    "app_id",
                    "app-id",
                    "application_id",
                    "application-id",
                ]
                .iter()
                .any(|k| low.contains(k));
                if mentions_id && id.is_empty() {
                    println!("warning: the file mentions a client id, but [discord].client_id was NOT picked up — it must sit under an exact lowercase [discord] header with the exact key `client_id` (watch out for [Discord], client-id, clientID, app_id …). Unknown keys are kept as-is, so fix the spelling instead of retyping the value.");
                }
                if raw.contains("[Discord]") || raw.contains("[DISCORD]") {
                    println!("warning: found [Discord] with a capital letter — TOML headers are case-sensitive, use [discord].");
                }
            }
            if !cfg.discord.enabled {
                println!(
                    "hint: presence is OFF — set enabled = true under [discord] in {}",
                    config::config_dir().join("config.toml").display()
                );
            }
            Ok(())
        }
        Some(Commands::Media) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            for line in crate::platform::media_controls::probe(cfg.media.enabled).await {
                println!("{line}");
            }
            if cfg.media.enabled {
                println!(
                    "hint: start the TUI, then control it with media keys, \
                     `playerctl -p tuitone play-pause`, or your desktop's media widget"
                );
            } else {
                println!(
                    "hint: media controls is OFF — set enabled = true under [media] in {} (or toggle it in Settings)",
                    config::config_dir().join("config.toml").display()
                );
            }
            Ok(())
        }
        Some(Commands::Spectrum { url, format }) => {
            let headers = std::collections::HashMap::new();
            let cfg = config::Config::load(None)?;
            match crate::spectrum::SpectrumAnalyzer::start(
                &url,
                &headers,
                format.as_deref(),
                &cfg.spectrum.ffmpeg_binary,
            ) {
                None => {
                    println!("skipped: unsupported URL, or a manifest without an ffmpeg decoder configured");
                    println!("hint: pass an http(s):// or file:// audio URL, set [spectrum] ffmpeg_binary, or check the format hint");
                }
                Some(a) => {
                    println!("analyzing (10s max, Ctrl-C to stop)…");
                    for i in 1..=20 {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        match a.spectrum_at(i as f64 * 0.5) {
                            Some(b) => {
                                let peak = b
                                    .iter()
                                    .enumerate()
                                    .max_by(|x, y| x.1.partial_cmp(y.1).unwrap())
                                    .map(|(k, _)| k)
                                    .unwrap_or(0);
                                let bar: String = b
                                    .iter()
                                    .map(|v| {
                                        let g = ['_', '.', '-', '=', '#'];
                                        g[(v.clamp(0.0, 1.0) * 4.0).round() as usize].to_string()
                                    })
                                    .collect();
                                println!("t={:4.1}s peak={:2} [{bar}]", i as f64 * 0.5, peak);
                                if i >= 6 && b.iter().any(|v| *v > 0.01) {
                                    break;
                                }
                            }
                            None => println!("t={:4.1}s …decoding", i as f64 * 0.5),
                        }
                    }
                }
            }
            Ok(())
        }
        Some(Commands::Login {
            token,
            cookie,
            index,
        }) => {
            let mut cfg = config::Config::load(cli.config.as_deref())?;
            let (kind, secret) = match (token, cookie) {
                (Some(t), _) => ("token", t),
                (None, Some(c)) => ("cookie", c),
                (None, None) => {
                    println!("Sign in to YouTube Music (same model as ArchiveTune)\n");
                    println!("Option A — cookie (recommended, long-lived):");
                    println!("  1. Open https://music.youtube.com in a browser and sign in.");
                    println!(
                        "  2. DevTools → Network → any `youtubei/v1` request → Request Headers."
                    );
                    println!(
                        "  3. Copy the `cookie:` header (must contain LOGIN_INFO=… and SAPISID=…)."
                    );
                    println!("Option B — Google OAuth access token (starts with ya29., expires in ~1 h).\n");
                    print!("Paste cookie or token, then Enter: ");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line)?;
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        anyhow::bail!("nothing pasted");
                    }
                    let low = line.to_lowercase();
                    if low.contains("sapisid=") || low.contains("login_info=") {
                        ("cookie", line)
                    } else {
                        ("token", line)
                    }
                }
            };
            cfg.ytmusic.account_index = index;
            let secret = secret.trim().to_string();
            if kind == "cookie" {
                providers::ytmusic::validate_login_cookie(&secret)?;
                cfg.ytmusic.cookie = secret.clone();
                cfg.ytmusic.auth_token.clear();
                // Brand accounts need the delegated page id for X-Goog-PageId.
                if let Some(sync) = providers::ytmusic::cookie_data_sync_id(&secret) {
                    cfg.ytmusic.data_sync_id = sync.to_string();
                } else {
                    cfg.ytmusic.data_sync_id.clear();
                }
            } else {
                cfg.ytmusic.auth_token = secret;
                cfg.ytmusic.data_sync_id.clear();
            }
            let y = ytmusic_for(&cfg)?;
            match y.fetch_account_info().await {
                Ok(info) => {
                    cfg.ytmusic.account_name = info.name.clone();
                    cfg.ytmusic.account_email = info.email.clone();
                    if !info.visitor_data.is_empty() {
                        cfg.ytmusic.visitor_data = info.visitor_data.clone();
                    }
                    cfg.save()?;
                    protect_config(&cfg);
                    let email = if info.email.is_empty() {
                        String::new()
                    } else {
                        format!(" <{}>", info.email)
                    };
                    println!("Signed in as {}{email}", info.name);
                    println!(
                        "Saved to {} (owner-only permissions).",
                        config::config_dir().join("config.toml").display()
                    );
                    println!(
                        "Suggestions: ready · history saving: {} · threshold {} s",
                        if cfg.ytmusic.save_history {
                            "on"
                        } else {
                            "off"
                        },
                        cfg.ytmusic.history_threshold_secs
                    );
                    if kind == "token" {
                        println!("note: OAuth tokens expire in ~1 h — `tuitone login` again or use a cookie.");
                    }
                }
                Err(e) => {
                    eprintln!("Login failed: {e:#}");
                    eprintln!("hint: copy the WHOLE cookie header (LOGIN_INFO + SAPISID), or a fresh token; also check clock sync.");
                }
            }
            Ok(())
        }
        Some(Commands::Logout) => {
            let mut cfg = config::Config::load(cli.config.as_deref())?;
            cfg.ytmusic.cookie.clear();
            cfg.ytmusic.auth_token.clear();
            cfg.ytmusic.data_sync_id.clear();
            cfg.ytmusic.account_name.clear();
            cfg.ytmusic.account_email.clear();
            cfg.ytmusic.account_index = 0;
            cfg.save()?;
            protect_config(&cfg);
            println!("Signed out — YouTube Music runs anonymously again.");
            Ok(())
        }
        Some(Commands::Account) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let y = ytmusic_for(&cfg)?;
            println!("login: {}", if y.is_logged_in() { "yes" } else { "no" });
            if !y.is_logged_in() {
                println!("hint: run `tuitone login` (cookie or Google token).");
                return Ok(());
            }
            println!(
                "method: {}",
                if !cfg.ytmusic.cookie.trim().is_empty() {
                    "cookie (SAPISIDHASH)"
                } else {
                    "Google OAuth bearer token"
                }
            );
            if !cfg.ytmusic.account_name.is_empty() || !cfg.ytmusic.account_email.is_empty() {
                println!(
                    "saved: {} <{}>",
                    cfg.ytmusic.account_name, cfg.ytmusic.account_email
                );
            }
            println!(
                "visitorData: {}",
                if cfg.ytmusic.visitor_data.is_empty() {
                    "(none)"
                } else {
                    "set"
                }
            );
            println!(
                "history saving: {} (threshold {} s)",
                if cfg.ytmusic.save_history {
                    "on"
                } else {
                    "off"
                },
                cfg.ytmusic.history_threshold_secs
            );
            match y.fetch_account_info().await {
                Ok(info) => {
                    let email = if info.email.is_empty() {
                        String::new()
                    } else {
                        format!(" <{}>", info.email)
                    };
                    let handle = if info.channel_handle.trim().is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", info.channel_handle.trim())
                    };
                    println!("verified: {}{email}{handle}", info.name);
                }
                Err(e) => println!(
                    "verify: FAILED ({e:#}) — run `tuitone login` with a fresh cookie/token"
                ),
            }
            Ok(())
        }
        Some(Commands::History { remote, limit }) => {
            if remote {
                let cfg = config::Config::load(cli.config.as_deref())?;
                let y = ytmusic_for(&cfg)?;
                if !y.is_logged_in() {
                    anyhow::bail!("account history needs a login — run `tuitone login`");
                }
                let tracks = y.fetch_history().await?;
                if tracks.is_empty() {
                    println!("no history returned (listen to something on YouTube Music first)");
                }
                for (i, t) in tracks.iter().take(limit).enumerate() {
                    println!(
                        "{:>3}. {} — {} [{}]",
                        i + 1,
                        t.title,
                        t.artist_line(),
                        t.duration_str()
                    );
                }
            } else {
                let p = config::data_dir().join("history.json");
                let tracks: Vec<core::Track> = std::fs::read_to_string(&p)
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                if tracks.is_empty() {
                    println!("local history is empty — play something in the TUI first");
                }
                for (i, t) in tracks.iter().take(limit).enumerate() {
                    println!(
                        "{:>3}. {} — {} [{}]",
                        i + 1,
                        t.title,
                        t.artist_line(),
                        t.duration_str()
                    );
                }
            }
            Ok(())
        }
        Some(Commands::Suggest { query }) => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let y = ytmusic_for(&cfg)?;
            let s = y.fetch_suggestions(&query).await?;
            println!("queries:");
            for q in &s.queries {
                println!("  {q}");
            }
            if s.queries.is_empty() {
                println!("  (none)");
            }
            println!("items:");
            for t in &s.items {
                println!("  {} — {}", t.title, t.artist_line());
            }
            if s.items.is_empty() {
                println!("  (none)");
            }
            Ok(())
        }
        Some(Commands::Tui) | None => {
            let cfg = config::Config::load(cli.config.as_deref())?;
            let mut application = app::App::new(cfg, cli.no_player).await?;
            application.run().await?;
            Ok(())
        }
    }
}
