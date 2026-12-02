//! Modern TUI — dark rounded theme, keyboard-driven, vim-like.
//!
//! Design: header with brand + tabs, content cards with rounded borders,
//! now-playing footer with a custom progress bar, cover placeholder,
//! volume meter and one-line key hints. No popups, no external windows.

use crate::app::{Screen, SearchTab, SettingsFocus};
use crate::player::PlayState;
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Wrap},
    Frame,
};

// ---------- theme (Catppuccin Mocha inspired) ----------
const BG: Color = Color::Rgb(30, 30, 46);
const MANTLE: Color = Color::Rgb(24, 24, 37);
const SURFACE: Color = Color::Rgb(49, 50, 68);
const TEXT: Color = Color::Rgb(205, 214, 244);
const SUBTEXT: Color = Color::Rgb(166, 173, 200);
const DIM: Color = Color::Rgb(127, 132, 156);
const ACCENT: Color = Color::Rgb(137, 180, 250);
const ACCENT2: Color = Color::Rgb(203, 166, 247);
const GOOD: Color = Color::Rgb(166, 227, 161);
const WARN: Color = Color::Rgb(250, 179, 135);
const PINK: Color = Color::Rgb(243, 139, 168);
const SEL_BG: Color = Color::Rgb(69, 71, 90);

fn card(title: impl Into<String>) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(SURFACE))
        .title(Span::styled(
            format!(" {} ", title.into()),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
        .title_style(Style::default().fg(ACCENT))
}

/// Like [`card`], but the focused pane's border/title glows.
fn card_state(title: impl Into<String>, focused: bool) -> Block<'static> {
    let color = if focused { ACCENT } else { SURFACE };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
        .title(Span::styled(
            format!(" {} ", title.into()),
            Style::default()
                .fg(if focused { ACCENT } else { DIM })
                .add_modifier(Modifier::BOLD),
        ))
        .title_style(Style::default().fg(if focused { ACCENT } else { DIM }))
}

fn dim_span(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::default().fg(DIM))
}

pub fn draw(f: &mut Frame, app: &crate::app::App) {
    f.render_widget(
        Block::default().style(Style::default().bg(BG).fg(TEXT)),
        f.area(),
    );
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(6),
        ])
        .split(f.area());

    draw_header(f, app, root[0]);

    match app.screen {
        Screen::Search => draw_search(f, app, root[1]),
        Screen::Queue => draw_queue(f, app, root[1]),
        Screen::Library => draw_library(f, app, root[1]),
        Screen::Settings => draw_settings(f, app, root[1]),
        Screen::Help => draw_help(f, app, root[1]),
        Screen::NowPlaying => draw_now_playing(f, app, root[1]),
    }

    draw_player(f, app, root[2]);
}

// ---------- header ----------
fn draw_header(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let tabs = ["Now", "Search", "Queue", "Library", "Settings", "Help"];
    let idx = match app.screen {
        Screen::NowPlaying => 0,
        Screen::Search => 1,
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
                Style::default().fg(DIM)
            },
        ));
        spans.push(Span::raw(" "));
    }
    if app.input_mode {
        spans.push(Span::styled(
            " TYPE + ENTER ",
            Style::default()
                .fg(Color::Black)
                .bg(WARN)
                .add_modifier(Modifier::BOLD),
        ));
    } else if app.history_syncing {
        spans.push(Span::styled(" ↻ syncing ", Style::default().fg(ACCENT)));
    }
    let p = Paragraph::new(Line::from(spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(SURFACE))
            .style(Style::default().bg(MANTLE)),
    );
    f.render_widget(p, area);
}

// ---------- search ----------
fn search_prompt(app: &crate::app::App) -> Line<'_> {
    if app.input_mode {
        Line::from(vec![
            Span::styled("  ", Style::default().fg(ACCENT)),
            Span::styled(app.query.clone(), Style::default().fg(TEXT)),
            Span::styled("▌", Style::default().fg(WARN)),
            dim_span("   (↑↓ suggestions · Enter search · Esc close)"),
        ])
    } else {
        Line::from(vec![
            Span::styled("  ", Style::default().fg(DIM)),
            if app.query.is_empty() {
                dim_span("press / and type — try \"metallica\", \"queen\", \"lofi\"")
            } else {
                Span::styled(app.query.clone(), Style::default().fg(TEXT))
            },
            dim_span("   (/ = search, Enter = play any tab, a = queue, Tab = switch results)"),
        ])
    }
}

