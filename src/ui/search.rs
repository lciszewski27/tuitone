//! Search screen: prompt, autocomplete, result tabs, discover landing page,
//! and the detail pane beside the results.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, Paragraph, Wrap},
    Frame,
};

use super::theme::*;
use super::visualizer::square_placeholder;
use crate::app::SearchTab;

fn search_prompt(app: &crate::app::App, width: u16) -> Line<'static> {
    // No Nerd Font glyph here: the search icon renders as a box in most
    // terminals, so a plain "/" reads everywhere.
    // The label (query or placeholder) is truncated only after the hint has
    // claimed its space, so a hint is never clipped mid-word.
    let budget = width.saturating_sub(2) as usize; // card borders
    let label = if app.query.is_empty() && !app.input_mode {
        "press / and type — try \"metallica\", \"queen\", \"lofi\"".to_string()
    } else {
        app.query.clone()
    };
    let hint_full = if app.input_mode {
        "   ↑↓ suggestions · Enter search · Esc close"
    } else {
        "   / search · Enter play · a queue · Tab switch"
    };
    let hint_short = if app.input_mode {
        "   ↑↓ · Enter · Esc"
    } else {
        "   / search · Enter"
    };
    // Prefix (" / " + optional cursor) and the label compete with the hint.
    let cursor = if app.input_mode { 1 } else { 0 }; // ▌
    let prefix = 3 + cursor;
    // A placeholder is disposable (it gets truncated anyway), so reserve room
    // for the full hint and only shrink the label. A typed query is the
    // user's own text: keep it whole and shorten the hint instead.
    let placeholder = app.query.is_empty() && !app.input_mode;
    let label_w = textwrap::core::display_width(&label);
    let hint = if placeholder {
        if prefix + textwrap::core::display_width(hint_full) + 6 <= budget {
            hint_full
        } else if prefix + textwrap::core::display_width(hint_short) + 6 <= budget {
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
        Style::default().fg(if app.input_mode { ACCENT } else { DIM }),
    )];
    spans.push(Span::styled(
        label,
        Style::default().fg(if app.query.is_empty() && !app.input_mode {
            DIM
        } else {
            TEXT
        }),
    ));
    if app.input_mode {
        spans.push(Span::styled("▌", Style::default().fg(WARN)));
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
        String::new()
    } else {
        format!(" · {}", account_name.trim())
    };
    f.render_widget(
        Paragraph::new(search_prompt(app, cols[0].width)).block(card(fit_title(
            &format!("YouTube Music{account}"),
            None,
            cols[0].width,
        ))),
        cols[0],
    );

    // Empty search box → Discover, like ArchiveTune's search landing page:
    // recent searches, listening history and a few starters when both are empty.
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

    let tab_titles = [
        format!("Tracks ({})", app.results.tracks.len()),
        format!("Albums ({})", app.results.albums.len()),
        format!("Artists ({})", app.results.artists.len()),
        format!("Playlists ({})", app.results.playlists.len()),
    ];
    let tab_idx = match app.search_tab {
        SearchTab::Tracks => 0,
        SearchTab::Albums => 1,
        SearchTab::Artists => 2,
        SearchTab::Playlists => 3,
    };
    let mut pill: Vec<Span> = Vec::new();
    for (i, t) in tab_titles.iter().enumerate() {
        let on = i == tab_idx;
        pill.push(Span::styled(
            format!(" {t} "),
            if on {
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(DIM)
            },
        ));
        pill.push(Span::raw(" "));
    }
    f.render_widget(Paragraph::new(Line::from(pill)), parts[1]);

    // Results on the left, details + cover art on the right.
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
        .split(parts[2]);
    let list_area = body[0];
    let preview_area = body[1];

    let visible = list_area.height.saturating_sub(2) as usize;
    match app.search_tab {
        SearchTab::Tracks => {
            let start = scroll_start(app.results.tracks.len(), app.sel_track, visible);
            let items: Vec<ListItem> = app
                .results
                .tracks
                .iter()
                .enumerate()
                .skip(start)
                .take(visible.max(1))
                .map(|(i, t)| {
                    let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
                    let sel = i == app.sel_track;
                    let marker = if cur { "▶" } else { " " };
                    let style = if sel {
                        Style::default().bg(SEL_BG).fg(Color::White)
                    } else {
                        Style::default().fg(TEXT)
                    };
                    let row = Line::from(vec![
                        Span::styled(
                            format!("{marker} {:>2}  ", i + 1),
                            Style::default().fg(if cur { GOOD } else { DIM }),
                        ),
                        Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                        Span::raw("  "),
                        Span::styled(t.artist_line(), Style::default().fg(DIM)),
                        Span::raw("  "),
                        Span::styled(
                            format!("[{}]", t.duration_str()),
                            Style::default().fg(ACCENT2),
                        ),
                    ]);
                    ListItem::new(row).style(style)
                })
                .collect();
            let list = List::new(if items.is_empty() {
                vec![ListItem::new(dim_span(
                    "No results yet — press / and search.",
                ))]
            } else {
                items
            })
            .block(card(fit_title(
                &format!("Results ({})", app.results.tracks.len()),
                Some("Enter play · a queue · scroll loads more"),
                list_area.width,
            )))
            .highlight_style(Style::default().bg(SEL_BG));
            f.render_widget(list, list_area);
        }
        SearchTab::Albums => {
            let start = scroll_start(app.results.albums.len(), app.sel_album, visible);
            let items: Vec<ListItem> = app
                .results
                .albums
                .iter()
                .enumerate()
                .skip(start)
                .take(visible.max(1))
                .map(|(i, a)| {
                    let style = if i == app.sel_album {
                        Style::default().bg(SEL_BG).fg(Color::White)
                    } else {
                        Style::default().fg(TEXT)
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM)),
                        Span::styled(a.title.clone(), style.add_modifier(Modifier::BOLD)),
                        dim_span(format!("  — {}", a.artists.join(", "))),
                    ]))
                    .style(style)
                })
                .collect();
            f.render_widget(
                List::new(if items.is_empty() {
                    vec![ListItem::new(dim_span("No albums"))]
                } else {
                    items
                })
                .block(card(fit_title(
                    &format!("Albums ({})", app.results.albums.len()),
                    Some("scroll loads more"),
                    list_area.width,
                ))),
                list_area,
            );
        }
        SearchTab::Artists => {
            let start = scroll_start(app.results.artists.len(), app.sel_artist, visible);
            let items: Vec<ListItem> = app
                .results
                .artists
                .iter()
                .enumerate()
                .skip(start)
                .take(visible.max(1))
                .map(|(i, a)| {
                    let style = if i == app.sel_artist {
                        Style::default().bg(SEL_BG).fg(Color::White)
                    } else {
                        Style::default().fg(TEXT)
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{:>2}  ○ ", i + 1), Style::default().fg(DIM)),
                        Span::styled(a.name.clone(), style.add_modifier(Modifier::BOLD)),
                    ]))
                    .style(style)
                })
                .collect();
            f.render_widget(
                List::new(if items.is_empty() {
                    vec![ListItem::new(dim_span("No artists"))]
                } else {
                    items
                })
                .block(card(fit_title(
                    &format!("Artists ({})", app.results.artists.len()),
                    Some("scroll loads more"),
                    list_area.width,
                ))),
                list_area,
            );
        }
        SearchTab::Playlists => {
            let start = scroll_start(app.results.playlists.len(), app.sel_playlist, visible);
            let items: Vec<ListItem> = app
                .results
                .playlists
                .iter()
                .enumerate()
                .skip(start)
                .take(visible.max(1))
                .map(|(i, p)| {
                    let style = if i == app.sel_playlist {
                        Style::default().bg(SEL_BG).fg(Color::White)
                    } else {
                        Style::default().fg(TEXT)
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("{:>2}  ▤ ", i + 1), Style::default().fg(DIM)),
                        Span::styled(p.title.clone(), style),
                    ]))
                    .style(style)
                })
                .collect();
            f.render_widget(
                List::new(if items.is_empty() {
                    vec![ListItem::new(dim_span("No playlists"))]
                } else {
                    items
                })
                .block(card(fit_title(
                    &format!("Playlists ({})", app.results.playlists.len()),
                    Some("scroll loads more"),
                    list_area.width,
                ))),
                list_area,
            );
        }
    }
    draw_search_preview(f, app, preview_area);
}

