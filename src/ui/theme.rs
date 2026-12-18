//! Shared appearance: palette, cards, pills, progress bars, text fitting.
//!
//! Everything visual lives here. Screens compose these primitives instead
//! of hard-coding colours or border styles, so the whole app re-themes from
//! one place. Built-in themes (Tokyo Night, Catppuccin, Rosé Pine, Gruvbox,
//! Nord, Dracula) and user themes from `themes.toml` feed the process-wide
//! active [`Palette`]; the colour handles below (`BG`, `TEXT`, `ACCENT`, …)
//! resolve against it at draw time, so switching themes in Settings
//! re-colours the whole UI on the next frame.

use anyhow::{bail, Context, Result};
use ratatui::{
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
    Frame,
};
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::RwLock;

// ---------- palettes ----------

const fn rgb_hex(hex: u32) -> Color {
    Color::Rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

/// Complete colour palette for one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) bg: Color,
    pub(crate) mantle: Color,
    pub(crate) panel: Color,
    pub(crate) surface: Color,
    pub(crate) border: Color,
    pub(crate) text: Color,
    pub(crate) subtext: Color,
    pub(crate) dim: Color,
    pub(crate) accent: Color,
    pub(crate) accent2: Color,
    pub(crate) good: Color,
    pub(crate) warn: Color,
    pub(crate) pink: Color,
    pub(crate) sel_bg: Color,
}

impl Palette {
    /// Palette variant that leaves the terminal background visible: the
    /// large surfaces (app bg, header mantle, card/popup panels) become
    /// `Color::Reset` while text, borders, accents, pills and selection
    /// highlights keep their colours.
    pub(crate) fn without_background(mut self) -> Self {
        self.bg = Color::Reset;
        self.mantle = Color::Reset;
        self.panel = Color::Reset;
        self
    }

    fn slot_mut(&mut self, name: &str) -> Option<&mut Color> {
        Some(match name {
            "bg" => &mut self.bg,
            "mantle" => &mut self.mantle,
            "panel" => &mut self.panel,
            "surface" => &mut self.surface,
            "border" => &mut self.border,
            "text" => &mut self.text,
            "subtext" => &mut self.subtext,
            "dim" => &mut self.dim,
            "accent" => &mut self.accent,
            "accent2" => &mut self.accent2,
            "good" => &mut self.good,
            "warn" => &mut self.warn,
            "pink" => &mut self.pink,
            "sel_bg" => &mut self.sel_bg,
            _ => return None,
        })
    }
}

const TOKYO_NIGHT: Palette = Palette {
    bg: rgb_hex(0x1a1b26),
    mantle: rgb_hex(0x16161e),
    panel: rgb_hex(0x1f2232),
    surface: rgb_hex(0x292e42),
    border: rgb_hex(0x343b58),
    text: rgb_hex(0xc0caf5),
    subtext: rgb_hex(0xa9b1d6),
    dim: rgb_hex(0x7a82a3),
    accent: rgb_hex(0x7aa2f7),
    accent2: rgb_hex(0xbb9af7),
    good: rgb_hex(0x9ece6a),
    warn: rgb_hex(0xe0af68),
    pink: rgb_hex(0xf7768e),
    sel_bg: rgb_hex(0x293457),
};

const CATPPUCCIN_MOCHA: Palette = Palette {
    bg: rgb_hex(0x1e1e2e),
    mantle: rgb_hex(0x181825),
    panel: rgb_hex(0x24273a),
    surface: rgb_hex(0x45475a),
    border: rgb_hex(0x585b70),
    text: rgb_hex(0xcdd6f4),
    subtext: rgb_hex(0xbac2de),
    dim: rgb_hex(0x7f849c),
    accent: rgb_hex(0x89b4fa),
    accent2: rgb_hex(0xcba6f7),
    good: rgb_hex(0xa6e3a1),
    warn: rgb_hex(0xf9e2af),
    pink: rgb_hex(0xf38ba8),
    sel_bg: rgb_hex(0x313244),
};