fn draw_search(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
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
        Paragraph::new(search_prompt(app)).block(card(format!("YouTube Music{account}"))),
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
            .block(card(format!(
                "Results ({}) — Enter play · a queue · scroll loads more",
                app.results.tracks.len()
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
                .block(card(format!(
                    "Albums ({}) — scroll loads more",
                    app.results.albums.len()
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
                .block(card(format!(
                    "Artists ({}) — scroll loads more",
                    app.results.artists.len()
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
                .block(card(format!(
                    "Playlists ({}) — scroll loads more",
                    app.results.playlists.len()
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
fn scroll_start(count: usize, sel: usize, visible: usize) -> usize {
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

// ---------- queue + lyrics ----------
fn draw_queue(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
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
        .block(card(format!(
            "Queue ({})  ·  ↑↓ select · Enter play · x remove · n/p next/prev",
            app.queue.len()
        ))),
        parts[0],
    );
    let (pos, _) = app.progress();
    draw_synced_lyrics(f, app, parts[1], pos);
}

// ---------- library ----------
fn draw_library(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let fav_focus = app.library_pane == crate::app::LibraryPane::Favorites;
    let hist_focus = !fav_focus;

    let fav_visible = cols[0].height.saturating_sub(2) as usize;
    let fav_start = scroll_start(app.liked.len(), app.liked_sel, fav_visible);
    let items: Vec<ListItem> = app
        .liked
        .iter()
        .enumerate()
        .skip(fav_start)
        .take(fav_visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = fav_focus && i == app.liked_sel;
            let style = if sel {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    if cur { "▶ " } else { "♥ " },
                    Style::default().fg(if cur { GOOD } else { PINK }),
                ),
                Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM)),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                dim_span(format!("  — {}", t.artist_line())),
            ]))
            .style(style)
        })
        .collect();
    f.render_widget(
        List::new(if items.is_empty() {
            vec![ListItem::new(dim_span(
                "No favorites yet — press l while a track plays.",
            ))]
        } else {
            items
        })
        .block(card_state(
            format!(
                "{} Favorites ({}) · Enter play · a queue · l like · Tab switch",
                if fav_focus { "▸" } else { " " },
                app.liked.len()
            ),
            fav_focus,
        )),
        cols[0],
    );

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let hist_visible = cols[1].height.saturating_sub(2) as usize;
    let hist_start = scroll_start(app.history.len(), app.history_sel, hist_visible);
    let mut history: Vec<ListItem> = app
        .history
        .iter()
        .enumerate()
        .skip(hist_start)
        .take(hist_visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = hist_focus && i == app.history_sel;
            let style = if sel {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            ListItem::new(Line::from(vec![
                Span::styled(if cur { "▶ " } else { "♪ " }, Style::default().fg(GOOD)),
                Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM)),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                dim_span(format!("  — {}", t.artist_line())),
            ]))
            .style(style)
        })
        .collect();
    if history.is_empty() {
        history.push(ListItem::new(dim_span(
            "Nothing played yet — history is recorded here.",
        )));
        if !logged_in {
            history.push(ListItem::new(Line::from("")));
            history.push(ListItem::new(dim_span(
                "tuitone login syncs listens to YouTube Music.",
            )));
        }
    }
    let hist_title = if app.history_syncing {
        format!(
            "{} Recently played · syncing YT Music …",
            if hist_focus { "▸" } else { " " }
        )
    } else if logged_in {
        format!(
            "{} Recently played ({}) · YT Music synced · r refresh",
            if hist_focus { "▸" } else { " " },
            app.history.len()
        )
    } else {
        format!(
            "{} Recently played ({}) · local",
            if hist_focus { "▸" } else { " " },
            app.history.len()
        )
    };
    f.render_widget(
        List::new(history).block(card_state(hist_title, hist_focus)),
        cols[1],
    );
}

// ---------- settings + modules ----------
fn draw_settings(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let on_off = |on: bool| if on { "ON" } else { "OFF" };
    let rows: [(&str, String); crate::app::SETTINGS_ROWS] = [
        (
            "Autoplay next track when one ends",
            on_off(app.cfg.player.autoplay_next).to_string(),
        ),
        (
            "Autoplay similar when the queue ends",
            on_off(app.cfg.player.autoplay_similar).to_string(),
        ),
        (
            "QuickJS modules (.arch providers)",
            on_off(app.use_modules).to_string(),
        ),
        (
            "Save listens to YouTube Music history",
            if app.cfg.ytmusic.save_history {
                if logged_in {
                    "ON".to_string()
                } else {
                    "ON · needs login".to_string()
                }
            } else {
                "OFF".to_string()
            },
        ),
        (
            "History threshold (playback seconds)",
            format!("{} s", app.cfg.ytmusic.history_threshold_secs),
        ),
        (
            "Seek step (←/→, b/f)",
            format!("{} s", app.cfg.player.seek_step_secs),
        ),
        ("Volume step (+/−)", app.cfg.player.volume_step.to_string()),
        (
            "Spectrum visualizer (next track)",
            on_off(app.cfg.spectrum.enabled).to_string(),
        ),
        (
            "Lyrics pane on Now Playing",
            on_off(app.cfg.ui.show_lyrics_pane).to_string(),
        ),
    ];
    let items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let sel = i == app.settings_sel && app.settings_focus == SettingsFocus::Options;
            let style = if sel {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            let value_style = if value.starts_with("ON")
                || value.ends_with(" s")
                || value.parse::<u8>().is_ok()
            {
                Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(DIM)
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("  {:<38}", label),
                    style.add_modifier(Modifier::BOLD),
                ),
                Span::styled(value.clone(), value_style),
            ]))
            .style(style)
        })
        .collect();
    let block = card(if app.settings_focus == SettingsFocus::Options {
        "Settings · ↑↓ move · Enter toggle · Tab modules"
    } else {
        "Settings · Tab back to options"
    });
    f.render_widget(List::new(items).block(block), cols[0]);

    draw_modules_panel(f, app, cols[1]);
}

fn draw_modules_panel(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let focus = app.settings_focus == SettingsFocus::Modules;
    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            dim_span("Status: "),
            Span::styled(
                if app.use_modules {
                    "ENABLED"
                } else {
                    "DISABLED (enable in Settings)"
                },
                Style::default()
                    .fg(if app.use_modules { GOOD } else { WARN })
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(dim_span("Dir: ~/.local/share/tuitone/modules/ (<id>.arch)")),
        Line::from(dim_span(if focus {
            "↑↓ select · Enter enable/disable · ←/→ off/on · Tab options"
        } else {
            "Tab to focus modules · then Enter to disable one"
        })),
        Line::from(""),
    ];
    if app.modules.modules.is_empty() {
        lines.push(Line::from(vec![
            dim_span("No modules installed. Demo: "),
            Span::styled("modules/example/", Style::default().fg(WARN)),
        ]));
    }
    let selected = app
        .module_sel
        .min(app.modules.modules.len().saturating_sub(1));
    for (i, m) in app.modules.modules.iter().enumerate() {
        let enabled = app.modules.is_enabled(m);
        let dot = if enabled { "●" } else { "○" };
        let dot_c = if enabled { GOOD } else { DIM };
        let row_style = if focus && i == selected {
            Style::default().bg(SEL_BG).fg(Color::White)
        } else {
            Style::default().fg(TEXT)
        };
        let cursor = if focus && i == selected { "› " } else { "  " };
        lines.push(
            Line::from(vec![
                Span::styled(cursor, Style::default().fg(ACCENT2)),
                Span::styled(format!("{dot} "), Style::default().fg(dot_c)),
                Span::styled(
                    m.name(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                dim_span(format!(
                    "  {} v{} · {}{}",
                    m.id(),
                    m.manifest.module.version,
                    m.manifest.module.capabilities.join(", "),
                    if enabled { "" } else { " · DISABLED" }
                )),
            ])
            .style(row_style),
        );
        let effective = m.effective_settings();
        let missing: Vec<String> = m
            .manifest
            .module
            .settings
            .iter()
            .filter(|(k, d)| {
                d.required
                    && match effective.get(*k) {
                        None | Some(serde_json::Value::Null) => true,
                        Some(serde_json::Value::String(s)) => s.trim().is_empty(),
                        _ => false,
                    }
            })
            .map(|(k, _)| k.clone())
            .collect();
        if !missing.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("     ! missing required settings: {}", missing.join(", ")),
                Style::default().fg(WARN),
            )));
        }
    }
    if !app.modules.load_errors.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Load errors:",
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )));
        for (file, err) in &app.modules.load_errors {
            lines.push(Line::from(Span::styled(
                format!("  ✗ {file}: {err}"),
                Style::default().fg(PINK),
            )));
        }
    }
    if !app.module_attempts.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Last playback resolution:",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )));
        for a in &app.module_attempts {
            let (mark, col) = if a.ok { ("✓", GOOD) } else { ("✗", PINK) };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {mark} {} ", a.module_id),
                    Style::default().fg(col),
                ),
                dim_span(a.detail.clone()),
            ]));
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(card(if focus {
                "Modules · Enter enable/disable"
            } else {
                "Modules & Status · Tab to focus"
            }))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_help(f: &mut Frame, _app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);
    let left = vec![
        Line::from(Span::styled(
            "Navigate & play",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        help_row("/", "search mode (Enter search, Esc cancel)"),
        help_row("Enter", "play highlighted track"),
        help_row("j/k · ↑/↓", "move selection"),
        help_row("g/G · Home/End", "jump to top / bottom of list"),
        help_row("Tab / Shift+Tab", "switch tab or pane"),
        help_row(
            "1–6 · ,",
            "Now · Search · Queue · Library · Settings · Help",
        ),
        help_row("1", "Now Playing: cover + synced lyrics + visualizer"),
        Line::from(""),
        help_row("Space", "pause / resume"),
        help_row("n · p", "next / previous track"),
        help_row("←/→ · b/f", "seek back/forward (step in Settings)"),
        help_row("s", "stop playback"),
    ];
    let right = vec![
        Line::from(Span::styled(
            "Library & system",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        help_row("+/- · m", "volume up / down · mute toggle"),
        help_row("a", "add highlighted track to queue"),
        help_row("x · c", "Queue: remove track · clear queue"),
        help_row("r", "Library: sync YouTube Music history"),
        help_row("l", "like / unlike current track"),
        help_row("5 · ,", "Settings & Modules status"),
        help_row(
            "Tab (Settings)",
            "focus modules · Enter enables/disables one",
        ),
        help_row("q · Ctrl+C", "quit"),
        Line::from(""),
        Line::from(dim_span("Files:")),
        Line::from(dim_span("  config   ~/.config/tuitone/config.toml")),
        Line::from(dim_span("  modules  ~/.local/share/tuitone/modules/")),
        Line::from(dim_span("  liked    ~/.local/share/tuitone/liked.json")),
        Line::from(dim_span("  session  ~/.local/share/tuitone/session.json")),
        Line::from(""),
        Line::from(dim_span("Discord RPC: set discord.client_id in config")),
        Line::from(vec![
            dim_span("Audio: "),
            Span::styled("headless mpv daemon", Style::default().fg(GOOD)),
            dim_span(" — never opens a window."),
        ]),
    ];
    f.render_widget(
        Paragraph::new(left)
            .block(card("Help — keys"))
            .wrap(Wrap { trim: false }),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(right)
            .block(card("Library & audio"))
            .wrap(Wrap { trim: false }),
        cols[1],
    );
}

fn help_row<'a>(key: &'a str, desc: &'a str) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!(" {key:<14}"),
            Style::default()
                .fg(Color::Black)
                .bg(SURFACE)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(desc.to_string(), Style::default().fg(TEXT)),
    ])
}

