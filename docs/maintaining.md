# Maintaining Rot: writing an update

Every change reaches installed machines the same way: a commit on the
release branch that hosts follow, with a version and a changelog section.
Within a day, each machine's automatic update locks the new commit, builds
it in the background and offers it at the next restart
([updating.md](updating.md)). This page is the whole path from a change to
that notification. Building and publishing the release files themselves
is in [release.md](release.md).

```
change ─► CHANGELOG.md [Unreleased] ─► bump.sh X.Y.Z ─► CI ─► build.sh ─► publish.sh ─► followed branch
                                                                                              │
                     hosts: rot-update.timer ─► nix flake update rot ─► build ─► next boot ◄──┘
```

## 1. Make the change

Edit, then check what CI checks:

```console
$ nix flake check --no-build --all-systems
$ cd pkgs/rot && cargo clippy --all-targets && cargo test
```

Try it on a real machine before it ships. The host flake builds against
your checkout without touching its lockfile:

```console
$ sudo nixos-rebuild build --flake /etc/nixos#<host> --override-input rot path:$HOME/src/rot
$ nix store diff-closures /run/current-system ./result
$ sudo nixos-rebuild boot --flake /etc/nixos#<host> --override-input rot path:$HOME/src/rot
```

Rules that keep updates safe for everyone:

- An update must evaluate and build on every supported host without the
  user touching their files. Never rename or remove an option or a rot.json
  key in a patch or minor release; deprecate it with `lib.mkRenamedOptionModule`
  or a warning first, and say so in the changelog.
- Never change `system.stateVersion` defaults of existing hosts; it is
  written once into each host's `configuration.nix`.
- Anything that needs a reboot is fine (updates are always staged for the
  next boot); anything that needs the user to act goes into the changelog
  entry, saying exactly what to do.

## 2. Write the changelog entry

`CHANGELOG.md` at the repository root is what users see: `rot update`
prints the sections between their version and the new one, and the
automatic update puts the new version's headline in its notification.
Add your entry under `## [Unreleased]` in the same commit as the change:

```markdown
## [Unreleased]

Laptops sleep and wake reliably, and updates tell you what they bring.

### Added
- `rot update` lists what changed since your version.

### Fixed
- Closing the lid of an M1 MacBook Pro suspends it again.

### Security
- Nixpkgs moved to the 2026-12-17 revision of nixos-26.11.
```

- **Headline**: the first paragraph, one sentence, no Markdown. It is the
  notification text after "Rot X.Y.Z is ready". If several changes land in
  one version, rewrite it so it sums up the release.
- **Sections**: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`,
  `Security` ([Keep a Changelog](https://keepachangelog.com/en/1.1.0/)), one
  line per change, in the words of someone using Rot: what they notice and
  what, if anything, to do. Internal refactors need no entry.
- Keep each section short: `rot update` shows the first 20 lines of all
  new sections together, then points to the file.

## 3. Bump the version

```console
$ release/bump.sh 0.2.0
```

The script:

1. checks that the version is MAJOR.MINOR.PATCH[-PRERELEASE] and newer than
   `version` in `release/release.nix` (equal is allowed for a version's
   first release, before its changelog section exists);
2. writes it into `release/release.nix`;
3. moves the `[Unreleased]` notes into `## [0.2.0] - <today>` and leaves an
   empty `[Unreleased]` above; it refuses when the notes are missing or do
   not start with a headline;
4. runs `nix flake check --no-build --all-systems` (`--no-check` skips it);
5. prints the commands for the next steps and the branch installed machines
   follow. It never commits, tags or pushes.

`release/bump.sh --check` changes nothing and fails unless `CHANGELOG.md`
has a dated section with a headline for the version in
`release/release.nix`. `release/build.sh` and `release/publish.sh` run it
and refuse a version without its section.

Versions:

| Bump | When |
|---|---|
| patch `0.2.1` | fixes, Nixpkgs moves along the same NixOS release |
| minor `0.3.0` | new features, defaults that change what users see |
| major `1.0.0` | a new NixOS release (26.11 → 27.05), or anything that needs users to act |
| pre-release `0.3.0-rc.1` | for testing on a separate branch; never on the branch hosts follow |

### Moving Nixpkgs

`flake.nix` pins one revision of the `nixos-26.11` branch, and every host
follows it through Rot. To ship newer packages and security fixes:

```console
$ git ls-remote https://github.com/NixOS/nixpkgs refs/heads/nixos-26.11
$ $EDITOR flake.nix            # nixpkgs.url = "github:NixOS/nixpkgs/<that revision>"
$ nix flake lock
$ nix flake check --no-build --all-systems
```

Record the new revision and date in the Pins table of
[architecture.md](architecture.md), and review the nixos-apple-silicon pin
against it as described there. Mention the move under `Security` or
`Changed` in the changelog.

## 4. Commit and let CI check it

Installed machines follow `flakeUrl` in `release/release.nix`
(`github:computatorium/rot`, so the repository's default branch; a
reference like `github:computatorium/rot/stable` names another). Every
commit on that branch reaches them at their next automatic update, so it
only ever receives finished releases. Push the release commit to a branch
of its own first:

```console
$ git diff
$ git commit -am "Rot 0.2.0"
$ git push origin HEAD:rot-0.2.0
```

CI checks every pushed commit, starting with the same flake check. Build
and publish only from a commit that passed.

## 5. Build, publish, release

```console
$ release/build.sh
$ release/publish.sh --dry-run release-out
$ release/publish.sh release-out
$ git push origin HEAD:<followed branch>   # from now on installed machines update
```

`publish.sh` verifies the build results and, once `release/release.nix`
names a binary cache, uploads Rot's store paths there, so that machines
download the new system instead of building it. It then prints the two
steps left: creating the GitHub release `v0.2.0` with the installer files,
and uploading the website. Push to the followed branch after the cache
upload and before those two steps. [release.md](release.md) lists the
environment `publish.sh` needs and what each step does.

## 6. What happens on installed machines

Within a day (or a week, for machines set to weekly), each machine's
automatic update locks the new commit, fetches what the binary caches have
and builds the rest in the background, stages it for the next boot and
shows the headline. `rot status` there shows "Rot 0.2.0 is ready". A system
that does not finish booting falls back to the previous generation by
itself, and `rot doctor` reports it.

If a release turns out broken, publish a fixed patch release the same way;
do not move the branch backwards (machines that already took the broken
commit would not go back). Machines whose build failed retry after one,
two, four and then seven days, and every `rot update` by hand tries at
once.
