"""Generate themes/palettes/schemes.json from a tinted-theming/schemes checkout.

Usage: python3 -I generate.py <checkout> <rev> > schemes.json

Reads every base16 scheme and the curated base24 schemes below, validates
them (24 or 16 lower-cased "#rrggbb" colours, a variant that agrees with the
colours, unique ids) and pairs dark and light schemes of one family under a
shared palette id, so that `rot theme light|dark` can switch between them.
"""

import json
import re
import sys
from pathlib import Path

REPOSITORY = "https://github.com/tinted-theming/schemes"

# Well-known base24 schemes that have no base16 counterpart.
BASE24 = [
    "breeze",
    "challenger-deep",
    "cobalt2",
    "dark-plus",
    "elementary",
    "hybrid",
    "jet-brains-darcula",
    "one-half-light",
    "pencil-dark",
    "pencil-light",
    "ubuntu",
    "wombat",
]

# Families whose dark and light schemes are not named <x>-dark/<x>-light.
PAIRS = {
    "catppuccin": ("catppuccin-mocha", "catppuccin-latte"),
    "github": ("github-dark", "github"),
    "one": ("onedark", "one-light"),
    "pencil": ("pencil-dark", "pencil-light"),
    "rose-pine": ("rose-pine", "rose-pine-dawn"),
}

BASE16_KEYS = [f"base0{d}" for d in "0123456789ABCDEF"]
BASE24_KEYS = BASE16_KEYS + [f"base1{d}" for d in "01234567"]
TOP_KEYS = {"system", "name", "author", "variant", "slug", "description", "palette"}
SLUG = re.compile(r"^[a-z0-9][a-z0-9-]*$")
HEX = re.compile(r'^"#([0-9a-fA-F]{6})"$')
SCALAR = re.compile(r'^"((?:[^"\\]|\\.)*)"$')


def fail(path, msg):
    sys.exit(f"generate.py: {path}: {msg}")


def unquote(path, raw):
    raw = raw.strip()
    m = SCALAR.match(raw)
    if m:
        return json.loads('"' + m.group(1) + '"')
    if raw and raw[0] not in "\"'|>&*!%@`{[" and "#" not in raw:
        return raw
    fail(path, f"unsupported YAML value {raw!r}")


def parse(path):
    """The flat YAML subset the scheme files use."""
    top, palette = {}, {}
    block = None
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        stripped = line.strip()
        if not stripped or stripped.startswith("#") or stripped == "---":
            continue
        if line[0] in " \t":
            if block == "palette":
                key, sep, value = stripped.partition(":")
                if not sep:
                    fail(path, f"line {lineno}: expected `baseXX: \"#rrggbb\"`")
                value = value.split(" #", 1)[0].strip()
                m = HEX.match(value)
                if not m:
                    fail(path, f"line {lineno}: {key} is not a \"#rrggbb\" colour: {value!r}")
                if key in palette:
                    fail(path, f"line {lineno}: {key} is defined twice")
                palette[key] = "#" + m.group(1).lower()
            elif block != "description":
                fail(path, f"line {lineno}: unexpected indented line")
            continue
        key, sep, value = line.partition(":")
        if not sep or key not in TOP_KEYS:
            fail(path, f"line {lineno}: unexpected key {key!r}")
        if key in top:
            fail(path, f"line {lineno}: {key} is defined twice")
        value = value.split(" #", 1)[0].strip()
        if key == "palette":
            if value:
                fail(path, f"line {lineno}: palette must be a block")
            block = "palette"
            top[key] = True
        elif key == "description" and value in ("|", ">", "|-", ">-"):
            block = "description"
            top[key] = ""
        else:
            block = None
            top[key] = unquote(path, value)
    return top, palette


def channel(c):
    c /= 255
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def luminance(hex_colour):
    r, g, b = (int(hex_colour[i : i + 2], 16) for i in (1, 3, 5))
    return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)