// ---------- now playing: big cover + synced lyrics + visualizer ----------
fn draw_now_playing(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(area);

    let cover_title = match &app.current {
        Some(t) => format!("♪ {} — {}", t.title, t.artist_line()),
        None => "♪ Nothing playing".to_string(),
    };
    let (pos, _) = app.progress();
    let live_fft = app
        .spectrum
        .as_ref()
        .and_then(|s| s.spectrum_at(pos))
        .is_some();
    let spec_title = if live_fft {
        "Spectrum · live FFT"
    } else {
        "Spectrum"
    };

    // Text-only terminals (no Kitty/Sixel/iTerm2): hide the cover pane
    // entirely and give all left-column space to a big multi-row spectrum.
    if !crate::cover::full_image_support() {
        let block = card(spec_title);
        let inner = block.inner(cols[0]);
        f.render_widget(block, cols[0]);
        if inner.width >= 8 && inner.height >= 3 {
            let rows = big_spectrum(app, inner.width as usize, inner.height as usize);
            f.render_widget(Paragraph::new(rows), inner);
        }
        if app.cfg.ui.show_lyrics_pane {
            draw_synced_lyrics(f, app, cols[1], pos);
        } else {
            draw_lyrics_off(f, cols[1]);
        }
        return;
    }

    // Left: big cover (all remaining space, min 6 rows) + EQ strip.
    let spec_h = if cols[0].height >= 24 { 6 } else { 5 };
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(6), Constraint::Length(spec_h)])
        .split(cols[0]);

    let has_cover = app.cover.lock().map(|s| s.proto.is_some()).unwrap_or(false);
    if has_cover {
        let block = card(cover_title.as_str());
        let inner = block.inner(left[0]);
        f.render_widget(block, left[0]);
        if let Ok(mut slot) = app.cover.lock() {
            crate::cover::render_cover(f, inner, slot.proto.as_mut());
        }
    } else {
        let block = card(cover_title.as_str());
        let inner = block.inner(left[0]);
        f.render_widget(block, left[0]);
        if inner.width >= 8 && inner.height >= 5 {
            let rows = square_placeholder(inner.width as usize, inner.height as usize, "no cover");
            f.render_widget(Paragraph::new(rows), inner);
        }
    }

    // Compact multi-row spectrum. It used to be a 5-row card with a single
    // line of glyphs inside, so it took space without looking like a spectrum.
    let block = card(spec_title);
    let inner = block.inner(left[1]);
    f.render_widget(block, left[1]);
    if inner.width >= 8 && inner.height >= 1 {
        let rows = big_spectrum(app, inner.width as usize, inner.height as usize);
        f.render_widget(Paragraph::new(rows), inner);
    }

    // Right: synced lyrics with current-line highlight, auto-scrolled.
    if app.cfg.ui.show_lyrics_pane {
        draw_synced_lyrics(f, app, cols[1], pos);
    } else {
        draw_lyrics_off(f, cols[1]);
    }
}

