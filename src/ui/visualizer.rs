//! Lyrics rendering and the spectrum visualizer (bars, colours, labels).

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget, Wrap},
    Frame,
};

use super::theme::*;
use crate::player::PlayState;

pub(super) fn spectrum_color(amp: f64) -> Color {
    // Palette endpoints come from the theme, so a re-theme never leaves the
    // analyzer on stale colours.
    fn rgb(c: Color) -> (u8, u8, u8) {
        match c {
            Color::Rgb(r, g, b) => (r, g, b),
            _ => (255, 255, 255),
        }
    }
    let low = rgb(GOOD.into());
    let mid = rgb(ACCENT.into());
    let high = rgb(PINK.into());
    let a = amp.clamp(0.0, 1.0);
    let (from, to, t) = if a < 0.5 {
        (low, mid, a / 0.5)
    } else {
        (mid, high, (a - 0.5) / 0.5)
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
                (" ", DIM.into())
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

/// Centered placeholder label (used where cover art would go but the
/// terminal has no graphics protocol or no image yet). Just the label,
/// vertically and horizontally centered — no ASCII box: a bordered
/// square clipped by short panes reads as a stray line stuck to the
/// top of the card.
pub(super) fn square_placeholder(width: usize, height: usize, label: &str) -> Vec<Line<'static>> {
    let text: String = format!("♪ {label}").chars().take(width).collect();
    let pad_x = width.saturating_sub(text.chars().count()) / 2;
    let pad_y = height / 2;
    let mut rows = Vec::new();
    for _ in 0..pad_y {
        rows.push(Line::from(""));
    }
    rows.push(Line::from(vec![Span::styled(
        format!("{}{text}", " ".repeat(pad_x)),
        Style::default()
            .fg(ACCENT2.into())
            .add_modifier(Modifier::BOLD),
    )]));
    rows
}

/// Link styling for clickable credit labels (accent + underline).
fn link_style() -> Style {
    Style::default()
        .fg(ACCENT.into())
        .add_modifier(Modifier::ITALIC | Modifier::UNDERLINED)
}

fn dim_credit_style() -> Style {
    Style::default()
        .fg(DIM.into())
        .add_modifier(Modifier::ITALIC)
}

/// Styled credit label: the contextual prefix stays quiet, the clickable
/// name (service or submitter) is accent + underlined.
fn credit_spans(text: &str, linked: bool) -> Vec<Span<'static>> {
    if !linked {
        return vec![Span::styled(text.to_string(), dim_credit_style())];
    }
    for prefix in ["submitted by ", "Lyrics from "] {
        if let Some(name) = text.strip_prefix(prefix) {
            return vec![
                Span::styled(prefix.to_string(), dim_credit_style()),
                Span::styled(name.to_string(), link_style()),
            ];
        }
    }
    vec![Span::styled(text.to_string(), link_style())]
}

/// Compact "via <author>" footer + link for non-Unison sources. The URL
/// is the click target, not text: long source URLs used to be printed
/// and truncated in the pane.
fn via_line(l: &crate::core::Lyrics) -> (String, Option<String>) {
    if crate::lyrics::attribution_rows(l).is_some() {
        return (String::new(), None);
    }
    let author = l
        .author
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            l.source_url
                .as_deref()
                .and_then(|u| url::Url::parse(u).ok())
                .and_then(|u| u.host_str().map(ToString::to_string))
        })
        .unwrap_or_else(|| "?".to_string());
    let url = l
        .source_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(ToString::to_string);
    (format!("via {author}"), url)
}

