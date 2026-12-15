//! Queue screen: the queue itself, full width.
//!
//! Information architecture (like spotify-player's queue page): this
//! screen answers "what plays next" — a wide, scannable list — with a
//! Now Playing rail so the current track stays visible while browsing
//! the queue. Lyrics deliberately do NOT live here: they belong to the
//! immersive Now Playing screen (`1`), not duplicated in two places.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, Paragraph},
    Frame,
};

use super::search::scroll_start;
use super::theme::*;
use crate::config::RepeatMode;
use crate::player::PlayState;

pub(super) fn draw_queue(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let wide = area.width >= 90;
    if wide {
        // List | rail (Now Playing on top, queue stats below).
        let parts = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(area);
        draw_queue_list(f, app, parts[0]);
        let rail = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(52), Constraint::Min(0)])
            .split(parts[1]);
        draw_now_playing_card(f, app, rail[0]);
        draw_queue_stats(f, app, rail[1]);
    } else {
        // Narrow: list on top, compact Now Playing strip below. The
        // stats card yields (its facts are visible in the list/footer).
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(area);
        draw_queue_list(f, app, parts[0]);
        draw_now_playing_card(f, app, parts[1]);
    }
}

fn draw_queue_list(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let visible = area.height.saturating_sub(2) as usize;
    let start = scroll_start(app.queue.len(), app.queue_sel, visible);
    let items: Vec<ListItem> = app
        .queue
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, t)| {
            let is_cur = Some(i) == app.queue_pos;
            let selected = i == app.queue_sel;
            let style = if selected {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else if is_cur {
                Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            let glyph = playing_glyph(app, is_cur);
            let spans = vec![
                Span::styled(
                    format!("{glyph} {:>2}  ", i + 1),
                    Style::default().fg(if is_cur { GOOD } else { DIM }),
                ),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("  — {}", t.artist_line()),
                    Style::default().fg(if selected { SUBTEXT } else { DIM }),
                ),
            ];
            let line = match row_duration(app, t, is_cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(ACCENT2),
                    area.width.saturating_sub(2) as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(style)
        })
        .collect();
    f.render_widget(
        List::new(if items.is_empty() {
            vec![ListItem::new(dim_span(
                "Queue is empty — from Search press Enter or a.",
            ))]
        } else {
            items
        })
        .block(card_state(
            fit_title(
                &format!("Queue ({})", app.queue.len()),
                Some("↑↓ select · Enter play · x remove · c clear · r repeat · S shuffle"),
                area.width,
            ),
            true,
        )),
        area,
    );
}

/// Compact now-playing card for the Queue rail: cover, title/artist,
/// progress, state. Deliberately NOT a second lyrics view.
fn draw_now_playing_card(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card("Now Playing");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 12 || inner.height < 3 {
        return;
    }
    let (pos, dur) = app.progress();
    let ratio = match dur {
        Some(d) if d > 0.0 => (pos / d).clamp(0.0, 1.0),
        _ => 0.0,
    };

    // Cover slot on the left (own protocol size, like the footer thumb),
    // text on the right. Falls back to a glyph tile without art. Like
    // the browse slots, the rail cover also renders under halfblocks:
    // at this size the glyph art stays readable and a tile would not.
    let real_pixels = crate::cover::full_image_support();
    let has_cover = app
        .cover
        .lock()
        .map(|s| s.proto_queue.is_some())
        .unwrap_or(false);
    let (fw, fh) = crate::cover::cell_size().unwrap_or((8, 16));
    let cover_w: u16 = if has_cover || real_pixels {
        ((inner.height as u32 * fh as u32).div_ceil((fw as u32).max(1)) as u16)
            .max(4)
            .min((inner.width / 3).max(4))
    } else {
        6
    };
    let show_cover = inner.width >= cover_w + 12;
    let text_area = if show_cover {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(cover_w), Constraint::Min(10)])
            .split(inner);
        if has_cover {
            f.render_widget(Block::default().style(Style::default().bg(BG)), cols[0]);
            if let Ok(mut slot) = app.cover.lock() {
                crate::cover::render_cover(f, cols[0], slot.proto_queue.as_mut());
            }
        } else {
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
                    Line::from(Span::styled(
                        eq,
                        Style::default().fg(match app.player.state {
                            PlayState::Playing => GOOD,
                            PlayState::Paused => WARN,
                            PlayState::Stopped => DIM,
                        }),
                    )),
                ])
                .alignment(ratatui::layout::Alignment::Center),
                cols[0],
            );
        }
        cols[1]
    } else {
        inner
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
            "play something from Search".to_string(),
            None,
        ),
    };
    let tw = text_area.width as usize;
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            truncate_text(&title, tw),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        )),
        Line::from(dim_span(truncate_text(&artist, tw))),
    ];
    if inner.height >= 5 {
        if let Some(album) = album {
            lines.push(Line::from(Span::styled(
                truncate_text(&album, tw),
                Style::default().fg(ACCENT2),
            )));
        }
    }
    // Progress (same geometry accounting as the footer bar).
    let pos_s = fmt_clock(pos);
    let dur_s = dur.map(fmt_clock).unwrap_or_else(|| "--:--".into());
    let bar_w = tw.saturating_sub(pos_s.len() + dur_s.len() + 2).max(4);
    let filled = ((ratio * bar_w as f64).round() as usize).min(bar_w);
    let knob_at = if filled >= bar_w { bar_w - 1 } else { filled };
    lines.push(Line::from(vec![
        Span::styled(format!("{pos_s} "), Style::default().fg(ACCENT)),
        Span::styled("━".repeat(knob_at), Style::default().fg(ACCENT)),
        Span::styled("●", Style::default().fg(PINK)),
        Span::styled(
            "─".repeat(bar_w.saturating_sub(knob_at + 1)),
            Style::default().fg(SURFACE),
        ),
        Span::styled(format!(" {dur_s}"), Style::default().fg(DIM)),
    ]));
    let (state_text, state_color) = match app.player.state {
        PlayState::Playing => ("▶ PLAYING", GOOD),
        PlayState::Paused => ("⏸ PAUSED", WARN),
        PlayState::Stopped => ("⏹ STOPPED", DIM),
    };
    let mut state_spans = vec![Span::styled(
        format!(" {state_text} "),
        Style::default()
            .fg(Color::Black)
            .bg(state_color)
            .add_modifier(Modifier::BOLD),
    )];
    if let Some(info) = app.current_info.as_deref().filter(|s| !s.is_empty()) {
        state_spans.push(Span::styled(
            format!("  {info}"),
            Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
        ));
    }
    lines.push(Line::from(truncate_spans(state_spans, tw)));
    f.render_widget(Paragraph::new(lines), text_area);
}

