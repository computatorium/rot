# Making a Rot release

A release is a Git commit of this repository with a complete `flake.lock`,
installer images built from that commit, Rot's own store paths in Rot's
binary cache, and a tag (and optionally a branch) that installed hosts
follow. The scripts in `release/` do each step and refuse to continue when
something is missing.

## Generated metadata

These files are produced by tools, never written by hand.

| What | State | How to produce it |
|---|---|---|
| `flake.lock` | not yet generated | `nix flake lock` in the repository root (run by `release/prepare.sh`). It locks the revisions pinned in `flake.nix`: `nixpkgs` at `dd3cfcafd3168dacca0c76edcb40f60247041ade` (nixos-26.11) and `apple-silicon` at `63771ad9cbd476931681191c1b93cd9a8a497dc0` with `nixpkgs` following. |
| `pkgs/rot/Cargo.lock` | present | Regenerate after changing dependencies in `Cargo.toml`: `cd pkgs/rot && cargo generate-lockfile`. The package reads it with `cargoLock.lockFile`; there is no separate vendor hash. |
| `release/release.nix` `version`, `flakeUrl` | `flakeUrl = null` | `release/prepare.sh VERSION FLAKE-URL`. Installer images refuse to build while `flakeUrl` is null. |
| `release/release.nix` `cache` | empty | Edit by hand once a cache exists (below). |
| Host lock seeds | built in | The installer's `/etc/rot/catalog.json` carries the revision, NAR hash and modification time of Rot and its inputs (`lib.sourceInfo`); rot-install seeds each host's `flake.lock` from it. Nothing to do, but images must be built from a clean commit. |
| `manifest.json`, `SHA256SUMS` | built | `nix build .#release-manifest` (run by `release/build.sh`). |

Host lock seeds use the NAR hash of the source tree the image was built
from. A host later fetches the same commit from `flakeUrl`; the hashes agree
only if the repository uses no `export-ignore` or `export-subst` in
`.gitattributes` and no Git submodules. Keep it that way.

## Binary cache and signing key

Rot reuses cache.nixos.org for everything Nixpkgs builds. Rot's cache holds
what only Rot builds: its packages and theme trees, configuration files of
the reference hosts, and for Apple Silicon the Asahi kernel, m1n1 and U-Boot.
Without it, installed Macs build the kernel themselves.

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
release/prepare.sh 0.1.0 github:<owner>/<repo>/<branch>
git diff
git commit -m "Release 0.1.0" release/release.nix flake.lock
```

`FLAKE-URL` is what every installed host follows with `rot update`: name the
published repository and the branch (or tag) of this release line. The
script validates both values, edits `release/release.nix`, and runs
`nix flake lock`.

### 2. Build

```
release/build.sh all           # or: pc, apple
```

The script requires a committed tree (untracked files are ignored) and a
`flakeUrl`, and builds per system into `release-out/<system>/`:
`installer` (the ISO), `system` (the installer's NixOS system), `host` (the
reference host `pc` or `macbook-pro-m1`) and `manifest`.

The Apple image and host build on `aarch64-linux`: on an ARM64 machine, or
from x86-64 through a remote builder (`release/builders.nix`). Building with
QEMU emulation works but takes many hours for the kernel.

`manifest/manifest.json` records the version, `flakeUrl`, revision and NAR
hash of Rot and of its `nixpkgs` and `apple-silicon` inputs, and for each
image its file name, size and SHA-256. `manifest/SHA256SUMS` is in
`sha256sum -c` format; both are computed from the built files.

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
export ROT_RELEASE_DEST='<rsync destination, e.g. <host>:<directory>>'
export ROT_RELEASE_REMOTE=<git remote name>
export ROT_RELEASE_BRANCH=<branch named in flakeUrl>    # optional
release/publish.sh --dry-run release-out
release/publish.sh release-out
```

| Variable | Meaning |
|---|---|
| `ROT_CACHE_URL` | Store URI that `nix copy --to` uploads to. It may differ from the public URL in `release.nix` (for example an S3 bucket behind an HTTPS endpoint). |
| `ROT_CACHE_SIGNING_KEY` | File with the secret key. Its public half must be in `cache.trustedPublicKeys`, or the script stops. |
| `ROT_RELEASE_DEST` | Where images, `manifest.json` and `SHA256SUMS` go; a directory named after the version is created there. |
| `ROT_RELEASE_REMOTE` | Git remote that receives the tag `v<version>`. |
| `ROT_RELEASE_BRANCH` | Optional branch on that remote that is fast-forwarded to the release commit. Set it when `flakeUrl` follows a branch. |
| `ROT_UPSTREAM_CACHE` | Optional; paths available there are not signed with Rot's key. Default `https://cache.nixos.org`. |

`publish.sh` works in this order and stops at the first failure:

1. Verifies every manifest's checksums, that all manifests describe the
   same release, that they were built from `HEAD`, and that the tag does
   not exist yet. Merges them into one `manifest.json` and `SHA256SUMS`.
2. Lists the closures of the installer systems and reference hosts, drops
   what the upstream cache already has, signs the rest with
   `nix store sign` and uploads it with `nix copy`. Signing local store
   paths needs a trusted Nix user (root, or a member of `trusted-users`).
   `nix copy` always copies complete closures, so the Rot cache also
   receives the upstream dependencies of Rot-built paths that it does not
   hold yet (with their upstream signatures). The first release therefore
   uploads much of the closure; later releases upload only new paths.
3. Copies the images, `manifest.json` and `SHA256SUMS` to
   `$ROT_RELEASE_DEST/<version>/`.
4. Creates the annotated tag `v<version>`, pushes it, and fast-forwards
   `ROT_RELEASE_BRANCH` if set.

The reference moves last, so hosts that follow it never see a release whose
cache paths or images are missing. If a step fails, fix the cause and run
the script again; uploads are idempotent and the tag is created only at the
end.

### What is never published

- Apple's peripheral firmware. Rot loads it from each Mac's ESP at boot
  (`hardware.asahi.peripheralFirmwareDirectory = null`), so it is in no
  closure and no image. `publish.sh` refuses to continue if any path or
  file name looks like it (`asahi-peripheral-firmware`, `firmware.cpio`,
  `vendorfw`).
- Unfree software that may not be redistributed. The reference hosts
  contain none; do not add such packages to them.
- Signing keys, passwords and host configurations of real machines.
