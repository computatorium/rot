#!/usr/bin/env python3
"""Build the Rot-Dark and Rot-Light icon theme overlays.

Runs once, at package build time. For every (context, name) pair in the curated
manifest it looks the icon up in each non-symbolic directory of the matching
Papirus variant, converts the SVG to luminance-preserving grayscale and writes
it under the same directory name in the Rot theme. Other names in the same
Papirus directory that resolve to the same artwork (Papirus' aliases) are kept
as relative symlinks. Artwork that is shared between directories or between
the two themes is written once and linked.

Grayscale is computed in linear light with the BT.709 / sRGB luma weights
(Y = 0.2126 R + 0.7152 G + 0.0722 B) and re-encoded with the sRGB transfer
function, so a colour and its gray have the same luminance; alpha is kept.
Only colour-bearing properties are rewritten (fill, stroke, stop-color,
flood-color, lighting-color, color, solid-color, as XML attributes or CSS
declarations); url(...) references, currentColor, none and inherit are left
alone.

Usage:
  rot-icon-overlay.py --papirus DIR --papirus-version V --manifest FILE \
                      --logo FILE --out DIR --doc DIR
"""

import argparse
import json
import os
import re
import sys
import xml.etree.ElementTree as ET

THEMES = [
    # (name, Papirus variant, comment)
    ("Rot-Dark", "Papirus-Dark", "Rot grayscale icon overlay for dark themes"),
    ("Rot-Light", "Papirus-Light", "Rot grayscale icon overlay for light themes"),
]

# Contexts of the scalable directories that carry Rot's own logo icons.
LOGO_CONTEXTS = {
    "apps": "Applications",
    "places": "Places",
}

PROPERTIES = (
    "fill",
    "stroke",
    "stop-color",
    "flood-color",
    "lighting-color",
    "color",
    "solid-color",
)
_PROP = "|".join(re.escape(p) for p in PROPERTIES)

# fill="..." and friends; not namespaced attributes such as inkscape:color and
# not longer names such as pagecolor.
ATTR_RE = re.compile(r"(?<![-\w:])(" + _PROP + r")(\s*=\s*)([\"'])(.*?)\3", re.S)
# fill:... in style attributes and <style> blocks.
CSS_RE = re.compile(r"(?<![-\w])(" + _PROP + r")(\s*:\s*)([^;}\"'<>]+)")
URL_RE = re.compile(r"url\([^)]*\)")
TOKEN_RE = re.compile(
    r"#(?P<hex>[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{4}|[0-9a-fA-F]{3})(?![0-9A-Za-z_-])"
    r"|(?P<fn>rgba?)\(\s*(?P<args>[^)]*)\)"
    r"|(?<![-\w#])(?P<name>[A-Za-z]+)(?![-\w(])"
)
RASTER_RE = re.compile(r"data:image/(?!svg)[a-z+.-]+", re.I)

# Named colours that occur in icon artwork. Keywords that are not colours
# (none, currentColor, inherit, transparent) are not in the table and are kept.
NAMED = {
    "black": (0, 0, 0),
    "white": (255, 255, 255),
    "red": (255, 0, 0),
    "lime": (0, 255, 0),
    "green": (0, 128, 0),
    "blue": (0, 0, 255),
    "yellow": (255, 255, 0),
    "cyan": (0, 255, 255),
    "aqua": (0, 255, 255),
    "magenta": (255, 0, 255),
    "fuchsia": (255, 0, 255),
    "orange": (255, 165, 0),
    "purple": (128, 0, 128),
    "navy": (0, 0, 128),
    "teal": (0, 128, 128),
    "maroon": (128, 0, 0),
    "olive": (128, 128, 0),
    "silver": (192, 192, 192),
    "gray": (128, 128, 128),
    "grey": (128, 128, 128),
}


class Stats:
    def __init__(self):
        self.converted = 0
        self.linked = 0
        self.unparsed = []
        self.rasters = []


