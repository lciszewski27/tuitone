//! Settings + modules: toggles, steppers, and the installed-module panel.

use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph, Wrap},
    Frame,
};

use super::theme::*;
use crate::app::SettingsFocus;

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
            [Constraint::Percentage(52), Constraint::Percentage(48)]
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
    // Width-aware two-column layout: value right-aligned, long labels
    // truncated instead of pushing the value out of the card.
    let inner_w = cols[0].width.saturating_sub(2) as usize;
    let value_col = 18usize.min(inner_w / 2);
    let label_col = inner_w.saturating_sub(value_col + 2);
    let items: Vec<ListItem> = rows
        .iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let sel = i == app.settings_sel && app.settings_focus == SettingsFocus::Options;
            let style = if sel {
                Style::default().bg(SEL_BG).fg(Color::White)
            } else {
                Style::default().fg(TEXT)
            };
            let value_style = if value.starts_with("ON")
                || value == "ALL"
                || value == "ONE"
                || value.ends_with(" s")
                || value.parse::<u8>().is_ok()
            {
                Style::default().fg(GOOD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(DIM)
            };
            // Boolean values render as toggle pills (filled when ON,
            // recessed when OFF) — scannable at a glance, like a switch.
            let value_span = if value == "ON" {
                Span::styled(
                    " ON ",
                    Style::default()
                        .fg(Color::Black)
                        .bg(GOOD)
                        .add_modifier(Modifier::BOLD),
                )
            } else if value == "OFF" {
                Span::styled(
                    " OFF ",
                    Style::default()
                        .fg(SUBTEXT)
                        .bg(SURFACE)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(truncate_text(value, value_col), value_style)
            };
            let label = truncate_text(label, label_col.saturating_sub(2));
            let pad = label_col.saturating_sub(textwrap::core::display_width(&label));
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("  {label}{}", " ".repeat(pad)),
                    style.add_modifier(Modifier::BOLD),
                ),
                value_span,
            ]))
            .style(style)
        })
        .collect();
    let block = card_state(
        fit_title(
            "Settings",
            Some(if app.settings_focus == SettingsFocus::Options {
                "↑↓ move · Enter toggle · Tab modules"
            } else {
                "Tab back to options"
            }),
            cols[0].width,
        ),
        app.settings_focus == SettingsFocus::Options,
    );
    f.render_widget(List::new(items).block(block), cols[0]);

    draw_modules_panel(f, app, cols[1]);
}

