//! Shared appearance: palette, cards, pills, progress bars, text fitting.
//!
//! Everything visual lives here. Screens compose these primitives instead
//! of hard-coding colours or border styles, so the whole app re-themes from
//! one file. The look is "quiet chrome, loud content": dark neutral panels,
//! one blue accent, one violet secondary, and green/amber/red reserved for
//! state.

use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
    Frame,
};

// ---------- palette (Tokyo Night inspired) ----------
pub(super) const BG: Color = Color::Rgb(26, 27, 38);
pub(super) const MANTLE: Color = Color::Rgb(22, 22, 30);
/// Slightly raised card surface (one step above [`BG`]).
pub(super) const PANEL: Color = Color::Rgb(31, 34, 50);
/// Chips, key badges, meters.
pub(super) const SURFACE: Color = Color::Rgb(41, 46, 66);
/// Unfocused card border: visible, but never competing with content.
pub(super) const BORDER: Color = Color::Rgb(52, 59, 88);
pub(super) const TEXT: Color = Color::Rgb(192, 202, 245);
pub(super) const SUBTEXT: Color = Color::Rgb(169, 177, 214);
pub(super) const DIM: Color = Color::Rgb(122, 130, 163);
pub(super) const ACCENT: Color = Color::Rgb(122, 162, 247);
pub(super) const ACCENT2: Color = Color::Rgb(187, 154, 247);
pub(super) const GOOD: Color = Color::Rgb(158, 206, 106);
pub(super) const WARN: Color = Color::Rgb(224, 175, 104);
pub(super) const PINK: Color = Color::Rgb(247, 118, 142);
pub(super) const SEL_BG: Color = Color::Rgb(41, 52, 87);

// ---------- cards ----------

fn base_card(focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused { ACCENT } else { BORDER }))
        .padding(Padding::horizontal(1))
        .style(Style::default().bg(PANEL))
}

fn title_style(focused: bool) -> Style {
    Style::default()
        .fg(if focused { TEXT } else { SUBTEXT })
        .add_modifier(Modifier::BOLD)
}

/// A card with a left-aligned title on the top border.
pub(super) fn card(title: impl Into<String>) -> Block<'static> {
    card_hint(title, None, false, u16::MAX)
}

/// Card with a title on the left and a key hint on the right of the top
/// border. The hint is dropped whole when it does not fit (never clipped
/// mid-word), and the title itself is truncated only as a last resort.
pub(super) fn card_hint(
    title: impl Into<String>,
    hint: Option<&str>,
    focused: bool,
    width: u16,
) -> Block<'static> {
    let mut block = base_card(focused);
    let title = title.into();
    let inner_w = width.saturating_sub(2) as usize; // border corners
    let hint = hint.filter(|h| !h.trim().is_empty());
    // Reserve 2 cells of breathing room around the title and 2 for the hint.
    let title_budget = inner_w.saturating_sub(2);
    let title_text = truncate_text(title.trim(), title_budget);
    block = block.title_top(Line::from(Span::styled(
        format!(" {title_text} "),
        title_style(focused),
    )));
    if let Some(hint) = hint {
        let used = textwrap::core::display_width(&title_text) + 2;
        let hint_w = textwrap::core::display_width(hint) + 2;
        // One extra gap cell so title and hint never touch.
        if used + hint_w < inner_w {
            block = block.title_top(Line::from(Span::styled(
                format!(" {hint} "),
                Style::default().fg(DIM),
            )));
        }
    }
    block
}

// ---------- small components ----------

pub(super) fn dim_span(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::default().fg(DIM))
}

/// Filled label: black text on a colour, used for state chips (PLAYING,
/// ON/OFF, kind tags). Always paired with a word, never colour alone.
pub(super) fn pill(text: impl Into<String>, bg: Color) -> Span<'static> {
    Span::styled(
        format!(" {} ", text.into()),
        Style::default()
            .fg(Color::Black)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    )
}

pub(super) fn on_off_pill(on: bool) -> Span<'static> {
    if on {
        pill("ON", GOOD)
    } else {
        Span::styled(
            " OFF ",
            Style::default()
                .fg(SUBTEXT)
                .bg(SURFACE)
                .add_modifier(Modifier::BOLD),
        )
    }
}

/// Keyboard key badge (` / ` on a raised surface).
pub(super) fn key_chip(key: &str) -> Span<'static> {
    Span::styled(
        format!(" {key} "),
        Style::default()
            .fg(TEXT)
            .bg(SURFACE)
            .add_modifier(Modifier::BOLD),
    )
}

/// Uppercase section label with a trailing rule, e.g. `PLAYBACK ─────────`.
pub(super) fn section_rule(label: &str, width: usize) -> Line<'static> {
    let label = format!(" {label} ");
    let used = textwrap::core::display_width(&label);
    let rule = "─".repeat(width.saturating_sub(used + 1));
    Line::from(vec![
        Span::styled(
            label,
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        ),
        Span::styled(rule, Style::default().fg(BORDER)),
    ])
}

