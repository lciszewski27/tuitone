//! Now Playing: a hero card (cover art, track identity, progress), a compact
//! spectrum strip, and the synced lyrics pane.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

use super::theme::*;
use super::visualizer::{big_spectrum, draw_lyrics_off, draw_synced_lyrics, spectrum_title};

pub(super) fn draw_now_playing(f: &mut Frame, app: &crate::app::App, area: Rect) {
    // Side-by-side cover+lyrics needs ~90 cells; below that the panes
    // stack (hero/spectrum on top, lyrics below) instead of squeezing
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

    // Left: hero on top, spectrum strip pinned below it. The strip stays
    // even on short panes so the screen always shows live audio.
    let spec_h = if cols[0].height >= 24 {
        6
    } else if cols[0].height >= 12 {
        4
    } else {
        3
    };
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(spec_h)])
        .split(cols[0]);

    draw_hero(f, app, left[0], wide);
    draw_spectrum_strip(f, app, left[1]);

    // Right: synced lyrics with the current line pinned to the middle.
    if app.cfg.ui.show_lyrics_pane {
        let (pos, _) = app.progress();
        draw_synced_lyrics(f, app, cols[1], pos);
    } else {
        draw_lyrics_off(f, cols[1]);
    }
}

fn draw_hero(f: &mut Frame, app: &crate::app::App, area: Rect, wide: bool) {
    let title = match &app.current {
        Some(t) => t.title.clone(),
        None => "Nothing playing".to_string(),
    };
    let block = card_hint(
        "Now Playing",
        Some(if wide { "Space pause" } else { "" }),
        false,
        area.width,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }

    let (pos, dur) = app.progress();
    let ratio = match dur {
        Some(d) if d > 0.0 => (pos / d).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let (state_label, state_c) = match app.player.state {
        crate::player::PlayState::Playing => ("PLAYING", GOOD.into()),
        crate::player::PlayState::Paused => ("PAUSED", WARN.into()),
        crate::player::PlayState::Stopped => ("STOPPED", DIM.into()),
    };

    let (artist, album) = match &app.current {
        Some(t) => (
            t.artist_line(),
            t.album
                .clone()
                .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(&t.title)),
        ),
        None => ("Press / and search to start".to_string(), None),
    };
    let w = inner.width as usize;

    // The text block is built first: title, artist, (album), progress,
    // and — only when wide — the state line. Narrow terminals drop the
    // optional lines instead of squeezing artwork and text into 4 rows.
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            truncate_text(&title, w),
            Style::default()
                .fg(TEXT.into())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate_text(&artist, w),
            Style::default().fg(SUBTEXT.into()),
        )),
    ];
    if inner.height >= 4 {
        let mut meta: Vec<Span> = Vec::new();
        if let Some(album) = album {
            meta.push(Span::styled(album, Style::default().fg(ACCENT2.into())));
        }
        if wide && inner.height >= 5 {
            if let Some(d) = dur {
                if !meta.is_empty() {
                    meta.push(dim_span("  ·  "));
                }
                meta.push(dim_span(fmt_clock(d)));
            }
        }
        if !meta.is_empty() {
            lines.push(Line::from(truncate_spans(meta, w)));
        }
    }
    // Progress: times at both ends, bar in between.
    let pos_s = fmt_clock(pos);
    let dur_s = dur.map(fmt_clock).unwrap_or_else(|| "--:--".into());
    let bar_w = w.saturating_sub(pos_s.len() + dur_s.len() + 3).max(6);
    let mut progress = vec![Span::styled(
        format!("{pos_s} "),
        Style::default().fg(SUBTEXT.into()),
    )];
    progress.extend(progress_bar(ratio, bar_w));
    progress.push(Span::styled(
        format!(" {dur_s}"),
        Style::default().fg(DIM.into()),
    ));
    lines.push(Line::from(progress));
    if wide && inner.height >= 6 {
        let mut state = vec![pill(state_label, state_c)];
        if let Some(info) = app.current_info.as_deref().filter(|s| !s.is_empty()) {
            state.push(Span::styled(
                format!("  {info}"),
                Style::default()
                    .fg(DIM.into())
                    .add_modifier(Modifier::ITALIC),
            ));
        }
        lines.push(Line::from(truncate_spans(state, w)));
    }

    // Artwork takes whatever height is left over, but only when it can be
    // a meaningful square; otherwise the text owns the card and centers.
    let text_h = lines.len() as u16;
    let free = inner.height.saturating_sub(text_h + 1);
    let show_art = free >= 6 && inner.width >= 16;
    let (art_area, text_area) = if show_art {
        (
            Some(Rect {
                height: free,
                ..inner
            }),
            Rect {
                y: inner.y + free + 1,
                height: text_h,
                ..inner
            },
        )
    } else {
        (
            None,
            Rect {
                y: inner.y + inner.height.saturating_sub(text_h) / 2,
                height: text_h,
                ..inner
            },
        )
    };

    if let Some(rows0) = art_area {
        let art = centered_square(rows0);
        let canvas_ready = app.canvas_active();
        let has_cover = app.cover.lock().map(|s| s.proto.is_some()).unwrap_or(false);
        if (canvas_ready || has_cover) && art.width >= 4 && art.height >= 2 {
            f.render_widget(
                Block::default().style(Style::default().bg(PANEL.into())),
                art,
            );
            if canvas_ready {
                if let Ok(mut slot) = app.canvas.lock() {
                    crate::cover::render_cover(f, art, slot.proto.as_mut());
                }
            } else if let Ok(mut slot) = app.cover.lock() {
                crate::cover::render_cover(f, art, slot.proto.as_mut());
            }
        } else if art.width >= 8 && art.height >= 3 {
            let tile = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(BORDER.into()))
                .style(Style::default().bg(PANEL.into()));
            let tile_inner = tile.inner(art);
            f.render_widget(tile, art);
            let hint = if tile_inner.width >= 24 {
                "Album art appears here."
            } else {
                ""
            };
            empty_state(f, tile_inner, "♪", "No cover art", hint);
        }
    }
    f.render_widget(Paragraph::new(lines), text_area);
}

fn draw_spectrum_strip(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let block = card(spectrum_title(app));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width >= 8 && inner.height >= 1 {
        let rows = big_spectrum(app, inner.width as usize, inner.height as usize);
        f.render_widget(Paragraph::new(rows), inner);
    }
}

/// Largest square (in cells, 2:1 cell aspect) that fits `area`, centered.
fn centered_square(area: Rect) -> Rect {
    let h = (area.width as u32 / 2).min(area.height as u32) as u16;
    let w = (h * 2).min(area.width);
    Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

fn fmt_clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
