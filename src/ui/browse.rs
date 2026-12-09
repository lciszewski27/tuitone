//! Browse screen: an opened album/artist/playlist from Search.
//!
//! Albums and playlists are a single tracklist. Artists get a fuller
//! page (like Spotify's artist view): logo + Top 5 + Albums/EPs on the
//! left, and a live preview on the right — highlighting an album/EP
//! shows its artwork and tracklist there, Tab moves keyboard focus
//! into the preview, Enter plays.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, List, ListItem, Paragraph},
    Frame,
};

use super::search::scroll_start;
use super::theme::*;
use crate::app::BrowseImageSlot;
use std::sync::{Arc, Mutex};

pub(super) fn draw_browse(f: &mut Frame, app: &crate::app::App, area: Rect) {
    if !app.browse_is_artist {
        draw_browse_list(f, app, area);
        return;
    }
    let wide = area.width >= 90;
    let parts = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(area);
    draw_artist_left(f, app, parts[0]);
    draw_artist_preview(f, app, parts[1]);
}

fn draw_browse_list(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let kind = if app.browse_kind_label.is_empty() {
        "Browse"
    } else {
        &app.browse_kind_label
    };
    let title = if app.browse_title.is_empty() {
        "Browse".to_string()
    } else {
        format!("{kind}: {}", app.browse_title)
    };
    let mut hint = format!("{} tracks", app.browse_tracks.len());
    if !app.browse_subtitle.is_empty() {
        hint = format!("{} · {hint}", app.browse_subtitle);
    }
    hint.push_str(" · Enter play · a queue · A all · Esc back");

    let visible = area.height.saturating_sub(2) as usize;
    let start = scroll_start(app.browse_tracks.len(), app.browse_sel, visible);
    let inner_w = area.width.saturating_sub(2) as usize;
    let items: Vec<ListItem> = app
        .browse_tracks
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = i == app.browse_sel;
            let glyph = playing_glyph(app, cur);
            let style = if sel {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else if cur {
                Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            let spans = vec![
                Span::styled(
                    format!("{glyph} {:>2}  ", i + 1),
                    Style::default().fg(if cur { GOOD } else { DIM }),
                ),
                Span::styled(t.title.clone(), style.add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("  — {}", t.artist_line()),
                    Style::default().fg(if sel { SUBTEXT } else { DIM }),
                ),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(ACCENT2),
                    inner_w,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(style)
        })
        .collect();
    f.render_widget(
        List::new(if items.is_empty() {
            vec![ListItem::new(dim_span(
                "No tracks — Esc returns to search results.",
            ))]
        } else {
            items
        })
        .block(card_state(fit_title(&title, Some(&hint), area.width), true)),
        area,
    );
}

/// Render one browse image slot (logo or release cover), or a ♪ tile.
/// Unlike the big Now Playing cover, browse slots also render under
/// the halfblocks protocol (like the Search Details preview): the
/// slot rects are small enough that halfblocks stay readable, and a
/// ♪ tile where an image could be drawn looks broken.
fn draw_cover_slot(f: &mut Frame, slot: &Arc<Mutex<BrowseImageSlot>>, rect: Rect) {
    let has = slot.lock().map(|s| s.proto.is_some()).unwrap_or(false);
    if has {
        f.render_widget(Block::default().style(Style::default().bg(BG)), rect);
        if let Ok(mut s) = slot.lock() {
            crate::cover::render_cover(f, rect, s.proto.as_mut());
        }
    } else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "♪",
                Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
            )))
            .alignment(ratatui::layout::Alignment::Center),
            rect,
        );
    }
}

