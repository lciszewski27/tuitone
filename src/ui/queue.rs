//! Queue screen: upcoming tracks plus the synced lyrics pane.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem},
    Frame,
};

use super::search::scroll_start;
use super::theme::*;
use super::visualizer::draw_synced_lyrics;

// ---------- queue + lyrics ----------
pub(super) fn draw_queue(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let parts = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(area);
    let visible = parts[0].height.saturating_sub(2) as usize;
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
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("{} {:>2}  ", if is_cur { "▶" } else { " " }, i + 1),
                    Style::default().fg(if is_cur { GOOD } else { DIM }),
                ),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                dim_span(format!("  — {}", t.artist_line())),
                Span::raw("  "),
                Span::styled(
                    format!("[{}]", t.duration_str()),
                    Style::default().fg(ACCENT2),
                ),
            ]))
            .style(style)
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
        .block(card(fit_title(
            &format!("Queue ({})", app.queue.len()),
            Some("↑↓ select · Enter play · x remove · c clear"),
            parts[0].width,
        ))),
        parts[0],
    );
    let (pos, _) = app.progress();
    draw_synced_lyrics(f, app, parts[1], pos);
}
