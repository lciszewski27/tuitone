//! Library screen: liked tracks and listening history.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem},
    Frame,
};

use super::search::scroll_start;
use super::theme::*;

pub(super) fn draw_library(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    // Same rule as Settings: side-by-side when there is room, stacked
    // otherwise, so track titles keep a usable width.
    let wide = area.width >= 96;
    let cols = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints(if wide {
            [Constraint::Percentage(52), Constraint::Percentage(48)]
        } else {
            [Constraint::Min(6), Constraint::Min(6)]
        })
        .split(area);

    let fav_focus = app.library_pane == crate::app::LibraryPane::Favorites;
    let hist_focus = !fav_focus;

    let fav_block = card_hint(
        format!("Favorites · {}", app.liked.len()),
        Some("Enter play · a queue · l like"),
        fav_focus,
        cols[0].width,
    );
    let fav_inner = fav_block.inner(cols[0]);
    let fav_visible = fav_inner.height as usize;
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
            let slot = if cur {
                playing_glyph(app, true)
            } else {
                "♥  "
            };
            let spans = vec![
                selection_bar(sel),
                Span::styled(
                    slot,
                    Style::default().fg(if cur { GOOD.into() } else { PINK.into() }),
                ),
                Span::styled(
                    format!(" {:>2}  ", i + 1),
                    Style::default().fg(if sel { SUBTEXT.into() } else { DIM.into() }),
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
                    fav_inner.width as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(row_style(sel, cur))
        })
        .collect();
    f.render_widget(fav_block, cols[0]);
    if items.is_empty() {
        empty_state(
            f,
            fav_inner,
            "♥",
            "No favorites yet",
            "Press l while a track plays to keep it.",
        );
    } else {
        f.render_widget(List::new(items), fav_inner);
    }

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let hist_hint = if app.history_syncing {
        "syncing YT Music …"
    } else if logged_in {
        "YT Music synced · r refresh"
    } else {
        "local · r sync"
    };
    let hist_block = card_hint(
        format!("Recently played · {}", app.history.len()),
        Some(hist_hint),
        hist_focus,
        cols[1].width,
    );
    let hist_inner = hist_block.inner(cols[1]);
    let hist_visible = hist_inner.height as usize;
    let hist_start = scroll_start(app.history.len(), app.history_sel, hist_visible);
    let history: Vec<ListItem> = app
        .history
        .iter()
        .enumerate()
        .skip(hist_start)
        .take(hist_visible.max(1))
        .map(|(i, t)| {
            let cur = app.current.as_ref().map(|c| c.id == t.id).unwrap_or(false);
            let sel = hist_focus && i == app.history_sel;
            let slot = if cur {
                playing_glyph(app, true)
            } else {
                "♪  "
            };
            let spans = vec![
                selection_bar(sel),
                Span::styled(
                    slot,
                    Style::default().fg(if cur { GOOD.into() } else { DIM.into() }),
                ),
                Span::styled(
                    format!(" {:>2}  ", i + 1),
                    Style::default().fg(if sel { SUBTEXT.into() } else { DIM.into() }),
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
                    hist_inner.width as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(row_style(sel, cur))
        })
        .collect();
    f.render_widget(hist_block, cols[1]);
    if history.is_empty() {
        let hint = if logged_in {
            "Play something — history is recorded here."
        } else {
            "Play something, or run tuitone login to sync."
        };
        empty_state(f, hist_inner, "♪", "Nothing played yet", hint);
    } else {
        f.render_widget(List::new(history), hist_inner);
    }
}
