# Making a Rot release

A release is a Git commit of this repository with a complete `flake.lock`,
the release files built from that commit and served from the site URL,
Rot's own store paths in Rot's binary cache, and a tag (and optionally a
branch) that installed hosts follow. The scripts in `release/` do each step
and refuse to continue when something is missing.

## Release files

Everything is served flat from `siteUrl` (`release/release.nix`):

| File | What it is |
|---|---|
| `install` | The one-command installer, `curl -fsSL <siteUrl>/install \| sh` (installer/bootstrap). It embeds the SHA-256 of every file it downloads. |
| `install.ps1` | The same for Windows, where it writes the PC installer to a USB stick. |
| `rot-<v>-pc-x86_64-linux.iso` | PC installer: USB stick, and the source of the in-place installation. |
| `rot-<v>-apple-silicon-aarch64-linux.zip` | Rot as an OS package for the Asahi installer (below). |
| `installer_data.json` | The Asahi installer's data for that package, offering Rot only. |
| `rot-<v>-apple-silicon-recovery-aarch64-linux.iso` | Recovery media for Apple Silicon Macs (`images/apple-iso.nix`, [recovery.md](recovery.md)); not part of installing. |
| `checksums.json` | `{ "version": …, "files": { "<file>": { "sha256": …, "size": … } } }` for every file above. |
| `index.html`, … | The website, built from `checksums.json` by `website/build.sh`; it prints each file's SHA-256 next to its link. |

`nix build .#release` builds all files but the website into one directory
(`release/default.nix`). The images are checksummed first
(`release/checksums.nix`); the bootstrap scripts are built with those
checksums; `checksums.json` then lists every file including the scripts.
Checksums and sizes are always computed from the built files.

## Generated metadata

These values are produced by tools, never written by hand.

| What | State | How to produce it |
|---|---|---|
| `flake.lock` | not yet generated | `nix flake lock` in the repository root (run by `release/prepare.sh`). It locks the revisions pinned in `flake.nix`: `nixpkgs` at `dd3cfcafd3168dacca0c76edcb40f60247041ade` (nixos-26.11) and `apple-silicon` at `63771ad9cbd476931681191c1b93cd9a8a497dc0` with `nixpkgs` following. |
| `pkgs/rot/Cargo.lock` | present | Regenerate after changing dependencies in `Cargo.toml`: `cd pkgs/rot && cargo generate-lockfile`. The package reads it with `cargoLock.lockFile`; there is no separate vendor hash. |
| `release/release.nix` `version`, `flakeUrl`, `siteUrl` | `flakeUrl`, `siteUrl` null | `release/prepare.sh VERSION FLAKE-URL SITE-URL`. Images refuse to build while `flakeUrl` is null; a release refuses to build or publish while either is null. |
| `release/release.nix` `asahiInstaller` | null | `release/pin-asahi-installer.sh` (below). A release refuses to build or publish while any of its values is null. |
| `release/release.nix` `cache` | empty | Edit by hand once a cache exists (below). |
| Host lock seeds | built in | The catalog in each image (`/etc/rot/catalog.json`) carries the revision, NAR hash and modification time of Rot and its inputs (`lib.sourceInfo`); rot-install seeds each host's `flake.lock` from it. Nothing to do, but images must be built from a clean commit. |
| Partition sizes in `installer_data.json` | built | Computed from the root image when the package is built. |
| `checksums.json` | built | `nix build .#release` (run by `release/build.sh`). |

Host lock seeds use the NAR hash of the source tree the image was built
from. A host later fetches the same commit from `flakeUrl`; the hashes agree
only if the repository uses no `export-ignore` or `export-subst` in
`.gitattributes` and no Git submodules. Keep it that way.

### The Asahi installer pin