/// Register click targets for the visible credit labels. Widgets cannot
/// read back the frame buffer, so the same paragraph is rendered into a
/// throwaway buffer to find where the labels (possibly centered or
/// wrapped) actually landed, then those cell rects become click targets.
fn register_links(
    app: &crate::app::App,
    area: Rect,
    para: &Paragraph,
    labels: &[(String, String)],
) {
    if labels.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let mut probe = ratatui::buffer::Buffer::empty(area);
    para.clone().render(area, &mut probe);
    for (label, url) in labels {
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        'rows: for y in (area.top()..area.bottom()).rev() {
            let mut row = String::new();
            let mut starts: Vec<(usize, u16)> = Vec::new();
            let mut x = area.left();
            while x < area.right() {
                let sym = probe[(x, y)].symbol();
                if sym.is_empty() {
                    x += 1;
                    continue;
                }
                starts.push((row.len(), x));
                row.push_str(sym);
                let w = textwrap::core::display_width(sym).max(1) as u16;
                x = x.saturating_add(w);
            }
            if let Some(byte) = row.find(label) {
                if let Some(&(_, x0)) = starts.iter().find(|(b, _)| *b == byte) {
                    let w = textwrap::core::display_width(label) as u16;
                    if w > 0 && x0.saturating_add(w) <= area.right() {
                        app.register_link(Rect::new(x0, y, w, 1), url);
                        break 'rows;
                    }
                }
            }
        }
    }
}