fn draw_artist_left(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let title = format!("Artist: {}", app.browse_title);
    let hint = format!(
        "{} top · {} albums · {} EPs",
        app.browse_tracks.len(),
        app.browse_albums.len(),
        app.browse_eps.len()
    );
    let block = card_state(
        fit_title(&title, Some(&hint), area.width),
        !app.browse_pane_right,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 10 || inner.height < 4 {
        return;
    }
    let logo_h: u16 = if inner.height >= 14 { 5 } else { 3 };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(logo_h), Constraint::Min(0)])
        .split(inner);

    // Logo row: artist thumbnail (square) + name/counts.
    let (fw, fh) = crate::cover::cell_size().unwrap_or((8, 16));
    let logo_w: u16 = if crate::cover::full_image_support() {
        ((logo_h as u32 * fh as u32).div_ceil((fw as u32).max(1)) as u16)
            .max(3)
            .min((inner.width / 2).max(3))
    } else {
        6
    };
    let logo_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(logo_w), Constraint::Min(0)])
        .split(rows[0]);
    draw_cover_slot(f, &app.browse_logo, logo_cols[0]);
    let mut logo_lines = vec![Line::from(Span::styled(
        truncate_text(&app.browse_title, logo_cols[1].width as usize),
        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
    ))];
    if logo_h >= 5 {
        logo_lines.push(Line::from(dim_span(truncate_text(
            "↑↓ select · Tab preview · Enter play",
            logo_cols[1].width as usize,
        ))));
    }
    f.render_widget(Paragraph::new(logo_lines), logo_cols[1]);

    // Sections: Top tracks | Albums | EPs (+ Singles inside Albums).
    let mut items: Vec<ListItem> = Vec::new();
    let mut sel_item: Option<usize> = None;
    let mut selectable = 0usize;
    let header = |label: &str, count: usize, items: &mut Vec<ListItem>| {
        items.push(ListItem::new(Line::from(vec![
            Span::styled(
                label.to_string(),
                Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
            ),
            dim_span(format!("  ({count})")),
        ])));
    };
    let list_w = rows[1].width as usize;
    if !app.browse_tracks.is_empty() {
        header("Top tracks", app.browse_tracks.len(), &mut items);
        for (i, t) in app.browse_tracks.iter().enumerate() {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel_here = selectable == app.browse_sel;
            if sel_here {
                sel_item = Some(items.len());
            }
            selectable += 1;
            let glyph = playing_glyph(app, cur);
            let style = row_style(sel_here, app.browse_pane_right, cur);
            let spans = vec![
                Span::styled(
                    format!("{glyph} {:>2}  ", i + 1),
                    Style::default().fg(if cur { GOOD } else { DIM }),
                ),
                Span::styled(
                    t.title.clone(),
                    title_style(style, sel_here, app.browse_pane_right),
                ),
                Span::styled(
                    format!("  — {}", t.artist_line()),
                    Style::default().fg(if sel_here && !app.browse_pane_right {
                        SUBTEXT
                    } else {
                        DIM
                    }),
                ),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(ACCENT2),
                    list_w,
                )),
                None => Line::from(spans),
            };
            items.push(ListItem::new(line).style(style));
        }
    }
    for (label, rels) in [("Albums", &app.browse_albums), ("EPs", &app.browse_eps)] {
        if rels.is_empty() {
            continue;
        }
        header(label, rels.len(), &mut items);
        for (i, rel) in rels.iter().enumerate() {
            let sel_here = selectable == app.browse_sel;
            if sel_here {
                sel_item = Some(items.len());
            }
            selectable += 1;
            let style = row_style(sel_here, app.browse_pane_right, false);
            let mut meta = rel.kind.clone();
            if let Some(y) = rel.year {
                meta.push_str(&format!(" · {y}"));
            }
            let spans = vec![
                Span::styled(format!("   {:>2}  ", i + 1), Style::default().fg(DIM)),
                Span::styled(
                    rel.title.clone(),
                    title_style(style, sel_here, app.browse_pane_right),
                ),
                Span::styled(
                    format!("  — {meta}"),
                    Style::default().fg(if sel_here && !app.browse_pane_right {
                        SUBTEXT
                    } else {
                        DIM
                    }),
                ),
            ];
            items.push(ListItem::new(Line::from(spans)).style(style));
        }
    }
    if items.is_empty() {
        items.push(ListItem::new(dim_span("No tracks, albums or EPs found.")));
    }
    let visible = rows[1].height as usize;
    let start = scroll_start(items.len(), sel_item.unwrap_or(0), visible.max(1));
    let window: Vec<ListItem> = items.into_iter().skip(start).take(visible.max(1)).collect();
    f.render_widget(List::new(window), rows[1]);
}

fn row_style(sel_here: bool, pane_right: bool, cur: bool) -> Style {
    if sel_here && !pane_right {
        Style::default().bg(SEL_BG).fg(Color::White)
    } else if cur {
        Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT)
    }
}