The Mac bootstrap downloads one fixed release of the
[Asahi installer](https://github.com/AsahiLinux/asahi-installer) and checks
it against the SHA-256 in `release/release.nix`. Upstream publishes each
release at `https://cdn.asahilinux.org/installer/installer-<version>.tar.gz`
and names the current one in `https://cdn.asahilinux.org/installer/latest`
(the locations its own `scripts/bootstrap-prod.sh` uses). To pin the current
release:

```
release/pin-asahi-installer.sh            # or: release/pin-asahi-installer.sh v0.9.2
git diff release/release.nix
```

The script downloads the tarball, checks that its `version.tag` is the
requested version, and writes `version`, `url` and `sha256`. By hand, the
same values come from:

```
ver=$(curl -fsSL https://cdn.asahilinux.org/installer/latest)
curl -fLO "https://cdn.asahilinux.org/installer/installer-$ver.tar.gz"
tar -xzOf "installer-$ver.tar.gz" ./version.tag     # must print $ver
sha256sum "installer-$ver.tar.gz"
```

Before moving to a new Asahi installer release, read its changes for the
installer data format (`src/osinstall.py`, `src/main.py`) and the firmware
versions it offers, and check `images/apple-silicon/installer-data.nix`.

## Rot for Apple Silicon (the Asahi installer package)

`nix build .#asahi-package` (on `aarch64-linux`) builds
`images/apple-silicon`: a generic Rot system (default desktop and settings,
no machine profile) packaged in the Asahi installer's OS package format.

```
rot-<v>-apple-silicon-aarch64-linux.zip
  esp/       ESP contents: m1n1/boot.bin (stage-2 m1n1, device trees,
             U-Boot), systemd-boot, the kernel, initrd and boot entry
  root.img   ext4 root file system (the system closure, the Rot sources
             for offline evaluation, /etc/nixos)
  rot.icns   boot picker icon
installer_data.json
  one OS, "Rot <v>": an EFI partition (1 GiB, FAT32, peripheral firmware
  and installer data copied in by the Asahi installer) and a root
  partition (the image plus 4 GiB at least, grown to the size the user
  chooses)
```

On the first start the system registers its store, grows its root file
system and runs `rot-install --firstboot` on the console before any
graphical session; setup ends by switching to the configured generation
and starting its desktop. The image's `/etc/nixos` is an ordinary host flake
that setup rewrites.

To try a package on a Mac without publishing it, put the files the
bootstrap downloads in one folder and run the Asahi installer from macOS
the same way the bootstrap does:

```
mkdir -p rot-test/os && cd rot-test
cp <result>/rot-<v>-apple-silicon-aarch64-linux.zip os/
curl -fLO <asahiInstaller.url from release/release.nix>     # check its sha256
mkdir installer && tar -xzf installer-*.tar.gz -C installer
cp <result>/installer_data.json installer/
cd installer && sudo env REPO_BASE="$PWD/.." ./install.sh
```

## Binary cache and signing key

Rot reuses cache.nixos.org for everything Nixpkgs builds. Rot's cache holds
what only Rot builds: its packages and theme trees, configuration files of
the reference hosts and images, and for Apple Silicon the Asahi kernel,
m1n1 and U-Boot. Without it, installed Macs build the kernel themselves.

1. Create the key pair once, on the machine that will sign, and keep the
   secret key off any shared storage:

   ```
   nix key generate-secret --key-name <cache-name>-1 > rot-cache-1.secret
   nix key convert-secret-to-public < rot-cache-1.secret
   ```

   `<cache-name>` is the name you choose for the cache (conventionally its
   host name); the `-1` suffix allows rotating keys later.
2. Put the public key and the cache's public HTTPS URL into
   `release/release.nix`:

   ```nix
   cache = {
     substituters = [ "https://<your cache host>" ];
     trustedPublicKeys = [ "<output of convert-secret-to-public>" ];
   };
   ```

   `modules/base/nix.nix` asserts that a substituter always comes with a
   key. Installed systems trust exactly these keys.

Never add a key that was not produced by these commands.

## Steps

### 1. Prepare

```
release/prepare.sh 0.1.0 github:<owner>/<repo>/<branch> https://<site host>
release/pin-asahi-installer.sh
git diff
git commit -m "Release 0.1.0" release/release.nix flake.lock
```

`FLAKE-URL` is what every installed host follows with `rot update`: name the
published repository and the branch (or tag) of this release line.
`SITE-URL` is where the release files and the website are served, without a
trailing slash; the bootstrap scripts and the website embed it. The script
validates the values, edits `release/release.nix`, and runs
`nix flake lock`.

### 2. Build

```
release/build.sh               # or: release/build.sh --out <dir>
```

The script requires a committed tree (untracked files are ignored), a
`flake.lock` and every release value, and builds into `release-out/`:

| Result | Contents |
|---|---|
| `release/` | every release file and `checksums.json` |
| `site/` | the website for this release (`website/build.sh`) |
| `closures/pc`, `closures/macbook-pro-m1` | the reference hosts |
| `closures/installer-pc`, `closures/installer-apple`, `closures/asahi-package` | the systems inside the images |

The Apple Silicon files build on `aarch64-linux`: on an ARM64 machine, or
from x86-64 through a remote builder (`release/builders.nix`); the PC ISO
builds on `x86_64-linux`. Building with QEMU emulation works but takes many
hours for the kernel.

An image with the offline closure of the reference host
(`rot.installer.offline.enable`, see `images/installer-common.nix`) is not
part of the standard release. To build one for testing:

```
nix build --impure --expr "((builtins.getFlake \"git+file://$PWD\").nixosConfigurations.installer-pc.extendModules { modules = [ { rot.installer.offline.enable = true; } ]; }).config.system.build.isoImage"
```

### 3. Publish

```
export ROT_CACHE_URL='<Nix store URI to upload to, e.g. s3://<bucket>?region=<region>>'
export ROT_CACHE_SIGNING_KEY=/path/to/rot-cache-1.secret
export ROT_RELEASE_DEST='<rsync destination served as siteUrl, e.g. <host>:<directory>>'
export ROT_RELEASE_REMOTE=<git remote name>
export ROT_RELEASE_BRANCH=<branch named in flakeUrl>    # optional
release/publish.sh --dry-run release-out
release/publish.sh release-out
```

| Variable | Meaning |
|---|---|
| `ROT_CACHE_URL` | Store URI that `nix copy --to` uploads to. It may differ from the public URL in `release.nix` (for example an S3 bucket behind an HTTPS endpoint). |
| `ROT_CACHE_SIGNING_KEY` | File with the secret key. Its public half must be in `cache.trustedPublicKeys`, or the script stops. |
| `ROT_RELEASE_DEST` | The directory that `siteUrl` serves. Release files keep their versioned names, so earlier releases' images stay until you remove them. |
| `ROT_RELEASE_REMOTE` | Git remote that receives the tag `v<version>`. |
| `ROT_RELEASE_BRANCH` | Optional branch on that remote that is fast-forwarded to the release commit. Set it when `flakeUrl` follows a branch. |
| `ROT_UPSTREAM_CACHE` | Optional; paths available there are not signed with Rot's key. Default `https://cache.nixos.org`. |

`publish.sh` refuses to run while `flakeUrl`, `siteUrl` or a value of
`asahiInstaller` is null, and works in this order, stopping at the first
failure:

1. Verifies that `release-out/release` and every closure are exactly what
   `HEAD` evaluates to, that `checksums.json` matches every file and lists
   all of them, and that the tag does not exist yet. Builds the website
   from the release files.
2. Lists the closures, drops what the upstream cache already has, signs
   the rest with `nix store sign` and uploads it with `nix copy`. Signing
   local store paths needs a trusted Nix user (root, or a member of
   `trusted-users`). `nix copy` always copies complete closures, so the Rot
   cache also receives the upstream dependencies of Rot-built paths that it
   does not hold yet (with their upstream signatures). The first release
   therefore uploads much of the closure; later releases upload only new
   paths.
3. Creates the annotated tag `v<version>` and pushes it, so the commit that
   installed systems lock is on the remote.
4. Copies the images and `installer_data.json` to `$ROT_RELEASE_DEST/`.
5. Copies `install`, `install.ps1`, `checksums.json` and the website. Until
   this step, the site still serves the previous release's scripts, which
   download only the previous release's files.
6. Fast-forwards `ROT_RELEASE_BRANCH` if set, which moves installed hosts.

If a step fails, fix the cause and run the script again; uploads are
idempotent. A failure after step 3 leaves the tag in place: delete it
locally and on the remote (`git tag -d v<version>`,
`git push <remote> :refs/tags/v<version>`) before running the script again.

### What is never published

- Apple's peripheral firmware. Rot loads it from each Mac's ESP at boot
  (`hardware.asahi.peripheralFirmwareDirectory = null`), and the Asahi
  installer copies it to the ESP from macOS, so it is in no closure, image
  or package. `publish.sh` refuses to continue if any path or file name
  looks like it (`asahi-peripheral-firmware`, `firmware.cpio`, `vendorfw`).
- Unfree software that may not be redistributed. The reference hosts and
  images contain none; do not add such packages to them.
- Signing keys, passwords and host configurations of real machines.