def die(msg):
    print("rot-icon-overlay: " + msg, file=sys.stderr)
    sys.exit(1)


# Colour conversion -----------------------------------------------------------


def _to_linear(c):
    c = c / 255.0
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def _to_srgb(y):
    v = 12.92 * y if y <= 0.0031308 else 1.055 * (y ** (1 / 2.4)) - 0.055
    return max(0, min(255, int(round(v * 255))))


def luma(r, g, b):
    """Gray level (0..255) with the same relative luminance as (r, g, b)."""
    if r == g == b:
        return r
    y = 0.2126 * _to_linear(r) + 0.7152 * _to_linear(g) + 0.0722 * _to_linear(b)
    return _to_srgb(y)


def _hex(v):
    return "#{0:02x}{0:02x}{0:02x}".format(v)


def _channel(s):
    s = s.strip()
    if s.endswith("%"):
        return max(0, min(255, int(round(float(s[:-1]) * 2.55))))
    return max(0, min(255, int(round(float(s)))))


def _convert_token(m, stats, where):
    if m.group("hex"):
        h = m.group("hex")
        if len(h) in (3, 4):
            h = "".join(c * 2 for c in h)
        r, g, b = (int(h[i : i + 2], 16) for i in (0, 2, 4))
        alpha = h[6:8].lower()
        return _hex(luma(r, g, b)) + alpha
    if m.group("fn"):
        parts = [p for p in re.split(r"[\s,/]+", m.group("args").strip()) if p]
        try:
            if len(parts) not in (3, 4):
                raise ValueError(m.group(0))
            v = luma(*(_channel(p) for p in parts[:3]))
        except ValueError:
            stats.unparsed.append("{}: {}".format(where, m.group(0)))
            return m.group(0)
        if len(parts) == 4:
            return "rgba({0},{0},{0},{1})".format(v, parts[3])
        return _hex(v)
    name = m.group("name")
    rgb = NAMED.get(name.lower())
    if rgb is None:
        return name
    return _hex(luma(*rgb))


def convert_value(value, stats, where):
    out = []
    pos = 0
    for u in URL_RE.finditer(value):
        out.append(TOKEN_RE.sub(lambda m: _convert_token(m, stats, where), value[pos : u.start()]))
        out.append(u.group(0))
        pos = u.end()
    out.append(TOKEN_RE.sub(lambda m: _convert_token(m, stats, where), value[pos:]))
    return "".join(out)


def convert_svg(text, stats, where):
    text = ATTR_RE.sub(
        lambda m: m.group(1) + m.group(2) + m.group(3) + convert_value(m.group(4), stats, where) + m.group(3),
        text,
    )
    text = CSS_RE.sub(lambda m: m.group(1) + m.group(2) + convert_value(m.group(3), stats, where), text)
    if RASTER_RE.search(text):
        stats.rasters.append(where)
    try:
        ET.fromstring(text.encode("utf-8"))
    except ET.ParseError as e:
        die("{}: converted SVG is not well-formed: {}".format(where, e))
    return text


# index.theme -------------------------------------------------------------------


def parse_index(path):
    """Return (ordered list of (section, [(key, value)]))."""
    sections = []
    current = None
    with open(path, encoding="utf-8") as f:
        for raw in f:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            if line.startswith("[") and line.endswith("]"):
                current = (line[1:-1], [])
                sections.append(current)
                continue
            if current is None or "=" not in line:
                die("{}: unexpected line: {}".format(path, line))
            k, v = line.split("=", 1)
            current[1].append((k.strip(), v.strip()))
    return sections


def _split_list(v):
    return [d for d in (x.strip() for x in v.split(",")) if d]


# Papirus directory scanning --------------------------------------------------


