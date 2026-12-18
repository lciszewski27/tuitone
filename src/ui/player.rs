//! Now-playing bar: cover thumb, track identity, progress, volume, status.
//!
//! Deliberately borderless — a hairline separates it from the content, so
//! the chrome stays quiet and the track information is the loudest thing
//! on screen. Five rows total (rule + four content rows).

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use super::theme::*;
use crate::config::RepeatMode;
use crate::player::PlayState;

pub(super) fn draw_player(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    if area.height < 2 || area.width < 20 {
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(area.width as usize),
            Style::default().fg(BORDER.into()),
        ))),
        rows[0],
    );
    let body = rows[1];
    if body.height < 3 || body.width < 20 {
        return;
    }

    let (pos, dur) = app.progress();
    let ratio = match dur {
        Some(d) if d > 0.0 => (pos / d).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let (state_label, state_c) = match &app.player.state {
        PlayState::Playing => ("PLAYING", GOOD.into()),
        PlayState::Paused => ("PAUSED", WARN.into()),
        PlayState::Stopped => ("STOPPED", DIM.into()),
    };

    // Cover thumb only where pixels actually render; halfblocks at four
    // rows degenerate into noise (AGENTS.md rule 6), so text terminals get
    // the full width instead.
    let real_pixels = crate::cover::full_image_support();
    let has_cover = app
        .cover
        .lock()
        .map(|s| s.proto_small.is_some())
        .unwrap_or(false);
    let (fw, fh) = crate::cover::cell_size().unwrap_or((8, 16));
    let cover_w = if real_pixels && has_cover {
        ((body.height as u32 * fh as u32).div_ceil((fw as u32).max(1)) as u16)
            .clamp(4, (body.width / 3).max(4))
    } else {
        0
    };
    let text_area = if cover_w > 0 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(cover_w + 2), Constraint::Min(10)])
            .split(body);
        let slot = ratatui::layout::Rect {
            x: cols[0].x,
            y: cols[0].y,
            width: cover_w,
            height: body.height,
        };
        if let Ok(mut slot_state) = app.cover.lock() {
            crate::cover::render_cover(f, slot, slot_state.proto_small.as_mut());
        }
        cols[1]
    } else {
        body
    };

    let (title, artist, album) = match &app.current {
        Some(t) => (
            t.title.clone(),
            t.artist_line(),
            t.album
                .clone()
                .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(&t.title)),
        ),
        None => (
            "Nothing playing".to_string(),
            "press / and search".to_string(),
            None,
        ),
    };
    let is_liked = app
        .current
        .as_ref()
        .map(|c| app.liked.iter().any(|x| x.id == c.id))
        .unwrap_or(false);
    let src = app.current_info.clone().unwrap_or_default();
    let w = text_area.width as usize;

    // Row 1: title + artist, right-aligned state and queue position.
    let mut left = vec![
        Span::styled(
            title.clone(),
            Style::default()
                .fg(TEXT.into())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  ·  {artist}"),
            Style::default().fg(SUBTEXT.into()),
        ),
    ];
    if is_liked {
        left.push(Span::styled("  ♥", Style::default().fg(PINK.into())));
    }
    let mut right = vec![
        pill(state_label, state_c),
        Span::raw(" "),
        dim_span(format!(
            "{}/{}",
            app.queue_pos.map(|p| p + 1).unwrap_or(0),
            app.queue.len()
        )),
    ];
    if app.history_registered && app.cfg.ytmusic.save_history {
        right.insert(
            0,
            Span::styled("✓ synced  ", Style::default().fg(GOOD.into())),
        );
    }
    let line1 = with_right(left, right, w);

    // Row 2: album, source, active modes only.
    let mut meta: Vec<Span> = Vec::new();
    if let Some(album) = album {
        meta.push(Span::styled(album, Style::default().fg(ACCENT2.into())));
    }
    if !src.is_empty() {
        if !meta.is_empty() {
            meta.push(dim_span("  ·  "));
        }
        meta.push(Span::styled(
            src,
            Style::default()
                .fg(DIM.into())
                .add_modifier(Modifier::ITALIC),
        ));
    }
    let repeat = app.cfg.player.repeat_mode();
    if repeat != RepeatMode::Off {
        if !meta.is_empty() {
            meta.push(dim_span("  ·  "));
        }
        meta.push(Span::styled(
            format!("Repeat {}", repeat.as_str()),
            Style::default()
                .fg(ACCENT2.into())
                .add_modifier(Modifier::BOLD),
        ));
    }
    if app.cfg.player.shuffle {
        if !meta.is_empty() {
            meta.push(dim_span("  ·  "));
        }
        meta.push(Span::styled(
            "Shuffle",
            Style::default()
                .fg(GOOD.into())
                .add_modifier(Modifier::BOLD),
        ));
    }
    let line2 = truncate_spans(meta, w);

    // Row 3: time + progress bar + duration, volume meter on the right.
    let pos_s = fmt_time(pos);
    let dur_s = dur.map(fmt_time).unwrap_or_else(|| "--:--".into());
    let vol_cells = 8usize;
    let vol = progress_bar(app.cfg.player.volume as f64 / 100.0, vol_cells);
    let vol_label = format!(" {:>3}%", app.cfg.player.volume);
    let right_w = 4 + vol_cells + vol_label.len(); // "VOL " + meter + pct
    let bar_w = w
        .saturating_sub(pos_s.len() + dur_s.len() + 3 + right_w + 2)
        .max(6);
    let mut progress = vec![Span::styled(
        format!("{pos_s} "),
        Style::default().fg(SUBTEXT.into()),
    )];
    progress.extend(progress_bar(ratio, bar_w));
    progress.push(Span::styled(
        format!(" {dur_s}"),
        Style::default().fg(DIM.into()),
    ));
    let mut right = vec![Span::styled("VOL ", Style::default().fg(DIM.into()))];
    right.extend(vol);
    right.push(Span::styled(vol_label, Style::default().fg(DIM.into())));
    let line3 = with_right(progress, right, w);

    // Row 4: status, or contextual hints when there is no status.
    let status_text = if app.status.trim().is_empty() {
        if app.current.is_some() {
            "Space play/pause · n/p track · ←/→ seek · a queue · l like · ? help".to_string()
        } else {
            "/ search · 1-6 screens · ? help".to_string()
        }
    } else {
        app.status.trim().to_string()
    };
    let low = app.status.to_lowercase();
    let status_style = if low.contains("error") || low.contains("fail") {
        Style::default().fg(PINK.into())
    } else if low.contains("resum") || low.contains("playing") || low.contains("synced") {
        Style::default().fg(GOOD.into())
    } else {
        Style::default().fg(DIM.into())
    };
    let line4 = Line::from(Span::styled(truncate_text(&status_text, w), status_style));

    f.render_widget(
        Paragraph::new(vec![
            Line::from(line1),
            Line::from(line2),
            Line::from(line3),
            line4,
        ]),
        text_area,
    );
}

fn fmt_time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