/// Discover view shown when the search box is empty: recent searches,
/// local listening history, and starter queries if the user is new.
fn draw_discover(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(area);

    // Tab switches the focused pane; ↑/↓ moves the cursor inside it.
    let recent_focus = app.discover_pane == crate::app::DiscoverPane::Recent;
    let foryou_focus = !recent_focus;
    let recent_items = app.discover_recent();
    let recent_visible = cols[0].height.saturating_sub(2) as usize;
    let recent_start = scroll_start(recent_items.len(), app.discover_sel, recent_visible);
    let recent: Vec<ListItem> = recent_items
        .iter()
        .enumerate()
        .skip(recent_start)
        .take(recent_visible.max(1))
        .map(|(i, q)| {
            let on = recent_focus && i == app.discover_sel;
            let style = if on {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    if on { " ▶  " } else { " ⌕  " },
                    Style::default().fg(if on { ACCENT } else { ACCENT2 }),
                ),
                Span::styled(q.clone(), style.add_modifier(Modifier::BOLD)),
            ]))
            .style(style)
        })
        .collect();
    let recent_title = if app.search_history.is_empty() {
        format!(
            "Recent searches · popular starts ({}) · Tab switches pane",
            recent_items.len()
        )
    } else {
        format!(
            "Recent searches ({}) · ↑↓ select · Enter search",
            recent_items.len()
        )
    };
    f.render_widget(
        List::new(recent).block(card_state(
            format!("{} {recent_title}", if recent_focus { "▸" } else { " " }),
            recent_focus,
        )),
        cols[0],
    );

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(cols[1]);

    // "For you": personalized picks when signed in, trending otherwise.
    let mut picks: Vec<ListItem> = Vec::new();
    if app.home.is_empty() {
        let msg = if app.home_loading {
            "Loading picks from YouTube Music …"
        } else if logged_in {
            "Nothing came back — try again later or search above."
        } else {
            "No picks right now — sign in for personal recommendations."
        };
        picks.push(ListItem::new(Line::from(dim_span(msg))));
    } else {
        let visible = right[0].height.saturating_sub(2) as usize;
        let start = scroll_start(app.home.len(), app.home_sel, visible);
        for (i, t) in app.home.iter().enumerate().skip(start).take(visible.max(1)) {
            let on = foryou_focus && i == app.home_sel;
            let style = if on {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            picks.push(
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{} {:>2}  ", if on { "▶" } else { " " }, i + 1),
                        Style::default().fg(if on { ACCENT } else { DIM }),
                    ),
                    Span::styled(
                        t.title.clone(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    dim_span(format!("  — {}", t.artist_line())),
                ]))
                .style(style),
            );
        }
    }
    let picks_title = if logged_in {
        "For you · personalized (YouTube Music)"
    } else {
        "For you · trending on YouTube Music"
    };
    f.render_widget(
        List::new(picks).block(card_state(
            format!(
                "{} {picks_title} · ↑↓ select · Enter play · a queue",
                if foryou_focus { "▸" } else { " " }
            ),
            foryou_focus,
        )),
        right[0],
    );

    let mut played: Vec<ListItem> = app
        .history
        .iter()
        .take(8)
        .map(|t| {
            ListItem::new(Line::from(vec![
                Span::styled("  ♪  ", Style::default().fg(GOOD)),
                Span::styled(
                    t.title.clone(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                dim_span(format!("  — {}", t.artist_line())),
            ]))
        })
        .collect();
    if played.is_empty() {
        played.push(ListItem::new(Line::from(dim_span(
            "Play anything and it will show up here.",
        ))));
        if logged_in {
            let who = if app.cfg.ytmusic.account_name.trim().is_empty() {
                "your account".to_string()
            } else {
                app.cfg.ytmusic.account_name.clone()
            };
            played.push(ListItem::new(Line::from(vec![
                dim_span("Signed in as "),
                Span::styled(who, Style::default().fg(GOOD)),
                dim_span(" — plays sync to YouTube Music history."),
            ])));
        } else {
            played.push(ListItem::new(Line::from(dim_span(
                "Sign in to sync history: tuitone login",
            ))));
        }
    }
    f.render_widget(
        List::new(played).block(card(if logged_in {
            "Recently played · synced"
        } else {
            "Recently played · local"
        })),
        right[1],
    );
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
    let visible = area.height.saturating_sub(2) as usize;
    let selected = app.suggest_sel.unwrap_or(0);
    let start = if total > visible && visible > 0 {
        selected.saturating_sub(visible - 1)
    } else {
        0
    };
    let mut rows: Vec<ListItem> = Vec::new();
    for i in start..total.min(start + visible) {
        let on = Some(i) == app.suggest_sel;
        let style = if on {
            Style::default().bg(SEL_BG).fg(Color::White)
        } else {
            Style::default().fg(TEXT)
        };
        let line = if i < query_count {
            Line::from(vec![
                Span::styled("  ⌕  ", Style::default().fg(ACCENT2)),
                Span::styled(app.suggestions.queries[i].clone(), style),
            ])
        } else {
            let t = &app.suggestions.items[i - query_count];
            Line::from(vec![
                Span::styled("  ♪  ", Style::default().fg(GOOD)),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                dim_span(format!("  — {}", t.artist_line())),
                Span::raw("  "),
                Span::styled(
                    format!("[{}]", t.duration_str()),
                    Style::default().fg(ACCENT2),
                ),
            ])
        };
        rows.push(ListItem::new(line).style(style));
    }
    f.render_widget(
        List::new(rows).block(card(
            "Suggestions · ↑↓ choose · Enter search/play · Esc close",
        )),
        area,
    );
}

// ---------- search details pane: one Detail card, cover + metadata together ----------
fn draw_search_preview(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let block = card("Details");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 10 || inner.height < 6 {
        return;
    }
    let cover_h = (inner.height / 2).clamp(6, 12);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(cover_h), Constraint::Min(3)])
        .split(inner);

    // Cover art on top, inside the same frame.
    let has_image = app
        .preview
        .lock()
        .map(|s| s.proto.is_some())
        .unwrap_or(false);
    if has_image {
        // Clear the graphics surface first (images bypass the cell diff).
        f.render_widget(Block::default().style(Style::default().bg(BG)), rows[0]);
        if let Ok(mut slot) = app.preview.lock() {
            crate::cover::render_cover(f, rows[0], slot.proto.as_mut());
        }
    } else {
        let pending = app.preview.lock().map(|s| s.pending).unwrap_or(false);
        let label = if pending { "loading" } else { "no art" };
        let rows_box = square_placeholder(rows[0].width as usize, rows[0].height as usize, label);
        f.render_widget(Paragraph::new(rows_box), rows[0]);
    }

    // Metadata below the cover, same frame.
    let (kind, title, lines) = match app.preview.lock() {
        Ok(s) => (s.kind.clone(), s.title.clone(), s.lines.clone()),
        Err(_) => (String::new(), String::new(), Vec::new()),
    };
    let mut meta: Vec<Line> = vec![
        Line::from(vec![Span::styled(
            format!(" {kind} "),
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT2)
                .add_modifier(Modifier::BOLD),
        )]),
        Line::from(Span::styled(
            title,
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        )),
    ];
    for l in &lines {
        meta.push(Line::from(dim_span(l.clone())));
    }
    if lines.is_empty() {
        meta.push(Line::from(dim_span("Search something to preview it here.")));
    }
    meta.push(Line::from(""));
    meta.push(Line::from(dim_span("Enter play · a queue · Tab switch")));
    f.render_widget(Paragraph::new(meta).wrap(Wrap { trim: true }), rows[1]);
}