const CATPPUCCIN_LATTE: Palette = Palette {
    bg: rgb_hex(0xeff1f5),
    mantle: rgb_hex(0xe6e9ef),
    panel: rgb_hex(0xf7f8fb),
    surface: rgb_hex(0xdce0e8),
    border: rgb_hex(0xbcc0cc),
    text: rgb_hex(0x4c4f69),
    subtext: rgb_hex(0x5c5f77),
    dim: rgb_hex(0x8c8fa1),
    accent: rgb_hex(0x1e66f5),
    accent2: rgb_hex(0x8839ef),
    good: rgb_hex(0x40a02b),
    warn: rgb_hex(0xdf8e1d),
    pink: rgb_hex(0xd20f39),
    sel_bg: rgb_hex(0xccd0da),
};

const ROSE_PINE: Palette = Palette {
    bg: rgb_hex(0x191724),
    mantle: rgb_hex(0x16141f),
    panel: rgb_hex(0x1f1d2e),
    surface: rgb_hex(0x26233a),
    border: rgb_hex(0x403d52),
    text: rgb_hex(0xe0def4),
    subtext: rgb_hex(0x908caa),
    dim: rgb_hex(0x6e6a86),
    accent: rgb_hex(0xc4a7e7),
    accent2: rgb_hex(0xebbcba),
    good: rgb_hex(0x9ccfd8),
    warn: rgb_hex(0xf6c177),
    pink: rgb_hex(0xeb6f92),
    sel_bg: rgb_hex(0x2a273f),
};

const ROSE_PINE_MOON: Palette = Palette {
    bg: rgb_hex(0x232136),
    mantle: rgb_hex(0x1f1d30),
    panel: rgb_hex(0x2a273f),
    surface: rgb_hex(0x393552),
    border: rgb_hex(0x44415a),
    text: rgb_hex(0xe0def4),
    subtext: rgb_hex(0x908caa),
    dim: rgb_hex(0x6e6a86),
    accent: rgb_hex(0xc4a7e7),
    accent2: rgb_hex(0xea9a97),
    good: rgb_hex(0x9ccfd8),
    warn: rgb_hex(0xf6c177),
    pink: rgb_hex(0xeb6f92),
    sel_bg: rgb_hex(0x393552),
};

const ROSE_PINE_DAWN: Palette = Palette {
    bg: rgb_hex(0xfaf4ed),
    mantle: rgb_hex(0xf4ede8),
    panel: rgb_hex(0xfffaf3),
    surface: rgb_hex(0xf2e9e1),
    border: rgb_hex(0xdfdad9),
    text: rgb_hex(0x575279),
    subtext: rgb_hex(0x797593),
    dim: rgb_hex(0x9893a5),
    accent: rgb_hex(0x286983),
    accent2: rgb_hex(0x907aa9),
    good: rgb_hex(0x56949f),
    warn: rgb_hex(0xea9d34),
    pink: rgb_hex(0xb4637a),
    sel_bg: rgb_hex(0xf2e9e1),
};

const GRUVBOX_DARK: Palette = Palette {
    bg: rgb_hex(0x282828),
    mantle: rgb_hex(0x1d2021),
    panel: rgb_hex(0x32302f),
    surface: rgb_hex(0x3c3836),
    border: rgb_hex(0x504945),
    text: rgb_hex(0xebdbb2),
    subtext: rgb_hex(0xd5c4a1),
    dim: rgb_hex(0x928374),
    accent: rgb_hex(0x83a598),
    accent2: rgb_hex(0xd3869b),
    good: rgb_hex(0xb8bb26),
    warn: rgb_hex(0xfabd2f),
    pink: rgb_hex(0xfb4934),
    sel_bg: rgb_hex(0x45403d),
};

const NORD: Palette = Palette {
    bg: rgb_hex(0x2e3440),
    mantle: rgb_hex(0x272c36),
    panel: rgb_hex(0x3b4252),
    surface: rgb_hex(0x434c5e),
    border: rgb_hex(0x4c566a),
    text: rgb_hex(0xeceff4),
    subtext: rgb_hex(0xd8dee9),
    dim: rgb_hex(0x7b88a1),
    accent: rgb_hex(0x88c0d0),
    accent2: rgb_hex(0xb48ead),
    good: rgb_hex(0xa3be8c),
    warn: rgb_hex(0xebcb8b),
    pink: rgb_hex(0xbf616a),
    sel_bg: rgb_hex(0x434c5e),
};