/// Left edge marker for the focused/selected list row.
pub(super) fn selection_bar(selected: bool) -> Span<'static> {
    Span::styled(
        if selected { "▌" } else { " " },
        Style::default().fg(ACCENT),
    )
}

/// Filled/track progress bar of `width` cells (knob included).
pub(super) fn progress_bar(ratio: f64, width: usize) -> Vec<Span<'static>> {
    let width = width.max(3);
    let filled = ((ratio.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    let knob_at = filled.min(width - 1);
    vec![
        Span::styled("━".repeat(knob_at), Style::default().fg(ACCENT)),
        Span::styled("●", Style::default().fg(ACCENT)),
        Span::styled("─".repeat(width - knob_at - 1), Style::default().fg(BORDER)),
    ]
}

/// Left spans padded so the right spans end flush at `width`. The left side
/// yields (truncated) before the right side is ever clipped.
pub(super) fn with_right(
    mut left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: usize,
) -> Vec<Span<'static>> {
    let lw: usize = left
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    let rw: usize = right
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    if lw + rw + 1 > width {
        left = truncate_spans(left, width.saturating_sub(rw + 1));
    }
    let lw: usize = left
        .iter()
        .map(|s| textwrap::core::display_width(&s.content))
        .sum();
    left.push(Span::raw(" ".repeat(width.saturating_sub(lw + rw))));
    left.extend(right);
    left
}

/// Centered empty state: a glyph, a bold title and a dim next action.
/// Empty panes used to be a lone dim sentence stuck to the top-left.
pub(super) fn empty_state(f: &mut Frame, area: Rect, glyph: &str, title: &str, hint: &str) {
    if area.width < 8 || area.height < 2 {
        return;
    }
    let w = area.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    if area.height >= 5 {
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled(
        glyph.to_string(),
        Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        truncate_text(title, w),
        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
    )));
    if !hint.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_text(hint, w),
            Style::default().fg(DIM),
        )));
    }
    let used = lines.len() as u16;
    let pad = area.height.saturating_sub(used) / 2;
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .block(Block::default().padding(Padding::vertical(pad))),
        area,
    );
}

// ---------- list rows ----------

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
        crate::player::PlayState::Paused => "▐▐ ",
        crate::player::PlayState::Stopped => "▪  ",
    }
}

/// Style for a list row: the selected row gets the soft blue band, the
/// playing track is green, everything else default text.
pub(super) fn row_style(selected: bool, current: bool) -> Style {
    if selected {
        Style::default().bg(SEL_BG).fg(TEXT)
    } else if current {
        Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT)
    }
}

/// Secondary style on a row: brighter while selected so the artist line
/// stays readable on [`SEL_BG`].
pub(super) fn row_secondary_style(selected: bool) -> Style {
    Style::default().fg(if selected { SUBTEXT } else { DIM })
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

/// `m:ss` for a track row, or `None` when the duration is unknown —
/// callers then skip the right-hand column entirely instead of showing a
/// `--:--` placeholder on every row (anonymous home-feed tracks rarely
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
    if s >= 3600 {
        Some(format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60))
    } else {
        Some(format!("{}:{:02}", s / 60, s % 60))
    }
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
            right_aligned_duration(spans, "3:45", Style::default(), total)
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        // Short title: padded so the duration ends flush at `total`.
        let t = render(vec![Span::raw("AB")], 10);
        assert_eq!(t, "AB    3:45");
        assert_eq!(textwrap::core::display_width(&t), 10);
        // Long title: the left side yields, the duration never clips.
        let t = render(vec![Span::raw("LongTitle  Artist")], 10);
        assert_eq!(t, "LongT 3:45");
        // Very narrow: duration yields entirely.
        let t = render(vec![Span::raw("LongTitle")], 5);
        assert!(!t.contains("3:45"), "{t}");
        assert!(textwrap::core::display_width(&t) <= 5);
    }

    #[test]
    fn progress_bar_fills_and_keeps_the_knob_inside() {
        let text = |ratio: f64, w: usize| -> String {
            progress_bar(ratio, w)
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        assert_eq!(textwrap::core::display_width(&text(0.0, 8)), 8);
        assert_eq!(textwrap::core::display_width(&text(1.0, 8)), 8);
        assert_eq!(text(1.0, 8).chars().filter(|c| *c == '●').count(), 1);
        assert_eq!(text(0.0, 8), "●───────");
    }

    #[test]
    fn section_rule_fits_the_width() {
        let line = section_rule("Playback", 20);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with(" Playback "), "{text}");
        assert_eq!(textwrap::core::display_width(&text), 19);
    }
}
