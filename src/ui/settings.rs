//! Settings + modules: toggles, steppers, and the installed-module panel.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph, Wrap},
    Frame,
};

use super::search::scroll_start;
use super::theme::*;
use crate::app::SettingsFocus;

/// Section header before each group of options (index into the settings rows).
const SECTIONS: &[(usize, &str)] = &[
    (0, "Playback"),
    (4, "Modules"),
    (5, "Account"),
    (7, "Controls"),
    (9, "Interface"),
];

const DESCRIPTIONS: [&str; crate::app::SETTINGS_ROWS] = [
    "When the queue ends, keep playing related tracks.",
    "At the queue end, add similar tracks instead of stopping.",
    "Off, repeat the whole queue, or repeat one track.",
    "Randomize what plays next.",
    "Load QuickJS .arch modules as extra audio sources.",
    "Report listens to your YouTube Music account history.",
    "Seconds a track must play before it counts as a listen.",
    "Seconds the ←/→ keys jump.",
    "How much +/- changes the volume per press.",
    "Live FFT bars on Now Playing and in the footer.",
    "Show the synced lyrics pane on Now Playing.",
    "MPRIS / SMTC / Now Playing desktop controls.",
    "Animated video canvas in the Now Playing cover pane.",
];

pub(super) fn draw_settings(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    // Side-by-side needs room for the label+value columns; on narrow
    // terminals stack the modules panel under the options instead of
    // squeezing both to unreadable widths.
    let wide = area.width >= 96;
    let cols = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints(if wide {
            [Constraint::Percentage(54), Constraint::Percentage(46)]
        } else {
            [Constraint::Min(12), Constraint::Percentage(45)]
        })
        .split(area);

    let logged_in =
        !app.cfg.ytmusic.cookie.trim().is_empty() || !app.cfg.ytmusic.auth_token.trim().is_empty();
    let on_off = |on: bool| if on { "ON" } else { "OFF" };
    let rows: [(&str, String); crate::app::SETTINGS_ROWS] = [
        (
            "Autoplay next track",
            on_off(app.cfg.player.autoplay_next).to_string(),
        ),
        (
            "Autoplay similar at queue end",
            on_off(app.cfg.player.autoplay_similar).to_string(),
        ),
        (
            "Repeat mode",
            app.cfg.player.repeat_mode().label().to_string(),
        ),
        ("Shuffle", on_off(app.cfg.player.shuffle).to_string()),
        ("QuickJS .arch modules", on_off(app.use_modules).to_string()),
        (
            "Sync listens to YT Music",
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
            "History threshold",
            format!("{} s", app.cfg.ytmusic.history_threshold_secs),
        ),
        ("Seek step", format!("{} s", app.cfg.player.seek_step_secs)),
        ("Volume step", app.cfg.player.volume_step.to_string()),
        (
            "Spectrum visualizer",
            on_off(app.cfg.spectrum.enabled).to_string(),
        ),
        (
            "Lyrics pane",
            on_off(app.cfg.ui.show_lyrics_pane).to_string(),
        ),
        (
            "Media keys (OS controls)",
            on_off(app.cfg.media.enabled).to_string(),
        ),
        (
            "Canvas animation",
            on_off(app.cfg.ui.show_canvas).to_string(),
        ),
    ];

    let focus = app.settings_focus == SettingsFocus::Options;
    let block = card_hint(
        "Settings",
        Some(if focus {
            "↑↓ move · Enter toggle · Tab modules"
        } else {
            "Tab back to options"
        }),
        focus,
        cols[0].width,
    );
    let inner = block.inner(cols[0]);
    f.render_widget(block, cols[0]);
    if inner.width < 12 || inner.height < 3 {
        return;
    }
    // Reserve two rows for the selected option's description.
    let show_desc = inner.height >= 8;
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if show_desc {
            [Constraint::Min(3), Constraint::Length(2)]
        } else {
            [Constraint::Min(3), Constraint::Length(0)]
        })
        .split(inner);
    let list_area = parts[0];

    let w = list_area.width as usize;
    let value_col = 16usize.min(w / 2).max(6);
    let label_col = w.saturating_sub(value_col + 2);
    let mut visual: Vec<(usize, ListItem)> = Vec::new();
    for (i, (label, value)) in rows.iter().enumerate() {
        if let Some((_, name)) = SECTIONS.iter().find(|(at, _)| *at == i) {
            visual.push((usize::MAX, ListItem::new(section_rule(name, w))));
        }
        let sel = i == app.settings_sel && focus;
        let base = row_style(sel, false);
        let line = with_right(
            vec![
                selection_bar(sel),
                Span::styled(
                    truncate_text(label, label_col),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
            ],
            vec![settings_value(value)],
            w,
        );
        visual.push((i, ListItem::new(Line::from(line)).style(base)));
    }
    let selected_visual = visual
        .iter()
        .position(|(i, _)| *i == app.settings_sel)
        .unwrap_or(0);
    let visible = list_area.height as usize;
    let start = scroll_start(visual.len(), selected_visual, visible);
    let window: Vec<ListItem> = visual
        .into_iter()
        .skip(start)
        .take(visible.max(1))
        .map(|(_, item)| item)
        .collect();
    f.render_widget(List::new(window), list_area);

    if show_desc {
        let desc = DESCRIPTIONS
            .get(app.settings_sel)
            .copied()
            .unwrap_or_default();
        f.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    "─".repeat(parts[1].width as usize),
                    Style::default().fg(BORDER),
                )),
                Line::from(dim_span(truncate_text(desc, parts[1].width as usize))),
            ]),
            parts[1],
        );
    }

    draw_modules_panel(f, app, cols[1]);
}

