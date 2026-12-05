//! Shared appearance: palette, card blocks, title fitting, text truncation.

use ratatui::{
    style::{Color, Modifier, Style},
    text::Span,
    widgets::{Block, BorderType, Borders},
};

// ---------- theme (Catppuccin Mocha inspired) ----------
pub(super) const BG: Color = Color::Rgb(30, 30, 46);
pub(super) const MANTLE: Color = Color::Rgb(24, 24, 37);
pub(super) const SURFACE: Color = Color::Rgb(49, 50, 68);
pub(super) const TEXT: Color = Color::Rgb(205, 214, 244);
pub(super) const SUBTEXT: Color = Color::Rgb(166, 173, 200);
pub(super) const DIM: Color = Color::Rgb(127, 132, 156);
pub(super) const ACCENT: Color = Color::Rgb(137, 180, 250);
pub(super) const ACCENT2: Color = Color::Rgb(203, 166, 247);
pub(super) const GOOD: Color = Color::Rgb(166, 227, 161);
pub(super) const WARN: Color = Color::Rgb(250, 179, 135);
pub(super) const PINK: Color = Color::Rgb(243, 139, 168);
pub(super) const SEL_BG: Color = Color::Rgb(69, 71, 90);

pub(super) fn card(title: impl Into<String>) -> Block<'static> {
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
pub(super) fn card_state(title: impl Into<String>, focused: bool) -> Block<'static> {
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

pub(super) fn dim_span(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::default().fg(DIM))
}

/// Build a card title that always fits `width` cells. `head` is the label
/// (never dropped); `hint` is the optional key help after a separator and is
/// dropped entirely rather than clipped mid-word (`n/p next/p╮`).
pub(super) fn fit_title(head: &str, hint: Option<&str>, width: u16) -> String {
    let budget = width.saturating_sub(3) as usize; // borders + padding
    if budget == 0 {
        return String::new();
    }
    let Some(hint) = hint.filter(|h| !h.is_empty()) else {
        return truncate_text(head, budget);
    };
    let full = format!("{head} · {hint}");
    if textwrap::core::display_width(&full) <= budget {
        return full;
    }
    // Too wide with the hint: keep the label alone if it fits, losing the
    // hint is far better than showing a chopped instruction.
    if textwrap::core::display_width(head) <= budget {
        return head.to_string();
    }
    truncate_text(head, budget)
}

pub(super) fn truncate_text(s: &str, max: usize) -> String {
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
pub(super) fn truncate_spans(spans: Vec<Span<'static>>, max: usize) -> Vec<Span<'static>> {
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
