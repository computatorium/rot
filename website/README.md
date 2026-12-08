# Rot website

One page: the Rot mark, the install command, a desktop screenshot, the
release files with their sizes and SHA-256 checksums, and the manual USB
route. No frameworks, web fonts or build tools; the only script is
click-to-copy, and without it every command and checksum stays selectable.

| File | Purpose |
|---|---|
| `index.html` | The page and its template. Opened directly it is the preview. |
| `style.css` | All styling and motion. |
| `screenshot-desktop.png` | The desktop screenshot, 1600 x 1000 (16:10). A placeholder until a real one replaces it under the same name; update the `alt` text in `index.html` then. |
| `build.sh` | Fills the template from release data. |

## Building

```
website/build.sh --out DIR RELEASE-DIR   # a release site
website/build.sh --out DIR --preview     # placeholders, no release data
```

`RELEASE-DIR` holds `checksums.json` and every file it lists
(`release/build.sh` produces both in `release-out/release`):

```
{ "version": "0.1.0",
  "files": { "<file name>": { "sha256": "<64 hex digits>", "size": <bytes> } } }
```

The site URL is `siteUrl` in `release/release.nix`. The build refuses to run
when `siteUrl` is null or not a plain https URL, when the version differs
from `release.nix`, when any file lacks a SHA-256 or size, when a listed file
is missing from `RELEASE-DIR` or does not match its checksum and size, or
when no `*-pc-x86_64-linux.iso` is listed. It needs `bash`, `jq`,
`nix-instantiate` and `sha256sum`. `DIR` (default `website-out`) is replaced.

`release/build.sh` and `release/publish.sh` call it; the result is served at
the root of `siteUrl`, next to the release files it links to.

## Template slots

Values are written between markers; the text inside is the preview default:

| Slot | Release value |
|---|---|
| `<!--@install-->…<!--/@install-->` | `<siteUrl>/install` |
| `<!--@version-->…<!--/@version-->` | `Rot <version>` |
| `<!--@files-->…<!--/@files-->` | one row per file: link, size, SHA-256 |
| `<!--@iso-->…<!--/@iso-->` | the PC ISO file name |
| `<!--@windows--><!--/@windows-->` | the PowerShell command, when `install.ps1` is released |

## Look

Black, white and greys from `assets/palette.nix` (Rot Minimal), following
the system light or dark setting, with one accent defined in `style.css` as
`oklch(… var(--hue))`; change `--hue` to move it. Motion runs only with
`prefers-reduced-motion: no-preference`; scroll-linked effects only where
`animation-timeline: view()` is supported. Every newer feature degrades to
a complete static page.