class DirIndex:
    """Entries of one Papirus directory grouped by the artwork they resolve to."""

    def __init__(self, path):
        self.name_to_real = {}
        self.real_to_names = {}
        with os.scandir(path) as it:
            for e in it:
                if not e.name.endswith(".svg"):
                    continue
                real = os.path.realpath(e.path)
                if not os.path.isfile(real):
                    continue
                self.name_to_real[e.name] = real
                self.real_to_names.setdefault(real, []).append(e.name)
        for names in self.real_to_names.values():
            names.sort()


_dir_cache = {}


def dir_index(path):
    key = os.path.realpath(path)
    if key not in _dir_cache:
        _dir_cache[key] = DirIndex(key)
    return _dir_cache[key]


def _relink(target, link):
    os.symlink(os.path.relpath(target, os.path.dirname(link)), link)


def emit(outdir, real, members, written, stats):
    os.makedirs(outdir, exist_ok=True)
    base = os.path.basename(real)
    primary = base if base in members else members[0]
    primary_path = os.path.join(outdir, primary)
    if not os.path.lexists(primary_path):
        if real in written:
            _relink(written[real], primary_path)
            stats.linked += 1
        else:
            with open(real, encoding="utf-8") as f:
                text = f.read()
            with open(primary_path, "w", encoding="utf-8") as f:
                f.write(convert_svg(text, stats, primary_path))
            written[real] = primary_path
            stats.converted += 1
    for name in members:
        p = os.path.join(outdir, name)
        if not os.path.lexists(p):
            os.symlink(primary, p)
            stats.linked += 1