/// Placeholder when the lyrics pane is switched off in Settings.
fn draw_lyrics_off(f: &mut Frame, area: ratatui::layout::Rect) {
    let block = card("Lyrics");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                "Lyrics pane is off.",
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(dim_span("Press , (Settings) → “Lyrics pane” → Enter.")),
        ])
        .alignment(ratatui::layout::Alignment::Center),
        inner,
    );
}

/// Shared bar color: green lows, blue/ pink peaks.
fn spectrum_color(amp: f64) -> Color {
    if amp > 0.8 {
        Color::Rgb(243, 139, 168)
    } else if amp > 0.55 {
        WARN
    } else if amp > 0.3 {
        ACCENT
    } else {
        GOOD
    }
}

/// Pseudo-spectrum used while the real analyzer is still decoding (or for
/// DASH/HLS streams it deliberately skips). Bass-heavy 1/f-like slope plus a
/// few animated sines makes it read as a spectrum instead of a random wave.
fn fallback_amplitude(pos: f64, i: usize, width: usize, seed: u64) -> f64 {
    let x = i as f64 / width.max(2).saturating_sub(1) as f64;
    let slope = (1.0 - x).powf(0.65);
    let phase = (seed % 97) as f64 / 9.0 + i as f64 * 0.62;
    let a = (pos * 1.7 + phase).sin() * 0.5 + 0.5;
    let b = (pos * 0.47 + phase * 1.9).cos() * 0.5 + 0.5;
    let c = (pos * 3.1 + phase * 0.37).sin() * 0.5 + 0.5;
    let envelope = 0.5 * a + 0.3 * b + 0.2 * c;
    (0.04 + slope * (0.10 + 0.78 * envelope)).clamp(0.03, 0.98)
}

