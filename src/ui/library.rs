//! Library screen: liked tracks and listening history.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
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
            let slot = if cur {
                playing_glyph(app, true)
            } else {
                "♥  "
            };
            let spans = vec![
                Span::styled(slot, Style::default().fg(if cur { GOOD } else { PINK })),
                Span::styled(
                    format!("{:>2}  ", i + 1),
                    Style::default().fg(if sel { SUBTEXT } else { DIM }),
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
                    cols[0].width.saturating_sub(2) as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(style)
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
            fit_title(
                &format!(
                    "{} Favorites ({})",
                    if fav_focus { "▸" } else { " " },
                    app.liked.len()
                ),
                Some("Enter play · a queue · l like · Tab switch"),
                cols[0].width,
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
            let slot = if cur {
                playing_glyph(app, true)
            } else {
                "♪  "
            };
            let spans = vec![
                Span::styled(slot, Style::default().fg(GOOD)),
                Span::styled(
                    format!("{:>2}  ", i + 1),
                    Style::default().fg(if sel { SUBTEXT } else { DIM }),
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
                    cols[1].width.saturating_sub(2) as usize,
                )),
                None => Line::from(spans),
            };
            ListItem::new(line).style(style)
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
    let prefix = if hist_focus { "▸" } else { " " };
    let hist_title = if app.history_syncing {
        fit_title(
            &format!("{prefix} Recently played"),
            Some("syncing YT Music …"),
            cols[1].width,
        )
    } else if logged_in {
        fit_title(
            &format!("{prefix} Recently played ({})", app.history.len()),
            Some("YT Music synced · r refresh"),
            cols[1].width,
        )
    } else {
        fit_title(
            &format!("{prefix} Recently played ({})", app.history.len()),
            Some("local"),
            cols[1].width,
        )
    };
    f.render_widget(
        List::new(history).block(card_state(hist_title, hist_focus)),
        cols[1],
    );
}
