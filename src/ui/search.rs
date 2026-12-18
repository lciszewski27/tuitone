//! Search screen: prompt, autocomplete, result tabs, discover landing page,
//! and the detail pane beside the results.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph, Wrap},
    Frame,
};

use super::theme::*;
use super::visualizer::square_placeholder;
use crate::app::SearchTab;

/// One-line search prompt: `/ query` plus the contextual key hint. The
/// label is the user's text and is never sacrificed for a hint.
fn search_prompt(app: &crate::app::App, width: u16) -> Line<'static> {
    let budget = width.saturating_sub(4) as usize; // borders + padding
    let label = if app.query.is_empty() && !app.input_mode {
        "Search YouTube Music — try \"metallica\", \"queen\", \"lofi\"".to_string()
    } else {
        app.query.clone()
    };
    let hint_full = if app.input_mode {
        "   ←/→ move · ↑↓ suggestions · Enter · Esc"
    } else {
        "   / to edit · Enter play · Tab switch"
    };
    let hint_short = if app.input_mode {
        "   ↑↓ · Enter · Esc"
    } else {
        "   / edit · Enter"
    };
    let cursor = if app.input_mode { 1 } else { 0 }; // ▌
    let prefix = 3 + cursor;
    let placeholder = app.query.is_empty() && !app.input_mode;
    let label_w = textwrap::core::display_width(&label);
    let hint = if placeholder {
        if prefix + textwrap::core::display_width(hint_full) + 4 <= budget {
            hint_full
        } else if prefix + textwrap::core::display_width(hint_short) + 4 <= budget {
            hint_short
        } else {
            ""
        }
    } else if prefix + label_w + textwrap::core::display_width(hint_full) <= budget {
        hint_full
    } else if prefix + label_w + textwrap::core::display_width(hint_short) <= budget {
        hint_short
    } else {
        ""
    };
    let label_budget = budget
        .saturating_sub(prefix + textwrap::core::display_width(hint))
        .max(6);
    let label = truncate_text(&label, label_budget);
    let mut spans = vec![Span::styled(
        " / ",
        Style::default().fg(if app.input_mode {
            ACCENT.into()
        } else {
            DIM.into()
        }),
    )];
    let label_style = Style::default().fg(if placeholder { DIM.into() } else { TEXT.into() });
    if app.input_mode {
        // Draw the cursor block at the actual editing position.
        let at = app.query_cursor.min(label.chars().count());
        let before: String = label.chars().take(at).collect();
        let after: String = label.chars().skip(at).collect();
        spans.push(Span::styled(before, label_style));
        spans.push(Span::styled("▌", Style::default().fg(WARN.into())));
        spans.push(Span::styled(after, label_style));
    } else {
        spans.push(Span::styled(label, label_style));
    }
    spans.push(dim_span(hint));
    Line::from(spans)
}

pub(super) fn draw_search(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(5)])
        .split(area);
    let account_name = app
        .provider
        .account()
        .map(|a| a.name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| app.cfg.ytmusic.account_name.clone());
    let account = if account_name.trim().is_empty() {
        "YouTube Music".to_string()
    } else {
        format!("YouTube Music · {}", account_name.trim())
    };
    f.render_widget(
        Paragraph::new(search_prompt(app, cols[0].width)).block(card_hint(
            "Search",
            Some(&account),
            app.input_mode,
            cols[0].width,
        )),
        cols[0],
    );

    // Empty search box → Discover, like ArchiveTune's search landing page:
    // recent searches and a few starters when there is no history.
    if app.query.trim().is_empty() {
        draw_discover(f, app, cols[1]);
        return;
    }

    let suggestion_total = app.suggestions.queries.len() + app.suggestions.items.len();
    let suggestion_h = if app.input_mode && suggestion_total > 0 {
        (suggestion_total.min(6) + 2) as u16
    } else {
        0
    };
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(suggestion_h),
            Constraint::Length(1),
            Constraint::Min(3),
        ])
        .split(cols[1]);
    if suggestion_h > 0 {
        draw_suggestions(f, app, parts[0]);
    }
    draw_tab_bar(f, app, parts[1]);

    // Results on the left, details + cover art on the right. Below ~80
    // columns the detail pane would be a sliver, so it yields entirely.
    let body = if parts[2].width >= 80 {
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(parts[2]);
        draw_search_preview(f, app, body[1]);
        body[0]
    } else {
        parts[2]
    };
    draw_results(f, app, body);
}