fn sample_band(bands: &[f32; crate::spectrum::BANDS], pos: f64) -> f64 {
    let max_idx = (crate::spectrum::BANDS - 1) as f64;
    let x = (pos * max_idx).clamp(0.0, max_idx);
    let i0 = x.floor() as usize;
    let i1 = (i0 + 1).min(crate::spectrum::BANDS - 1);
    let frac = x - i0 as f64;
    let v = bands[i0] as f64 * (1.0 - frac) + bands[i1] as f64 * frac;
    v.clamp(0.0, 1.0)
}

/// Multi-row vertical spectrum: real FFT bands when available, a bass-heavy
/// animated fallback otherwise. Interpolates smoothly across bands and uses
/// 1-column gaps on wider panes so bars read like a crisp equalizer.
fn big_spectrum(app: &crate::app::App, width: usize, height: usize) -> Vec<Line<'static>> {
    let w = width.clamp(4, 160);
    let h = height.clamp(1, 40);
    let bands_opt = app
        .spectrum
        .as_ref()
        .and_then(|s| s.spectrum_at(app.playback_position()));
    let playing = app.player.state == PlayState::Playing;
    let (pos, _) = app.progress();
    let seed: u64 = app
        .current
        .as_ref()
        .map(|t| {
            t.id.bytes()
                .fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64))
        })
        .unwrap_or(7);
    let spaced = w >= 32;
    let vals: Vec<f64> = (0..w)
        .map(|i| {
            if spaced && i % 2 == 1 {
                return 0.0;
            }
            let norm_x = if w <= 1 {
                0.0
            } else {
                i as f64 / (w - 1) as f64
            };
            if let Some(bands) = bands_opt.as_ref() {
                sample_band(bands, norm_x)
            } else if playing {
                fallback_amplitude(pos, i, w, seed)
            } else {
                0.04 + 0.06 * (1.0 - norm_x)
            }
        })
        .collect();

    spectrum_rows(&vals, h)
}