/// Render a settings value as a right-aligned control: a filled pill for
/// booleans, accent text for steppers, plain text for enums.
fn settings_value(value: &str) -> Span<'static> {
    if value == "ON" {
        on_off_pill(true)
    } else if value == "OFF" {
        on_off_pill(false)
    } else if value.starts_with("ON ·") {
        Span::styled(
            value.to_string(),
            Style::default().fg(GOOD).add_modifier(Modifier::BOLD),
        )
    } else if value.ends_with(" s") || value.parse::<u8>().is_ok() {
        Span::styled(
            value.to_string(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(value.to_string(), Style::default().fg(SUBTEXT))
    }
}

fn draw_modules_panel(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let focus = app.settings_focus == SettingsFocus::Modules;
    let block = card_hint(
        "Modules & status",
        Some(if focus {
            "↑↓ · Enter toggle"
        } else {
            "Tab to focus"
        }),
        focus,
        area.width,
    );
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width < 8 || inner.height < 3 {
        return;
    }
    let w = inner.width as usize;
    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            Span::styled("Status  ", Style::default().fg(DIM)),
            if app.use_modules {
                pill("ENABLED", GOOD)
            } else {
                pill("DISABLED", WARN)
            },
            Span::styled(
                format!("  {} installed", app.modules.modules.len()),
                Style::default().fg(DIM),
            ),
        ]),
        Line::from(dim_span(truncate_text(
            "~/.local/share/tuitone/modules/ · <id>.arch",
            w,
        ))),
        Line::from(""),
        section_rule("Installed", w),
    ];
    if app.modules.modules.is_empty() {
        lines.push(Line::from(""));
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
        let is_sel = focus && i == selected;
        let row = if is_sel {
            Style::default().bg(SEL_BG).fg(TEXT)
        } else {
            Style::default().fg(TEXT)
        };
        lines.push(
            Line::from(vec![
                selection_bar(is_sel),
                Span::styled(
                    if enabled { "● " } else { "○ " },
                    Style::default().fg(if enabled { GOOD } else { DIM }),
                ),
                Span::styled(
                    m.name(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                dim_span(format!("  v{}", m.manifest.module.version)),
            ])
            .style(row),
        );
        lines.push(Line::from(Span::styled(
            truncate_text(
                &format!(
                    "   {} · {}",
                    m.id(),
                    m.manifest.module.capabilities.join(" · ")
                ),
                w,
            ),
            Style::default().fg(DIM),
        )));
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
                truncate_text(&format!("   ! missing settings: {}", missing.join(", ")), w),
                Style::default().fg(WARN),
            )));
        }
    }
    if !app.modules.load_errors.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Load errors",
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )));
        for (file, err) in &app.modules.load_errors {
            lines.push(Line::from(Span::styled(
                truncate_text(&format!("  ✗ {file}: {err}"), w),
                Style::default().fg(PINK),
            )));
        }
    }
    if !app.module_attempts.is_empty() {
        lines.push(Line::from(""));
        lines.push(section_rule("Last resolution", w));
        for a in &app.module_attempts {
            let (mark, col) = if a.ok { ("✓", GOOD) } else { ("✗", PINK) };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {mark} {} ", a.module_id),
                    Style::default().fg(col),
                ),
                dim_span(truncate_text(&a.detail, w.saturating_sub(6))),
            ]));
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

