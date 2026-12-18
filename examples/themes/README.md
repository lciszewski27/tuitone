# tuitone themes

tuitone ships nine built-in palettes (`Tokyo Night` default, `Catppuccin
Mocha`, `Catppuccin Latte`, `Rosé Pine`, `Rosé Pine Moon`, `Rosé Pine Dawn`,
`Gruvbox Dark`, `Nord`, `Dracula`) and loads your own from:

```
~/.config/tuitone/themes/*.toml
```

(On Windows: `%APPDATA%\tuitone\tuitone\themes\`.) Put as many `.toml`
files there as you like; each file can hold one or more `[theme-key]`
tables. A single `~/.config/tuitone/themes.toml` file is also accepted.

Pick a theme in **Settings (`5` or `,`) → Theme**: **Enter** opens the
picker (with palette swatches), **←/→** cycles in place, and the choice is
saved to `[ui] theme = "…"` in `config.toml`. A broken file is skipped with
a warning in the log (`RUST_LOG=tuitone=warn`) instead of blocking startup.

Theme files are hot-reloaded: tuitone watches this folder in the background
and re-applies the palette within a fraction of a second when a generator
(matugen, pywal, wallust, base16) rewrites the file — no restart needed.
Files that are mid-write or invalid keep the last good palette until the
next valid write; adding or removing a theme updates the Settings picker
live.

## Theme format

```toml
[my-theme]              # the table name is the theme key (spaces/_ become -)
label = "My Theme"      # optional display name (defaults from the key)
extends = "tokyo-night" # optional base: any built-in or custom theme key
accent = "#6cb6ff"      # every colour below is optional; omitted = base
```

Colours are `#RRGGBB` or `#RGB` strings. Keys:

| Key | Used for |
| --- | --- |
| `bg` | app background |
| `mantle` | header background |
| `panel` | cards and popups |
| `surface` | chips, key badges, meters |
| `border` | unfocused card borders |
| `text` | primary text |
| `subtext` | secondary text |
| `dim` | hints, metadata, disabled values |
| `accent` | focused borders, selection, progress bar |
| `accent2` | section labels, album/chip highlights |
| `good` | playing state, ON pills, success |
| `warn` | paused state, warnings |
| `pink` | hearts, errors, high spectrum bars |
| `sel_bg` | selected list row background |

## Examples in this folder

- [`plain.toml`](plain.toml) — hand-written full theme, plus a second table
  showing `extends` with only two overridden accents.
- [`generate.py`](generate.py) — **recommended** for pywal, wallust and
  base16: reads the generator's color file and derives light/dark-aware
  panels, borders, dim text and selection color by blending the actual
  background with the foreground/accent, so light schemes really get a
  light UI (no dark ANSI-color panels) and dark schemes stay dark:
  ```sh
  python3 examples/themes/generate.py pywal ~/.cache/wal/colors.json
  python3 examples/themes/generate.py wallust ~/.cache/wallust/colors.json
  python3 examples/themes/generate.py base16 ~/.config/tinty/schemes/mine.yaml
  ```
  Default output is `~/.config/tuitone/themes/<engine>.toml` (override with
  `-o`, `--key`, `--label`). Run it from a pywal/wallust hook and tuitone
  hot-reloads the theme.
- [`pywal.toml`](pywal.toml) — simple pywal template
  (`{background}`, `{color0}`…), light/dark safe (panels follow the
  background instead of a potentially dark ANSI slot). Copy to
  `~/.config/wal/templates/tuitone.toml`, run `wal -R`, then copy
  `~/.cache/wal/tuitone.toml` to `~/.config/tuitone/themes/pywal.toml`.
- [`matugen.toml`](matugen.toml) — Matugen template
  (`{{colors.primary.default.hex}}`…), using Material surface/on-surface
  roles so it follows matugen's mode. Add to `~/.config/matugen/config.toml`:
  ```toml
  [config]

  [templates.tuitone]
  input_path = "/path/to/tuitone/examples/themes/matugen.toml"
  output_path = "~/.config/tuitone/themes/matugen.toml"
  ```
  The `[config]` table is required by matugen. Pick light mode on the CLI:
  `matugen -m light image wallpaper.png` (or `-m smart`); matugen's default
  `-m dark` overrides a `mode` line in the config, so a light wallpaper
  still produces a dark scheme unless `-m light`/`-m smart` is passed.
- [`wallust.toml`](wallust.toml) — simple wallust template
  (`{{background}}`, `{{colorN}}`…), light/dark safe; use `generate.py`
  for derived surfaces.
- [`base16.toml`](base16.toml) — Base16 builder template
  (`{{base00-hex}}`…). Roles follow the scheme's brightness (base00
  background, base01/02 surfaces, base05 text); tuitone accepts hex with or
  without `#`, so both builder styles work.

Each generated file uses its own theme key (`pywal`, `matugen`, `wallust`,
`base16`), so several can live side by side in `~/.config/tuitone/themes/`
and all show up in the Settings picker. A partial custom theme without
`extends` that sets a light `bg` automatically inherits the light
`catppuccin-latte` base instead of the dark default.