fn draw_modules_panel(f: &mut Frame, app: &crate::app::App, area: ratatui::layout::Rect) {
    let focus = app.settings_focus == SettingsFocus::Modules;
    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            dim_span("Status: "),
            Span::styled(
                if app.use_modules {
                    "ENABLED"
                } else {
                    "DISABLED (enable in Settings)"
                },
                Style::default()
                    .fg(if app.use_modules { GOOD } else { WARN })
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(dim_span("Dir: ~/.local/share/tuitone/modules/ (<id>.arch)")),
        Line::from(dim_span(if focus {
            "↑↓ select · Enter enable/disable · ←/→ off/on · Tab options"
        } else {
            "Tab to focus modules · then Enter to disable one"
        })),
        Line::from(""),
    ];
    if app.modules.modules.is_empty() {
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
        let dot = if enabled { "●" } else { "○" };
        let dot_c = if enabled { GOOD } else { DIM };
        let row_style = if focus && i == selected {
            Style::default().bg(SEL_BG).fg(Color::White)
        } else {
            Style::default().fg(TEXT)
        };
        let cursor = if focus && i == selected { "› " } else { "  " };
        lines.push(
            Line::from(vec![
                Span::styled(cursor, Style::default().fg(ACCENT2)),
                Span::styled(format!("{dot} "), Style::default().fg(dot_c)),
                Span::styled(
                    m.name(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                dim_span(format!(
                    "  {} v{} · {}{}",
                    m.id(),
                    m.manifest.module.version,
                    m.manifest.module.capabilities.join(", "),
                    if enabled { "" } else { " · DISABLED" }
                )),
            ])
            .style(row_style),
        );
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
                format!("     ! missing required settings: {}", missing.join(", ")),
                Style::default().fg(WARN),
            )));
        }
    }
    if !app.modules.load_errors.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Load errors:",
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )));
        for (file, err) in &app.modules.load_errors {
            lines.push(Line::from(Span::styled(
                format!("  ✗ {file}: {err}"),
                Style::default().fg(PINK),
            )));
        }
    }
    if !app.module_attempts.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Last playback resolution:",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )));
        for a in &app.module_attempts {
            let (mark, col) = if a.ok { ("✓", GOOD) } else { ("✗", PINK) };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {mark} {} ", a.module_id),
                    Style::default().fg(col),
                ),
                dim_span(a.detail.clone()),
            ]));
        }
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(card_state(
                if focus {
                    "Modules · Enter enable/disable"
                } else {
                    "Modules & Status · Tab to focus"
                },
                focus,
            ))
            .wrap(Wrap { trim: false }),
        area,
    );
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
    // Key column is sized to the longest key; the description gets the rest.
    let key_w = 15usize;
    let desc_w = cols[0].width.saturating_sub(key_w as u16 + 5) as usize;
    let help = |key: &str, desc: &str| help_row(key, desc, key_w, desc_w);
    let left = vec![
        Line::from(Span::styled(
            "Navigate & play",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        help("/", "search (←/→ · Del · Ctrl+W edit)"),
        help("Enter", "play highlighted track"),
        help("j/k · ↑/↓", "move selection"),
        help("PgUp/PgDn", "move by 10 (here: scroll help)"),
        help("g/G", "jump top / bottom"),
        help("Tab", "switch tab / pane"),
        help("1–6 · ,", "screens"),
        help("1", "Now Playing (cover, lyrics)"),
        Line::from(""),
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
        Line::from(Span::styled(
            "Library & system",
            Style::default().fg(ACCENT2).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        help("+/- · m", "volume up / down · mute toggle"),
        help("a", "queue highlighted (Search/Library)"),
        help("x · c", "remove · clear queue (Queue only)"),
        help("r", "sync YT Music history (Library only)"),
        help("l", "like / unlike current track"),
        help("L", "choose lyrics source (if several)"),
        help("media controls", "media keys · desktop controls"),
        help("5 · ,", "Settings & Modules status"),
        help("Tab (Settings)", "Settings: focus modules"),
        help("q · Ctrl+C", "quit"),
        Line::from(""),
        Line::from(dim_span("Files:")),
        Line::from(dim_span("  config   ~/.config/tuitone/config.toml")),
        Line::from(dim_span("  modules  ~/.local/share/tuitone/modules/")),
        Line::from(dim_span("  liked    ~/.local/share/tuitone/liked.json")),
        Line::from(dim_span("  session  ~/.local/share/tuitone/session.json")),
        Line::from(""),
        Line::from(dim_span("Discord RPC: set discord.client_id in config")),
        Line::from(vec![
            dim_span("Audio: "),
            Span::styled("embedded libmpv", Style::default().fg(GOOD)),
            dim_span(" — never opens a window."),
        ]),
    ];
    // The key lists are taller than a standard 24-row pane; scroll both
    // columns by the same offset (j/k/↑/↓/PgUp/PgDn/g/G on this screen).
    let scroll = (app.help_scroll, 0);
    f.render_widget(
        Paragraph::new(left).scroll(scroll).block(card(fit_title(
            "Help — keys",
            Some("↑↓ scroll · Esc back"),
            cols[0].width,
        ))),
        cols[0],
    );
    f.render_widget(
        Paragraph::new(right).scroll(scroll).block(card(fit_title(
            "Library & audio",
            None,
            cols[1].width,
        ))),
        cols[1],
    );
}

fn help_row(key: &str, desc: &str, key_w: usize, desc_w: usize) -> Line<'static> {
    // Truncate the description rather than letting it wrap into the next
    // key line (which made the two-column help unreadable at 100 columns).
    let padded_key = format!(" {key:<key_w$}");
    Line::from(vec![
        Span::styled(
            padded_key,
            // TEXT on SURFACE: black-on-dark chips were ~2:1 contrast.
            Style::default()
                .fg(TEXT)
                .bg(SURFACE)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            truncate_text(desc, desc_w.max(8)),
            Style::default().fg(TEXT),
        ),
    ])
}
