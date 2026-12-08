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

/// 3-cell playback marker for list rows: blank for non-current tracks, an
/// animated equalizer while playing, a frozen level while paused. This is
/// the "now playing" affordance every modern player uses (Spotify-style),
/// replacing the static ▶ that gave no sense of motion/state.
pub(super) fn playing_glyph(app: &crate::app::App, is_current: bool) -> &'static str {
    if !is_current {
        return "   ";
    }
    match app.player.state {
        crate::player::PlayState::Playing => {
            const FRAMES: [&str; 4] = ["▁▄▆", "▄▆▁", "▆▁▄", "▃▆▂"];
            FRAMES[((app.playback_position() * 3.0) as usize) % FRAMES.len()]
        }
        crate::player::PlayState::Paused => "▂ ▂",
        crate::player::PlayState::Stopped => "───",
    }
}

/// Append `dur_text` right-aligned at `total` cells: the left spans are
/// truncated (never the duration) and the gap is padded with spaces, so
/// track times form a clean right-hand column instead of trailing after
/// the artist at whatever column the title happened to end. On very
/// narrow panes the duration yields entirely rather than clipping.
pub(super) fn right_aligned_duration(
    spans: Vec<Span<'static>>,
    dur_text: &str,
    dur_style: Style,
    total: usize,
) -> Vec<Span<'static>> {
    let dw = textwrap::core::display_width(dur_text);
    if total <= dw + 1 {
        return truncate_spans(spans, total);
    }
    let mut spans = truncate_spans(spans, total - dw - 1);
    let used: usize = spans
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    let pad = total - used - dw;
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(Span::styled(dur_text.to_string(), dur_style));
    spans
}

/// `[m:ss]` for a track row, or `None` when the duration is unknown —
/// callers then skip the right-hand column entirely instead of showing a
/// `[--:--]` placeholder on every row (anonymous home-feed tracks rarely
/// carry durations). For the currently playing track the player's own
/// duration wins, since module/OpenUri tracks may not carry one.
pub(super) fn row_duration(
    app: &crate::app::App,
    t: &crate::core::Track,
    is_current: bool,
) -> Option<String> {
    let secs = if is_current {
        app.player
            .duration_secs
            .or_else(|| t.duration_secs.map(|s| s as f64))
    } else {
        t.duration_secs.map(|s| s as f64)
    }?;
    let s = secs.max(0.0) as u64;
    Some(format!("[{}:{:02}]", s / 60, s % 60))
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
    // Width of a single char without allocating a String per character
    // (this runs on every list row of every frame).
    let mut buf = [0u8; 4];
    for ch in s.chars() {
        let cw = textwrap::core::display_width(ch.encode_utf8(&mut buf));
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
            let mut buf = [0u8; 4];
            for ch in text.chars() {
                let cw = textwrap::core::display_width(ch.encode_utf8(&mut buf));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_right_aligns_and_truncates_the_left_side() {
        let render = |spans: Vec<Span<'static>>, total: usize| -> String {
            right_aligned_duration(spans, "[3:45]", Style::default(), total)
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        // Short title: padded so the duration ends flush at `total`.
        let t = render(vec![Span::raw("AB")], 10);
        assert_eq!(t, "AB  [3:45]");
        assert_eq!(textwrap::core::display_width(&t), 10);
        // Long title: the left side yields, the duration never clips.
        let t = render(vec![Span::raw("LongTitle  Artist")], 10);
        assert_eq!(t, "Lon [3:45]");
        // Very narrow: duration yields entirely.
        let t = render(vec![Span::raw("LongTitle")], 5);
        assert!(!t.contains("[3:45]"), "{t}");
        assert!(textwrap::core::display_width(&t) <= 5);
    }
}
