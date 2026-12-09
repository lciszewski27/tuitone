//! Now Playing: cover art, synced lyrics, and the spectrum visualizer.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::Style,
    widgets::{Block, Paragraph},
    Frame,
};

use super::theme::*;
use super::visualizer::{
    big_spectrum, draw_lyrics_off, draw_synced_lyrics, spectrum_title, square_placeholder,
};

pub(super) fn draw_now_playing(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    // Side-by-side cover+lyrics needs ~90 cells; below that the panes
    // stack (cover/spectrum on top, lyrics below) instead of squeezing
    // both columns — same rule as Settings/Library (AGENTS.md UI rule 2).
    let wide = area.width >= 90;
    let cols = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints(if wide {
            [Constraint::Percentage(45), Constraint::Percentage(55)]
        } else {
            [Constraint::Percentage(52), Constraint::Min(5)]
        })
        .split(area);

    let cover_title = match &app.current {
        Some(t) => format!("♪ {} — {}", t.title, t.artist_line()),
        None => "♪ Nothing playing".to_string(),
    };
    let (pos, _) = app.progress();
    let spec_title = spectrum_title(app);

    // Text-only terminals (no Kitty/Sixel/iTerm2): hide the cover pane
    // entirely and give all left-column space to a big multi-row
    // spectrum — unless the animated canvas is live, which renders
    // fine as halfblock glyphs and takes the cover pane (ArchiveTune
    // canvas-style motion loop: BetterLyrics/Tidal/Apple video frames,
    // storyboard fallback).
    let canvas_ready = app.canvas_active();
    if !crate::cover::full_image_support() && !canvas_ready {
        let block = card(spec_title);
        let inner = block.inner(cols[0]);
        f.render_widget(block, cols[0]);
        if inner.width >= 8 && inner.height >= 3 {
            let rows = big_spectrum(app, inner.width as usize, inner.height as usize);
            f.render_widget(Paragraph::new(rows), inner);
        }
        if app.cfg.ui.show_lyrics_pane {
            draw_synced_lyrics(f, app, cols[1], pos);
        } else {
            draw_lyrics_off(f, cols[1]);
        }
        return;
    }

    // Left: big cover (all remaining space) + EQ strip. The strip shrinks
    // on short panes (stacked layout) so the cover keeps ≥3 rows; on very
    // short panes the cover card is dropped entirely and the spectrum
    // takes the whole left pane instead of an empty bordered box.
    let show_cover = cols[0].height >= 10;
    let spec_h = if cols[0].height >= 24 {
        6
    } else if cols[0].height >= 14 {
        5
    } else {
        3
    };
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if show_cover {
            [Constraint::Min(4), Constraint::Length(spec_h)]
        } else {
            [Constraint::Length(0), Constraint::Min(3)]
        })
        .split(cols[0]);

    let has_cover = app.cover.lock().map(|s| s.proto.is_some()).unwrap_or(false);
    if canvas_ready {
        // Animated canvas replaces the static cover while it plays.
        let block = card(fit_title(&cover_title, Some("canvas"), left[0].width));
        let inner = block.inner(left[0]);
        f.render_widget(block, left[0]);
        f.render_widget(Block::default().style(Style::default().bg(BG)), inner);
        if let Ok(mut slot) = app.canvas.lock() {
            crate::cover::render_cover(f, inner, slot.proto.as_mut());
        }
    } else if has_cover {
        let block = card(fit_title(&cover_title, None, left[0].width));
        let inner = block.inner(left[0]);
        f.render_widget(block, left[0]);
        // Pixel protocols write graphics outside ratatui's cell diff, so a
        // previous frame's image is not cleared by the next one. Erase the
        // area explicitly before drawing the current image.
        f.render_widget(Block::default().style(Style::default().bg(BG)), inner);
        if let Ok(mut slot) = app.cover.lock() {
            crate::cover::render_cover(f, inner, slot.proto.as_mut());
        }
    } else {
        let block = card(fit_title(&cover_title, None, left[0].width));
        let inner = block.inner(left[0]);
        f.render_widget(block, left[0]);
        if inner.width >= 8 && inner.height >= 5 {
            let rows = square_placeholder(inner.width as usize, inner.height as usize, "no cover");
            f.render_widget(Paragraph::new(rows), inner);
        }
    }

    // Compact multi-row spectrum. It used to be a 5-row card with a single
    // line of glyphs inside, so it took space without looking like a spectrum.
    let block = card(spec_title);
    let inner = block.inner(left[1]);
    f.render_widget(block, left[1]);
    if inner.width >= 8 && inner.height >= 1 {
        let rows = big_spectrum(app, inner.width as usize, inner.height as usize);
        f.render_widget(Paragraph::new(rows), inner);
    }

    // Right: synced lyrics with current-line highlight, auto-scrolled.
    if app.cfg.ui.show_lyrics_pane {
        draw_synced_lyrics(f, app, cols[1], pos);
    } else {
        draw_lyrics_off(f, cols[1]);
    }
}
