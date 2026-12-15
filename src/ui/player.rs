//! Now-playing footer: thumbnail, state chip, progress + volume bar, status.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
    Frame,
};

use super::theme::*;
use super::visualizer::spectrum_color;
use crate::config::RepeatMode;
use crate::player::PlayState;

pub(super) fn draw_player(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card("Player");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 20 || inner.height < 4 {
        return;
    }
    // Square cover: height H cells * (font_h / font_w) wide, so pixels are 1:1.
    // Status is merged into the last text line, so this bar is never empty.
    let (pos, dur) = app.progress();
    let ratio = match dur {
        Some(d) if d > 0.0 => (pos / d).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let state_icon = match app.player.state {
        PlayState::Playing => "▶",
        PlayState::Paused => "⏸",
        PlayState::Stopped => "⏹",
    };
    let state_c = match app.player.state {
        PlayState::Playing => GOOD,
        PlayState::Paused => WARN,
        PlayState::Stopped => DIM,
    };

    // Square cover: height H cells * (font_h / font_w) wide, so pixels are 1:1.
    // Status is merged into the last text line, so this bar is never empty.
    // Halfblocks only get one pixel per cell here: a 4-row thumbnail renders
    // as 4x2 pixels and degrades into noise, so that fallback gets a glyph.
    let real_pixels = crate::cover::full_image_support();
    let cover_h = inner.height;
    let (fw, fh) = crate::cover::cell_size().unwrap_or((8, 16));
    let cover_w = if real_pixels {
        ((cover_h as u32 * fh as u32).div_ceil((fw as u32).max(1)) as u16)
            .max(4)
            .min(inner.width / 3)
    } else {
        6
    };
    let mid = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(cover_w), Constraint::Min(10)])
        .split(inner);

    // Footer uses its own small protocol: resizing the big Now Playing
    // protocol down to this thumbnail every frame made the cover look tiny.
    let has_cover = app
        .cover
        .lock()
        .map(|s| s.proto_small.is_some())
        .unwrap_or(false);
    if has_cover && real_pixels {
        f.render_widget(Block::default().style(Style::default().bg(BG)), mid[0]);
        if let Ok(mut slot) = app.cover.lock() {
            crate::cover::render_cover(f, mid[0], slot.proto_small.as_mut());
        }
    } else {
        // Text fallback: a framed album tile with a state glyph, centred in
        // the slot. Keeps the footer readable on terminals without pixels.
        // The glyph must fit `cover_w`, else the line wraps and the spill
        // lands on the next footer row next to the title.
        let eq = match app.player.state {
            PlayState::Playing => "▂▄▆",
            PlayState::Paused => "▂ ▂",
            PlayState::Stopped => "───",
        };
        let eq: String = eq.chars().take(cover_w as usize).collect();
        f.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    "♪",
                    Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(eq, Style::default().fg(state_c))),
            ])
            .alignment(ratatui::layout::Alignment::Center),
            mid[0],
        );
    }

    let (title, artist, album) = match &app.current {
        Some(t) => (
            t.title.clone(),
            t.artist_line(),
            t.album.clone().unwrap_or_default(),
        ),
        None => (
            "Nothing playing".to_string(),
            "press / and search".to_string(),
            String::new(),
        ),
    };
    let is_liked = app
        .current
        .as_ref()
        .map(|c| app.liked.iter().any(|x| x.id == c.id))
        .unwrap_or(false);
    let src = app.current_info.clone().unwrap_or_default();

    // Compact 8-cell volume meter (100% = full), colored by loudness so it
    // reads at a glance instead of a wall of identical squares.
    let vol_cells = 8usize;
    let vol_fill = ((app.cfg.player.volume as usize * vol_cells) / 100).min(vol_cells);
    let vol: String = format!(
        "{}{}",
        "█".repeat(vol_fill),
        "░".repeat(vol_cells - vol_fill)
    );
    let vol_c = spectrum_color(app.cfg.player.volume as f64 / 100.0);
    let pos_s = fmt_time(pos);
    let dur_s = dur.map(fmt_time).unwrap_or_else(|| "--:--".into());
    let vol_text = format!("  VOL {vol} {:>3}%", app.cfg.player.volume);
    // Use the entire width of mid[1] for the progress bar + volume meter.
    let fixed_w = pos_s.len() + 1 + 1 + dur_s.len() + vol_text.len() + 1;
    let bar_w = (mid[1].width as usize).saturating_sub(fixed_w).max(8);
    // The ● knob owns one of the bar_w cells (it used to be appended on
    // top, making the line one cell wider than budgeted and clipping the
    // volume meter at the right edge).
    let filled = ((ratio * bar_w as f64).round() as usize).min(bar_w);
    let knob_at = if filled >= bar_w { bar_w - 1 } else { filled };
    let bar_done = "━".repeat(knob_at);
    let bar_rest = "─".repeat(bar_w.saturating_sub(knob_at + 1));

    let state_label = match app.player.state {
        PlayState::Playing => format!(" {state_icon} PLAYING "),
        PlayState::Paused => format!(" {state_icon} PAUSED "),
        PlayState::Stopped => format!(" {state_icon} STOPPED "),
    };
    let mut top_line = vec![
        Span::styled(
            state_label,
            Style::default()
                .fg(Color::Black)
                .bg(state_c)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            title.clone(),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  —  {artist}"), Style::default().fg(SUBTEXT)),
    ];
    if is_liked {
        top_line.push(Span::styled("  ♥", Style::default().fg(PINK)));
    }
    if app.history_registered && app.cfg.ytmusic.save_history {
        top_line.push(Span::styled("  ✓ synced", Style::default().fg(GOOD)));
    }

    let mut meta_parts: Vec<Span> = Vec::new();
    // YouTube singles often report the album as the track title; repeating
    // it wastes the line, so only show a genuinely distinct album.
    if !album.is_empty() && !album.eq_ignore_ascii_case(&title) {
        meta_parts.push(Span::styled(album, Style::default().fg(ACCENT2)));
    }
    if let Some(qp) = app.queue_pos {
        if !meta_parts.is_empty() {
            meta_parts.push(dim_span("  ·  "));
        }
        meta_parts.push(dim_span(format!("Queue {}/{}", qp + 1, app.queue.len())));
    }
    // Loop/shuffle state, only when active — the toggle keys (r/S) and
    // the status line say so when they change; this keeps it visible
    // at a glance afterwards without permanent clutter when off.
    let repeat = app.cfg.player.repeat_mode();
    if repeat != RepeatMode::Off {
        if !meta_parts.is_empty() {
            meta_parts.push(dim_span("  ·  "));
        }
        meta_parts.push(Span::styled(
            format!("Repeat {}", repeat.as_str()),
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        ));
    }
    if app.cfg.player.shuffle {
        if !meta_parts.is_empty() {
            meta_parts.push(dim_span("  ·  "));
        }
        meta_parts.push(Span::styled(
            "Shuffle",
            Style::default().fg(GOOD).add_modifier(Modifier::BOLD),
        ));
    }
    if !src.is_empty() {
        if !meta_parts.is_empty() {
            meta_parts.push(dim_span("  ·  "));
        }
        meta_parts.push(Span::styled(
            src,
            Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
        ));
    }
    if meta_parts.is_empty() {
        meta_parts.push(dim_span(
            "Space play/pause · / search · 1-6 screens · ? help",
        ));
    }

    // The status line carries only status + transient hints, never the track
    // title again (it already owns the first line). Key hints live on Help.
    let status_text = if app.status.trim().is_empty() {
        if app.current.is_some() {
            "Space play/pause · n/p next · ←/→ seek · a queue · A artist · B album · l like · ? help".to_string()
        } else {
            "/ search · 1-6 screens · ? help".to_string()
        }
    } else {
        app.status.trim().to_string()
    };
    let low = app.status.to_lowercase();
    let status_style = if low.contains("error") || low.contains("fail") {
        Style::default().fg(PINK)
    } else if low.contains("resum") || low.contains("playing") || low.contains("synced") {
        Style::default().fg(GOOD)
    } else {
        Style::default().fg(DIM)
    };

    f.render_widget(
        Paragraph::new(vec![
            Line::from(truncate_spans(top_line, mid[1].width as usize)),
            Line::from(truncate_spans(meta_parts, mid[1].width as usize)),
            Line::from(vec![
                Span::styled(format!("{pos_s} "), Style::default().fg(ACCENT)),
                Span::styled(bar_done, Style::default().fg(ACCENT)),
                Span::styled("●", Style::default().fg(PINK)),
                Span::styled(bar_rest, Style::default().fg(SURFACE)),
                Span::styled(format!(" {dur_s}"), Style::default().fg(DIM)),
                Span::styled("  VOL ", Style::default().fg(DIM)),
                Span::styled(vol, Style::default().fg(vol_c)),
                Span::styled(
                    format!(" {:>3}%", app.cfg.player.volume),
                    Style::default().fg(DIM),
                ),
            ]),
            Line::from(Span::styled(
                truncate_text(&status_text, mid[1].width as usize),
                status_style,
            )),
        ]),
        mid[1],
    );
}

fn fmt_time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