/// Queue facts at a glance: size, total runtime, position, autoplay
/// switches, and the keys that act on this screen.
fn draw_queue_stats(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card(fit_title(
        "Queue stats",
        Some("n/p next/prev · Space pause"),
        area.width,
    ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 3 {
        return;
    }
    let tw = inner.width as usize;
    let known_secs: u64 = app
        .queue
        .iter()
        .filter_map(|t| t.duration_secs)
        .map(|s| s as u64)
        .sum();
    let unknown = app
        .queue
        .iter()
        .filter(|t| t.duration_secs.is_none())
        .count();
    let runtime = if unknown == 0 {
        fmt_total(known_secs)
    } else {
        format!("{} (+{unknown} unknown)", fmt_total(known_secs))
    };
    let position = match app.queue_pos {
        Some(i) => format!("{} / {}", i + 1, app.queue.len()),
        None => "—".to_string(),
    };
    let on_off = |on: bool| {
        Span::styled(
            if on { "ON" } else { "OFF" },
            Style::default()
                .fg(if on { GOOD } else { DIM })
                .add_modifier(Modifier::BOLD),
        )
    };
    let row = |label: &str, value: Span<'static>| vec![dim_span(format!("{label:<14}")), value];
    let mut lines: Vec<Line> = vec![
        Line::from(row(
            "Tracks",
            Span::styled(app.queue.len().to_string(), Style::default().fg(TEXT)),
        )),
        Line::from(row(
            "Runtime",
            Span::styled(runtime, Style::default().fg(TEXT)),
        )),
        Line::from(row(
            "Position",
            Span::styled(position, Style::default().fg(TEXT)),
        )),
        Line::from(row("Autoplay next", on_off(app.cfg.player.autoplay_next))),
        Line::from(row(
            "Autoplay sim.",
            on_off(app.cfg.player.autoplay_similar),
        )),
        Line::from(row("Repeat", {
            let mode = app.cfg.player.repeat_mode();
            if mode == RepeatMode::Off {
                Span::styled(mode.label(), Style::default().fg(TEXT))
            } else {
                Span::styled(
                    mode.label(),
                    Style::default().fg(GOOD).add_modifier(Modifier::BOLD),
                )
            }
        })),
        Line::from(row("Shuffle", on_off(app.cfg.player.shuffle))),
        Line::from(""),
        Line::from(dim_span(truncate_text(
            "Enter play · x remove · c clear all",
            tw,
        ))),
        Line::from(dim_span(truncate_text(
            "a adds from Search · l likes current",
            tw,
        ))),
        Line::from(dim_span(truncate_text(
            "1 Now Playing: cover, lyrics, spectrum",
            tw,
        ))),
    ];
    if lines.len() > inner.height as usize {
        lines.truncate(inner.height as usize);
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn fmt_clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn fmt_total(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_runtime_formats_hours() {
        assert_eq!(fmt_total(65), "1:05");
        assert_eq!(fmt_total(3661), "1:01:01");
        assert_eq!(fmt_total(0), "0:00");
    }
}
