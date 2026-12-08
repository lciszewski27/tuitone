//! Lyrics rendering and the spectrum visualizer (bars, colours, labels).

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::theme::*;
use crate::player::PlayState;

pub(super) fn spectrum_color(amp: f64) -> Color {
    const LOW: (u8, u8, u8) = (166, 227, 161); // GOOD green
    const MID: (u8, u8, u8) = (137, 180, 250); // ACCENT blue
    const HIGH: (u8, u8, u8) = (243, 139, 168); // PINK
    let a = amp.clamp(0.0, 1.0);
    let (from, to, t) = if a < 0.5 {
        (LOW, MID, a / 0.5)
    } else {
        (MID, HIGH, (a - 0.5) / 0.5)
    };
    let mix = |f: u8, t: u8, k: f64| (f as f64 + (t as f64 - f as f64) * k).round() as u8;
    Color::Rgb(
        mix(from.0, to.0, t),
        mix(from.1, to.1, t),
        mix(from.2, to.2, t),
    )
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

/// Card label for the visualizer, matching exactly what [`big_spectrum`]
/// draws: live FFT only when decoded bands exist, an explicit "waiting"
/// while the decoder catches up, and a quiet idle state otherwise.
pub(super) fn spectrum_title(app: &crate::app::App) -> &'static str {
    if !app.cfg.spectrum.enabled {
        "Spectrum · off"
    } else if app.spectrum_is_live() {
        "Spectrum · live FFT"
    } else if app.current.is_none() {
        "Spectrum · idle"
    } else if app.player.state == PlayState::Playing {
        "Spectrum · decoding…"
    } else {
        "Spectrum · paused"
    }
}

/// Multi-row vertical spectrum: real FFT bands when available, a bass-heavy
/// animated fallback while the decoder is still warming up (or for streams it
/// cannot decode), and silence when nothing is playing. Uses 1-column gaps on
/// wider panes so bars read like a crisp equalizer.
pub(super) fn big_spectrum(
    app: &crate::app::App,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let w = width.clamp(4, 160);
    let h = height.clamp(1, 40);
    let bands_opt = app.live_spectrum();
    let animating = app.player.state == PlayState::Playing && bands_opt.is_none();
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
            } else if animating {
                // Not decoded yet: a low, clearly decorative waveform rather
                // than bars that pretend to be the song.
                fallback_amplitude(pos, i, w, seed) * 0.35
            } else {
                // Paused / stopped / idle: flat silence, not a fake spectrum.
                0.0
            }
        })
        .collect();

    spectrum_rows(&vals, h)
}

/// Turn per-column amplitudes (0..1) into `h` rows of bars, bottom-up.
/// The top partial cell uses a half-block glyph so a 1–2 row strip still
/// reads as a spectrum instead of a binary on/off pattern.
fn spectrum_rows(vals: &[f64], h: usize) -> Vec<Line<'static>> {
    // Static glyphs, not String per cell: this runs every frame at up to
    // ~160×40 cells, and a heap allocation per cell was the single biggest
    // per-frame cost in the visualizer.
    const GLYPHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let h = h.max(1);
    let mut rows = Vec::with_capacity(h);
    for r in (0..h).rev() {
        let lower = r as f64 / h as f64;
        let upper = (r + 1) as f64 / h as f64;
        let cell = 1.0 / h as f64;
        let mut spans = Vec::with_capacity(vals.len());
        for v in vals {
            let (ch, color): (&'static str, Color) = if *v >= upper {
                ("█", spectrum_color(upper))
            } else if *v <= lower {
                (" ", DIM)
            } else {
                let frac = ((*v - lower) / cell).clamp(0.0, 1.0);
                let level = (frac * 8.0).round().clamp(1.0, 7.0) as usize;
                (GLYPHS[level - 1], spectrum_color(*v))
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
pub(super) fn square_placeholder(width: usize, height: usize, label: &str) -> Vec<Line<'static>> {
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

pub(super) fn draw_synced_lyrics(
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

pub(super) fn draw_lyrics_off(f: &mut Frame, area: ratatui::layout::Rect) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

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
    fn paused_spectrum_draws_no_fake_bars() {
        // With no analyzer attached the visualizer must be flat, not a fake
        // spectrum, whenever the player is not actively decoding.
        // `spectrum_rows` is the only drawing primitive; an all-zero input
        // must render empty cells.
        let rows = spectrum_rows(&[0.0; 8], 3);
        for row in &rows {
            let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
            assert!(text.trim().is_empty(), "flat row expected, got {text:?}");
        }
    }

    #[test]
    fn spectrum_color_scales_from_green_to_pink() {
        // Endpoints are the theme colors; midpoints interpolate.
        assert_eq!(spectrum_color(1.0), PINK);
        assert_eq!(spectrum_color(0.0), GOOD);
        assert_eq!(spectrum_color(0.5), ACCENT);
        // Monotonic toward pink: red rises with amplitude.
        let red = |a: f64| match spectrum_color(a) {
            Color::Rgb(r, _, _) => r,
            _ => unreachable!(),
        };
        assert!(red(0.9) > red(0.7) && red(0.7) > red(0.3));
    }
}