/// Segmented result tabs with dim counts. The active tab is a filled pill.
fn draw_tab_bar(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let tabs = [
        ("Tracks", app.results.tracks.len()),
        ("Albums", app.results.albums.len()),
        ("Artists", app.results.artists.len()),
        ("Playlists", app.results.playlists.len()),
    ];
    let active = match app.search_tab {
        SearchTab::Tracks => 0,
        SearchTab::Albums => 1,
        SearchTab::Artists => 2,
        SearchTab::Playlists => 3,
    };
    let mut spans: Vec<Span> = Vec::new();
    for (i, (name, count)) in tabs.iter().enumerate() {
        if i == active {
            spans.push(pill(format!("{name} {count}"), ACCENT.into()));
        } else {
            spans.push(Span::styled(
                format!(" {name} "),
                Style::default().fg(SUBTEXT.into()),
            ));
            spans.push(Span::styled(
                format!("{count}"),
                Style::default().fg(DIM.into()).add_modifier(Modifier::BOLD),
            ));
        }
        spans.push(Span::raw("  "));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_results(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let (title, hint) = match app.search_tab {
        SearchTab::Tracks => ("Tracks".to_string(), "Enter play · a queue"),
        SearchTab::Albums => ("Albums".to_string(), "Enter browse · a queue"),
        SearchTab::Artists => ("Artists".to_string(), "Enter browse · a queue"),
        SearchTab::Playlists => ("Playlists".to_string(), "Enter browse · a queue"),
    };
    let block = card_hint(title, Some(hint), !app.input_mode, area.width);
    let inner = block.inner(area);
    let visible = inner.height as usize;
    let w = inner.width as usize;

    let mut items: Vec<ListItem> = Vec::new();
    match app.search_tab {
        SearchTab::Tracks => {
            let start = scroll_start(app.results.tracks.len(), app.sel_track, visible);
            for (i, t) in app.results.tracks.iter().enumerate().skip(start) {
                if items.len() >= visible.max(1) {
                    break;
                }
                let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
                let sel = i == app.sel_track;
                let spans = vec![
                    selection_bar(sel),
                    Span::styled(
                        playing_glyph(app, cur),
                        Style::default().fg(if cur { GOOD.into() } else { DIM.into() }),
                    ),
                    Span::styled(
                        format!(" {:>2}  ", i + 1),
                        Style::default().fg(if cur { GOOD.into() } else { DIM.into() }),
                    ),
                    Span::styled(
                        t.title.clone(),
                        Style::default()
                            .fg(TEXT.into())
                            .add_modifier(Modifier::BOLD),
                    ),
                    dim_span(" · "),
                    Span::styled(t.artist_line(), row_secondary_style(sel)),
                ];
                let line = match row_duration(app, t, cur) {
                    Some(d) => Line::from(right_aligned_duration(
                        spans,
                        &d,
                        Style::default().fg(SUBTEXT.into()),
                        w,
                    )),
                    None => Line::from(spans),
                };
                items.push(ListItem::new(line).style(row_style(sel, cur)));
            }
        }
        SearchTab::Albums => {
            let start = scroll_start(app.results.albums.len(), app.sel_album, visible);
            for (i, a) in app.results.albums.iter().enumerate().skip(start) {
                if items.len() >= visible.max(1) {
                    break;
                }
                let sel = i == app.sel_album;
                let mut spans = vec![
                    selection_bar(sel),
                    Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM.into())),
                    Span::styled(
                        a.title.clone(),
                        Style::default()
                            .fg(TEXT.into())
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                let mut meta = a.artists.join(", ");
                if let Some(y) = a.year {
                    if !meta.is_empty() {
                        meta.push_str(" · ");
                    }
                    meta.push_str(&y.to_string());
                }
                if !meta.is_empty() {
                    spans.push(dim_span(" · "));
                    spans.push(Span::styled(meta, row_secondary_style(sel)));
                }
                items.push(ListItem::new(Line::from(spans)).style(row_style(sel, false)));
            }
        }
        SearchTab::Artists => {
            let start = scroll_start(app.results.artists.len(), app.sel_artist, visible);
            for (i, a) in app.results.artists.iter().enumerate().skip(start) {
                if items.len() >= visible.max(1) {
                    break;
                }
                let sel = i == app.sel_artist;
                items.push(
                    ListItem::new(Line::from(vec![
                        selection_bar(sel),
                        Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM.into())),
                        Span::styled("○ ", Style::default().fg(ACCENT2.into())),
                        Span::styled(
                            a.name.clone(),
                            Style::default()
                                .fg(TEXT.into())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]))
                    .style(row_style(sel, false)),
                );
            }
        }
        SearchTab::Playlists => {
            let start = scroll_start(app.results.playlists.len(), app.sel_playlist, visible);
            for (i, p) in app.results.playlists.iter().enumerate().skip(start) {
                if items.len() >= visible.max(1) {
                    break;
                }
                let sel = i == app.sel_playlist;
                let mut spans = vec![
                    selection_bar(sel),
                    Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM.into())),
                    Span::styled("▤ ", Style::default().fg(ACCENT2.into())),
                    Span::styled(p.title.clone(), Style::default().fg(TEXT.into())),
                ];
                let mut meta: Vec<String> = Vec::new();
                if let Some(a) = p.author.as_ref().filter(|s| !s.trim().is_empty()) {
                    meta.push(a.clone());
                }
                if let Some(n) = p.track_count {
                    meta.push(format!("{n} tracks"));
                }
                if !meta.is_empty() {
                    spans.push(dim_span(" · "));
                    spans.push(Span::styled(meta.join(" · "), row_secondary_style(sel)));
                }
                items.push(ListItem::new(Line::from(spans)).style(row_style(sel, false)));
            }
        }
    }

    f.render_widget(block, area);
    if items.is_empty() {
        empty_state(
            f,
            inner,
            "♪",
            "Nothing here yet",
            "Press / and search for something.",
        );
    } else {
        f.render_widget(List::new(items), inner);
    }
}

