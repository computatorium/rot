# Rot website

One page: the Rot mark, the install command, a link to the virtual machine
route, a desktop screenshot, the release files with their sizes and SHA-256
checksums, and the manual USB route. Plain PHP, no frameworks, web fonts or build tools; the only script
is click-to-copy, and without it every command and checksum stays
selectable.

A release build is one folder that goes onto any PHP host as it is: drag it
into the folder the host serves, at the top or in a subfolder. There is
nothing to set up. Every request works out the site's own address (http or
https, host name, subfolder), so the page shows the right command and
`/install` serves the installer with the right addresses in it.

| File | Purpose |
|---|---|
| `index.php` | The page, rendered from `checksums.json`. |
| `install/index.php` | `GET /install`: the bootstrap template (`install/install.sh`) with this site's addresses filled in, as `text/plain`, never cached. |
| `rot.php` | What both share: the site's address, the release data, where each file is downloaded from, optional settings. |
| `config.example.php` | Optional settings, all commented out. |
| `.htaccess` | Optional, Apache: MIME types for `.iso`, `.zip`, `.json`. |
| `style.css` | All styling and motion. |
| `screenshot-desktop.png` | The desktop screenshot, 1600 x 1000 (16:10). A placeholder until a real one replaces it under the same name; update the `alt` text in `index.php` then. |
| `build.sh` | Assembles the folder from a release. |

## Building

```
website/build.sh --out DIR RELEASE-DIR                 # the site of a release
website/build.sh --out DIR --with-images RELEASE-DIR   # the same, holding the images
website/build.sh --out DIR --preview                   # no release data, placeholders
```

`RELEASE-DIR` is `release-out/release` from `release/build.sh`, which calls
this script: `checksums.json`, every file it lists, and `install`, the
bootstrap template. The build checks the version against
`release/release.nix` and every name, size and SHA-256, and copies the
small files (`installer_data.json`) into the site; the `.iso`, `.zip` and
`.qcow2` images only with `--with-images`. It needs `bash`, `jq`, `nix-instantiate`
and `sha256sum`. `DIR` (default `website-out`) is replaced.

The site's `checksums.json` gains `downloads`: the GitHub release of this
version, `https://github.com/<owner>/<repo>/releases/download/v<version>`,
from `flakeUrl` (`github:<owner>/<repo>[/<ref>]`) in `release/release.nix`,
and `docs`, the documentation at that release's tag, which the page links
for the virtual machine route (`docs/vm.md`). With another kind of
`flakeUrl` the build needs `--with-images`.

## Where files are downloaded from

For each release file the page and the installer use the copy next to
`index.php` when it is there with the right size (a half-finished upload
does not count), and the GitHub release otherwise. A host that limits
uploads or bandwidth serves only the page and the installer; uploading the
images later moves their downloads to the site without any change. The
installer downloads only over https: on a site reached over plain http it
takes every file from the GitHub release. Every download is checked against
the SHA-256 built into the installer, wherever it comes from.

## Settings

None are needed. To override one, copy `config.example.php` to `config.php`
next to it:

| Setting | Default |
|---|---|
| `url` | worked out per request: the scheme (`HTTPS`, `X-Forwarded-Proto`, `X-Forwarded-SSL`, port 443), the `Host` header (host-name characters only, otherwise the server name) and the folder `index.php` is in |
| `downloads` | the GitHub release of this version; any https URL of a folder holding the release files |

A wrong value stops the site with a plain message naming the setting.

## Servers

Tested with PHP's built-in server, Apache 2.4 with PHP-FPM (with and
without `.htaccess`) and nginx with PHP-FPM, at the top and in a subfolder.
Any host that runs `index.php` as a folder's index works, PHP 7.4 to 8.5.
`/install` is the folder `install/`: the server answers it with a redirect
to `/install/`, which `curl -L` in the command follows. The release files
are served by the web server itself, never read through PHP; directory
listings never appear because every folder has an `index.php`. PHP errors
are logged, not shown.

The page is `no-cache`, with a Content-Security-Policy that allows only its
own stylesheet, its image and its one inline script (by hash); the
installer is `no-store`. No request value reaches the output without
validation or escaping.

## Look

Black, white and greys from `assets/palette.nix` (Rot Minimal), following
the system light or dark setting, with one accent defined in `style.css` as
`oklch(… var(--hue))`; change `--hue` to move it. Motion runs only with
`prefers-reduced-motion: no-preference`; scroll-linked effects only where
`animation-timeline: view()` is supported. Every newer feature degrades to
a complete static page.
