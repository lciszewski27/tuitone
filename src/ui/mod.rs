//! Modern TUI — dark rounded theme, keyboard-driven, vim-like.
//!
//! Split by concern: [`theme`] owns the palette and shared widgets, one
//! module per screen, [`visualizer`] the lyrics + spectrum rendering, and
//! [`player`] the now-playing footer. [`draw`] wires them together.

mod browse;
mod header;
mod library;
mod now;
mod player;
mod queue;
mod search;
mod settings;
pub(crate) mod theme;
mod visualizer;

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::Style,
    widgets::Block,
    Frame,
};

use crate::app::Screen;
use theme::*;

use browse::draw_browse;
use header::draw_header;
use library::draw_library;
use now::draw_now_playing;
use player::draw_player;
use queue::draw_queue;
use search::draw_search;
use settings::{draw_help, draw_settings};

#[cfg(test)]
static DRAW_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn draw(f: &mut Frame, app: &crate::app::App) {
    // Tests render several apps in parallel threads while the palette is
    // process-wide; serialise test draws so they cannot observe each
    // other's intermediate palette.
    #[cfg(test)]
    let _draw_guard = DRAW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The Settings theme picker only updates config state; sync the
    // process-wide palette here so the change lands before this frame.
    let mut palette = app
        .themes
        .find(&app.cfg.ui.theme)
        .map(|e| e.palette)
        .unwrap_or_else(|| app.themes.default_entry().palette);
    if app.cfg.ui.transparent_background {
        palette = palette.without_background();
    }
    if theme::active_palette() != palette {
        theme::set_active_palette(palette);
    }
    // Links from the previous frame are stale; widgets re-register the
    // ones they actually draw (and keep visible) below.
    app.clear_click_targets();
    f.render_widget(
        Block::default().style(Style::default().bg(BG.into()).fg(TEXT.into())),
        f.area(),
    );
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Min(8),
            Constraint::Length(5),
        ])
        .split(f.area());

    draw_header(f, app, root[0]);

    match app.screen {
        Screen::Search => draw_search(f, app, root[1]),
        Screen::Browse => draw_browse(f, app, root[1]),
        Screen::Queue => draw_queue(f, app, root[1]),
        Screen::Library => draw_library(f, app, root[1]),
        Screen::Settings => draw_settings(f, app, root[1]),
        Screen::Help => draw_help(f, app, root[1]),
        Screen::NowPlaying => draw_now_playing(f, app, root[1]),
    }

    draw_player(f, app, root[2]);

    // Modal popups render last, over everything else; while one is open
    // links underneath must not be clickable through it.
    if app.lyrics_overlay {
        app.clear_click_targets();
        visualizer::draw_lyrics_overlay(f, app);
    }
    if app.theme_overlay {
        app.clear_click_targets();
        settings::draw_theme_overlay(f, app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Render any screen to a plain-text grid with ratatui's TestBackend.
    /// Catches layout/content regressions without a terminal.
    async fn render_screen(screen: crate::app::Screen, w: u16, h: u16) -> String {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = screen;
        let backend = TestBackend::new(w, h);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| draw(f, &app)).unwrap();
        let buffer = term.backend().buffer();
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[tokio::test]
    async fn every_screen_renders_its_title() {
        // Each screen must draw its distinctive card/title, at both a roomy
        // and a narrow size (the header tabs must not hide the content).
        for (w, h) in [(120, 40), (70, 24)] {
            assert!(render_screen(crate::app::Screen::Search, w, h)
                .await
                .contains("YouTube Music"));
            assert!(render_screen(crate::app::Screen::Settings, w, h)
                .await
                .contains("Autoplay next track"));
            assert!(render_screen(crate::app::Screen::Help, w, h)
                .await
                .contains("Navigate & play"));
            assert!(render_screen(crate::app::Screen::NowPlaying, w, h)
                .await
                .contains("Spectrum"));
        }
    }

    #[tokio::test]
    async fn narrow_screens_stack_and_stay_readable() {
        // Below the side-by-side threshold the panes stack, so labels keep
        // their full width instead of being truncated to a few cells.
        let settings = render_screen(crate::app::Screen::Settings, 70, 24).await;
        assert!(settings.contains("Autoplay next track"), "{settings}");
        assert!(settings.contains("Modules & status"), "{settings}");
        let help = render_screen(crate::app::Screen::Help, 70, 24).await;
        assert!(help.contains("search (←/→ · Del · Ctrl+W edit)"), "{help}");
        let library = render_screen(crate::app::Screen::Library, 70, 24).await;
        assert!(library.contains("Favorites"), "{library}");
        assert!(library.contains("Recently played"), "{library}");
    }

    #[tokio::test]
    async fn lyrics_overlay_shows_candidates_with_previews() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        let mk = |author: &str, url: &str, text: &str| crate::core::Lyrics {
            format: "lrc".into(),
            text: text.into(),
            author: Some(author.into()),
            source_url: Some(url.into()),
            author_url: None,
        };
        app.lyrics_choices = vec![
            mk(
                "boidu",
                "https://unison.betterlyrics.org/song/Ugr4KKK_SqY",
                "[00:01.00]unison first line",
            ),
            mk(
                "lrclib",
                "https://lrclib.net",
                "[00:01.00]lrclib first line",
            ),
        ];
        app.lyrics_choice_previews = app
            .lyrics_choices
            .iter()
            .map(crate::lyrics::preview_lines)
            .collect();
        app.lyrics_overlay = true;
        app.lyrics_choice_sel = 0;
        for (w, h) in [(110u16, 30u16), (70, 24)] {
            let backend = TestBackend::new(w, h);
            let mut term = Terminal::new(backend).unwrap();
            term.draw(|f| draw(f, &app)).unwrap();
            let buffer = term.backend().buffer();
            let text: String = buffer
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<Vec<_>>()
                .join("");
            assert!(text.contains("Lyrics source"), "{w}x{h}:\n{text}");
            assert!(text.contains("Unison"), "{w}x{h}:\n{text}");
            assert!(text.contains("unison first line"), "{w}x{h}:\n{text}");
            assert!(text.contains("lrclib first line"), "{w}x{h}:\n{text}");
        }
    }

    #[tokio::test]
    async fn header_keeps_brand_and_drops_tabs_when_narrow() {
        let narrow = render_screen(crate::app::Screen::Search, 60, 20).await;
        assert!(narrow.contains("tuitone"), "brand stays visible: {narrow}");
        // At 60 columns the tab row cannot fit next to the status chip.
        assert!(
            !narrow.contains("6:Help"),
            "tabs yield to content: {narrow}"
        );
    }

    #[tokio::test]
    async fn footer_does_not_repeat_the_title() {
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.current = Some(crate::core::Track {
            id: "x".into(),
            title: "Unique Title".into(),
            artists: vec!["A".into()],
            album: Some("Unique Title".into()), // YT singles alias album=title
            duration_secs: Some(200),
            ..Default::default()
        });
        app.status = "Session restored".into();
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let backend = TestBackend::new(120, 40);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| draw(f, &app)).unwrap();
        let buffer = term.backend().buffer();
        let mut footer = String::new();
        for y in 34..40 {
            for x in 0..120 {
                footer.push_str(buffer[(x, y)].symbol());
            }
            footer.push('\n');
        }
        assert_eq!(
            footer.matches("Unique Title").count(),
            1,
            "title must appear once in the footer:\n{footer}"
        );
    }

    #[tokio::test]
    async fn footer_shows_repeat_and_shuffle_only_when_active() {
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.current = Some(crate::core::Track {
            id: "x".into(),
            title: "Song".into(),
            artists: vec!["A".into()],
            duration_secs: Some(200),
            ..Default::default()
        });
        app.queue = vec![app.current.clone().unwrap()];
        app.queue_pos = Some(0);
        let text = buffer_text(&render_custom(&app, 110, 30).await, 110, 30);
        assert!(
            !text.contains("Repeat") && !text.contains("Shuffle"),
            "{text}"
        );

        app.cfg
            .player
            .set_repeat_mode(crate::config::RepeatMode::All);
        app.cfg.player.shuffle = true;
        let text = buffer_text(&render_custom(&app, 110, 30).await, 110, 30);
        assert!(text.contains("Repeat all"), "{text}");
        assert!(text.contains("Shuffle"), "{text}");

        app.cfg
            .player
            .set_repeat_mode(crate::config::RepeatMode::One);
        let text = buffer_text(&render_custom(&app, 110, 30).await, 110, 30);
        assert!(text.contains("Repeat one"), "{text}");
    }

    /// Render an app with the given setup to a TestBackend buffer grid.
    async fn render_custom(app: &crate::app::App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let backend = TestBackend::new(w, h);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        term.backend().buffer().clone()
    }

    fn buffer_text(buffer: &ratatui::buffer::Buffer, w: u16, h: u16) -> String {
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[tokio::test]
    async fn track_durations_right_align() {
        // Durations form a right-hand column: both tracks' m:ss labels end
        // at the same column despite very different title lengths.
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = crate::app::Screen::Search;
        app.query = "x".into(); // non-empty: results, not Discover
        app.results.tracks = vec![
            crate::core::Track {
                id: "a".into(),
                title: "Short".into(),
                artists: vec!["A".into()],
                duration_secs: Some(225),
                ..Default::default()
            },
            crate::core::Track {
                id: "b".into(),
                title: "A much longer track title that takes more room".into(),
                artists: vec!["Some Artist".into()],
                duration_secs: Some(65),
                ..Default::default()
            },
            crate::core::Track {
                id: "c".into(),
                title: "No duration known".into(),
                artists: vec!["Someone".into()],
                duration_secs: None,
                ..Default::default()
            },
        ];
        let text = buffer_text(&render_custom(&app, 110, 30).await, 110, 30);
        let cols: Vec<usize> = ["3:45", "1:05"]
            .iter()
            .map(|d| {
                let line = text.lines().find(|l| l.contains(d)).expect(d);
                // Byte offsets differ because box-drawing glyphs are
                // multibyte; compare display columns instead.
                let at = line.rfind(d).expect(d);
                textwrap::core::display_width(&line[..at]) + textwrap::core::display_width(d)
            })
            .collect();
        assert_eq!(
            cols[0], cols[1],
            "durations must share a right column:\n{text}"
        );
        // Unknown durations hide the column instead of showing a placeholder.
        let unknown_row = text
            .lines()
            .find(|l| l.contains("No duration known"))
            .expect("unknown-duration row");
        assert!(
            !unknown_row.contains("--:--"),
            "no placeholder duration on the row:\n{unknown_row}"
        );
    }

    #[tokio::test]
    async fn settings_on_renders_as_filled_pill() {
        // ON values are filled pills: black text on the GOOD green.
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = crate::app::Screen::Settings;
        let buf = render_custom(&app, 110, 30).await;
        let mut found = false;
        for y in 0..30u16 {
            for x in 0..109u16 {
                let c = &buf[(x, y)];
                if c.symbol() == "O"
                    && buf[(x + 1, y)].symbol() == "N"
                    && c.bg == ratatui::style::Color::from(GOOD)
                {
                    found = true;
                }
            }
        }
        assert!(found, "expected an ON pill with GOOD background");
    }

    #[tokio::test]
    async fn settings_theme_row_is_visible_and_named() {
        for (w, h) in [(110, 30), (70, 24)] {
            let mut app = crate::app::App::new(crate::config::Config::default(), true)
                .await
                .unwrap();
            app.screen = crate::app::Screen::Settings;
            app.settings_sel = 13;
            let buf = render_custom(&app, w, h).await;
            let text = buffer_text(&buf, w, h);
            assert!(
                text.contains("Theme"),
                "missing Theme row at {w}x{h}:\n{text}"
            );
            assert!(
                text.contains("Tokyo Night"),
                "missing current theme value at {w}x{h}:\n{text}"
            );
            assert!(
                text.contains("9 themes"),
                "missing theme count hint at {w}x{h}:\n{text}"
            );
        }
    }

    #[tokio::test]
    async fn transparent_background_leaves_cells_reset() {
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.cfg.ui.transparent_background = true;
        let buf = render_custom(&app, 110, 30).await;
        // Header hairline and footer area: large surfaces with no pill span.
        assert_eq!(buf[(60, 1)].bg, ratatui::style::Color::Reset);
        assert_eq!(buf[(109, 29)].bg, ratatui::style::Color::Reset);
    }

    #[tokio::test]
    async fn theme_overlay_lists_available_themes() {
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = crate::app::Screen::Settings;
        app.theme_overlay = true;
        app.theme_sel = 1;
        let buf = render_custom(&app, 110, 40).await;
        let text = buffer_text(&buf, 110, 40);
        assert!(text.contains("Tokyo Night"), "{text}");
        assert!(text.contains("Catppuccin Mocha"), "{text}");
        assert!(text.contains("Rosé Pine"), "{text}");
        assert!(text.contains("Dracula"), "{text}");
    }

    #[tokio::test]
    async fn now_playing_with_canvas_keeps_spectrum_strip() {
        // With a live canvas, Now Playing takes the graphics layout
        // (animated cover pane + spectrum strip) even though the test
        // terminal has no pixel protocol.
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = crate::app::Screen::NowPlaying;
        app.current = Some(crate::core::Track {
            id: "x".into(),
            title: "misery.".into(),
            artists: vec!["pupsies".into()],
            ..Default::default()
        });
        {
            let mut slot = app.canvas.lock().unwrap();
            let img = std::sync::Arc::new(image::DynamicImage::new_rgb8(8, 8));
            slot.proto = Some(crate::cover::make_protocol(&img));
            slot.frames = vec![img.clone(), img];
            slot.last_swap = std::time::Instant::now();
        }
        assert!(app.canvas_active());
        for (w, h) in [(110, 30), (70, 24)] {
            let text = buffer_text(&render_custom(&app, w, h).await, w, h);
            assert!(text.contains("Spectrum"), "spectrum strip at {w}:\n{text}");
            assert!(text.contains("misery."), "cover title at {w}:\n{text}");
        }
    }

    #[tokio::test]
    async fn queue_screen_is_list_and_now_playing_not_lyrics() {
        // Information architecture: lyrics live only on Now Playing.
        // Queue is the list plus a Now Playing rail, at both sizes.
        for (w, h) in [(110, 30), (70, 24)] {
            let text = render_screen(crate::app::Screen::Queue, w, h).await;
            assert!(text.contains("Queue ·"), "queue list title at {w}:\n{text}");
            assert!(
                text.contains("Now Playing"),
                "now-playing rail at {w}:\n{text}"
            );
            assert!(
                !text.contains("No lyrics for this track"),
                "lyrics must not duplicate onto Queue at {w}:\n{text}"
            );
        }
        // Wide Queue also gets the stats card; narrow drops it.
        let wide = render_screen(crate::app::Screen::Queue, 110, 30).await;
        assert!(wide.contains("Queue stats"), "{wide}");
        let narrow = render_screen(crate::app::Screen::Queue, 70, 24).await;
        assert!(!narrow.contains("Queue stats"), "{narrow}");
    }

    #[tokio::test]
    async fn browse_screen_shows_opened_tracklist() {
        // Enter on an album/artist/playlist in Search opens this screen:
        // kind + title in the card header, tracks with durations listed.
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        app.screen = crate::app::Screen::Browse;
        app.browse_kind_label = "Album".into();
        app.browse_title = "Master of Puppets".into();
        app.browse_subtitle = "Metallica".into();
        app.browse_tracks = vec![
            crate::core::Track {
                id: "t1".into(),
                title: "Battery".into(),
                artists: vec!["Metallica".into()],
                duration_secs: Some(313),
                ..Default::default()
            },
            crate::core::Track {
                id: "t2".into(),
                title: "Master of Puppets".into(),
                artists: vec!["Metallica".into()],
                duration_secs: Some(516),
                ..Default::default()
            },
        ];
        for (w, h) in [(110, 30), (70, 24)] {
            let text = buffer_text(&render_custom(&app, w, h).await, w, h);
            assert!(text.contains("Album"), "{text}");
            assert!(text.contains("Master of Puppets"), "{text}");
            assert!(text.contains("Battery"), "{text}");
            // Album identity lives in the artwork header: artist, count and
            // runtime beside the cover, above the "Tracks" rule.
            assert!(text.contains("Metallica"), "{text}");
            assert!(text.contains("2 tracks"), "{text}");
            assert!(text.contains("Tracks"), "{text}");
            assert!(text.contains("5:13"), "duration shown at {w}:\n{text}");
            // The hint fits at 110; at 70 card_hint drops it whole (by
            // design) rather than clipping it mid-word.
            if w >= 100 {
                assert!(text.contains("Enter play"), "hints at {w}:\n{text}");
            }
        }
    }

    #[tokio::test]
    async fn artist_browse_shows_sections_and_preview() {
        // Artist page: logo/name header, Top tracks + Albums + EPs on
        // the left, selected top track's details on the right.
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        let top = crate::core::Track {
            id: "t1".into(),
            title: "Nothing Else Matters".into(),
            artists: vec!["Metallica".into()],
            album: Some("Metallica".into()),
            duration_secs: Some(388),
            ..Default::default()
        };
        app.screen = crate::app::Screen::Browse;
        app.browse_is_artist = true;
        app.browse_kind_label = "Artist".into();
        app.browse_title = "Metallica".into();
        app.browse_tracks = vec![top.clone()];
        app.browse_albums = vec![crate::core::ArtistRelease {
            id: "MPREb_x".into(),
            title: "Master of Puppets".into(),
            kind: "Album".into(),
            year: Some(1986),
            thumbnail_url: None,
            artists: vec![],
        }];
        app.browse_eps = vec![crate::core::ArtistRelease {
            id: "MPREb_y".into(),
            title: "Garage Days".into(),
            kind: "EP".into(),
            year: Some(1987),
            thumbnail_url: None,
            artists: vec![],
        }];
        app.browse_preview_track = Some(top);
        for (w, h) in [(110, 30), (70, 24)] {
            let text = buffer_text(&render_custom(&app, w, h).await, w, h);
            assert!(text.contains("Artist · Metallica"), "{text}");
            assert!(text.contains("Top tracks"), "{text}");
            assert!(
                text.contains("Nothing Else Matters"),
                "right preview at {w}:\n{text}"
            );
            // Albums/EPs rows are below the fold at 70 cols (the list
            // scrolls); both sections must be visible when wide.
            if w >= 100 {
                assert!(text.contains("Albums"), "{text}");
                assert!(text.contains("EPs"), "{text}");
                assert!(text.contains("Master of Puppets"), "album row:\n{text}");
                assert!(text.contains("Garage Days"), "EP row:\n{text}");
            }
        }
    }

    #[tokio::test]
    async fn discover_has_no_history_pane() {
        // History's home is Library; Discover is recent searches + picks.
        let text = render_screen(crate::app::Screen::Search, 110, 30).await;
        assert!(text.contains("For you"), "{text}");
        assert!(
            !text.contains("Recently played ·"),
            "history pane must not duplicate onto Discover:\n{text}"
        );
    }

    #[tokio::test]
    async fn playing_glyph_animates_only_for_the_current_track() {
        use crate::player::PlayState;
        let mut app = crate::app::App::new(crate::config::Config::default(), true)
            .await
            .unwrap();
        let t = crate::core::Track {
            id: "x".into(),
            title: "T".into(),
            ..Default::default()
        };
        // Non-current rows are blank in every state.
        assert_eq!(playing_glyph(&app, false), "   ");
        app.current = Some(t);
        app.player.state = PlayState::Playing;
        let g = playing_glyph(&app, true);
        assert!(
            ["▁▄▆", "▄▆▁", "▆▁▄", "▃▆▂"].contains(&g),
            "animated frame expected, got {g:?}"
        );
        app.player.state = PlayState::Paused;
        assert_eq!(playing_glyph(&app, true), "▐▐ ");
        app.player.state = PlayState::Stopped;
        assert_eq!(playing_glyph(&app, true), "▪  ");
    }

    #[test]
    fn truncation_respects_width() {
        assert_eq!(truncate_text("hello", 10), "hello");
        let t = truncate_text("hello world", 8);
        assert_eq!(t, "hello w\u{2026}");
        assert!(textwrap::core::display_width(&t) <= 8);
    }
}
