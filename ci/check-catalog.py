#!/usr/bin/env python3
"""Check every package in arch/catalog.toml exists in the repositories of
each platform it targets. Downloads repository databases (read-only) into a
cache directory; AUR names are checked against the AUR RPC.

usage: ci/check-catalog.py [--cache DIR] [--no-aur]
"""
import argparse, json, os, sys, tarfile, tomllib, urllib.parse, urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ARCH_MIRROR = "https://geo.mirror.pkgbuild.com/{repo}/os/x86_64/{repo}.db"
DBS = {
    "pc": [ARCH_MIRROR.format(repo=r) for r in ("core", "extra", "multilib")],
    "arm64": [f"http://mirror.archlinuxarm.org/aarch64/{r}/{r}.db" for r in ("core", "extra", "alarm")],
}
DBS["apple-silicon"] = DBS["arm64"] + [
    "https://github.com/asahi-alarm/asahi-alarm/releases/download/aarch64/asahi-alarm.db"
]


def names(url, cache):
    path = os.path.join(cache, urllib.parse.quote(url, safe=""))
    if not os.path.exists(path):
        urllib.request.urlretrieve(url, path)
    out, groups = set(), set()
    with tarfile.open(path) as t:
        for m in t.getmembers():
            if m.name.endswith("/desc"):
                lines = t.extractfile(m).read().decode().split("\n")
                key = None
                for line in lines:
                    if line.startswith("%"):
                        key = line
                    elif line and key == "%NAME%":
                        out.add(line)
                    elif line and key == "%GROUPS%":
                        groups.add(line)
                    elif line and key == "%PROVIDES%":
                        out.add(line.split("=")[0])
    return out, groups


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", default=os.path.join(ROOT, "target", "repo-cache"))
    ap.add_argument("--no-aur", action="store_true")
    a = ap.parse_args()
    os.makedirs(a.cache, exist_ok=True)
    cat = tomllib.load(open(os.path.join(ROOT, "arch", "catalog.toml"), "rb"))
    avail = {}
    for plat, urls in DBS.items():
        n, g = set(), set()
        for u in urls:
            x, y = names(u, a.cache)
            n |= x
            g |= y
        avail[plat] = n | g
    rot_pkgs = set()
    for d in os.listdir(os.path.join(ROOT, "arch", "pkgbuilds")):
        rot_pkgs |= {d}
    errors, aur = [], set()
    for kind in ("group", "desktop"):
        for item in cat.get(kind, []):
            plats = item.get("platforms") or list(DBS)
            for p in plats:
                only = item.get("only", {})
                for pkg in item.get("packages", []) + item.get("external", []) + item.get("headers", []):
                    if pkg in only and p not in only[pkg]:
                        continue
                    if pkg not in avail[p]:
                        errors.append(f"{kind} {item['id']}: {pkg} not in {p} repositories")
            for pkg in item.get("rot", []):
                if pkg not in rot_pkgs and not any(pkg.startswith(r) for r in rot_pkgs):
                    errors.append(f"{kind} {item['id']}: {pkg} has no PKGBUILD in arch/pkgbuilds")
            aur |= set(item.get("aur", []))
    if aur and not a.no_aur:
        q = "&".join("arg[]=" + urllib.parse.quote(n) for n in sorted(aur))
        r = json.load(urllib.request.urlopen("https://aur.archlinux.org/rpc/v5/info?" + q))
        found = {x["Name"] for x in r["results"]}
        errors += [f"AUR package {n} does not exist" for n in sorted(aur - found)]
    for e in errors:
        print(e)
    print(f"{len(errors)} problem(s)", file=sys.stderr)
    sys.exit(1 if errors else 0)


main()
