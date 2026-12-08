//! Top bar: brand, screen tabs, transient status chip.
//! The tab row yields to content on narrow terminals rather than pushing
//! the chip off-screen.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};

use super::theme::*;
use crate::app::Screen;

pub(super) fn draw_header(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let tabs = ["Now", "Search", "Queue", "Library", "Settings", "Help"];
    let idx = match app.screen {
        Screen::NowPlaying => 0,
        // Browse is a sub-view of Search: keep its tab highlighted.
        Screen::Search | Screen::Browse => 1,
        Screen::Queue => 2,
        Screen::Library => 3,
        Screen::Settings => 4,
        Screen::Help => 5,
    };
    let mut spans: Vec<Span> = vec![
        Span::styled(
            " ♪ tuitone ",
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            app.provider.name().to_string(),
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    for (i, t) in tabs.iter().enumerate() {
        let active = i == idx;
        spans.push(Span::styled(
            format!(" {}:{} ", i + 1, t),
            if active {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT2)
                    .add_modifier(Modifier::BOLD)
            } else {
                // SUBTEXT (not DIM) for inactive tabs: readable at a
                // glance without competing with the active pill.
                Style::default().fg(SUBTEXT)
            },
        ));
        spans.push(Span::raw(" "));
    }
    // Right-aligned status chip: it must stay visible on narrow terminals,
    // where the left-hand brand/tabs would otherwise push it off-screen.
    let mut right: Vec<Span> = Vec::new();
    if app.input_mode {
        right.push(Span::styled(
            " TYPE ",
            Style::default()
                .fg(Color::Black)
                .bg(WARN)
                .add_modifier(Modifier::BOLD),
        ));
    } else if app.history_syncing {
        right.push(Span::styled(
            " ↻ syncing ",
            Style::default()
                .fg(ACCENT)
                .bg(SURFACE)
                .add_modifier(Modifier::BOLD),
        ));
    }
    let left_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let right_w: usize = right.iter().map(|s| s.content.chars().count()).sum();
    let inner = area.width.saturating_sub(2) as usize;
    // Drop the tab row (keep the brand) when it cannot fit beside the chip.
    if left_w + right_w + 1 > inner && inner >= 12 {
        spans.truncate(3);
        let brand_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let gap = inner.saturating_sub(brand_w + right_w).max(1);
        spans.push(Span::raw(" ".repeat(gap)));
    } else {
        let gap = inner.saturating_sub(left_w + right_w).max(1);
        spans.push(Span::raw(" ".repeat(gap)));
    }
    spans.extend(right);
    let p = Paragraph::new(Line::from(spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(SURFACE))
            .style(Style::default().bg(MANTLE)),
    );
    f.render_widget(p, area);
}
