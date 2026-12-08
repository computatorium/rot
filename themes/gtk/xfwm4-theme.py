#!/usr/bin/env python3
"""Write a small xfwm4 window-border theme from Rot palette colours.

Usage: xfwm4-theme.py OUTDIR COLORS.json

COLORS.json holds the palette of one theme/mode (background, text, focused,
unfocused, separator, surface, muted, selection, selectionText).

The theme has 1 px borders, a flat 24 px title bar with a 1 px top edge in the
border colour, and 8x8 monochrome button glyphs. Every image is an XPM with
literal colours, so xfwm4 needs no extra image loaders. Inactive windows use
the unfocused border colour and muted glyphs; the title text colour changes as
well, so focus is never signalled by colour alone.
"""

import json
import os
import sys

TITLE_HEIGHT = 24
BUTTON_WIDTH = 22

GLYPHS = {
    "close": [
        "#......#",
        "##....##",
        ".##..##.",
        "..####..",
        "..####..",
        ".##..##.",
        "##....##",
        "#......#",
    ],
    "maximize": [
        "########",
        "########",
        "#......#",
        "#......#",
        "#......#",
        "#......#",
        "#......#",
        "########",
    ],
    "maximize-toggled": [
        "..######",
        "..######",
        "..#....#",
        "######.#",
        "######.#",
        "#....###",
        "#....#..",
        "######..",
    ],
    "hide": [
        "........",
        "........",
        "........",
        "........",
        "........",
        "........",
        "########",
        "########",
    ],
    "menu": [
        "........",
        "########",
        "........",
        "########",
        "........",
        "########",
        "........",
        "........",
    ],
    "shade": [
        "........",
        "...##...",
        "..####..",
        ".##..##.",
        "##....##",
        "#......#",
        "........",
        "........",
    ],
    "shade-toggled": [
        "........",
        "#......#",
        "##....##",
        ".##..##.",
        "..####..",
        "...##...",
        "........",
        "........",
    ],
    "stick": [
        "........",
        "..####..",
        ".#....#.",
        ".#....#.",
        ".#....#.",
        ".#....#.",
        "..####..",
        "........",
    ],
    "stick-toggled": [
        "........",
        "..####..",
        ".######.",
        ".######.",
        ".######.",
        ".######.",
        "..####..",
        "........",
    ],
}


def write_xpm(path, rows, palette):
    """rows: list of strings using the keys of palette ({char: '#rrggbb'})."""
    height = len(rows)
    width = len(rows[0])
    if any(len(r) != width for r in rows):
        raise ValueError(f"{path}: ragged image")
    used = sorted({c for r in rows for c in r})
    for c in used:
        if c not in palette:
            raise ValueError(f"{path}: no colour for pixel key {c!r}")
    name = os.path.basename(path).replace("-", "_").replace(".", "_")
    lines = [
        "/* XPM */",
        f"static char * {name}[] = {{",
        f'"{width} {height} {len(used)} 1",',
    ]
    lines += [f'"{c} c {palette[c]}",' for c in used]
    lines += [f'"{r}",' for r in rows[:-1]] + [f'"{rows[-1]}"', "};", ""]
    with open(path, "w", encoding="ascii") as f:
        f.write("\n".join(lines))


def solid(width, height, key):
    return [key * width for _ in range(height)]


def title_strip(width):
    # Top edge in the border colour, then title background.
    return ["b" * width] + ["t" * width for _ in range(TITLE_HEIGHT - 1)]


def button(glyph):
    rows = [list(r) for r in title_strip(BUTTON_WIDTH)]
    gh = len(glyph)
    gw = len(glyph[0])
    top = 1 + (TITLE_HEIGHT - 1 - gh) // 2
    left = (BUTTON_WIDTH - gw) // 2
    for y, line in enumerate(glyph):
        for x, px in enumerate(line):
            if px == "#":
                rows[top + y][left + x] = "g"
    return ["".join(r) for r in rows]


def button_background(rows, key):
    # Replace the title background under a button with a state colour.
    return [rows[0]] + [r.replace("t", key) for r in rows[1:]]


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: xfwm4-theme.py OUTDIR COLORS.json")
    outdir, colors_path = sys.argv[1], sys.argv[2]
    with open(colors_path, encoding="utf-8") as f:
        c = json.load(f)
    os.makedirs(outdir, exist_ok=True)

    states = {
        # name: (border, title bg, glyph, state bg or None)
        "active": (c["focused"], c["background"], c["text"], None),
        "inactive": (c["unfocused"], c["background"], c["muted"], None),
        "prelight": (c["focused"], c["background"], c["selectionText"], c["selection"]),
        "pressed": (c["focused"], c["background"], c["background"], c["focused"]),
    }

    for focus in ("active", "inactive"):
        border, title_bg, _, _ = states[focus]
        pal = {"b": border, "t": title_bg}
        for i in range(1, 6):
            write_xpm(os.path.join(outdir, f"title-{i}-{focus}.xpm"), title_strip(1), pal)
            write_xpm(os.path.join(outdir, f"top-{i}-{focus}.xpm"), solid(1, 1, "b"), pal)
        for corner in ("top-left", "top-right"):
            write_xpm(os.path.join(outdir, f"{corner}-{focus}.xpm"), solid(1, TITLE_HEIGHT, "b"), pal)
        for part in ("left", "right", "bottom", "bottom-left", "bottom-right"):
            write_xpm(os.path.join(outdir, f"{part}-{focus}.xpm"), solid(1, 1, "b"), pal)

    for name, glyph in GLYPHS.items():
        base, toggled = (name[: -len("-toggled")], True) if name.endswith("-toggled") else (name, False)
        for state, (border, title_bg, fg, state_bg) in states.items():
            rows = button(glyph)
            pal = {"b": border, "t": title_bg, "g": fg}
            if state_bg is not None:
                rows = button_background(rows, "s")
                pal["s"] = state_bg
            prefix = f"{base}-toggled" if toggled else base
            write_xpm(os.path.join(outdir, f"{prefix}-{state}.xpm"), rows, pal)

    themerc = f"""# Rot xfwm4 theme, generated from assets/palette.nix
active_text_color={c["text"]}
inactive_text_color={c["muted"]}
active_text_shadow_color={c["background"]}
inactive_text_shadow_color={c["background"]}
active_border_color={c["focused"]}
inactive_border_color={c["unfocused"]}
button_offset=0
button_spacing=0
full_width_title=true
maximized_offset=0
show_app_icon=false
title_alignment=center
title_horizontal_offset=0
title_shadow_active=false
title_shadow_inactive=false
title_vertical_offset_active=0
title_vertical_offset_inactive=0
"""
    with open(os.path.join(outdir, "themerc"), "w", encoding="utf-8") as f:
        f.write(themerc)


if __name__ == "__main__":
    main()