def build_theme(name, variant, comment, args, manifest, logo_names, logo_text, written, stats):
    src_root = os.path.join(args.papirus, variant)
    out_root = os.path.join(args.out, name)
    sections = parse_index(os.path.join(src_root, "index.theme"))
    head = dict(sections[0][1]) if sections and sections[0][0] == "Icon Theme" else None
    if head is None:
        die("{}/index.theme has no [Icon Theme] section".format(src_root))
    dir_sections = {s: kv for s, kv in sections[1:]}

    found = {ctx: set() for ctx in manifest}
    populated = set()
    for key in ("Directories", "ScaledDirectories"):
        for d in _split_list(head.get(key, "")):
            parts = d.split("/")
            if any("symbolic" in p for p in parts):
                continue
            ctx = parts[-1]
            names = manifest.get(ctx)
            src = os.path.join(src_root, d)
            if not names or not os.path.isdir(src):
                continue
            idx = dir_index(src)
            for icon in names:
                real = idx.name_to_real.get(icon + ".svg")
                if real is None:
                    continue
                found[ctx].add(icon)
                emit(os.path.join(out_root, d), real, idx.real_to_names[real], written, stats)
                populated.add(d)

    missing = ["{}/{}".format(ctx, n) for ctx, names in manifest.items() for n in names if n not in found[ctx]]
    if missing:
        die("{} provides no icon for: {}".format(variant, ", ".join(missing)))

    # Rot's own icons, drawn from the logo, in scalable directories.
    logo_dirs = []
    for ctx, names in logo_names.items():
        if ctx not in LOGO_CONTEXTS:
            die("unsupported logo context: " + ctx)
        d = "scalable/" + ctx
        os.makedirs(os.path.join(out_root, d), exist_ok=True)
        for icon in names:
            with open(os.path.join(out_root, d, icon + ".svg"), "w", encoding="utf-8") as f:
                f.write(logo_text)
        logo_dirs.append(d)

    def keep(key):
        return [d for d in _split_list(head.get(key, "")) if d in populated]

    dirs = keep("Directories") + logo_dirs
    scaled = keep("ScaledDirectories")

    lines = [
        "[Icon Theme]",
        "Name=" + name,
        "Comment=" + comment,
        "Inherits={},hicolor".format(variant),
    ]
    skip = {"Name", "Comment", "Inherits", "Directories", "ScaledDirectories", "Hidden"}
    for k, v in sections[0][1]:
        if k not in skip:
            lines.append("{}={}".format(k, v))
    lines.append("Directories=" + ",".join(dirs))
    if scaled:
        lines.append("ScaledDirectories=" + ",".join(scaled))
    for d in keep("Directories") + scaled:
        if d not in dir_sections:
            die("{}/index.theme has no section for {}".format(src_root, d))
        lines.append("")
        lines.append("[{}]".format(d))
        lines.extend("{}={}".format(k, v) for k, v in dir_sections[d])
    for d in logo_dirs:
        lines += [
            "",
            "[{}]".format(d),
            "Context=" + LOGO_CONTEXTS[d.split("/")[-1]],
            "Size=64",
            "MinSize=8",
            "MaxSize=512",
            "Type=Scalable",
        ]
    with open(os.path.join(out_root, "index.theme"), "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    return sorted(populated)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--papirus", required=True, help="Papirus share/icons directory")
    ap.add_argument("--papirus-version", required=True)
    ap.add_argument("--manifest", required=True, help="JSON from icons.nix")
    ap.add_argument("--logo", required=True, help="SVG used for Rot's own icons")
    ap.add_argument("--out", required=True, help="output share/icons directory")
    ap.add_argument("--doc", required=True, help="output documentation directory")
    args = ap.parse_args()

    with open(args.manifest, encoding="utf-8") as f:
        data = json.load(f)
    manifest = data["papirus"]
    logo_names = data["rot"]
    with open(args.logo, encoding="utf-8") as f:
        logo_text = f.read()
    try:
        ET.fromstring(logo_text.encode("utf-8"))
    except ET.ParseError as e:
        die("{}: not well-formed: {}".format(args.logo, e))

    stats = Stats()
    written = {}
    report = []
    for name, variant, comment in THEMES:
        dirs = build_theme(name, variant, comment, args, manifest, logo_names, logo_text, written, stats)
        report.append((name, variant, dirs))

    if stats.unparsed:
        die("colours that could not be converted:\n  " + "\n  ".join(stats.unparsed))

    os.makedirs(args.doc, exist_ok=True)
    total = sum(len(v) for v in manifest.values())
    with open(os.path.join(args.doc, "PROVENANCE"), "w", encoding="utf-8") as f:
        f.write(
            "Rot-Dark and Rot-Light icon themes\n"
            "==================================\n\n"
            "Derived from Papirus icon theme {ver}\n"
            "  https://github.com/PapirusDevelopmentTeam/papirus-icon-theme\n"
            "  Copyright Papirus Development Team, licensed GPL-3.0-only.\n"
            "  The converted icons are distributed under the same licence.\n\n"
            "Transformation: each listed icon's SVG colours were replaced by the\n"
            "gray of equal relative luminance (BT.709 weights in linear light,\n"
            "sRGB transfer function); geometry, opacity and alpha are unchanged.\n"
            "Aliases are kept as symlinks. Nothing else in Papirus is altered;\n"
            "unlisted icons are inherited from Papirus unchanged.\n\n"
            "The icons named {logo} are drawn from the Rot logo\n"
            "(CC-BY-SA-4.0, see rot-branding).\n\n"
            "Curated names: {total}; SVG files converted: {conv}; links: {links}.\n".format(
                ver=args.papirus_version,
                logo=", ".join(sorted({n for v in logo_names.values() for n in v})),
                total=total,
                conv=stats.converted,
                links=stats.linked,
            )
        )
        if stats.rasters:
            f.write("\nFiles that embed raster images (left as they are):\n")
            f.writelines("  {}\n".format(os.path.relpath(p, args.out)) for p in stats.rasters)
        for name, variant, dirs in report:
            f.write("\n{} (from {}) directories:\n".format(name, variant))
            f.writelines("  {}\n".format(d) for d in dirs)

    for p in stats.rasters:
        print("rot-icon-overlay: warning: {} embeds a raster image; it keeps its colours".format(p), file=sys.stderr)
    print(
        "rot-icon-overlay: {} names, {} files converted, {} links".format(total, stats.converted, stats.linked),
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
