#!/usr/bin/env python3
"""Generate a light/dark-aware tuitone theme from a color generator.

Supported inputs:
  pywal    ~/.cache/wal/colors.json
  wallust  ~/.cache/wallust/colors.json (or any flat/colors JSON)
  base16   a base16 scheme file (.yaml/.toml/.json with base00..base0F)

The generated palette adapts to the background brightness: surfaces,
borders, secondary text and the selection band are derived by blending the
background with the foreground/accent, so light schemes stay light and dark
schemes stay dark.

Usage:
  python3 examples/themes/generate.py pywal ~/.cache/wal/colors.json \
      -o ~/.config/tuitone/themes/pywal.toml
  python3 examples/themes/generate.py wallust ~/.cache/wallust/colors.json
  python3 examples/themes/generate.py base16 ~/.config/tinty/schemes/mine.yaml

tuitone hot-reloads ~/.config/tuitone/themes/, so regenerating the file
updates the UI immediately (if that theme is selected in Settings → Theme).
"""

import argparse
import json
import os
import re
import sys
from pathlib import Path


def parse_color(value):
    if not isinstance(value, str):
        raise ValueError(f"not a color string: {value!r}")
    s = value.strip().strip('"').strip("'")
    if s.startswith("#"):
        s = s[1:]
    if len(s) == 3:
        s = "".join(ch * 2 for ch in s)
    if len(s) != 6 or any(ch not in "0123456789abcdefABCDEF" for ch in s):
        raise ValueError(f"invalid color: {value!r}")
    return (int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16))


def to_hex(rgb):
    return "#%02x%02x%02x" % tuple(max(0, min(255, round(c))) for c in rgb)


def mix(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def luminance(rgb):
    return (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]) / 255.0


def pick(mapping, *names):
    for name in names:
        for key in (name, name.upper()):
            value = mapping.get(key)
            if isinstance(value, str):
                return value
    return None


def load_ansi(path):
    data = json.loads(Path(path).read_text())
    colors = data.get("colors") if isinstance(data.get("colors"), dict) else {}
    special = data.get("special") if isinstance(data.get("special"), dict) else {}
    merged = {}
    for container in (special, colors, data):
        if isinstance(container, dict):
            merged.update({k: v for k, v in container.items() if isinstance(v, str)})
    bg = pick(merged, "background", "color0")
    fg = pick(merged, "foreground", "color7", "color15")
    if not bg or not fg:
        raise ValueError("input has no background/foreground colors")
    fallback = [
        bg, "#cc5555", "#55aa55", "#ccaa55", "#5588cc", "#aa55aa", "#55aaaa", fg,
        "#666666", "#ee7777", "#77dd77", "#eedd77", "#77aaff", "#dd77dd", "#77dddd", "#ffffff",
    ]
    ansi = []
    for i in range(16):
        value = pick(merged, f"color{i}") or fallback[i]
        ansi.append(parse_color(value))
    return {
        "bg": parse_color(bg),
        "fg": parse_color(fg),
        "accent": ansi[4],
        "accent2": ansi[5],
        "good": ansi[2],
        "warn": ansi[3],
        "pink": ansi[1],
    }


def load_base16(path):
    text = Path(path).read_text()
    values = {}
    stripped = text.lstrip()
    if stripped.startswith("{"):
        data = json.loads(text)
        if isinstance(data.get("palette"), dict):
            data = data["palette"]
        for key, value in data.items():
            if isinstance(value, str) and re.fullmatch(r"base0[0-9a-fA-F]", key):
                values[key.lower()] = value
    else:
        for line in text.splitlines():
            m = re.match(
                r'\s*(base0[0-9a-fA-F])\s*[:=]\s*["\']?(#?[0-9a-fA-F]{3,6})["\']?',
                line,
            )
            if m:
                values[m.group(1).lower()] = m.group(2)
    missing = [f"base0{i:x}" for i in (0, 5, 8, 0xa, 0xb, 0xd, 0xe) if f"base0{i:x}" not in values]
    if missing:
        raise ValueError(f"base16 scheme is missing: {', '.join(missing)}")
    get = lambda k: parse_color(values[k])
    return {
        "bg": get("base00"),
        "fg": get("base05"),
        "accent": get("base0d"),
        "accent2": get("base0e"),
        "good": get("base0b"),
        "warn": get("base0a"),
        "pink": get("base08"),
    }


def build_palette(base):
    bg, fg = base["bg"], base["fg"]
    # Surfaces are blended from the actual background toward the foreground,
    # which keeps them lighter than the background on light schemes and
    # darker than it on dark schemes (no hard-coded dark panel colors).
    palette = {
        "bg": bg,
        "mantle": mix(bg, fg, 0.035),
        "panel": mix(bg, fg, 0.06),
        "surface": mix(bg, fg, 0.13),
        "border": mix(bg, fg, 0.24),
        "text": fg,
        "subtext": mix(fg, bg, 0.18),
        "dim": mix(fg, bg, 0.42),
        "accent": base["accent"],
        "accent2": base["accent2"],
        "good": base["good"],
        "warn": base["warn"],
        "pink": base["pink"],
        "sel_bg": mix(mix(bg, base["accent"], 0.20), fg, 0.03),
    }
    return palette


def render_toml(key, label, palette, source):
    lines = [
        f"# Generated by examples/themes/generate.py ({source}).",
        "# Re-run the generator after changing colors; tuitone hot-reloads it.",
        f"[{key}]",
        f'label = "{label}"',
    ]
    for name in (
        "bg", "mantle", "panel", "surface", "border", "text", "subtext",
        "dim", "accent", "accent2", "good", "warn", "pink", "sel_bg",
    ):
        lines.append(f'{name} = "{to_hex(palette[name])}"')
    return "\n".join(lines) + "\n"


def default_output(key):
    root = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config"))
    return root / "tuitone" / "themes" / f"{key}.toml"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("engine", choices=["pywal", "wallust", "base16"])
    parser.add_argument("input", help="pywal/wallust colors.json or a base16 scheme file")
    parser.add_argument("-o", "--output", help="output theme TOML (default: ~/.config/tuitone/themes/<key>.toml)")
    parser.add_argument("--key", help="theme key (default: the engine name)")
    parser.add_argument("--label", help="display name in Settings (default: Pywal/Wallust/Base16)")
    args = parser.parse_args()

    try:
        if args.engine == "base16":
            base = load_base16(args.input)
        else:
            base = load_ansi(args.input)
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    key = args.key or args.engine
    label = args.label or args.engine.capitalize()
    if args.engine == "pywal":
        label = args.label or "Pywal"
    elif args.engine == "base16":
        label = args.label or "Base16"
    out = Path(args.output).expanduser() if args.output else default_output(key)
    out.parent.mkdir(parents=True, exist_ok=True)
    palette = build_palette(base)
    out.write_text(render_toml(key, label, palette, args.engine))
    print(out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