const DRACULA: Palette = Palette {
    bg: rgb_hex(0x282a36),
    mantle: rgb_hex(0x21222c),
    panel: rgb_hex(0x343746),
    surface: rgb_hex(0x44475a),
    border: rgb_hex(0x6272a4),
    text: rgb_hex(0xf8f8f2),
    subtext: rgb_hex(0xcccac2),
    dim: rgb_hex(0x8f95b2),
    accent: rgb_hex(0xbd93f9),
    accent2: rgb_hex(0xff79c6),
    good: rgb_hex(0x50fa7b),
    warn: rgb_hex(0xf1fa8c),
    pink: rgb_hex(0xff5555),
    sel_bg: rgb_hex(0x44475a),
};

/// Built-in themes in Settings-cycle order: (config key, display label, palette).
const BUILTINS: &[(&str, &str, Palette)] = &[
    ("tokyo-night", "Tokyo Night", TOKYO_NIGHT),
    ("catppuccin-mocha", "Catppuccin Mocha", CATPPUCCIN_MOCHA),
    ("catppuccin-latte", "Catppuccin Latte", CATPPUCCIN_LATTE),
    ("rose-pine", "Rosé Pine", ROSE_PINE),
    ("rose-pine-moon", "Rosé Pine Moon", ROSE_PINE_MOON),
    ("rose-pine-dawn", "Rosé Pine Dawn", ROSE_PINE_DAWN),
    ("gruvbox-dark", "Gruvbox Dark", GRUVBOX_DARK),
    ("nord", "Nord", NORD),
    ("dracula", "Dracula", DRACULA),
];

static ACTIVE: RwLock<Palette> = RwLock::new(TOKYO_NIGHT);

/// Palette currently driving the UI.
pub(crate) fn active_palette() -> Palette {
    ACTIVE.read().map(|p| *p).unwrap_or(TOKYO_NIGHT)
}

/// Switch the whole UI to `palette` (takes effect on the next draw).
pub(crate) fn set_active_palette(palette: Palette) {
    if let Ok(mut active) = ACTIVE.write() {
        *active = palette;
    }
}

/// Expand theme source paths into the concrete `.toml` files to read:
/// a directory contributes its sorted `*.toml` files, a file itself is
/// used directly. Unreadable directories become warnings.
fn source_files(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for path in paths {
        if path.is_dir() {
            match std::fs::read_dir(path) {
                Ok(rd) => {
                    let mut found: Vec<PathBuf> = rd
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|p| {
                            p.is_file()
                                && p.extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
                        })
                        .collect();
                    found.sort();
                    files.extend(found);
                }
                Err(e) => warnings.push(format!("{}: cannot read directory: {e}", path.display())),
            }
        } else if path.is_file() {
            files.push(path.clone());
        }
    }
    files.sort();
    files.dedup();
    (files, warnings)
}