pub(super) fn draw_help(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    // Two columns need ~90 cells for key + description. Below that a single
    // column gives every description its full width.
    let wide = area.width >= 90;
    let cols = Layout::default()
        .direction(if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .constraints(if wide {
            [Constraint::Percentage(50), Constraint::Percentage(50)]
        } else {
            [Constraint::Min(8), Constraint::Min(8)]
        })
        .split(area);
    let key_w = 10usize;
    let desc_w = cols[0].width.saturating_sub(key_w as u16 + 10) as usize;
    let help = |key: &str, desc: &str| help_row(key, desc, key_w, desc_w);
    let left = vec![
        section_rule("Navigate & play", cols[0].width.saturating_sub(4) as usize),
        help("/", "search (←/→ · Del · Ctrl+W edit)"),
        help("Enter", "play highlighted track"),
        help("j/k · ↑/↓", "move selection"),
        help("PgUp/PgDn", "move by 10 (here: scroll help)"),
        help("g/G", "jump top / bottom"),
        help("Tab", "switch tab / pane"),
        help("1–6 · ,", "screens"),
        help("1", "Now Playing (cover, lyrics)"),
        Line::from(""),
        section_rule("Transport", cols[0].width.saturating_sub(4) as usize),
        help("Space", "pause / resume"),
        help("n · p", "next / previous track"),
        help("r", "repeat off → all → one"),
        help("S", "shuffle: random next track"),
        help("←/→ · b/f", "seek back / forward"),
        help("s", "stop playback"),
        help("A", "artist page of current track"),
        help("B", "album page of current track"),
    ];
    let right = vec![
        section_rule("Library & system", cols[1].width.saturating_sub(4) as usize),
        help("+/- · m", "volume up / down · mute toggle"),
        help("a", "queue highlighted (Search/Library)"),
        help("x · c", "remove · clear queue (Queue only)"),
        help("r", "sync YT Music history (Library only)"),
        help("l", "like / unlike current track"),
        help("L", "choose lyrics source (if several)"),
        help("click", "open a lyrics credit link"),
        help("media keys", "MPRIS · SMTC desktop controls"),
        help("5 · ,", "Settings & Modules status"),
        help("Tab", "Settings: focus the modules panel"),
        help("q · Ctrl+C", "quit"),
        Line::from(""),
        section_rule("Files", cols[1].width.saturating_sub(4) as usize),
        Line::from(dim_span("  config   ~/.config/tuitone/config.toml")),
        Line::from(dim_span("  modules  ~/.local/share/tuitone/modules/")),
        Line::from(dim_span("  liked    ~/.local/share/tuitone/liked.json")),
        Line::from(dim_span("  session  ~/.local/share/tuitone/session.json")),
        Line::from(""),
        Line::from(vec![
            dim_span("Discord RPC  "),
            Span::styled("discord.client_id in config", Style::default().fg(SUBTEXT)),
        ]),
        Line::from(vec![
            dim_span("Audio        "),
            Span::styled("embedded libmpv", Style::default().fg(GOOD)),
            dim_span(" — never opens a window."),
        ]),
    ];
    // The key lists are taller than a standard 24-row pane; scroll both
    // columns by the same offset (j/k/↑/↓/PgUp/PgDn/g/G on this screen).
    let scroll = (app.help_scroll, 0);
    f.render_widget(
        Paragraph::new(left).scroll(scroll).block(card_hint(
            "Help — keys",
            Some("↑↓ scroll · Esc back"),
            false,
            cols[0].width,
        )),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(right).scroll(scroll).block(card_hint(
            "Library & audio",
            Some("? toggle help"),
            false,
            cols[1].width,
        )),
        cols[1],
    );
}

fn help_row(key: &str, desc: &str, key_w: usize, desc_w: usize) -> Line<'static> {
    // Key badges: a raised chip, then padding to a fixed description column,
    // then the action. Without the padding every row's description started
    // one key-length further right, which made the table look ragged.
    let key = truncate_text(key, key_w);
    let gap = key_w.saturating_sub(textwrap::core::display_width(&key)) + 3;
    Line::from(vec![
        Span::raw(" "),
        key_chip(&key),
        Span::raw(" ".repeat(gap)),
        Span::styled(
            truncate_text(desc, desc_w.max(8)),
            Style::default().fg(SUBTEXT),
        ),
    ])
}
