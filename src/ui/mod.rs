//! Modern TUI — dark rounded theme, keyboard-driven, vim-like.
//!
//! Split by concern: [`theme`] owns the palette and shared widgets, one
//! module per screen, [`visualizer`] the lyrics + spectrum rendering, and
//! [`player`] the now-playing footer. [`draw`] wires them together.

mod header;
mod library;
mod now;
mod player;
mod queue;
mod search;
mod settings;
mod theme;
mod visualizer;

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::Style,
    widgets::Block,
    Frame,
};

use crate::app::Screen;
use theme::*;

use header::draw_header;
use library::draw_library;
use now::draw_now_playing;
use player::draw_player;
use queue::draw_queue;
use search::draw_search;
use settings::{draw_help, draw_settings};

pub fn draw(f: &mut Frame, app: &crate::app::App) {
    f.render_widget(
        Block::default().style(Style::default().bg(BG).fg(TEXT)),
        f.area(),
    );
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(6),
        ])
        .split(f.area());

    draw_header(f, app, root[0]);

    match app.screen {
        Screen::Search => draw_search(f, app, root[1]),
        Screen::Queue => draw_queue(f, app, root[1]),
        Screen::Library => draw_library(f, app, root[1]),
        Screen::Settings => draw_settings(f, app, root[1]),
        Screen::Help => draw_help(f, app, root[1]),
        Screen::NowPlaying => draw_now_playing(f, app, root[1]),
    }

    draw_player(f, app, root[2]);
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
        assert!(settings.contains("Spectrum visualizer"), "{settings}");
        let help = render_screen(crate::app::Screen::Help, 70, 24).await;
        assert!(help.contains("search (Enter · Esc cancel)"), "{help}");
        let library = render_screen(crate::app::Screen::Library, 70, 24).await;
        assert!(library.contains("Favorites"), "{library}");
        assert!(library.contains("Recently played"), "{library}");
    }

    #[test]
    fn fit_title_drops_the_hint_before_chopping_it() {
        // Roomy: label + hint.
        assert_eq!(
            fit_title("Queue (3)", Some("x remove"), 40),
            "Queue (3) · x remove"
        );
        // Tight: hint is dropped, label stays whole.
        assert_eq!(
            fit_title("Queue (3)", Some("↑↓ select · Enter play"), 14),
            "Queue (3)"
        );
        // Too tight even for the label: truncated with an ellipsis.
        let t = fit_title("Recently played (12)", None, 12);
        assert!(t.ends_with('…') && textwrap::core::display_width(&t) <= 12);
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

    #[test]
    fn truncation_respects_width() {
        assert_eq!(truncate_text("hello", 10), "hello");
        let t = truncate_text("hello world", 8);
        assert_eq!(t, "hello w\u{2026}");
        assert!(textwrap::core::display_width(&t) <= 8);
    }
}
