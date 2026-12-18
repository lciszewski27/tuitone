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
- [`pywal.toml`](pywal.toml) — pywal template (`{background}`, `{color0}`…).
  Copy it to `~/.config/wal/templates/tuitone.toml`, run `wal -R`, then
  copy `~/.cache/wal/tuitone.toml` to
  `~/.config/tuitone/themes/pywal.toml` (or symlink it).
- [`matugen.toml`](matugen.toml) — Matugen/Tera template
  (`{{colors.primary.default.hex}}`…). Point a `[templates.tuitone]` entry
  in `~/.config/matugen/config.toml` at it, with
  `output_path = "~/.config/tuitone/themes/matugen.toml"`.
- [`wallust.toml`](wallust.toml) — wallust template
  (`{{background}}`, `{{colorN}}`…) rendered to
  `~/.config/tuitone/themes/wallust.toml`.
- [`base16.toml`](base16.toml) — Base16 builder template
  (`{{base00-hex}}`…); adjust `-hex`/`_hex` to your builder.

Each generated file uses its own theme key (`pywal`, `matugen`, `wallust`,
`base16`), so several can live side by side in `~/.config/tuitone/themes/`
and all show up in the Settings picker.