fn title_style(base: Style, sel_here: bool, pane_right: bool) -> Style {
    // In the unfocused pane the selection is shown as accent text
    // instead of the SEL_BG bar (the bar means "you are here").
    if sel_here && pane_right {
        Style::default().fg(ACCENT2)
    } else {
        base
    }
}

fn draw_artist_preview(f: &mut Frame, app: &crate::app::App, area: Rect) {
    // Top-track preview: the highlighted song's details + artwork.
    if let Some(t) = &app.browse_preview_track {
        let block = card_state(
            fit_title(&t.title, Some("Top track"), area.width),
            app.browse_pane_right,
        );
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 8 || inner.height < 3 {
            return;
        }
        let cover_h = (inner.height / 2).clamp(3, 10);
        let cols = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(cover_h), Constraint::Min(0)])
            .split(inner);
        draw_cover_slot(f, &app.browse_cover, cols[0]);
        let tw = cols[1].width as usize;
        let mut lines = vec![
            Line::from(Span::styled(
                truncate_text(&t.title, tw),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            )),
            Line::from(dim_span(truncate_text(
                &format!("Artist: {}", t.artist_line()),
                tw,
            ))),
        ];
        if let Some(album) = t.album.as_deref().filter(|a| !a.is_empty()) {
            lines.push(Line::from(Span::styled(
                truncate_text(&format!("Album: {album}"), tw),
                Style::default().fg(ACCENT2),
            )));
        }
        lines.push(Line::from(dim_span(truncate_text(
            &format!("Duration: {}", t.duration_str()),
            tw,
        ))));
        lines.push(Line::from(""));
        lines.push(Line::from(dim_span(truncate_text(
            "Enter play · a queue · Tab browse releases",
            tw,
        ))));
        f.render_widget(Paragraph::new(lines), cols[1]);
        return;
    }

    let title = if app.browse_preview_id.is_empty() {
        "Preview".to_string()
    } else {
        app.browse_preview_title.clone()
    };
    let mut sub = app.browse_preview_kind.clone();
    if let Some(y) = app.browse_preview_year {
        if !sub.is_empty() {
            sub.push_str(" · ");
        }
        sub.push_str(&y.to_string());
    }
    let block = card_state(
        fit_title(&title, Some(&sub), area.width),
        app.browse_pane_right,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 3 {
        return;
    }

    if app.browse_preview_loading && app.browse_preview_tracks.is_empty() {
        let mut lines: Vec<Line> = vec![Line::from(dim_span("Loading tracks …"))];
        if inner.height >= 8 {
            lines.insert(0, Line::from(""));
        }
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }
    if app.browse_preview_tracks.is_empty() {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    "Select an album or EP",
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                )),
                Line::from(dim_span("Its artwork and tracklist appear here.")),
                Line::from(dim_span("↑↓ in the left list to preview.")),
            ]),
            inner,
        );
        return;
    }

    // Release preview: artwork on top, tracklist below.
    let cover_h: u16 = if inner.height >= 10 {
        (inner.height / 3).clamp(4, 10)
    } else {
        0
    };
    let (cover_area, list_area) = if cover_h > 0 {
        let cols = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(cover_h), Constraint::Min(0)])
            .split(inner);
        (Some(cols[0]), cols[1])
    } else {
        (None, inner)
    };
    if let Some(rect) = cover_area {
        draw_cover_slot(f, &app.browse_cover, rect);
    }
    let visible = list_area.height as usize;
    let start = scroll_start(
        app.browse_preview_tracks.len(),
        app.browse_preview_sel,
        visible.max(1),
    );
    let list_w = list_area.width as usize;
    let focused = app.browse_pane_right;
    let items: Vec<ListItem> = app
        .browse_preview_tracks
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = i == app.browse_preview_sel;
            let glyph = playing_glyph(app, cur);
            let style = row_style(sel, !focused, cur);
            let spans = vec![
                Span::styled(
                    format!("{glyph} {:>2}  ", i + 1),
                    Style::default().fg(if cur { GOOD } else { DIM }),
                ),
                Span::styled(t.title.clone(), title_style(style, sel, !focused)),
                Span::styled(
                    format!("  — {}", t.artist_line()),
                    Style::default().fg(if sel && focused { SUBTEXT } else { DIM }),
                ),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(ACCENT2),
                    list_w,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(style)
        })
        .collect();
    f.render_widget(List::new(items), list_area);
}