/// Content fingerprint of all theme files: path + bytes, so edits,
/// additions, removals and atomic renames all change it.
fn fingerprint(paths: &[PathBuf]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let (files, _) = source_files(paths);
    for file in files {
        file.to_string_lossy().as_bytes().hash(&mut hasher);
        match std::fs::read(&file) {
            Ok(bytes) => bytes.hash(&mut hasher),
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// Hot-reload message pushed by the background theme watcher.
pub(crate) struct ThemeReload {
    pub(crate) book: ThemeBook,
    pub(crate) warning: Option<String>,
}

/// Start watching the theme sources (e.g. a matugen/pywal output file) in
/// a background thread. When the file content changes, the full theme book
/// is reloaded and sent over `tx` for the event loop to apply. The watch
/// stops when the returned stop handle is dropped.
pub(crate) fn spawn_watcher(
    paths: Vec<PathBuf>,
    tx: tokio::sync::mpsc::UnboundedSender<ThemeReload>,
) -> Option<std::sync::mpsc::Sender<()>> {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let mut last = fingerprint(&paths);
    let spawned = std::thread::Builder::new()
        .name("theme-watch".to_string())
        .spawn(move || {
            loop {
                match stop_rx.recv_timeout(std::time::Duration::from_millis(250)) {
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
                let fp = fingerprint(&paths);
                if fp == last {
                    continue;
                }
                // Debounce in-progress writes (matugen/editors may write a
                // file non-atomically): wait briefly and only reload once
                // the content has settled.
                std::thread::sleep(std::time::Duration::from_millis(80));
                let fp2 = fingerprint(&paths);
                if fp2 != fp {
                    continue;
                }
                last = fp;
                let (book, warning) = ThemeBook::load(&paths);
                if tx.send(ThemeReload { book, warning }).is_err() {
                    break;
                }
            }
        });
    match spawned {
        Ok(_handle) => Some(stop_tx),
        Err(e) => {
            tracing::debug!("theme watcher could not start: {e}");
            None
        }
    }
}

fn normalize_key(name: &str) -> String {
    name.trim().to_ascii_lowercase().replace([' ', '_'], "-")
}

fn title_case_key(key: &str) -> String {
    key.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn parse_hex_color(value: &str) -> Result<Color> {
    let trimmed = value.trim();
    // Generators differ on including the leading `#` (base16, wallust
    // stripped formats, …), so accept both `#RRGGBB` and bare `RRGGBB`.
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let (r, g, b) = match hex.len() {
        6 => (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        ),
        3 => {
            let expand = |s: &str| u8::from_str_radix(s, 16).map(|v| v * 17);
            (expand(&hex[0..1]), expand(&hex[1..2]), expand(&hex[2..3]))
        }
        _ => bail!("color `{trimmed}` must be #RRGGBB or RRGGBB"),
    };
    Ok(Color::Rgb(
        r.with_context(|| format!("invalid color `{trimmed}`"))?,
        g.with_context(|| format!("invalid color `{trimmed}`"))?,
        b.with_context(|| format!("invalid color `{trimmed}`"))?,
    ))
}

/// Whether a colour reads as a light background (used to pick a light base
/// palette for partial custom themes that omit `extends`).
fn is_light_color(value: &str) -> bool {
    match parse_hex_color(value) {
        Ok(Color::Rgb(r, g, b)) => {
            (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0 > 0.5
        }
        _ => false,
    }
}

/// One selectable theme (built-in or loaded from `themes.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThemeEntry {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) palette: Palette,
}

/// The built-in themes plus any user-defined ones from the themes folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThemeBook {
    entries: Vec<ThemeEntry>,
}

impl ThemeBook {
    pub(crate) fn builtins() -> Self {
        Self {
            entries: BUILTINS
                .iter()
                .map(|(key, label, palette)| ThemeEntry {
                    key: (*key).to_string(),
                    label: (*label).to_string(),
                    palette: *palette,
                })
                .collect(),
        }
    }

    /// Load user themes on top of the built-ins. A path may be a
    /// `themes.toml` file or a directory of `*.toml` files (the config
    /// directory's `themes/`); each file can define one or more theme
    /// tables. Broken files are reported in the returned warning and
    /// skipped, so a typo never stops the app from starting.
    pub(crate) fn load(paths: &[PathBuf]) -> (Self, Option<String>) {
        let mut book = Self::builtins();
        let (files, mut warnings) = source_files(paths);
        for file in files {
            let result = std::fs::read_to_string(&file)
                .context("cannot read file")
                .and_then(|txt| book.merge_custom(&txt));
            if let Err(e) = result {
                warnings.push(format!("{}: {e:#}", file.display()));
            }
        }
        let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
        (book, warning)
    }

    fn merge_custom(&mut self, txt: &str) -> Result<()> {
        let raw: toml::Table = toml::from_str(txt).context("invalid TOML")?;
        let mut pending: BTreeMap<String, toml::Table> = BTreeMap::new();
        for (name, value) in raw {
            let key = normalize_key(&name);
            if key.is_empty() {
                bail!("theme name cannot be empty");
            }
            let toml::Value::Table(table) = value else {
                bail!("theme `{name}` must be a [table] of colors");
            };
            if pending.contains_key(&key) {
                bail!("duplicate theme `{name}`");
            }
            pending.insert(key, table);
        }
        let mut resolved: HashMap<String, Palette> = self
            .entries
            .iter()
            .map(|e| (e.key.clone(), e.palette))
            .collect();
        let mut parsed: Vec<ThemeEntry> = Vec::new();
        while !pending.is_empty() {
            let mut progressed = false;
            let keys: Vec<String> = pending.keys().cloned().collect();
            for key in keys {
                let Some(table) = pending.get(&key) else {
                    continue;
                };
                let base_name =
                    match table.get("extends") {
                        Some(v) => normalize_key(v.as_str().with_context(|| {
                            format!("theme `{key}`: `extends` must be a string")
                        })?),
                        None => {
                            // A partial theme with a light background should
                            // inherit light surfaces, not dark Tokyo Night ones.
                            let light_bg = table
                                .get("bg")
                                .and_then(|v| v.as_str())
                                .is_some_and(is_light_color);
                            if light_bg {
                                "catppuccin-latte".to_string()
                            } else {
                                "tokyo-night".to_string()
                            }
                        }
                    };
                let Some(base) = resolved.get(&base_name).copied() else {
                    if !pending.contains_key(&base_name) {
                        bail!("theme `{key}`: unknown base theme `{base_name}`");
                    }
                    continue;
                };
                let mut palette = base;
                let mut label: Option<String> = None;
                for (field, value) in table {
                    match field.as_str() {
                        "extends" => {}
                        "label" => {
                            let s = value.as_str().with_context(|| {
                                format!("theme `{key}`: `label` must be a string")
                            })?;
                            if !s.trim().is_empty() {
                                label = Some(s.trim().to_string());
                            }
                        }
                        field => {
                            let Some(slot) = palette.slot_mut(field) else {
                                bail!("theme `{key}`: unknown field `{field}`");
                            };
                            let s = value.as_str().with_context(|| {
                                format!("theme `{key}`: `{field}` must be a '#RRGGBB' string")
                            })?;
                            *slot = parse_hex_color(s)
                                .with_context(|| format!("theme `{key}` field `{field}`"))?;
                        }
                    }
                }
                let label = label.unwrap_or_else(|| title_case_key(&key));
                parsed.push(ThemeEntry {
                    key: key.clone(),
                    label,
                    palette,
                });
                resolved.insert(key.clone(), palette);
                pending.remove(&key);
                progressed = true;
            }
            if !progressed {
                let unresolved: Vec<&str> = pending.keys().map(String::as_str).collect();
                bail!(
                    "unresolved or cyclic `extends` for: {}",
                    unresolved.join(", ")
                );
            }
        }
        // Custom definitions may add a new theme or override a built-in
        // (keeping the cycle order); add-ons come after the built-ins.
        for entry in parsed {
            if let Some(existing) = self.entries.iter_mut().find(|e| e.key == entry.key) {
                *existing = entry;
            } else {
                self.entries.push(entry);
            }
        }
        Ok(())
    }

    pub(crate) fn entries(&self) -> &[ThemeEntry] {
        &self.entries
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn find(&self, name: &str) -> Option<&ThemeEntry> {
        let key = normalize_key(name);
        self.entries.iter().find(|e| e.key == key)
    }

    pub(crate) fn index_of(&self, name: &str) -> Option<usize> {
        let key = normalize_key(name);
        self.entries.iter().position(|e| e.key == key)
    }

    pub(crate) fn default_entry(&self) -> &ThemeEntry {
        self.find("tokyo-night")
            .or_else(|| self.entries.first())
            .expect("at least one built-in theme")
    }

    pub(crate) fn label(&self, name: &str) -> String {
        self.find(name)
            .map(|e| e.label.clone())
            .unwrap_or_else(|| name.to_string())
    }

    /// Next/previous theme key in cycle order. An unknown/empty current
    /// value starts from the default theme (first on `+`, last on `-`).
    pub(crate) fn next_key(&self, current: &str, delta: i32) -> String {
        if self.entries.is_empty() {
            return "tokyo-night".to_string();
        }
        let n = self.entries.len() as i32;
        let found = self
            .find(current)
            .and_then(|e| self.entries.iter().position(|x| x.key == e.key));
        let idx = match found {
            Some(i) => (i as i32 + delta).rem_euclid(n),
            None if delta >= 0 => 0,
            None => n - 1,
        } as usize;
        self.entries[idx].key.clone()
    }
}

/// Marker for a palette slot, converted to the live [`Color`] wherever a
/// `Style::fg`/`bg` (or `impl Into<Color>`) expects a colour. Keeping the
/// existing `TEXT`/`ACCENT`/… names lets every screen stay palette-agnostic
/// while the actual values come from the active theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ThemeColor(u8);

pub(super) static BG: ThemeColor = ThemeColor(0);
pub(super) static MANTLE: ThemeColor = ThemeColor(1);
pub(super) static PANEL: ThemeColor = ThemeColor(2);
pub(super) static SURFACE: ThemeColor = ThemeColor(3);
pub(super) static BORDER: ThemeColor = ThemeColor(4);
pub(super) static TEXT: ThemeColor = ThemeColor(5);
pub(super) static SUBTEXT: ThemeColor = ThemeColor(6);
pub(super) static DIM: ThemeColor = ThemeColor(7);
pub(super) static ACCENT: ThemeColor = ThemeColor(8);
pub(super) static ACCENT2: ThemeColor = ThemeColor(9);
pub(super) static GOOD: ThemeColor = ThemeColor(10);
pub(super) static WARN: ThemeColor = ThemeColor(11);
pub(super) static PINK: ThemeColor = ThemeColor(12);
pub(super) static SEL_BG: ThemeColor = ThemeColor(13);

impl ThemeColor {
    fn resolve(self, p: Palette) -> Color {
        match self.0 {
            0 => p.bg,
            1 => p.mantle,
            2 => p.panel,
            3 => p.surface,
            4 => p.border,
            5 => p.text,
            6 => p.subtext,
            7 => p.dim,
            8 => p.accent,
            9 => p.accent2,
            10 => p.good,
            11 => p.warn,
            12 => p.pink,
            13 => p.sel_bg,
            _ => p.text,
        }
    }
}

impl From<ThemeColor> for Color {
    fn from(color: ThemeColor) -> Color {
        color.resolve(active_palette())
    }
}

// ---------- cards ----------

fn base_card(focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused {
            ACCENT.into()
        } else {
            BORDER.into()
        }))
        .padding(Padding::horizontal(1))
        .style(Style::default().bg(PANEL.into()))
}

fn title_style(focused: bool) -> Style {
    Style::default()
        .fg(if focused { TEXT.into() } else { SUBTEXT.into() })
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
                Style::default().fg(DIM.into()),
            )));
        }
    }
    block
}

