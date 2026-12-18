//! Browse screen: an opened album/artist/playlist from Search.
//!
//! Albums and playlists open with a square artwork header (title, artist,
//! track count and runtime beside it) over the tracklist. Artists get a
//! fuller page (like Spotify's artist view): logo + Top 5 + Albums/EPs on
//! the left, and a live preview on the right — highlighting an album/EP
//! shows its artwork and tracklist there, Tab moves keyboard focus
//! into the preview, Enter plays.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph},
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
    let block = card_hint(
        kind.to_string(),
        Some("Enter play · A all · Esc back"),
        true,
        area.width,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 2 {
        return;
    }

    // Album/playlist header: artwork beside the identity. Only when there
    // is room for both the cover and a few track rows.
    let header_h = if inner.height >= 9 && inner.width >= 40 {
        (inner.height / 3).clamp(4, 10)
    } else {
        0
    };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(header_h), Constraint::Min(1)])
        .split(inner);
    if header_h > 0 {
        draw_browse_header(f, app, rows[0]);
        f.render_widget(
            Paragraph::new(section_rule("Tracks", rows[1].width as usize)),
            Rect {
                height: 1,
                ..rows[1]
            },
        );
    }
    let list_area = if header_h > 0 {
        Rect {
            y: rows[1].y + 1,
            height: rows[1].height.saturating_sub(1),
            ..rows[1]
        }
    } else {
        rows[1]
    };
    let visible = list_area.height as usize;
    let start = scroll_start(app.browse_tracks.len(), app.browse_sel, visible);
    let items: Vec<ListItem> = app
        .browse_tracks
        .iter()
        .enumerate()
        .skip(start)
        .take(visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = i == app.browse_sel;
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
                    list_area.width as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(row_style(sel, cur))
        })
        .collect();
    if items.is_empty() {
        empty_state(
            f,
            list_area,
            "♪",
            "No tracks",
            "Esc returns to the search results.",
        );
    } else {
        f.render_widget(List::new(items), list_area);
    }
}

/// Album/playlist header: square artwork on the left, identity centered
/// beside it. Uses the slot filled by `poll_browse` when the page opens.
fn draw_browse_header(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let h = area.height;
    let cover_w = (h * 2).min(area.width.saturating_sub(20)).max(6);
    let show_cover = area.width >= 40 && cover_w >= 8;
    let text_area = if show_cover {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(cover_w + 2), Constraint::Min(16)])
            .split(area);
        let slot = Rect {
            width: cover_w,
            height: h,
            ..cols[0]
        };
        draw_square_cover(f, &app.browse_cover, slot);
        cols[1]
    } else {
        area
    };

    let tw = text_area.width as usize;
    let total: u64 = app
        .browse_tracks
        .iter()
        .filter_map(|t| t.duration_secs)
        .map(|s| s as u64)
        .sum();
    let mut lines = vec![Line::from(Span::styled(
        truncate_text(&app.browse_title, tw),
        Style::default()
            .fg(TEXT.into())
            .add_modifier(Modifier::BOLD),
    ))];
    if !app.browse_subtitle.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_text(&app.browse_subtitle, tw),
            Style::default().fg(SUBTEXT.into()),
        )));
    }
    lines.push(Line::from(dim_span(truncate_text(
        &format!(
            "{} tracks  ·  {}",
            app.browse_tracks.len(),
            fmt_total(total)
        ),
        tw,
    ))));
    let used = lines.len() as u16;
    f.render_widget(
        Paragraph::new(lines),
        Rect {
            y: text_area.y + text_area.height.saturating_sub(used) / 2,
            height: used.min(text_area.height),
            ..text_area
        },
    );
}

/// Square artwork tile for the album header: image when loaded, a framed
/// placeholder while loading, and a quiet "No art" state on failure.
fn draw_square_cover(f: &mut Frame, slot: &Arc<Mutex<BrowseImageSlot>>, rect: Rect) {
    let (has, pending) = slot
        .lock()
        .map(|s| (s.proto.is_some(), s.pending))
        .unwrap_or((false, false));
    if has {
        f.render_widget(
            Block::default().style(Style::default().bg(PANEL.into())),
            rect,
        );
        if let Ok(mut s) = slot.lock() {
            crate::cover::render_cover(f, rect, s.proto.as_mut());
        }
        return;
    }
    let tile = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER.into()))
        .style(Style::default().bg(PANEL.into()));
    let inner = tile.inner(rect);
    f.render_widget(tile, rect);
    if pending {
        empty_state(f, inner, "…", "Loading", "");
    } else {
        empty_state(f, inner, "♪", "No art", "");
    }
}

/// Render one browse image slot (logo or release cover), or a ♪ tile.
fn draw_cover_slot(f: &mut Frame, slot: &Arc<Mutex<BrowseImageSlot>>, rect: Rect) {
    let has = slot.lock().map(|s| s.proto.is_some()).unwrap_or(false);
    if has {
        f.render_widget(
            Block::default().style(Style::default().bg(PANEL.into())),
            rect,
        );
        if let Ok(mut s) = slot.lock() {
            crate::cover::render_cover(f, rect, s.proto.as_mut());
        }
    } else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "♪",
                Style::default()
                    .fg(ACCENT2.into())
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(ratatui::layout::Alignment::Center),
            rect,
        );
    }
}