pub(super) fn draw_synced_lyrics(
    f: &mut Frame,
    app: &crate::app::App,
    area: ratatui::layout::Rect,
    pos_secs: f64,
) {
    let has_links = app.lyrics.as_ref().is_some_and(|l| {
        l.source_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
            || l.author_url
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
    });
    let hint = match (app.lyrics_choices.len() > 1, has_links) {
        (true, true) => Some("L source · click credit"),
        (true, false) => Some("L source"),
        (false, true) => Some("click credit to open"),
        (false, false) => None,
    };
    let block = card_hint("Lyrics", hint, false, area.width);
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
        let mut links: Vec<(String, String)> = Vec::new();
        for _ in 0..pad {
            rows.push(Line::from(""));
        }
        for (i, l) in app.lyrics_lines.iter().enumerate().skip(start) {
            if rows.len() >= view_h {
                break;
            }
            let is_cur = i == cur;
            // Distance-based emphasis: the current line owns the accent,
            // neighbours stay readable, far lines recede.
            let distance = i.abs_diff(cur);
            let past = i < cur;
            let far_style = if past || distance > 3 {
                Style::default().fg(DIM.into())
            } else {
                Style::default().fg(SUBTEXT.into())
            };
            if l.credit {
                // Attribution rows (blank separator + Unison credit):
                // never karaoke-highlighted. Rows with a link are accent
                // underlined and clickable; the URL itself is not text.
                let url = l.link.as_deref().map(str::trim).filter(|u| !u.is_empty());
                if let Some(url) = url {
                    links.push((l.text.trim().to_string(), url.to_string()));
                }
                let spans = if url.is_some() && !l.text.trim().is_empty() {
                    let mut spans = vec![Span::styled("  ".to_string(), dim_credit_style())];
                    spans.extend(credit_spans(l.text.trim(), true));
                    truncate_spans(spans, max_w)
                } else {
                    vec![Span::styled(
                        truncate_text(&format!("  {}", l.text), max_w),
                        dim_credit_style(),
                    )]
                };
                rows.push(Line::from(spans));
            } else if is_cur && !l.words.is_empty() {
                let cw = crate::lyrics::current_word(l, pos_secs);
                let mut spans: Vec<Span> = Vec::new();
                for (wi, w) in l.words.iter().enumerate() {
                    let sung =
                        Some(wi) == cw || cw.map(|c| wi < c).unwrap_or(false) || w.end <= pos_secs;
                    let cur_w = Some(wi) == cw;
                    spans.push(Span::styled(
                        w.text.clone(),
                        if cur_w {
                            Style::default()
                                .fg(Color::Black)
                                .bg(ACCENT.into())
                                .add_modifier(Modifier::BOLD)
                        } else if sung {
                            Style::default().fg(GOOD.into())
                        } else {
                            Style::default()
                                .fg(ACCENT.into())
                                .add_modifier(Modifier::BOLD)
                        },
                    ));
                    spans.push(Span::raw(" "));
                }
                rows.push(Line::from(truncate_spans(spans, max_w)));
                if let Some(b) = l.backing.as_ref() {
                    if !b.is_empty() && rows.len() < view_h {
                        rows.push(Line::from(vec![Span::styled(
                            truncate_text(&format!("♪ {b}"), max_w),
                            Style::default()
                                .fg(DIM.into())
                                .add_modifier(Modifier::ITALIC),
                        )]));
                    }
                }
            } else if is_cur {
                rows.push(Line::from(Span::styled(
                    truncate_text(&l.text, max_w),
                    Style::default()
                        .fg(ACCENT.into())
                        .add_modifier(Modifier::BOLD),
                )));
            } else {
                rows.push(Line::from(Span::styled(
                    truncate_text(&l.text, max_w),
                    far_style,
                )));
            }
        }
        // Unison's required credit is already the last synced line
        // (App::apply_lyrics); the "via …" footer is for other sources.
        let (credit, credit_url) = app.lyrics.as_ref().map(via_line).unwrap_or_default();
        if rows.len() + 1 < view_h && !credit.is_empty() {
            rows.push(Line::from(""));
            let url = credit_url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty());
            if let Some(url) = url {
                links.push((credit.clone(), url.to_string()));
            }
            rows.push(Line::from(Span::styled(
                truncate_text(&credit, max_w),
                if url.is_some() {
                    link_style()
                } else {
                    dim_credit_style()
                },
            )));
        }
        let para = Paragraph::new(rows).alignment(ratatui::layout::Alignment::Center);
        register_links(app, inner, &para, &links);
        f.render_widget(para, inner);
    } else if let Some(l) = app.lyrics.as_ref() {
        // Unison credit rows (compact labels + click links) and the "via
        // …" footer for other sources. Long source URLs are never printed
        // in the pane, only used as click targets.
        let body = crate::lyrics::display_body(l, &app.lyrics_lines);
        let mut rows: Vec<Line> = body
            .lines()
            .map(|s| {
                Line::from(Span::styled(
                    s.to_string(),
                    Style::default().fg(TEXT.into()),
                ))
            })
            .collect();
        if rows.is_empty() {
            rows.push(Line::from(dim_span("Lyrics are empty.")));
        }
        let mut links: Vec<(String, String)> = Vec::new();
        if let Some(credits) = crate::lyrics::attribution_rows(l) {
            if !body.is_empty() {
                rows.push(Line::from(""));
            }
            for c in credits {
                let url = c.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
                if let Some(url) = url {
                    links.push((c.text.clone(), url.to_string()));
                }
                rows.push(Line::from(credit_spans(&c.text, url.is_some())));
            }
        } else {
            let (credit, url) = via_line(l);
            if !credit.is_empty() {
                rows.push(Line::from(""));
                let url = url.as_deref().map(str::trim).filter(|u| !u.is_empty());
                if let Some(url) = url {
                    links.push((credit.clone(), url.to_string()));
                }
                rows.push(Line::from(Span::styled(
                    credit,
                    if url.is_some() {
                        link_style()
                    } else {
                        dim_credit_style()
                    },
                )));
            }
        }
        let para = Paragraph::new(rows)
            .alignment(ratatui::layout::Alignment::Center)
            .wrap(Wrap { trim: false });
        register_links(app, inner, &para, &links);
        f.render_widget(para, inner);
    } else if app.lyrics_pending {
        // Fetch in flight: animate instead of claiming "no lyrics" —
        // the providers are still answering (parallel, shared budget).
        const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let frame = SPINNER[((ms / 90) as usize) % SPINNER.len()];
        empty_state(
            f,
            inner,
            frame,
            "Fetching lyrics …",
            "unison · lrc.red · lrclib · SimpMusic · KuGou",
        );
    } else {
        empty_state(
            f,
            inner,
            "♫",
            "No lyrics for this track",
            "L picks a source when several exist.",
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

/// Lyrics-source chooser popup, drawn over the current screen: one block
/// per candidate with a 4-line preview, selection moves with ↑↓/j/k,
/// Enter applies, Esc keeps the current source (see App::on_key).
pub(super) fn draw_lyrics_overlay(f: &mut Frame, app: &crate::app::App) {
    use ratatui::layout::Rect;
    use ratatui::widgets::Clear;
    let area = f.area();
    let n = app.lyrics_choices.len();
    if n == 0 || area.width < 12 || area.height < 6 {
        return;
    }
    // Popup geometry: as wide as reasonable, tall enough for every block
    // when it fits, windowed around the selection when it doesn't.
    let width =
        (((area.width as usize) * 72 / 100).clamp(30, 96) as u16).min(area.width.saturating_sub(2));
    let block_lines = |i: usize| -> usize {
        2 + app
            .lyrics_choice_previews
            .get(i)
            .map(|p| p.len())
            .unwrap_or(0)
    };
    let needed: usize = 2 + (0..n).map(block_lines).sum::<usize>() + 1;
    let height = (needed as u16)
        .clamp(5, area.height.saturating_sub(2).max(5))
        .min(area.height);
    let x = (area.width.saturating_sub(width)) / 2;
    let y = (area.height.saturating_sub(height)) / 2;
    let popup = Rect {
        x,
        y,
        width,
        height,
    };
    // Window of candidates that fits: keep the selection visible.
    let inner_h = height.saturating_sub(2) as usize;
    let sel = app.lyrics_choice_sel.min(n - 1);
    // Find the first candidate so that `sel` fits in the window.
    let mut acc = 0usize;
    let mut first = sel;
    while first > 0 {
        let prev = block_lines(first - 1);
        if acc + prev > inner_h {
            break;
        }
        acc += prev;
        first -= 1;
    }

    let mut lines: Vec<Line> = Vec::new();
    for i in first..n {
        if lines.len() >= inner_h {
            break;
        }
        let cand = &app.lyrics_choices[i];
        let selected = i == sel;
        let marker = if selected { "▸" } else { " " };
        let fmt = match cand.format.as_str() {
            "ttml" => "TTML",
            "lrc" | "syllable" => "synced",
            _ => "plain",
        };
        let header = format!(
            "{marker} {}. {} · {fmt}",
            i + 1,
            crate::lyrics::source_label(cand)
        );
        let style = if selected {
            Style::default()
                .fg(ACCENT.into())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT.into())
        };
        lines.push(Line::from(Span::styled(
            truncate_text(&header, width.saturating_sub(4) as usize),
            style,
        )));
        if let Some(preview) = app.lyrics_choice_previews.get(i) {
            for text in preview.iter().take(4) {
                if lines.len() >= inner_h {
                    break;
                }
                let pstyle = if selected {
                    Style::default().fg(TEXT.into())
                } else {
                    Style::default().fg(DIM.into())
                };
                lines.push(Line::from(Span::styled(
                    truncate_text(&format!("    {text}"), width.saturating_sub(4) as usize),
                    pstyle,
                )));
            }
        }
        if lines.len() < inner_h {
            lines.push(Line::from(""));
        }
    }

    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(lines).block(card_hint(
            "Lyrics source",
            Some("↑↓ choose · Enter select · Esc keep"),
            true,
            width,
        )),
        popup,
    );
}

