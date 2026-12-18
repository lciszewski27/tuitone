//! Top bar: brand, screen tabs, transient status chip, and a hairline rule.
//! No box: the header is chrome, not a pane, so the content keeps the
//! visual weight. On narrow terminals the tab row collapses to the active
//! screen instead of pushing the status chip off-screen.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use super::theme::*;
use crate::app::Screen;

const TABS: [&str; 6] = ["Now", "Search", "Queue", "Library", "Settings", "Help"];

pub(super) fn draw_header(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);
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
                .bg(ACCENT.into())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ", Style::default()),
        Span::styled(
            app.provider.name().to_string(),
            Style::default()
                .fg(ACCENT2.into())
                .add_modifier(Modifier::BOLD),
        ),
        dim_span("  ·  "),
    ];
    let brand_w: usize = spans
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();

    let right = status_chips(app);
    let right_w: usize = right
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    let width = area.width as usize;

    // Prefer the full tab row; otherwise show only the active screen.
    let full: Vec<Span> = TABS
        .iter()
        .enumerate()
        .flat_map(|(i, name)| tab_spans(i, name, i == idx))
        .collect();
    let full_w: usize = full
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    let nav = if brand_w + full_w + right_w < width {
        full
    } else {
        tab_spans(idx, TABS[idx], true)
    };
    let nav_w: usize = nav
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    spans.extend(nav);
    let gap = width.saturating_sub(brand_w + nav_w + right_w).max(1);
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right);
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(MANTLE.into())),
        rows[0],
    );

    // Hairline rule under the chrome, with the account/status tail on the
    // right so the bar never feels like dead space.
    let tail = rule_tail(app);
    let tail_w = textwrap::core::display_width(&tail).min(width);
    let rule = vec![
        Span::styled(
            "─".repeat(width.saturating_sub(tail_w)),
            Style::default().fg(BORDER.into()),
        ),
        Span::styled(
            tail,
            Style::default()
                .fg(DIM.into())
                .add_modifier(Modifier::ITALIC),
        ),
    ];
    f.render_widget(
        Paragraph::new(Line::from(rule)).style(Style::default().bg(MANTLE.into())),
        rows[1],
    );
}

/// One tab: dim shortcut digit, then the label. The active tab is a filled
/// accent pill with both parts in black.
fn tab_spans(i: usize, name: &str, active: bool) -> Vec<Span<'static>> {
    if active {
        vec![Span::styled(
            format!(" {} {name} ", i + 1),
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT.into())
                .add_modifier(Modifier::BOLD),
        )]
    } else {
        vec![
            Span::styled(
                format!(" {} ", i + 1),
                Style::default().fg(DIM.into()).add_modifier(Modifier::BOLD),
            ),
            Span::styled(name.to_string(), Style::default().fg(SUBTEXT.into())),
            Span::raw(" "),
        ]
    }
}

fn status_chips(app: &crate::app::App) -> Vec<Span<'static>> {
    let mut right: Vec<Span> = Vec::new();
    if app.input_mode {
        right.push(pill("TYPE", WARN.into()));
        right.push(Span::raw(" "));
    } else if app.history_syncing {
        right.push(Span::styled(
            " ↻ syncing ",
            Style::default()
                .fg(ACCENT.into())
                .bg(SURFACE.into())
                .add_modifier(Modifier::BOLD),
        ));
        right.push(Span::raw(" "));
    }
    right
}

/// Right side of the hairline: signed-in account, if any.
fn rule_tail(app: &crate::app::App) -> String {
    let name = app
        .provider
        .account()
        .map(|a| a.name)
        .unwrap_or_else(|| app.cfg.ytmusic.account_name.clone());
    let name = name.trim();
    if name.is_empty() {
        String::new()
    } else {
        format!(" {name} ")
    }
}