/// Turn per-column amplitudes (0..1) into `h` rows of bars, bottom-up.
/// The top partial cell uses a half-block glyph so a 1–2 row strip still
/// reads as a spectrum instead of a binary on/off pattern.
fn spectrum_rows(vals: &[f64], h: usize) -> Vec<Line<'static>> {
    const GLYPHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let h = h.max(1);
    let mut rows = Vec::with_capacity(h);
    for r in (0..h).rev() {
        let lower = r as f64 / h as f64;
        let upper = (r + 1) as f64 / h as f64;
        let cell = 1.0 / h as f64;
        let mut spans = Vec::with_capacity(vals.len());
        for v in vals {
            let (ch, color): (String, Color) = if *v >= upper {
                ("█".to_string(), spectrum_color(upper))
            } else if *v <= lower {
                (" ".to_string(), DIM)
            } else {
                let frac = ((*v - lower) / cell).clamp(0.0, 1.0);
                let level = (frac * 8.0).round().clamp(1.0, 7.0) as usize;
                (GLYPHS[level - 1].to_string(), spectrum_color(*v))
            };
            spans.push(Span::styled(ch, Style::default().fg(color)));
        }
        rows.push(Line::from(spans));
    }
    rows
}

/// Centered square ASCII box (used where cover art would go but the
/// terminal has no graphics protocol or no image yet). Size is limited
/// by the available width/height so it stays 1:1 in cell units.
fn square_placeholder(width: usize, height: usize, label: &str) -> Vec<Line<'static>> {
    let side = width.min(height.saturating_sub(2)).clamp(5, 18);
    let pad_x = width.saturating_sub(side) / 2;
    let pad_y = height.saturating_sub(side) / 2;
    let mut rows = Vec::new();
    for _ in 0..pad_y {
        rows.push(Line::from(""));
    }
    for r in 0..side {
        let content_w = side.saturating_sub(2);
        let inner = if r == 0 || r == side - 1 {
            format!("┌{}┐", "─".repeat(side.saturating_sub(2)))
        } else if r == side / 2 {
            let lab: String = format!("♪ {label}").chars().take(content_w).collect();
            let total = content_w.saturating_sub(lab.chars().count());
            let l = total / 2;
            let rr = total - l;
            format!("│{}{}{}│", " ".repeat(l), lab, " ".repeat(rr))
        } else {
            format!("│{}│", " ".repeat(side.saturating_sub(2)))
        };
        let line = format!("{}{}", " ".repeat(pad_x), inner);
        if r == side / 2 {
            rows.push(Line::from(vec![Span::styled(
                line,
                Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
            )]));
        } else {
            rows.push(Line::from(dim_span(line)));
        }
    }
    rows
}