/// Discover view shown when the search box is empty: recent searches
/// (left) and For-you picks (right, full height). Listening history
/// deliberately does not live here — Library (`4`) is its home.
fn draw_discover(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(area);

    // Tab switches the focused pane; ↑/↓ moves the cursor inside it.
    let recent_focus = app.discover_pane == crate::app::DiscoverPane::Recent;
    let foryou_focus = !recent_focus;
    let recent_items = app.discover_recent();

    let recent_block = card_hint(
        if app.search_history.is_empty() {
            "Popular searches".to_string()
        } else {
            format!("Recent searches · {}", recent_items.len())
        },
        Some(if recent_focus { "Tab pane" } else { "" }),
        recent_focus,
        cols[0].width,
    );
    let recent_inner = recent_block.inner(cols[0]);
    let recent_visible = recent_inner.height as usize;
    let recent_start = scroll_start(recent_items.len(), app.discover_sel, recent_visible);
    let recent: Vec<ListItem> = recent_items
        .iter()
        .enumerate()
        .skip(recent_start)
        .take(recent_visible.max(1))
        .map(|(i, q)| {
            let on = recent_focus && i == app.discover_sel;
            let style = row_style(on, false);
            ListItem::new(Line::from(vec![
                selection_bar(on),
                Span::styled(
                    if on { " › " } else { "   " },
                    Style::default().fg(ACCENT.into()),
                ),
                Span::styled(q.clone(), style.add_modifier(Modifier::BOLD)),
            ]))
            .style(style)
        })
        .collect();
    f.render_widget(recent_block, cols[0]);
    if recent.is_empty() {
        empty_state(
            f,
            recent_inner,
            "♪",
            "No recent searches",
            "Search something and it lands here.",
        );
    } else {
        f.render_widget(List::new(recent), recent_inner);
    }

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let picks_title = if logged_in {
        "For you · personalized".to_string()
    } else {
        "For you · trending".to_string()
    };
    let picks_block = card_hint(
        picks_title,
        Some("Enter play · a queue"),
        foryou_focus,
        cols[1].width,
    );
    let picks_inner = picks_block.inner(cols[1]);
    f.render_widget(picks_block, cols[1]);

    if app.home.is_empty() {
        let (title, hint) = if app.home_loading {
            ("Loading picks …", "YouTube Music is answering.")
        } else if logged_in {
            ("No picks right now", "Try again later, or search above.")
        } else {
            (
                "No picks right now",
                "Sign in for personal recommendations.",
            )
        };
        empty_state(f, picks_inner, "♪", title, hint);
        return;
    }
    let visible = picks_inner.height as usize;
    let start = scroll_start(app.home.len(), app.home_sel, visible);
    let picks: Vec<ListItem> = app
        .home
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, t)| {
            let on = foryou_focus && i == app.home_sel;
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let spans = vec![
                selection_bar(on),
                Span::styled(
                    playing_glyph(app, cur),
                    Style::default().fg(if cur { GOOD.into() } else { DIM.into() }),
                ),
                Span::styled(
                    format!(" {:>2}  ", i + 1),
                    Style::default().fg(if cur { GOOD.into() } else { DIM.into() }),
                ),
                Span::styled(
                    t.title.clone(),
                    Style::default()
                        .fg(TEXT.into())
                        .add_modifier(Modifier::BOLD),
                ),
                dim_span(" · "),
                Span::styled(t.artist_line(), row_secondary_style(on)),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(SUBTEXT.into()),
                    picks_inner.width as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(row_style(on, cur))
        })
        .collect();
    f.render_widget(List::new(picks), picks_inner);
}

