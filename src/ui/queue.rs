//! Queue screen: the queue itself, full width.
//!
//! Information architecture (like spotify-player's queue page): this
//! screen answers "what plays next" — a wide, scannable list — with a
//! Now Playing rail so the current track stays visible while browsing
//! the queue. Lyrics deliberately do NOT live here: they belong to the
//! immersive Now Playing screen (`1`), not duplicated in two places.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph},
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
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(area);
        draw_queue_list(f, app, parts[0]);
        // The stats card has a fixed, compact height so the Now Playing
        // rail keeps the space instead of both panes being half empty.
        let rail = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(7), Constraint::Length(11)])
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
    let block = card_hint(
        format!("Queue · {}", app.queue.len()),
        Some("Enter play · x remove · c clear"),
        true,
        area.width,
    );
    let inner = block.inner(area);
    let visible = inner.height as usize;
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
            let spans = vec![
                selection_bar(selected),
                Span::styled(
                    playing_glyph(app, is_cur),
                    Style::default().fg(if is_cur { GOOD.into() } else { DIM.into() }),
                ),
                Span::styled(
                    format!(" {:>2}  ", i + 1),
                    Style::default().fg(if is_cur { GOOD.into() } else { DIM.into() }),
                ),
                Span::styled(
                    t.title.clone(),
                    Style::default()
                        .fg(TEXT.into())
                        .add_modifier(Modifier::BOLD),
                ),
                dim_span(" · "),
                Span::styled(t.artist_line(), row_secondary_style(selected)),
            ];
            let line = match row_duration(app, t, is_cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(SUBTEXT.into()),
                    inner.width as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(row_style(selected, is_cur))
        })
        .collect();
    f.render_widget(block, area);
    if items.is_empty() {
        empty_state(
            f,
            inner,
            "♪",
            "The queue is empty",
            "From Search press Enter or a to queue a track.",
        );
    } else {
        f.render_widget(List::new(items), inner);
    }
}

/// Now Playing card for the Queue rail, laid out like a small poster:
/// cover art when there is room, then title, artist, album, progress,
/// state and what plays next — all centered. Deliberately NOT a second
/// lyrics view.
fn draw_now_playing_card(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card_hint("Now Playing", Some("Space pause"), false, area.width);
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
    let tw = inner.width as usize;

    // Text is built first and gets priority; artwork only takes leftover
    // vertical room, so a short card never clips the track identity.
    let mut lines: Vec<Line> = vec![
        Line::from(Span::styled(
            truncate_text(&title, tw),
            Style::default()
                .fg(TEXT.into())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate_text(&artist, tw),
            Style::default().fg(SUBTEXT.into()),
        )),
    ];
    if inner.height >= 5 {
        if let Some(album) = album {
            lines.push(Line::from(Span::styled(
                truncate_text(&album, tw),
                Style::default().fg(ACCENT2.into()),
            )));
        }
    }
    let pos_s = fmt_clock(pos);
    let dur_s = dur.map(fmt_clock).unwrap_or_else(|| "--:--".into());
    let bar_w = tw.saturating_sub(pos_s.len() + dur_s.len() + 3).max(4);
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

    let (state_text, state_color) = match app.player.state {
        PlayState::Playing => ("PLAYING", GOOD.into()),
        PlayState::Paused => ("PAUSED", WARN.into()),
        PlayState::Stopped => ("STOPPED", DIM.into()),
    };
    let mut state_spans = vec![pill(state_text, state_color)];
    if let Some(info) = app.current_info.as_deref().filter(|s| !s.is_empty()) {
        state_spans.push(Span::styled(
            format!("  {info}"),
            Style::default()
                .fg(DIM.into())
                .add_modifier(Modifier::ITALIC),
        ));
    }
    if inner.height >= 4 {
        lines.push(Line::from(truncate_spans(state_spans, tw)));
    }

    // What comes next, so the rail answers the queue's core question.
    if inner.height >= 7 {
        if let Some(next) = app.queue_pos.and_then(|p| app.queue.get(p + 1)) {
            lines.push(Line::from(vec![
                dim_span("Up next  "),
                Span::styled(
                    truncate_text(&next.title, tw.saturating_sub(10)),
                    Style::default().fg(SUBTEXT.into()),
                ),
            ]));
        }
    }

    let text_h = lines.len() as u16;
    let spare = inner.height.saturating_sub(text_h + 1);
    let show_art = spare >= 6 && inner.width >= 16;
    let art_h = if show_art {
        spare.min(12).min(inner.width / 2)
    } else {
        0
    };
    let total = text_h + art_h + u16::from(art_h > 0);
    let top = inner.y + inner.height.saturating_sub(total) / 2;
    let mut text_y = top;
    if art_h > 0 {
        let art = ratatui::layout::Rect {
            x: inner.x + inner.width.saturating_sub(art_h * 2) / 2,
            y: top,
            width: art_h * 2,
            height: art_h,
        };
        let has_cover = app
            .cover
            .lock()
            .map(|s| s.proto_queue.is_some())
            .unwrap_or(false);
        if has_cover {
            f.render_widget(
                Block::default().style(Style::default().bg(PANEL.into())),
                art,
            );
            if let Ok(mut s) = app.cover.lock() {
                crate::cover::render_cover(f, art, s.proto_queue.as_mut());
            }
        } else {
            let tile = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(BORDER.into()))
                .style(Style::default().bg(PANEL.into()));
            let tile_inner = tile.inner(art);
            f.render_widget(tile, art);
            empty_state(f, tile_inner, "♪", "No cover art", "Art appears here.");
        }
        text_y += art_h + 1;
    }
    f.render_widget(
        Paragraph::new(lines).alignment(ratatui::layout::Alignment::Center),
        ratatui::layout::Rect {
            x: inner.x,
            y: text_y,
            width: inner.width,
            height: text_h,
        },
    );
}

/// Queue facts at a glance: size, runtime, position, playback switches.
fn draw_queue_stats(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card_hint("Queue stats", Some("n/p next/prev"), false, area.width);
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
    let stat = |label: &str, value: String| -> Line<'static> {
        Line::from(with_right(
            vec![Span::styled(
                label.to_string(),
                Style::default().fg(DIM.into()),
            )],
            vec![Span::styled(value, Style::default().fg(TEXT.into()))],
            tw,
        ))
    };
    let toggle = |label: &str, on: bool| -> Line<'static> {
        Line::from(with_right(
            vec![Span::styled(
                label.to_string(),
                Style::default().fg(DIM.into()),
            )],
            vec![on_off_pill(on)],
            tw,
        ))
    };
    let mut lines: Vec<Line> = vec![
        section_rule("Queue", tw),
        stat("Tracks", app.queue.len().to_string()),
        stat("Runtime", runtime),
        stat("Position", position),
        section_rule("Playback", tw),
        toggle("Autoplay next", app.cfg.player.autoplay_next),
        toggle("Autoplay similar", app.cfg.player.autoplay_similar),
        Line::from(with_right(
            vec![Span::styled("Repeat", Style::default().fg(DIM.into()))],
            vec![{
                let mode = app.cfg.player.repeat_mode();
                Span::styled(
                    mode.label().to_string(),
                    if mode == RepeatMode::Off {
                        Style::default().fg(SUBTEXT.into())
                    } else {
                        Style::default()
                            .fg(GOOD.into())
                            .add_modifier(Modifier::BOLD)
                    },
                )
            }],
            tw,
        )),
        toggle("Shuffle", app.cfg.player.shuffle),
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