fn draw_artist_left(f: &mut Frame, app: &crate::app::App, area: Rect) {
    let title = format!("Artist · {}", app.browse_title);
    let hint = format!(
        "{} top · {} albums · {} EPs",
        app.browse_tracks.len(),
        app.browse_albums.len(),
        app.browse_eps.len()
    );
    let block = card_hint(title, Some(&hint), !app.browse_pane_right, area.width);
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
        .constraints([Constraint::Length(logo_w + 2), Constraint::Min(0)])
        .split(rows[0]);
    draw_cover_slot(f, &app.browse_logo, logo_cols[0]);
    let mut logo_lines = vec![Line::from(Span::styled(
        truncate_text(&app.browse_title, logo_cols[1].width as usize),
        Style::default()
            .fg(TEXT.into())
            .add_modifier(Modifier::BOLD),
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
    let list_w = rows[1].width as usize;
    let header = |label: &str, count: usize, items: &mut Vec<ListItem>| {
        items.push(ListItem::new(section_rule(
            &format!("{label} · {count}"),
            list_w,
        )));
    };
    if !app.browse_tracks.is_empty() {
        header("Top tracks", app.browse_tracks.len(), &mut items);
        for (i, t) in app.browse_tracks.iter().enumerate() {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel_here = selectable == app.browse_sel;
            if sel_here {
                sel_item = Some(items.len());
            }
            selectable += 1;
            let focused = !app.browse_pane_right;
            let spans = vec![
                selection_bar(sel_here && focused),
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
                Span::styled(
                    t.artist_line(),
                    Style::default().fg(if sel_here && focused {
                        SUBTEXT.into()
                    } else {
                        DIM.into()
                    }),
                ),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(SUBTEXT.into()),
                    list_w,
                )),
                None => Line::from(spans),
            };
            items.push(ListItem::new(line).style(browse_row_style(
                sel_here,
                app.browse_pane_right,
                cur,
            )));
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
            let focused = !app.browse_pane_right;
            let mut meta = rel.kind.clone();
            if let Some(y) = rel.year {
                meta.push_str(&format!(" · {y}"));
            }
            let spans = vec![
                selection_bar(sel_here && focused),
                Span::styled(format!("{:>2}  ", i + 1), Style::default().fg(DIM.into())),
                Span::styled(
                    rel.title.clone(),
                    Style::default()
                        .fg(TEXT.into())
                        .add_modifier(Modifier::BOLD),
                ),
                dim_span(" · "),
                Span::styled(
                    meta,
                    Style::default().fg(if sel_here && focused {
                        SUBTEXT.into()
                    } else {
                        DIM.into()
                    }),
                ),
            ];
            items.push(ListItem::new(Line::from(spans)).style(browse_row_style(
                sel_here,
                app.browse_pane_right,
                false,
            )));
        }
    }
    if items.is_empty() {
        empty_state(
            f,
            rows[1],
            "♪",
            "No tracks, albums or EPs",
            "Try another artist.",
        );
        return;
    }
    let visible = rows[1].height as usize;
    let start = scroll_start(items.len(), sel_item.unwrap_or(0), visible.max(1));
    let window: Vec<ListItem> = items.into_iter().skip(start).take(visible.max(1)).collect();
    f.render_widget(List::new(window), rows[1]);
}

fn browse_row_style(sel_here: bool, pane_right: bool, cur: bool) -> Style {
    if sel_here && !pane_right {
        Style::default().bg(SEL_BG.into()).fg(TEXT.into())
    } else if cur {
        Style::default()
            .fg(GOOD.into())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT.into())
    }
}

fn draw_artist_preview(f: &mut Frame, app: &crate::app::App, area: Rect) {
    // Top-track preview: the highlighted song's details + artwork.
    if let Some(t) = &app.browse_preview_track {
        let block = card_hint(
            t.title.clone(),
            Some("Top track"),
            app.browse_pane_right,
            area.width,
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
                Style::default()
                    .fg(TEXT.into())
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                truncate_text(&t.artist_line(), tw),
                Style::default().fg(SUBTEXT.into()),
            )),
        ];
        if let Some(album) = t.album.as_deref().filter(|a| !a.is_empty()) {
            lines.push(Line::from(Span::styled(
                truncate_text(album, tw),
                Style::default().fg(ACCENT2.into()),
            )));
        }
        lines.push(Line::from(dim_span(truncate_text(
            &format!("Duration  {}", t.duration_str()),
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
    let block = card_hint(title, Some(&sub), app.browse_pane_right, area.width);
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 3 {
        return;
    }

    if app.browse_preview_loading && app.browse_preview_tracks.is_empty() {
        empty_state(
            f,
            inner,
            "…",
            "Loading tracks",
            "The provider is answering.",
        );
        return;
    }
    if app.browse_preview_tracks.is_empty() {
        empty_state(
            f,
            inner,
            "♪",
            "Select an album or EP",
            "Its artwork and tracklist appear here.",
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
            let spans = vec![
                selection_bar(sel && focused),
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
                Span::styled(
                    t.artist_line(),
                    Style::default().fg(if sel && focused {
                        SUBTEXT.into()
                    } else {
                        DIM.into()
                    }),
                ),
            ];
            let line = match row_duration(app, t, cur) {
                Some(d) => Line::from(right_aligned_duration(
                    spans,
                    &d,
                    Style::default().fg(SUBTEXT.into()),
                    list_w,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(browse_row_style(sel, !focused, cur))
        })
        .collect();
    f.render_widget(List::new(items), list_area);
}

fn fmt_total(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    }
}