/// First row to render so the selection stays on screen.
pub(super) fn scroll_start(count: usize, sel: usize, visible: usize) -> usize {
    if visible == 0 || count <= visible {
        return 0;
    }
    sel.saturating_sub(visible - 1).min(count - visible)
}

/// Autocomplete dropdown under the search box (queries first, then tracks).
fn draw_suggestions(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let query_count = app.suggestions.queries.len();
    let total = query_count + app.suggestions.items.len();
    let block = card_hint(
        "Suggestions",
        Some("↑↓ choose · Enter · Esc"),
        false,
        area.width,
    );
    let inner = block.inner(area);
    let visible = inner.height as usize;
    let selected = app.suggest_sel.unwrap_or(0);
    let start = if total > visible && visible > 0 {
        selected.saturating_sub(visible - 1)
    } else {
        0
    };
    let mut rows: Vec<ListItem> = Vec::new();
    for i in start..total.min(start + visible) {
        let on = Some(i) == app.suggest_sel;
        let style = row_style(on, false);
        let line = if i < query_count {
            Line::from(vec![
                selection_bar(on),
                Span::styled(" › ", Style::default().fg(ACCENT2.into())),
                Span::styled(
                    app.suggestions.queries[i].clone(),
                    style.add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            let t = &app.suggestions.items[i - query_count];
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let slot = if cur {
                playing_glyph(app, true)
            } else {
                "♪  "
            };
            match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    vec![
                        selection_bar(on),
                        Span::styled(format!(" {slot} "), Style::default().fg(GOOD.into())),
                        Span::styled(
                            t.title.clone(),
                            Style::default()
                                .fg(TEXT.into())
                                .add_modifier(Modifier::BOLD),
                        ),
                        dim_span(" · "),
                        Span::styled(t.artist_line(), row_secondary_style(on)),
                    ],
                    &d,
                    Style::default().fg(SUBTEXT.into()),
                    inner.width as usize,
                )),
                None => Line::from(vec![
                    selection_bar(on),
                    Span::styled(format!(" {slot} "), Style::default().fg(GOOD.into())),
                    Span::styled(
                        t.title.clone(),
                        Style::default()
                            .fg(TEXT.into())
                            .add_modifier(Modifier::BOLD),
                    ),
                    dim_span(" · "),
                    Span::styled(t.artist_line(), row_secondary_style(on)),
                ]),
            }
        };
        rows.push(ListItem::new(line).style(style));
    }
    f.render_widget(block, area);
    f.render_widget(List::new(rows), inner);
}