// ---------- small components ----------

pub(super) fn dim_span(s: impl Into<String>) -> Span<'static> {
    Span::styled(s.into(), Style::default().fg(DIM.into()))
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
        pill("ON", GOOD.into())
    } else {
        Span::styled(
            " OFF ",
            Style::default()
                .fg(SUBTEXT.into())
                .bg(SURFACE.into())
                .add_modifier(Modifier::BOLD),
        )
    }
}

/// Keyboard key badge (` / ` on a raised surface).
pub(super) fn key_chip(key: &str) -> Span<'static> {
    Span::styled(
        format!(" {key} "),
        Style::default()
            .fg(TEXT.into())
            .bg(SURFACE.into())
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
            Style::default()
                .fg(ACCENT2.into())
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(rule, Style::default().fg(BORDER.into())),
    ])
}

/// Left edge marker for the focused/selected list row.
pub(super) fn selection_bar(selected: bool) -> Span<'static> {
    Span::styled(
        if selected { "▌" } else { " " },
        Style::default().fg(ACCENT.into()),
    )
}

/// Filled/track progress bar of `width` cells (knob included).
pub(super) fn progress_bar(ratio: f64, width: usize) -> Vec<Span<'static>> {
    let width = width.max(3);
    let filled = ((ratio.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    let knob_at = filled.min(width - 1);
    vec![
        Span::styled("━".repeat(knob_at), Style::default().fg(ACCENT.into())),
        Span::styled("●", Style::default().fg(ACCENT.into())),
        Span::styled(
            "─".repeat(width - knob_at - 1),
            Style::default().fg(BORDER.into()),
        ),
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
        Style::default()
            .fg(ACCENT2.into())
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(Span::styled(
        truncate_text(title, w),
        Style::default()
            .fg(TEXT.into())
            .add_modifier(Modifier::BOLD),
    )));
    if !hint.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_text(hint, w),
            Style::default().fg(DIM.into()),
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
        Style::default().bg(SEL_BG.into()).fg(TEXT.into())
    } else if current {
        Style::default()
            .fg(GOOD.into())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(TEXT.into())
    }
}