pub(super) fn draw_lyrics_off(f: &mut Frame, area: ratatui::layout::Rect) {
    let block = card("Lyrics");
    let inner = block.inner(area);
    f.render_widget(block, area);
    empty_state(
        f,
        inner,
        "♪",
        "Lyrics pane is off",
        "Press , → Lyrics pane → Enter to turn it on.",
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
    fn placeholder_is_centered_label_without_box_border() {
        // No ASCII box: a bordered square clipped by short panes left a
        // stray ┌──┐ line stuck to the top of the card.
        let rows = square_placeholder(40, 12, "no cover");
        let text: Vec<String> = rows
            .iter()
            .map(|r| r.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(text.iter().all(|r| !r.contains('┌') && !r.contains('─')));
        let label_row = text.iter().position(|r| r.contains("♪ no cover")).unwrap();
        assert_eq!(label_row, 6, "label should sit on the middle row: {text:?}");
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
        assert_eq!(spectrum_color(1.0), Color::from(PINK));
        assert_eq!(spectrum_color(0.0), Color::from(GOOD));
        assert_eq!(spectrum_color(0.5), Color::from(ACCENT));
        // Monotonic toward pink: red rises with amplitude.
        let red = |a: f64| match spectrum_color(a) {
            Color::Rgb(r, _, _) => r,
            _ => unreachable!(),
        };
        assert!(red(0.9) > red(0.7) && red(0.7) > red(0.3));
    }
}
