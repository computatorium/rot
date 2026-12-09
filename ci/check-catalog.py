#!/usr/bin/env python3
"""Check that every package in arch/catalog.toml exists in the repositories
of each platform it targets, and that every AUR name exists.

Repository databases are downloaded read-only into a cache directory.
Type-checked with `mypy --strict`.

usage: ci/check-catalog.py [--cache DIR] [--no-aur]
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import tarfile
import tomllib
import urllib.parse
import urllib.request
from typing import Any

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ARCH = "https://geo.mirror.pkgbuild.com/{0}/os/x86_64/{0}.db"
ALARM = "http://mirror.archlinuxarm.org/aarch64/{0}/{0}.db"
ASAHI = "https://github.com/asahi-alarm/asahi-alarm/releases/download/aarch64/asahi-alarm.db"

DBS: dict[str, list[str]] = {
    "pc": [ARCH.format(r) for r in ("core", "extra", "multilib")],
    "arm64": [ALARM.format(r) for r in ("core", "extra", "alarm")],
}
DBS["apple-silicon"] = DBS["arm64"] + [ASAHI]


def repo_names(url: str, cache: str) -> set[str]:
    """Package names, provides and group names in one repository database."""
    path = os.path.join(cache, urllib.parse.quote(url, safe=""))
    if not os.path.exists(path):
        urllib.request.urlretrieve(url, path)
    out: set[str] = set()
    with tarfile.open(path) as t:
        for m in t.getmembers():
            if not m.name.endswith("/desc"):
                continue
            f = t.extractfile(m)
            if f is None:
                continue
            key = ""
            for line in f.read().decode().split("\n"):
                if line.startswith("%"):
                    key = line
                elif line and key in ("%NAME%", "%GROUPS%"):
                    out.add(line)
                elif line and key == "%PROVIDES%":
                    out.add(line.split("=")[0])
    return out


def aur_missing(names: set[str]) -> set[str]:
    if not names:
        return set()
    query = "&".join("arg[]=" + urllib.parse.quote(n) for n in sorted(names))
    with urllib.request.urlopen("https://aur.archlinux.org/rpc/v5/info?" + query) as r:
        data: dict[str, Any] = json.load(r)
    found = {str(x["Name"]) for x in data["results"]}
    return names - found


def rot_packages() -> set[str]:
    """pkgname entries of every PKGBUILD under arch/pkgbuilds."""
    out: set[str] = set()
    base = os.path.join(ROOT, "arch", "pkgbuilds")
    for d in os.listdir(base):
        with open(os.path.join(base, d, "PKGBUILD")) as f:
            for line in f:
                if line.startswith("pkgname="):
                    out |= set(line.split("=", 1)[1].strip("()\n").split())
    return out


def check(catalog: dict[str, Any], avail: dict[str, set[str]], ours: set[str]) -> tuple[list[str], set[str]]:
    errors: list[str] = []
    aur: set[str] = set()
    for kind in ("group", "desktop"):
        for item in catalog.get(kind, []):
            only: dict[str, list[str]] = item.get("only", {})
            names: list[str] = item.get("packages", []) + item.get("external", []) + item.get("headers", [])
            for plat in item.get("platforms") or list(DBS):
                for pkg in names:
                    if pkg in only and plat not in only[pkg]:
                        continue
                    if pkg not in avail[plat]:
                        errors.append(f"{kind} {item['id']}: {pkg} is not in the {plat} repositories")
            for pkg in item.get("rot", []):
                if pkg not in ours:
                    errors.append(f"{kind} {item['id']}: {pkg} is not built by any PKGBUILD")
            aur |= set(item.get("aur", []))
    return errors, aur


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", default=os.path.join(ROOT, "target", "repo-cache"))
    ap.add_argument("--no-aur", action="store_true")
    args = ap.parse_args()
    cache: str = args.cache
    os.makedirs(cache, exist_ok=True)
    with open(os.path.join(ROOT, "arch", "catalog.toml"), "rb") as f:
        catalog = tomllib.load(f)
    avail: dict[str, set[str]] = {}
    for plat, urls in DBS.items():
        names: set[str] = set()
        for u in urls:
            names |= repo_names(u, cache)
        avail[plat] = names
    errors, aur = check(catalog, avail, rot_packages())
    if not args.no_aur:
        errors += [f"AUR package {n} does not exist" for n in sorted(aur_missing(aur))]
    for e in errors:
        print(e)
    print(f"{len(errors)} problem(s)", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