/// Secondary style on a row: brighter while selected so the artist line
/// stays readable on [`SEL_BG`].
pub(super) fn row_secondary_style(selected: bool) -> Style {
    Style::default().fg(if selected { SUBTEXT.into() } else { DIM.into() })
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
    fn builtin_themes_are_valid_and_cycle() {
        let book = ThemeBook::builtins();
        assert_eq!(book.len(), 9);
        assert_eq!(book.default_entry().key, "tokyo-night");
        assert_eq!(book.label("Catppuccin Mocha"), "Catppuccin Mocha");
        assert_eq!(book.label("rose-pine-moon"), "Rosé Pine Moon");
        assert_eq!(book.next_key("tokyo-night", 1), "catppuccin-mocha");
        assert_eq!(book.next_key("tokyo-night", -1), "dracula");
        assert_eq!(book.next_key("dracula", 1), "tokyo-night");
        // Every built-in palette must be usable: distinct foreground and
        // background and all slots resolved to real RGB colours.
        for entry in book.entries() {
            assert_ne!(entry.palette.bg, entry.palette.text, "{}", entry.key);
            assert_ne!(entry.palette.panel, entry.palette.text, "{}", entry.key);
            assert!(matches!(entry.palette.accent, Color::Rgb(..)));
        }
        // ThemeColor handles resolve against any palette.
        assert_eq!(ACCENT.resolve(CATPPUCCIN_MOCHA), CATPPUCCIN_MOCHA.accent);
        assert_eq!(BG.resolve(CATPPUCCIN_LATTE), CATPPUCCIN_LATTE.bg);
        assert_eq!(PINK.resolve(ROSE_PINE), ROSE_PINE.pink);
    }

    #[test]
    fn without_background_resets_only_large_surfaces() {
        let p = CATPPUCCIN_MOCHA.without_background();
        assert_eq!(p.bg, Color::Reset);
        assert_eq!(p.mantle, Color::Reset);
        assert_eq!(p.panel, Color::Reset);
        assert_eq!(p.text, CATPPUCCIN_MOCHA.text);
        assert_eq!(p.accent, CATPPUCCIN_MOCHA.accent);
        assert_eq!(p.sel_bg, CATPPUCCIN_MOCHA.sel_bg);
    }

    #[test]
    fn hex_colors_parse_rgb_rgba_short_and_errors() {
        assert_eq!(
            parse_hex_color("#123456").unwrap(),
            Color::Rgb(0x12, 0x34, 0x56)
        );
        assert_eq!(
            parse_hex_color(" #fff ").unwrap(),
            Color::Rgb(255, 255, 255)
        );
        // Generator output may omit the leading `#`.
        assert_eq!(
            parse_hex_color("123456").unwrap(),
            Color::Rgb(0x12, 0x34, 0x56)
        );
        assert_eq!(
            parse_hex_color("abc").unwrap(),
            Color::Rgb(0xaa, 0xbb, 0xcc)
        );
        assert!(parse_hex_color("#12345").is_err());
        assert!(parse_hex_color("#gggggg").is_err());
        assert!(parse_hex_color("").is_err());
    }

    #[test]
    fn partial_light_theme_inherits_light_base() {
        let mut book = ThemeBook::builtins();
        book.merge_custom(
            "[paper]\nbg = \"#faf8ff\"\ntext = \"#1a1b21\"\n\n\
             [night]\nbg = \"#101010\"\ntext = \"#eeeeee\"\n",
        )
        .unwrap();
        let paper = book.find("paper").unwrap();
        assert_eq!(paper.palette.panel, CATPPUCCIN_LATTE.panel);
        assert_eq!(paper.palette.bg, Color::Rgb(0xfa, 0xf8, 0xff));
        assert_eq!(paper.palette.text, Color::Rgb(0x1a, 0x1b, 0x21));
        // Light text stays readable on the inherited light panel.
        assert!(is_light_color("#faf8ff"));
        let night = book.find("night").unwrap();
        assert_eq!(night.palette.panel, TOKYO_NIGHT.panel);
    }

    #[test]
    fn custom_themes_load_from_multiple_files() {
        let dir = std::env::temp_dir().join(format!("tuitone-themes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("01-plain.toml"),
            "[my-theme]
extends = \"rose-pine\"\nlabel = \"My Theme\"\naccent = \"#123456\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("02-extra.toml"),
            "[solarized]\nbg = \"#002b36\"\ntext = \"#839496\"\n\n\
             [solarized-light]\nextends = \"solarized\"\nbg = \"#fdf6e3\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "not a theme").unwrap();

        let (book, warning) = ThemeBook::load(std::slice::from_ref(&dir));
        assert_eq!(warning, None);
        let my = book.find("My Theme").unwrap();
        assert_eq!(my.key, "my-theme");
        assert_eq!(my.label, "My Theme");
        assert_eq!(my.palette.bg, ROSE_PINE.bg);
        assert_eq!(my.palette.accent, Color::Rgb(0x12, 0x34, 0x56));
        // Unset slots inherit from the base; default base is Tokyo Night.
        let solar = book.find("solarized").unwrap();
        assert_eq!(solar.palette.bg, Color::Rgb(0, 0x2b, 0x36));
        assert_eq!(solar.palette.accent, TOKYO_NIGHT.accent);
        let light = book.find("solarized-light").unwrap();
        assert_eq!(light.palette.bg, Color::Rgb(0xfd, 0xf6, 0xe3));
        assert_eq!(light.palette.text, Color::Rgb(0x83, 0x94, 0x96));
        // Custom themes follow the built-ins in cycle order.
        assert_eq!(book.index_of("tokyo-night"), Some(0));
        assert_eq!(book.next_key("dracula", 1), "my-theme");
        assert_eq!(book.next_key("solarized-light", 1), "tokyo-night");

        // A broken file is reported and skipped without discarding the
        // themes that loaded fine from other files.
        std::fs::write(dir.join("03-bad.toml"), "[broken]\naccent = \"nope\"\n").unwrap();
        let (book2, warning2) = ThemeBook::load(std::slice::from_ref(&dir));
        assert!(warning2.unwrap().contains("03-bad.toml"));
        assert!(book2.find("broken").is_none());
        assert!(book2.find("solarized").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn watcher_hot_reloads_changed_theme_file() {
        let dir = std::env::temp_dir().join(format!("tuitone-themes-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("live.toml"),
            "[live]\nlabel = \"Live\"\naccent = \"#112233\"\n",
        )
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = spawn_watcher(vec![dir.clone()], tx).expect("watcher thread");
        // Rewrite the file as a generator (matugen/pywal) would.
        std::fs::write(
            dir.join("live.toml"),
            "[live]\nlabel = \"Live\"\naccent = \"#445566\"\n",
        )
        .unwrap();
        let msg = tokio::time::timeout(std::time::Duration::from_secs(4), rx.recv())
            .await
            .expect("reload within timeout")
            .expect("reload message");
        assert_eq!(msg.warning, None);
        let live = msg.book.find("live").expect("live theme");
        assert_eq!(live.palette.accent, Color::Rgb(0x44, 0x55, 0x66));
        drop(stop);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_plain_example_parses() {
        let mut book = ThemeBook::builtins();
        book.merge_custom(include_str!("../../examples/themes/plain.toml"))
            .expect("examples/themes/plain.toml must stay valid");
        let my = book.find("my-theme").expect("my-theme");
        assert_eq!(my.label, "My Theme");
        assert_eq!(my.palette.accent, Color::Rgb(0x6c, 0xb6, 0xff));
        let minimal = book.find("minimal").expect("minimal");
        assert_eq!(minimal.label, "Minimal");
        assert_eq!(minimal.palette.accent, Color::Rgb(0xfe, 0x80, 0x19));
        assert_eq!(minimal.palette.bg, GRUVBOX_DARK.bg);
    }

    #[test]
    fn custom_theme_can_override_builtin_and_typos_are_reported() {
        let dir =
            std::env::temp_dir().join(format!("tuitone-themes-override-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("override.toml"),
            "[tokyo-night]\naccent = \"#abcdef\"\n",
        )
        .unwrap();
        let (book, warning) = ThemeBook::load(std::slice::from_ref(&dir));
        assert_eq!(warning, None);
        assert_eq!(book.len(), 9);
        assert_eq!(
            book.find("tokyo-night").unwrap().palette.accent,
            Color::Rgb(0xab, 0xcd, 0xef)
        );
        std::fs::write(dir.join("typo.toml"), "[typo]\naccentt = \"#abcdef\"\n").unwrap();
        let (_, warning) = ThemeBook::load(std::slice::from_ref(&dir));
        assert!(warning.unwrap().contains("unknown field `accentt`"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn section_rule_fits_the_width() {
        let line = section_rule("Playback", 20);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with(" Playback "), "{text}");
        assert_eq!(textwrap::core::display_width(&text), 19);
    }
}