/// Search details pane: cover + metadata, one quiet card.
fn draw_search_preview(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card_hint("Details", Some("Enter play"), false, area.width);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 10 || inner.height < 4 {
        return;
    }
    let (kind, title, lines) = match app.preview.lock() {
        Ok(s) => (s.kind.clone(), s.title.clone(), s.lines.clone()),
        Err(_) => (String::new(), String::new(), Vec::new()),
    };
    if title.is_empty() || title == "No results" {
        empty_state(
            f,
            inner,
            "♪",
            "Nothing selected",
            "Highlight a result to preview it.",
        );
        return;
    }

    let cover_h = (inner.height / 2).clamp(5, 11);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(cover_h), Constraint::Min(3)])
        .split(inner);
    let has_image = app
        .preview
        .lock()
        .map(|s| s.proto.is_some())
        .unwrap_or(false);
    if has_image {
        // Clear the graphics surface first (images bypass the cell diff).
        f.render_widget(
            ratatui::widgets::Block::default().style(Style::default().bg(PANEL.into())),
            rows[0],
        );
        if let Ok(mut slot) = app.preview.lock() {
            crate::cover::render_cover(f, rows[0], slot.proto.as_mut());
        }
    } else {
        let pending = app.preview.lock().map(|s| s.pending).unwrap_or(false);
        let label = if pending { "loading art" } else { "no art" };
        let placeholder =
            square_placeholder(rows[0].width as usize, rows[0].height as usize, label);
        f.render_widget(Paragraph::new(placeholder), rows[0]);
    }

    let tw = rows[1].width as usize;
    let mut meta: Vec<Line> = vec![
        Line::from(pill(kind, ACCENT2.into())),
        Line::from(""),
        Line::from(Span::styled(
            truncate_text(&title, tw),
            Style::default()
                .fg(TEXT.into())
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for l in &lines {
        // IDs are debug detail, not something a listener needs.
        if l.starts_with("ID:") {
            continue;
        }
        if let Some(rest) = l.strip_prefix("Enter:") {
            meta.push(Line::from(""));
            meta.push(Line::from(dim_span(truncate_text(&format!("→{rest}"), tw))));
            continue;
        }
        if let Some((label, value)) = l.split_once(": ") {
            meta.push(Line::from(vec![
                Span::styled(format!("{label:<9}"), Style::default().fg(DIM.into())),
                Span::styled(
                    truncate_text(value, tw.saturating_sub(9)),
                    Style::default().fg(SUBTEXT.into()),
                ),
            ]));
        } else {
            meta.push(Line::from(dim_span(truncate_text(l, tw))));
        }
    }
    f.render_widget(Paragraph::new(meta).wrap(Wrap { trim: true }), rows[1]);
}