fn draw_synced_lyrics(
    f: &mut Frame,
    app: &crate::app::App,
    area: ratatui::layout::Rect,
    pos_secs: f64,
) {
    let block = card("Lyrics");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 4 || inner.height < 2 {
        return;
    }
    let view_h = inner.height as usize;
    let max_w = inner.width as usize;

    if !app.lyrics_lines.is_empty() {
        let cur = crate::lyrics::current_line(&app.lyrics_lines, pos_secs).unwrap_or(0);
        // The active line is pinned to the vertical middle: lines before it
        // scroll up, lines after scroll in from the bottom. When the song
        // starts, blank padding keeps it centred instead of stuck at the top.
        let (start, pad) = lyric_window(app.lyrics_lines.len(), cur, view_h);
        let mut rows: Vec<Line> = Vec::new();
        for _ in 0..pad {
            rows.push(Line::from(""));
        }
        for (i, l) in app.lyrics_lines.iter().enumerate().skip(start) {
            if rows.len() >= view_h {
                break;
            }
            let is_cur = i == cur;
            if is_cur && !l.words.is_empty() {
                let cw = crate::lyrics::current_word(l, pos_secs);
                let mut spans = vec![Span::styled(
                    "\u{25B6} ",
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                )];
                for (wi, w) in l.words.iter().enumerate() {
                    let sung =
                        Some(wi) == cw || cw.map(|c| wi < c).unwrap_or(false) || w.end <= pos_secs;
                    let cur_w = Some(wi) == cw;
                    spans.push(Span::styled(
                        w.text.clone(),
                        if cur_w {
                            Style::default()
                                .fg(Color::Black)
                                .bg(ACCENT)
                                .add_modifier(Modifier::BOLD)
                        } else if sung {
                            Style::default().fg(GOOD)
                        } else {
                            Style::default().fg(TEXT)
                        },
                    ));
                    spans.push(Span::raw(" "));
                }
                rows.push(Line::from(truncate_spans(spans, max_w)));
                if let Some(b) = l.backing.as_ref() {
                    if !b.is_empty() && rows.len() < view_h {
                        rows.push(Line::from(vec![Span::styled(
                            truncate_text(&format!("  \u{266A} {b}"), max_w),
                            Style::default().fg(DIM).add_modifier(Modifier::ITALIC),
                        )]));
                    }
                }
            } else if is_cur {
                rows.push(Line::from(vec![
                    Span::styled(
                        "\u{25B6} ",
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        truncate_text(&l.text, max_w.saturating_sub(2)),
                        Style::default()
                            .fg(Color::Black)
                            .bg(ACCENT)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
            } else if cur > i {
                rows.push(Line::from(vec![Span::styled(
                    truncate_text(&format!("  {}", l.text), max_w),
                    Style::default().fg(DIM),
                )]));
            } else {
                rows.push(Line::from(vec![Span::styled(
                    truncate_text(&format!("  {}", l.text), max_w),
                    Style::default().fg(TEXT),
                )]));
            }
        }
        let credit = app
            .lyrics
            .as_ref()
            .map(|l| {
                format!(
                    "via {} {}",
                    l.author.clone().unwrap_or_else(|| "?".into()),
                    l.source_url.clone().unwrap_or_default()
                )
            })
            .unwrap_or_default();
        if rows.len() + 1 < view_h && !credit.trim().is_empty() {
            rows.push(Line::from(""));
            rows.push(Line::from(dim_span(truncate_text(&credit, max_w))));
        }
        f.render_widget(Paragraph::new(rows), inner);
    } else if let Some(l) = app.lyrics.as_ref() {
        let credit = format!(
            "via {} {}",
            l.author.clone().unwrap_or_else(|| "?".into()),
            l.source_url.clone().unwrap_or_default()
        );
        let mut rows: Vec<Line> = crate::lyrics::display_text(l, &app.lyrics_lines)
            .lines()
            .map(|s| Line::from(Span::styled(s.to_string(), Style::default().fg(TEXT))))
            .collect();
        if rows.is_empty() {
            rows.push(Line::from(dim_span("Lyrics are empty.")));
        }
        rows.push(Line::from(""));
        rows.push(Line::from(dim_span(credit)));
        f.render_widget(Paragraph::new(rows).wrap(Wrap { trim: false }), inner);
    } else {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(dim_span("No lyrics for this track.")),
                Line::from(dim_span(
                    "Sources: module getLyrics \u{2192} unison \u{2192} lrc.red \u{2192} lrclib",
                )),
            ])
            .wrap(Wrap { trim: false }),
            inner,
        );
    }
}

/// First lyric line to render and how many blank rows to prepend, so the
/// active line always lands on the middle row of the card.
fn lyric_window(len: usize, cur: usize, view_h: usize) -> (usize, usize) {
    let mid = view_h / 2;
    let cur = cur.min(len.saturating_sub(1));
    (cur.saturating_sub(mid), mid.saturating_sub(cur))
}

/// Clip a plain string to `max` display columns, adding an ellipsis.
fn truncate_text(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if textwrap::core::display_width(s) <= max {
        return s.to_string();
    }
    let budget = max.saturating_sub(1);
    let mut out = String::new();
    let mut width = 0usize;
    for ch in s.chars() {
        let cw = textwrap::core::display_width(&ch.to_string());
        if width + cw > budget {
            break;
        }
        out.push(ch);
        width += cw;
    }
    out.push('\u{2026}');
    out
}

/// Clip styled word spans to `max` display columns (drops the overflow).
fn truncate_spans(spans: Vec<Span<'static>>, max: usize) -> Vec<Span<'static>> {
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in spans {
        if used >= max {
            break;
        }
        let text = span.content.into_owned();
        let width = textwrap::core::display_width(&text);
        if used + width <= max {
            used += width;
            out.push(Span::styled(text, span.style));
        } else {
            let budget = max - used;
            let mut clipped = String::new();
            let mut w = 0usize;
            for ch in text.chars() {
                let cw = textwrap::core::display_width(&ch.to_string());
                if w + cw > budget {
                    break;
                }
                clipped.push(ch);
                w += cw;
            }
            if !clipped.is_empty() {
                out.push(Span::styled(clipped, span.style));
            }
            break;
        }
    }
    out
}

fn draw_player(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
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
    let cover_h = inner.height;
    let (fw, fh) = crate::cover::cell_size().unwrap_or((8, 16));
    let cover_w = ((cover_h as u32 * fh as u32).div_ceil((fw as u32).max(1)) as u16)
        .max(4)
        .min(inner.width / 3);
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
    if has_cover {
        if let Ok(mut slot) = app.cover.lock() {
            crate::cover::render_cover(f, mid[0], slot.proto_small.as_mut());
        }
    } else {
        let eq = match app.player.state {
            PlayState::Playing => "▂▄▆",
            PlayState::Paused => "▂ ▂",
            PlayState::Stopped => "───",
        };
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

    let vol_blocks = (app.cfg.player.volume as usize * 10 / 130).min(10);
    let vol: String = format!("{}{}", "■".repeat(vol_blocks), "□".repeat(10 - vol_blocks));
    let pos_s = fmt_time(pos);
    let dur_s = dur.map(fmt_time).unwrap_or_else(|| "--:--".into());
    let vol_text = format!("  VOL {vol} {:>3}%", app.cfg.player.volume);
    // Use the entire width of mid[1] for the progress bar + volume meter.
    let fixed_w = pos_s.len() + 1 + 1 + dur_s.len() + vol_text.len() + 1;
    let bar_w = (mid[1].width as usize).saturating_sub(fixed_w).max(8);
    let filled = ((ratio * bar_w as f64).round() as usize).min(bar_w);
    let bar_done = "━".repeat(filled);
    let bar_rest = "─".repeat(bar_w.saturating_sub(filled));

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
            title,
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
    if !album.is_empty() {
        meta_parts.push(Span::styled(album, Style::default().fg(ACCENT2)));
    }
    if let Some(qp) = app.queue_pos {
        if !meta_parts.is_empty() {
            meta_parts.push(dim_span("  ·  "));
        }
        meta_parts.push(dim_span(format!("Queue {}/{}", qp + 1, app.queue.len())));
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
            "Space play/pause · / search · 1-7 screens · ? help",
        ));
    }

    let status_text = if app.status.trim().is_empty() {
        "Space play/pause · n/p next/prev · ←/→ seek · +/- vol · a queue · l like · ? help"
            .to_string()
    } else {
        format!(
            "{}  ·  Space play/pause · n/p · ←/→ · +/- · l · ?",
            app.status.trim()
        )
    };
    let status_style = if app.status.to_lowercase().contains("error")
        || app.status.to_lowercase().contains("fail")
    {
        Style::default().fg(PINK)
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
                Span::styled("●", Style::default().fg(Color::White)),
                Span::styled(bar_rest, Style::default().fg(SURFACE)),
                Span::styled(format!(" {dur_s}"), Style::default().fg(DIM)),
                Span::styled("  VOL ", Style::default().fg(DIM)),
                Span::styled(vol, Style::default().fg(ACCENT2)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_spectrum_is_bass_heavy_and_bounded() {
        let bass = fallback_amplitude(1.23, 0, 60, 7);
        let treble = fallback_amplitude(1.23, 59, 60, 7);
        assert!(bass > treble, "bass {bass} should beat treble {treble}");
        for i in 0..60 {
            for pos in [0.0, 1.0, 7.5] {
                let v = fallback_amplitude(pos, i, 60, 7);
                assert!((0.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn spectrum_rows_render_partial_top_cells() {
        // h=2: a 0.75 amplitude fills the bottom row and shows a partial
        // glyph in the top row; 0.10 stays empty.
        let rows = spectrum_rows(&[0.75, 0.10], 2);
        assert_eq!(rows.len(), 2);
        let top: String = rows[0].spans.iter().map(|s| s.content.as_ref()).collect();
        let bottom: String = rows[1].spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(top.chars().next(), Some('▄'));
        assert_eq!(top.chars().nth(1), Some(' '));
        assert_eq!(bottom.chars().next(), Some('█'));
        // 0.10 is a fifth of the bottom cell → a low partial block.
        assert_eq!(bottom.chars().nth(1), Some('▂'));
    }

    #[test]
    fn lyric_window_pins_current_line_to_the_middle() {
        // Beginning of the song: blank padding keeps the first line centred.
        assert_eq!(lyric_window(100, 0, 10), (0, 5));
        assert_eq!(lyric_window(100, 2, 10), (0, 3));
        // Later lines scroll up; the current line stays on row `mid`.
        let (start, pad) = lyric_window(100, 7, 10);
        assert_eq!(start, 2);
        assert_eq!(pad, 0);
        assert_eq!(pad + (7 - start), 5);
        // End of the song: start is clamped, current line still centred.
        let len = 20;
        let (start, pad) = lyric_window(len, len - 1, 10);
        assert_eq!(pad + ((len - 1) - start), 5);
    }

    #[test]
    fn truncation_respects_width() {
        assert_eq!(truncate_text("hello", 10), "hello");
        let t = truncate_text("hello world", 8);
        assert_eq!(t, "hello w\u{2026}");
        assert!(textwrap::core::display_width(&t) <= 8);
    }

    #[test]
    fn spectrum_color_scales_from_green_to_pink() {
        assert_eq!(spectrum_color(0.9), Color::Rgb(243, 139, 168));
        assert_eq!(spectrum_color(0.1), GOOD);
    }
}