def load(path, system):
    top, palette = parse(path)
    slug = path.name.rsplit(".", 1)[0]
    if top.get("system") != system:
        fail(path, f"system is {top.get('system')!r}, expected {system!r}")
    if top.get("slug", slug) != slug:
        fail(path, f"slug {top['slug']!r} differs from the file name")
    if not SLUG.match(slug):
        fail(path, f"invalid id {slug!r}")
    keys = BASE16_KEYS if system == "base16" else BASE24_KEYS
    if sorted(palette) != sorted(keys):
        fail(path, f"palette keys are {sorted(palette)}, expected {keys}")
    for field in ("name", "variant"):
        if not isinstance(top.get(field), str) or not top[field].strip():
            fail(path, f"{field} is missing")
    if not isinstance(top.get("author"), str):
        fail(path, "author is missing")
    variant = top["variant"]
    if variant not in ("dark", "light"):
        fail(path, f"variant {variant!r} is neither dark nor light")
    measured = "dark" if luminance(palette["base00"]) < luminance(palette["base05"]) else "light"
    if measured != variant:
        fail(path, f"declared {variant}, but base00 is {'darker' if measured == 'dark' else 'lighter'} than base05")
    return {
        "scheme": slug,
        "name": top["name"].strip(),
        "author": top["author"].strip(),
        "source": system,
        "variant": variant,
        "path": f"{system}/{path.name}",
        "license": "MIT",
        "colors": {k: palette[k] for k in keys},
    }


def families(schemes):
    """Map scheme slug -> palette id."""
    by_slug = {s["scheme"]: s for s in schemes}
    family = {}

    def pair(fid, dark, light):
        for slug, want in ((dark, "dark"), (light, "light")):
            if slug not in by_slug:
                sys.exit(f"generate.py: pair {fid}: scheme {slug} does not exist")
            if by_slug[slug]["variant"] != want:
                sys.exit(f"generate.py: pair {fid}: {slug} is not a {want} scheme")
            if slug in family:
                sys.exit(f"generate.py: {slug} is paired twice ({family[slug]} and {fid})")
            family[slug] = fid

    for fid, (dark, light) in PAIRS.items():
        pair(fid, dark, light)
    for slug, s in sorted(by_slug.items()):
        if slug in family or s["variant"] != "dark":
            continue
        parts = slug.split("-")
        if "dark" in parts:
            i = parts.index("dark")
            light = "-".join(parts[:i] + ["light"] + parts[i + 1 :])
            fid = "-".join(parts[:i] + parts[i + 1 :])
        else:
            light, fid = slug + "-light", slug
        if light in by_slug and light not in family and by_slug[light]["variant"] == "light" and fid:
            pair(fid, slug, light)
    for slug, s in sorted(by_slug.items()):
        if slug in family or s["variant"] != "light" or slug.endswith("-light"):
            continue
        dark = slug + "-dark"
        if dark in by_slug and dark not in family and by_slug[dark]["variant"] == "dark":
            pair(slug, dark, slug)
    for slug in by_slug:
        family.setdefault(slug, slug)
    owners = {}
    for slug, fid in family.items():
        owners.setdefault(fid, []).append(slug)
    for fid, slugs in owners.items():
        if fid in by_slug and fid not in slugs:
            sys.exit(f"generate.py: palette id {fid} of {slugs} is also a scheme of another palette")
        if len(slugs) > 2:
            sys.exit(f"generate.py: palette id {fid} has {len(slugs)} schemes: {slugs}")
    return family


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: generate.py <schemes checkout> <rev>")
    root, rev = Path(sys.argv[1]), sys.argv[2]
    if not re.fullmatch(r"[0-9a-f]{40}", rev):
        sys.exit(f"generate.py: {rev!r} is not a full commit hash")
    schemes = [load(p, "base16") for p in sorted((root / "base16").iterdir()) if p.suffix in (".yaml", ".yml")]
    base16 = {s["scheme"] for s in schemes}
    for slug in BASE24:
        if slug in base16:
            sys.exit(f"generate.py: base24 {slug} has a base16 scheme of the same id")
        candidates = [root / "base24" / f"{slug}.yaml", root / "base24" / f"{slug}.yml"]
        found = [p for p in candidates if p.exists()]
        if not found:
            sys.exit(f"generate.py: base24 scheme {slug} does not exist")
        schemes.append(load(found[0], "base24"))
    family = families(schemes)
    for s in schemes:
        s["id"] = family[s["scheme"]]
    schemes.sort(key=lambda s: (s["id"], s["variant"]))
    out = {
        "source": {
            "repository": REPOSITORY,
            "rev": rev,
            "license": "MIT",
            "licenseFile": "LICENSE.tinted-theming",
        },
        "palettes": [
            {k: s[k] for k in ("id", "scheme", "name", "author", "source", "variant", "path", "license", "colors")}
            for s in schemes
        ],
    }
    lines = ",\n".join("    " + json.dumps(p, ensure_ascii=False) for p in out["palettes"])
    sys.stdout.write('{\n  "source": ' + json.dumps(out["source"]) + ',\n  "palettes": [\n' + lines + "\n  ]\n}\n")


main()
