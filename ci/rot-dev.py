#!/usr/bin/env python3

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tarfile
import time
import tomllib
import urllib.parse
import urllib.request
from collections.abc import Sequence
from pathlib import Path
from typing import Any, NoReturn

ROOT = Path(__file__).resolve().parent.parent
TARGET = ROOT / "target"

class Failure(Exception):
    ...

def die(msg: str) -> NoReturn:
    raise Failure(msg)

def note(msg: str) -> None:
    print(msg, file=sys.stderr)

def warn(msg: str) -> None:
    print(f"rot-dev: warning: {msg}", file=sys.stderr)

def attempt(argv: Sequence[str | Path], *, cwd: Path | None = None, capture: bool = False,
            quiet: bool = False, input_text: str | None = None, env: dict[str, str] | None = None,
            timeout: float | None = None) -> subprocess.CompletedProcess[str]:
    args = [str(a) for a in argv]
    if shutil.which(args[0]) is None and not Path(args[0]).is_file():
        die(f"required program not found: {args[0]}")
    hidden = subprocess.DEVNULL if quiet else None
    try:
        return subprocess.run(args, cwd=cwd, check=False, text=True, input=input_text, timeout=timeout,
                              stdout=subprocess.PIPE if capture else hidden,
                              stderr=subprocess.PIPE if capture else hidden,
                              env={**os.environ, **env} if env else None)
    except OSError as e:
        die(f"could not start {args[0]}: {e}")

def run(argv: Sequence[str | Path], *, cwd: Path | None = None, capture: bool = False,
        input_text: str | None = None, env: dict[str, str] | None = None) -> str:
    args = [str(a) for a in argv]
    r = attempt(args, cwd=cwd, capture=capture, input_text=input_text, env=env)
    if r.returncode != 0:
        detail = (r.stderr or "").strip().splitlines()[-12:] if capture else []
        die(f"`{' '.join(args)}` failed with exit status {r.returncode}" +
            ("\n" + "\n".join(detail) if detail else ""))
    return r.stdout or ""

def remove_tree(path: Path) -> None:
    target = TARGET.resolve()
    if path.is_symlink():
        die(f"refusing to delete symlink {path}")
    resolved = path.resolve()
    if resolved == target or target not in resolved.parents:
        die(f"refusing to delete {path}: not inside {target}")
    if resolved.exists():
        shutil.rmtree(resolved)

@contextlib.contextmanager
def exclusive(name: str) -> Any:
    TARGET.mkdir(exist_ok=True)
    with open(TARGET / f".{name}.lock", "w") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            die(f"another `rot-dev {name}` is running; wait for it to finish")
        yield

def require_unprivileged() -> None:
    if os.geteuid() == 0:
        die("do not run this as root; it builds and tests as your user")

def pkgbuild_var(pkgbuild: Path, name: str) -> str:
    m = re.search(rf"^{name}=(.+)$", pkgbuild.read_text(), re.M)
    if not m:
        die(f"{pkgbuild}: no {name}=")
    return m.group(1).strip().strip("'\"")

def pkg_root(arch: str) -> Path:
    return TARGET / ("pkg" if arch == "x86_64" else f"pkg-{arch}")

def cargo_profile(release: bool) -> str:
    return "dist" if release else "release"

def cross_package_env(arch: str, profile: str) -> tuple[dict[str, str], list[str]]:
    env = cross_env()
    run(["cargo", "build", "--locked", "--release", "-p", "rot", "--bin", "rot"], cwd=ROOT)
    run(["cargo", "build", "--locked", "--profile", profile, "--workspace", "--bins", "--target", CROSS_TRIPLE],
        cwd=ROOT, env=env)
    conf = TARGET / f"makepkg-{arch}.conf"
    conf.write_text(f'source /etc/makepkg.conf\nCARCH="{arch}"\n')
    prebuilt = {"ROT_PREBUILT_DIR": str(TARGET / CROSS_TRIPLE), "ROT_NATIVE_ROT": str(TARGET / "release" / "rot")}
    return prebuilt, ["--config", str(conf), "--nodeps"]

CHECKSUMS = re.compile(r"^(?:ck|md5|sha1|sha224|sha256|sha384|sha512|b2)sums(?:_\w+)?=", re.M)

def with_checksum(pkgbuild: Path, digest: str) -> str:
    text = pkgbuild.read_text()
    if CHECKSUMS.search(text):
        die(f"{pkgbuild}: remove its checksum array; `rot-dev packages` writes the sha256 of the source it builds")
    staged, n = re.subn(r"^(source=\(.*?\))$", rf"\1\nsha256sums=('{digest}')", text, count=1, flags=re.M | re.S)
    if n != 1:
        die(f"{pkgbuild}: no source=(...) line to verify")
    return staged

def cmd_packages(args: argparse.Namespace) -> None:
    require_unprivileged()
    with exclusive("packages"):
        build_packages(args)

BUILD_INFO = "rot-build.json"
RELEASE_CONFIG = ROOT / "ci" / "release.toml"

def release_signer() -> str:
    signer = str(tomllib.loads(RELEASE_CONFIG.read_text()).get("signer", "")).replace(" ", "").upper()
    if not re.fullmatch(r"[0-9A-F]{40}", signer):
        die(f"set `signer` in {RELEASE_CONFIG.relative_to(ROOT)} to the 40-hex-digit fingerprint of the release signing key; "
            "a release build accepts only tags signed by that key")
    return signer

def verify_release_tag(tag: str) -> None:
    signer = release_signer()
    r = attempt(["git", "-C", ROOT, "verify-tag", "--raw", tag], capture=True)
    signers: set[str] = set()
    for line in r.stderr.splitlines():
        fields = line.split()
        if fields[:2] == ["[GNUPG:]", "VALIDSIG"] and len(fields) > 2:
            signers |= {fields[2].upper(), fields[-1].upper()}
    if r.returncode != 0 or signer not in signers:
        die(f"{tag} is not signed by the release key {signer} ({RELEASE_CONFIG.relative_to(ROOT)}): "
            "a release builds only from a tag with a good signature by that key")

def source_ref(release: bool, ver: str, allow_dirty: bool) -> dict[str, str]:
    commit = run(["git", "-C", ROOT, "rev-parse", "HEAD"], capture=True).strip()
    dirty = bool(run(["git", "-C", ROOT, "status", "--porcelain"], capture=True).strip())
    if not release:
        if dirty and not allow_dirty:
            warn("uncommitted changes are not included (packages build from HEAD)")
        note("development build from HEAD: `repo` marks it as such and `publish` refuses it")
        return {"kind": "dev", "ref": "HEAD", "commit": commit}
    tag = f"v{ver}"
    if dirty:
        die("a release build needs a clean working tree")
    verify_release_tag(tag)
    tagged = run(["git", "-C", ROOT, "rev-parse", f"{tag}^{{commit}}"], capture=True).strip()
    if tagged != commit:
        die(f"HEAD is not {tag}: check out the tag to build the release")
    return {"kind": "release", "ref": tag, "commit": commit}

def build_kind(paths: Sequence[Path]) -> str:
    kinds = set()
    for p in paths:
        info = p.parent / BUILD_INFO
        kinds.add(json.loads(info.read_text()).get("kind", "dev") if info.is_file() else "dev")
    return "release" if kinds == {"release"} else "dev"

def build_packages(args: argparse.Namespace) -> None:
    arch = getattr(args, "arch", "x86_64")
    out_root = pkg_root(arch)
    profile = cargo_profile(getattr(args, "release", False))
    env, conf = cross_package_env(arch, profile) if arch == "aarch64" else ({}, [])
    env = {**env, "ROT_CARGO_PROFILE": profile}
    for pkgdir in sorted((ROOT / "arch" / "pkgbuilds").iterdir()):
        pkgbuild = pkgdir / "PKGBUILD"
        if not pkgbuild.is_file():
            continue
        base, ver = pkgbuild_var(pkgbuild, "pkgbase"), pkgbuild_var(pkgbuild, "pkgver")
        work = out_root / pkgdir.name
        remove_tree(work)
        work.mkdir(parents=True)
        source = source_ref(getattr(args, "release", False), ver, getattr(args, "allow_dirty", False))
        tarball = work / f"{base}-{ver}.tar.gz"
        run(["git", "-C", ROOT, "archive", "--format=tar.gz", f"--prefix={base}-{ver}/", "-o", tarball, source["ref"]])
        (work / BUILD_INFO).write_text(json.dumps(source) + "\n")
        (work / "PKGBUILD").write_text(with_checksum(pkgbuild, hashlib.sha256(tarball.read_bytes()).hexdigest()))

        for extra in pkgdir.iterdir():
            if extra.is_file() and extra.name not in ("PKGBUILD", BUILD_INFO):
                shutil.copy2(extra, work / extra.name)
        flags = ["--cleanbuild", "--force", "--clean", *conf] + (["--noconfirm"] if args.noconfirm else []) + \
            (["--nocheck"] if getattr(args, "nocheck", False) else [])
        run(["makepkg", *flags], cwd=work, env=env)
        built = sorted(p.name for p in work.glob("*.pkg.tar.zst"))
        print(f"{pkgdir.name}: {' '.join(built)}")

ARCHES = ("x86_64", "aarch64")
ALARM_MIRROR = "http://mirror.archlinuxarm.org/aarch64"
ALARM_REPOS = ("core", "extra", "alarm")
CROSS_TRIPLE = "aarch64-unknown-linux-gnu"
CROSS_TOOLS = {"cargo", "python", "librsvg", "clang", "pkgconf"}
SYSROOT = TARGET / "sysroot-aarch64"
SYSROOT_CACHE = TARGET / "sysroot-aarch64-cache"

def fetch(url: str, dest: Path, sha256: str | None = None, md5: str | None = None) -> None:
    if dest.is_file():
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    part = dest.with_suffix(dest.suffix + ".part")
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=120) as r, open(part, "wb") as f:
                shutil.copyfileobj(r, f)
            break
        except OSError as e:
            if attempt == 3:
                die(f"could not download {url}: {e}")
            time.sleep(2 * (attempt + 1))
    if sha256 is not None:
        h = hashlib.sha256(part.read_bytes()).hexdigest()
        if h != sha256:
            part.unlink()
            die(f"checksum mismatch for {url}")
    if md5 is not None and hashlib.md5(part.read_bytes()).hexdigest() != md5:
        part.unlink()
        die(f"checksum mismatch for {url}")
    part.rename(dest)

def read_db(path: Path, repo: str) -> dict[str, dict[str, list[str]]]:
    entries: dict[str, dict[str, list[str]]] = {}
    with tarfile.open(path) as t:
        for m in t.getmembers():
            directory, _, leaf = m.name.partition("/")
            f = t.extractfile(m) if leaf in ("desc", "depends") else None
            if f is None:
                continue
            fields = entries.setdefault(directory, {"REPO": [repo]})
            key = ""
            for line in f.read().decode().split("\n"):
                if line.startswith("%") and line.endswith("%"):
                    key = line.strip("%")
                    fields[key] = []
                elif line and key:
                    fields[key].append(line)
    return {fields["NAME"][0]: fields for fields in entries.values() if "NAME" in fields}

def dep_name(spec: str) -> str:
    return re.split(r"[<>=]", spec, maxsplit=1)[0]

def native_roots() -> list[str]:
    text = (ROOT / "arch" / "pkgbuilds" / "rot" / "PKGBUILD").read_text()
    m = re.search(r"^makedepends=\((.*?)\)", text, re.M | re.S)
    if m is None:
        die("PKGBUILD: no makedepends=")
    return sorted(set(m.group(1).split()) - CROSS_TOOLS | {"glibc", "gcc-libs"})

def resolve_closure(roots: Sequence[str], db: dict[str, dict[str, list[str]]]) -> list[str]:
    providers: dict[str, str] = {}
    for name, fields in db.items():
        providers.setdefault(name, name)
        for prov in fields.get("PROVIDES", []):
            providers.setdefault(dep_name(prov), name)
    chosen: list[str] = []
    seen: set[str] = set()
    queue = list(roots)
    while queue:
        want = dep_name(queue.pop())
        found = providers.get(want)
        if found is None:
            die(f"no Arch Linux ARM package provides {want}")
        if found in seen:
            continue
        seen.add(found)
        chosen.append(found)
        queue += db[found].get("DEPENDS", [])
    return sorted(chosen)

def cmd_sysroot(args: argparse.Namespace) -> None:
    require_unprivileged()
    if args.arch != "aarch64":
        die("sysroot is for aarch64 only")
    with exclusive("sysroot"):
        db: dict[str, dict[str, list[str]]] = {}
        for repo in ALARM_REPOS:
            dbfile = SYSROOT_CACHE / f"{repo}.db"
            dbfile.unlink(missing_ok=True)
            fetch(f"{ALARM_MIRROR}/{repo}/{repo}.db", dbfile)
            for name, fields in read_db(dbfile, repo).items():
                db.setdefault(name, fields)
        names = resolve_closure(native_roots(), db)
        remove_tree(SYSROOT)
        SYSROOT.mkdir(parents=True)
        for name in names:
            fields = db[name]
            filename = fields["FILENAME"][0]
            archive = SYSROOT_CACHE / filename
            fetch(f"{ALARM_MIRROR}/{fields['REPO'][0]}/{filename}", archive, fields["SHA256SUM"][0])
            run(["bsdtar", "-xf", archive, "-C", SYSROOT, "--no-same-owner", "--exclude", ".[A-Z]*"])
        for link in ("lib", "bin", "sbin"):
            if not (SYSROOT / link).exists():
                (SYSROOT / link).symlink_to(f"usr/{link}")
        remove_tree(SYSROOT_CACHE)
        print(f"sysroot: {len(names)} packages in {SYSROOT}")

def cross_env() -> dict[str, str]:
    if not (SYSROOT / "usr" / "lib").is_dir():
        die("no aarch64 sysroot: run `ci/rot-dev.py sysroot --arch aarch64` first")
    sysroot = str(SYSROOT)
    lib = f"{sysroot}/usr/lib"
    triple = CROSS_TRIPLE.upper().replace("-", "_")
    return {
        "PKG_CONFIG_ALLOW_CROSS": "1",
        "PKG_CONFIG_SYSROOT_DIR": sysroot,
        "PKG_CONFIG_LIBDIR": f"{lib}/pkgconfig:{sysroot}/usr/share/pkgconfig",
        f"CARGO_TARGET_{triple}_LINKER": "aarch64-linux-gnu-gcc",
        f"CARGO_TARGET_{triple}_RUSTFLAGS": f"-C link-arg=--sysroot={sysroot} -C link-arg=-Wl,-rpath-link,{lib} -C link-arg=-Wl,--allow-shlib-undefined -C link-arg=-Wl,-z,pack-relative-relocs",
        "LD": "aarch64-linux-gnu-ld",
        f"CC_{CROSS_TRIPLE.replace('-', '_')}": "aarch64-linux-gnu-gcc",
        f"CFLAGS_{CROSS_TRIPLE.replace('-', '_')}": f"--sysroot={sysroot}",
        f"BINDGEN_EXTRA_CLANG_ARGS_{CROSS_TRIPLE.replace('-', '_')}": f"--sysroot={sysroot} --target=aarch64-linux-gnu",
    }

KEY_HOME = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share") / "rot-dev" / "gnupg"
KEYRING_DIR = ROOT / "arch" / "keyring"
KEY_UID = "Rot Package Signing <packages@rot.invalid>"

def gpg(*a: str | Path, capture: bool = True, input_text: str | None = None) -> str:
    return run(["gpg", "--homedir", KEY_HOME, "--batch", *a], capture=capture, input_text=input_text)

def keyring_attrs(fpr: str) -> list[str]:
    return ["service", "rot-dev", "purpose", "package-signing", "fingerprint", fpr]

def signing_passphrase(fpr: str) -> str | None:
    if shutil.which("secret-tool") is None:
        return None
    r = attempt(["secret-tool", "lookup", *keyring_attrs(fpr)], capture=True)
    return r.stdout if r.returncode == 0 and r.stdout else None

def sign(key: str, path: Path) -> None:
    secret = signing_passphrase(key)
    loopback = ["--pinentry-mode", "loopback", "--passphrase-fd", "0"] if secret else []
    gpg(*loopback, "--yes", "--detach-sign", "-u", key, "-o", f"{path}.sig", path, input_text=secret)

def managed_fingerprint() -> str:
    out = gpg("--list-secret-keys", "--with-colons", KEY_UID) if KEY_HOME.is_dir() else ""
    fprs = [l.split(":")[9] for l in out.splitlines() if l.startswith("fpr:")]
    if not fprs:
        die("no Rot signing key yet: run `ci/rot-dev.py key init`")
    return fprs[0]

def cmd_key(args: argparse.Namespace) -> None:
    require_unprivileged()
    if args.action == "init":
        if KEY_HOME.is_dir() and any(KEY_HOME.iterdir()):
            die(f"{KEY_HOME} already holds a keyring; refusing to replace the signing key")
        KEY_HOME.mkdir(parents=True, exist_ok=True)
        KEY_HOME.chmod(0o700)

        gpg("--quick-generate-key", KEY_UID, "ed25519", "sign", "2y", capture=False)
        fpr = managed_fingerprint()

        rev = KEY_HOME / "openpgp-revocs.d" / f"{fpr}.rev"
        if not rev.is_file():
            die(f"gpg did not write a revocation certificate ({rev})")
        print(f"created signing key {fpr}\nkeyring: {KEY_HOME}\nrevocation certificate: {rev}")
        note("back up the keyring directory somewhere offline; then run `ci/rot-dev.py key export`")
    elif args.action == "export":
        fpr = managed_fingerprint()
        KEYRING_DIR.mkdir(parents=True, exist_ok=True)
        (KEYRING_DIR / "rot.gpg").write_text(gpg("--armor", "--export", fpr))
        (KEYRING_DIR / "rot-trusted").write_text(f"{fpr}:4:\n")
        (KEYRING_DIR / "rot-revoked").write_text("")
        print(fpr)
        note(f"exported the public key to {KEYRING_DIR} (commit it; rot-keyring packages it)")
    elif args.action == "show":
        fpr = managed_fingerprint()
        print(gpg("--list-keys", fpr).strip())
        print(f"keyring: {KEY_HOME}\nrevocation certificate: {KEY_HOME / 'openpgp-revocs.d' / (fpr + '.rev')}")
    elif args.action == "passwd":
        fpr = managed_fingerprint()
        if signing_passphrase(fpr) is not None:
            die("the signing key already has a passphrase in the login keyring; "
                f"change it with `gpg --homedir {KEY_HOME} --passwd {fpr}` and update the keyring entry")
        secret = secrets.token_urlsafe(32)
        run(["secret-tool", "store", "--label", f"Rot package signing key {fpr}", *keyring_attrs(fpr)],
            input_text=secret)
        if signing_passphrase(fpr) != secret:
            die("the login keyring did not keep the passphrase; the signing key is unchanged")
        gpg("--pinentry-mode", "loopback", "--passphrase-fd", "0", "--passwd", fpr, input_text=secret + "\n")
        gpg("--pinentry-mode", "loopback", "--passphrase-fd", "0", "--clearsign", "-u", fpr, "-o", os.devnull,
            "--yes", Path("/dev/null"), input_text=secret)
        note(f"{fpr} is now protected by a random passphrase kept in the login keyring "
             f"(secret-tool lookup {' '.join(keyring_attrs(fpr))})")
    elif args.action == "extend":
        fpr = managed_fingerprint()
        gpg("--quick-set-expire", fpr, "2y", capture=False)
        note(f"{fpr} now expires in 2 years; run `key export` and rebuild rot-keyring")

def cmd_repo(args: argparse.Namespace) -> None:
    require_unprivileged()
    key = managed_fingerprint()
    pkgs = sorted((TARGET / "pkg").glob("*/*.pkg.tar.zst"))
    if not pkgs:
        die("no packages in target/pkg: run `ci/rot-dev.py packages` first")
    with exclusive("repo"):
        by_arch: dict[str, list[Path]] = {}
        for p in pkgs:
            arch = p.name.rsplit("-", 1)[1].split(".", 1)[0]
            by_arch.setdefault(arch, []).append(p)
        repo_root = TARGET / "repo"
        remove_tree(repo_root)

        arches = [a for a in by_arch if a != "any"] or ["x86_64"]
        for arch in arches:
            out = repo_root / arch
            out.mkdir(parents=True)
            for p in by_arch.get(arch, []) + by_arch.get("any", []):
                dst = out / p.name
                shutil.copy2(p, dst)
                sign(key, dst)
            run(["repo-add", "-q", "--verify", out / "rot.db.tar.gz",
                 *sorted(out.glob("*.pkg.tar.zst"))], env={"GNUPGHOME": str(KEY_HOME)})
            for db in ("rot.db", "rot.files"):
                sign(key, out / f"{db}.tar.gz")
                link = out / f"{db}.sig"
                link.unlink(missing_ok=True)
                link.symlink_to(f"{db}.tar.gz.sig")
        kind = build_kind(pkgs)
        (repo_root / BUILD_INFO).write_text(json.dumps({"kind": kind}) + "\n")
        if kind != "release":
            note("development packages: this repository is for VMs and cannot be published")
        pub = gpg("--armor", "--export", key)
        (repo_root / "rot.asc").write_text(pub)
        print(f"signed repository in {repo_root} for {', '.join(arches)}; public key {repo_root / 'rot.asc'}")
        note(f"clients: pacman-key --add rot.asc && pacman-key --lsign-key {key}")

def cmd_publish(args: argparse.Namespace) -> None:
    require_unprivileged()
    repo_root = TARGET / "repo"
    arches = sorted(d.name for d in repo_root.iterdir() if d.is_dir()) if repo_root.is_dir() else []
    if not arches:
        die("no signed repository: run `ci/rot-dev.py repo` first")
    info = repo_root / BUILD_INFO
    if not info.is_file() or json.loads(info.read_text()).get("kind") != "release":
        die("target/repo holds development packages: build them with `packages --release` from a signed tag")
    for arch in arches:
        d = repo_root / arch
        if not (d / "rot.db.tar.gz.sig").is_file():
            die(f"{d} is not signed (rot.db.tar.gz.sig missing)")
        tag = f"repo-{arch}"
        staging = TARGET / "publish" / arch
        remove_tree(staging)
        staging.mkdir(parents=True)
        for f in sorted(d.iterdir()):
            if ":" in f.name:
                die(f"{f.name}: GitHub release assets cannot contain ':' (package epoch)")
            if f.name != BUILD_INFO:
                shutil.copyfile(f.resolve(), staging / f.name)
        exists = attempt(["gh", "release", "view", tag], cwd=ROOT, capture=True).returncode == 0
        if not exists:
            run(["gh", "release", "create", tag, "--title", f"Rot repository ({arch})",
                 "--notes", "pacman repository; see docs. Assets are replaced on every publish.",
                 "--latest=false"], cwd=ROOT)
        run(["gh", "release", "upload", tag, "--clobber", *sorted(staging.iterdir())], cwd=ROOT)
        print(f"published {tag}: {len(list(staging.iterdir()))} files")
    note("then set `published = true` for the rot repository in arch/catalog.toml")

ISO_VM_MARKER = "ROT_ISO_BUILD_VM"
ISO_DATED = ("iso_label", "iso_version")

def dated(value: str) -> str:
    return f"$(date --date=\"@${{SOURCE_DATE_EPOCH:-$(date +%s)}}\" +'{value}')"

def cmd_iso(args: argparse.Namespace) -> None:
    if os.environ.get(ISO_VM_MARKER) != "1" or os.geteuid() != 0:
        die("the ISO is built only inside the build VM: run `ci/rot-dev.py iso-vm`")
    releng = Path("/usr/share/archiso/configs/releng")
    if not releng.is_dir():
        die("archiso is not installed")
    pkgs = sorted((TARGET / "pkg").glob("*/*.pkg.tar.zst"))
    if not pkgs:
        die("no packages in target/pkg: run `ci/rot-dev.py packages` first (as your user)")
    overlay = tomllib.loads((ROOT / "arch" / "iso" / "overlay.toml").read_text())
    iso = TARGET / "iso"
    profile, repo, work = iso / "profile", iso / "repo", iso / "work"
    for d in (profile, repo, work):
        remove_tree(d)
    shutil.copytree(releng, profile, symlinks=True)
    shutil.copytree(ROOT / "arch" / "iso" / "airootfs", profile / "airootfs", dirs_exist_ok=True, symlinks=True)
    for boot in ("syslinux", "efiboot"):
        shutil.copytree(ROOT / "arch" / "iso" / boot, profile / boot, dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("*.in"))
    repo.mkdir(parents=True)
    release = build_kind(pkgs) == "release"
    if not release:
        note("development packages: the ISO is marked as a development build")
    for p in pkgs:
        shutil.copy2(p, repo)
    run(["repo-add", "-q", repo / "rot.db.tar.gz", *sorted(repo.glob("*.pkg.tar.zst"))])
    with open(profile / "pacman.conf", "a") as f:
        f.write(f"\n[rot]\nSigLevel = Optional TrustAll\nServer = file://{repo}\n")

    shutil.copytree(repo, profile / "airootfs" / "opt" / "rot" / "repo")
    profiledef = profile / "profiledef.sh"
    text = profiledef.read_text()
    for key in ("iso_name", "iso_label", "iso_version", "iso_publisher", "iso_application"):
        value = str(overlay[key]).replace('"', "").replace("'", "")
        if not release and key == "iso_version":
            value += "-dev"
        elif not release and key == "iso_application":
            value += " (development build)"
        line = f'{key}="{dated(value) if key in ISO_DATED else value}"'
        text = re.sub(rf"^{key}=.*$", line.replace("\\", "\\\\"), text, flags=re.M)
    profiledef.write_text(text)
    sshd = profile / "airootfs" / "etc" / "systemd" / "system" / "multi-user.target.wants" / "sshd.service"
    sshd.unlink(missing_ok=True)
    remove_tree(profile / "airootfs" / "etc" / "ssh")
    rot = TARGET / "release" / "rot"
    if not rot.is_file():
        die("target/release/rot is missing: run `cargo build --release -p rot` as your user first")
    run([rot, "theme", "render", ROOT / "arch" / "iso" / "syslinux", "--out", profile / "syslinux"],
        env={"ROT_DATA_DIR": str(ROOT)})
    splash = profile / "syslinux" / "splash"
    run(["rsvg-convert", "-o", profile / "syslinux" / "splash.png", splash.with_suffix(".svg")])
    splash.with_suffix(".svg").unlink()
    with_args: list[str] = []
    for g in overlay.get("extra_groups", []):
        with_args += ["--with", str(g)]
    resolved = run([rot, "catalog", "resolve", str(overlay["profile"]), "--platform", "pc",
                    "--catalog", ROOT / "arch" / "catalog.toml", *with_args], capture=True)
    listing = profile / "packages.x86_64"
    extra = {str(p) for p in overlay.get("extra_packages", [])}
    drop = {str(p) for p in overlay.get("exclude_packages", [])}
    names = (set(listing.read_text().split()) | set(resolved.split()) | extra) - drop
    listing.write_text("\n".join(sorted(names)) + "\n")
    out = Path(args.out).resolve() if args.out else iso / "out"
    run(["mkarchiso", "-v", "-w", work, "-o", out, profile])

VM = TARGET / "vm"
BASE_IMAGE = VM / "base.qcow2"
VM_KEY = VM / "id"
OVMF_CODE = Path("/usr/share/edk2/x64/OVMF_CODE.4m.fd")
OVMF_VARS = Path("/usr/share/edk2/x64/OVMF_VARS.4m.fd")
IMAGE = "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2"
AARCH64_FIRMWARE = Path("/usr/share/edk2/aarch64/QEMU_EFI.fd")
AARCH64_VARS = Path("/usr/share/edk2/aarch64/QEMU_VARS.fd")
ALARM_TARBALL = "http://os.archlinuxarm.org/os/ArchLinuxARM-aarch64-latest.tar.gz"
ARM_DISK_SIZE = "12G"
ARM_PORT = 2230
ARM_CMDLINE = "root=/dev/vda rw rootwait console=ttyAMA0,115200"
ARM_IMAGE_SCRIPT = """set -eu
tarball=$1 root=$2 image=$3 size=$4 pubkey=$5
bsdtar -xpf "$tarball" -C "$root"
chmod -R u+rwX "$root"
echo rotvm > "$root/etc/hostname"
echo 'arch:x:1001:1001::/home/arch:/bin/bash' >> "$root/etc/passwd"
echo 'arch:*:19000:0:99999:7:::' >> "$root/etc/shadow"
echo 'arch:x:1001:' >> "$root/etc/group"
install -d -m 755 -o 1001 -g 1001 "$root/home/arch"
install -d -m 700 -o 1001 -g 1001 "$root/home/arch/.ssh"
install -m 600 -o 1001 -g 1001 /dev/null "$root/home/arch/.ssh/authorized_keys"
printf '%s\n' "$pubkey" > "$root/home/arch/.ssh/authorized_keys"
install -d -m 700 "$root/root/.ssh"
printf '%s\n' "$pubkey" > "$root/root/.ssh/authorized_keys"
chmod 600 "$root/root/.ssh/authorized_keys"
mkdir -p "$root/etc/ssh/sshd_config.d"
printf 'PermitRootLogin prohibit-password\n' > "$root/etc/ssh/sshd_config.d/10-rot-dev.conf"
printf '[Match]\nName=en* eth*\n\n[Network]\nDHCP=yes\n' > "$root/etc/systemd/network/20-wired.network"
wants="$root/etc/systemd/system/multi-user.target.wants"
mkdir -p "$wants"
ln -sf /usr/lib/systemd/system/systemd-networkd.service "$wants/systemd-networkd.service"
ln -sf /usr/lib/systemd/system/sshd.service "$wants/sshd.service"
rm -f "$root/etc/resolv.conf"
echo 'nameserver 10.0.2.3' > "$root/etc/resolv.conf"
truncate -s "$size" "$image"
mke2fs -q -F -t ext4 -L rootfs -d "$root" "$image"
"""

SERIAL_CREDENTIALS = ["-smbios", "type=11,value=io.systemd.credential:getty.ttys.serial=ttyS0",
                      "-smbios", "type=11,value=io.systemd.boot.kernel-cmdline-extra=console=tty0 console=ttyS0,,115200"]

def download_verified(url: str, dest: Path) -> None:
    sums = urllib.request.urlopen(url + ".SHA256", timeout=60).read().decode().split()
    want = sums[0]
    part = dest.with_suffix(".part")
    urllib.request.urlretrieve(url, part)
    h = hashlib.sha256()
    with open(part, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    if h.hexdigest() != want:
        part.unlink()
        die(f"checksum mismatch for {url}")
    part.rename(dest)

KEY_NAMES = {" ": "spc", "\n": "ret", "\t": "tab", "-": "minus", "=": "equal", ".": "dot",
             ",": "comma", "/": "slash", ";": "semicolon", "'": "apostrophe", "[": "bracket_left",
             "]": "bracket_right", "\\": "backslash", "`": "grave_accent"}
SHIFTED = {"_": "minus", "+": "equal", ">": "dot", "<": "comma", "?": "slash", ":": "semicolon",
           '"': "apostrophe", "{": "bracket_left", "}": "bracket_right", "|": "backslash", "~": "grave_accent",
           "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0"}

def sendkey_names(text: str) -> list[str]:
    out: list[str] = []
    i = 0
    while i < len(text):
        c = text[i]
        if c == "<" and ">" in text[i + 1:]:
            j = text.index(">", i)
            out.append(text[i + 1:j])
            i = j + 1
            continue
        if c.isascii() and (c.islower() or c.isdigit()):
            out.append(c)
        elif c.isascii() and c.isupper():
            out.append(f"shift-{c.lower()}")
        elif c in KEY_NAMES:
            out.append(KEY_NAMES[c])
        elif c in SHIFTED:
            out.append(f"shift-{SHIFTED[c]}")
        else:
            die(f"cannot type {c!r} with sendkey")
        i += 1
    return out

class Vm:

    def __init__(self, name: str, port: int, seed_port: int, arch: str = "x86_64") -> None:
        if name and not re.fullmatch(r"[a-z0-9][a-z0-9-]*", name):
            die(f"VM name {name!r}: use lower-case letters, digits and '-'")
        self.name = name
        self.arch = arch
        self.dir = VM / name if name else VM
        self.port = port
        self.seed_port = seed_port

    def path(self, f: str) -> Path:
        return self.dir / f

    def running(self) -> bool:
        pidfile = self.path("qemu.pid")
        if not pidfile.is_file():
            return False
        try:
            os.kill(int(pidfile.read_text().strip()), 0)
        except (ValueError, ProcessLookupError, PermissionError):
            return False
        return True

    def ssh_base(self, user: str = "arch") -> list[str]:
        return ["ssh", "-q", "-i", str(VM_KEY), "-o", "StrictHostKeyChecking=no",
                "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15",
                "-p", str(self.port), f"{user}@127.0.0.1"]

    def ssh(self, *cmd: str, capture: bool = False) -> str:
        return run([*self.ssh_base(), *cmd], capture=capture)

    def scp_base(self) -> list[str]:
        return ["scp", "-q", "-i", str(VM_KEY), "-o", "StrictHostKeyChecking=no",
                "-o", "UserKnownHostsFile=/dev/null", "-P", str(self.port)]

    def copy_in(self, files: Sequence[Path], dest: str = "/tmp/") -> None:
        run([*self.scp_base(), *files, f"arch@127.0.0.1:{dest}"])

    def copy_out(self, remote: str, local: Path) -> None:
        run([*self.scp_base(), f"arch@127.0.0.1:{remote}", local])

    def disks(self) -> list[Path]:
        return sorted(p for p in self.dir.glob("*.qcow2") if p.name not in ("disk.qcow2", "base.qcow2"))

    @staticmethod
    def serial_of(disk: Path) -> str:
        return "rotextra" if disk.stem == "extra" else disk.stem

    def disk_args(self, disks: Sequence[Path], first_index: int) -> list[str]:
        out: list[str] = []
        for i, d in enumerate(disks):
            out += ["-drive", f"file={d},if=none,id=d{i},cache=unsafe",
                    "-device", f"virtio-blk-pci,drive=d{i},serial={self.serial_of(d)},bootindex={first_index + i}"]
        return out

    def firmware(self, bios: bool) -> list[str]:
        if bios:
            return []
        if not OVMF_CODE.is_file():
            die("UEFI firmware missing: install edk2-ovmf")
        vars_file = self.path("vars.fd")
        if not vars_file.is_file():
            shutil.copyfile(OVMF_VARS, vars_file)
        return ["-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
                "-drive", f"if=pflash,format=raw,file={vars_file}"]

    def seed(self) -> list[str]:
        seed = self.path("seed")
        seed.mkdir(parents=True, exist_ok=True)
        key = (VM / "id.pub").read_text().strip()
        (seed / "user-data").write_text(
            "#cloud-config\nusers:\n  - name: arch\n    sudo: ALL=(ALL) NOPASSWD:ALL\n"
            f"    ssh_authorized_keys:\n      - {key}\n")
        (seed / "meta-data").write_text(f"instance-id: rot-vm-{self.name or 'test'}\nlocal-hostname: rotvm\n")
        (seed / "vendor-data").write_text("")
        self.stop_seed_server()
        server = subprocess.Popen([sys.executable, "-I", "-m", "http.server", str(self.seed_port), "--bind", "127.0.0.1"],
                                  cwd=seed, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.path("seed.pid").write_text(str(server.pid))
        return ["-smbios", f"type=1,serial=ds=nocloud;s=http://10.0.2.2:{self.seed_port}/"]

    def stop_seed_server(self) -> None:
        seed_pid = self.path("seed.pid")
        if seed_pid.is_file():
            try:
                os.kill(int(seed_pid.read_text().strip()), 15)
            except (ValueError, ProcessLookupError):
                pass
            seed_pid.unlink()

    def machine(self, memory: str) -> list[str]:
        if self.arch == "aarch64":
            return ["qemu-system-aarch64", "-M", "virt", "-cpu", "max", "-smp", "4", "-m", memory,
                    "-device", "virtio-gpu-pci", "-device", "virtio-keyboard-pci",
                    "-device", "virtio-mouse-pci", "-device", "virtio-rng-pci"]
        return ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", memory,
                "-device", "virtio-vga"]

    def start(self, args: list[str], *, ssh: bool, memory: str = "4096") -> None:
        if self.running():
            die(f"the VM {self.name or 'test'} is already running (`vm down` first)")
        fwd = f",hostfwd=tcp:127.0.0.1:{self.port}-:22" if ssh else ""
        self.path("serial.log").unlink(missing_ok=True)
        try:
            run([*self.machine(memory), *args,
                 "-nic", f"user,model=virtio-net-pci{fwd}",
                 "-display", "none",
                 "-monitor", f"unix:{self.path('monitor.sock')},server,nowait",
                 "-chardev", f"socket,id=ser0,path={self.path('serial.sock')},server=on,wait=off,logfile={self.path('serial.log')}",
                 "-serial", "chardev:ser0", "-daemonize", "-pidfile", self.path("qemu.pid")])
        except Failure:
            self.stop_seed_server()
            raise

    def wait_ssh(self, tries: int = 100) -> None:
        for _ in range(tries):
            if attempt([*self.ssh_base(), "true"]).returncode == 0:
                note(f"VM {self.name or 'test'} up (ssh port {self.port})")
                return
            if not self.running():
                die(f"the VM stopped; see {self.path('serial.log')}")
            time.sleep(3)
        die(f"the VM did not come up; see {self.path('serial.log')}")

    def build_arm_image(self) -> None:
        if not VM_KEY.is_file():
            run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", VM_KEY])
        cache = VM / "alarm"
        tarball = cache / "ArchLinuxARM-aarch64-latest.tar.gz"
        if not tarball.is_file():
            note("downloading the Arch Linux ARM root filesystem (checksum-verified)…")
            md5 = urllib.request.urlopen(ALARM_TARBALL + ".md5", timeout=60).read().decode().split()[0]
            fetch(ALARM_TARBALL, tarball, md5=md5)
        root = self.path("rootfs")
        remove_tree(root)
        root.mkdir(parents=True)
        image = self.path("disk.img")
        note("building the root filesystem image (bsdtar and mke2fs -d under fakeroot, no privileges)…")
        run(["fakeroot", "--", "sh", "-c", ARM_IMAGE_SCRIPT, "sh", tarball, root, image, ARM_DISK_SIZE,
             (VM / "id.pub").read_text().strip()])
        boot = self.path("boot")
        remove_tree(boot)
        boot.mkdir()
        for name in ("Image", "initramfs-linux.img"):
            shutil.copy2(root / "boot" / name, boot / name)
        remove_tree(root)
        remove_tree(cache)

    def arm_firmware(self) -> list[str]:
        for f in (AARCH64_FIRMWARE, AARCH64_VARS):
            if not f.is_file():
                die(f"{f} missing: install edk2-aarch64")
        vars_file = self.path("vars.fd")
        if not vars_file.is_file():
            shutil.copyfile(AARCH64_VARS, vars_file)
        return ["-drive", f"if=pflash,format=raw,readonly=on,file={AARCH64_FIRMWARE}",
                "-drive", f"if=pflash,format=raw,file={vars_file}"]

    def up_arm(self) -> None:
        self.dir.mkdir(parents=True, exist_ok=True)
        if not self.path("disk.img").is_file():
            self.build_arm_image()
        if self.running():
            note("VM already running")
            self.init_keyring()
            return
        drives = ["-drive", f"file={self.path('disk.img')},if=none,id=sys,format=raw,cache=unsafe",
                  "-device", "virtio-blk-pci,drive=sys", *self.disk_args(self.disks(), 1)]
        self.start([*self.arm_firmware(), "-kernel", str(self.path("boot/Image")),
                    "-initrd", str(self.path("boot/initramfs-linux.img")), "-append", ARM_CMDLINE, *drives],
                   ssh=True)
        self.wait_ssh(300)
        self.init_keyring()

    def root_sh(self, script: str, check: bool = True) -> int:
        r = attempt([*self.ssh_base("root"), "sh", "-c", shlex_quote(script)])
        if check and r.returncode != 0:
            die(f"in the VM: {script} failed with exit status {r.returncode}")
        return r.returncode

    def init_keyring(self) -> None:
        self.root_sh("pacman-key --list-keys alarm >/dev/null 2>&1 || "
                     "{ pacman-key --init && pacman-key --populate archlinuxarm; }")
        if self.root_sh("command -v sudo >/dev/null", check=False) != 0:
            self.root_sh("mkdir -p /etc/pacman.d/hooks; for h in $(grep -l daemon-reexec /usr/share/libalpm/hooks/*); do "
                         "ln -sf /dev/null /etc/pacman.d/hooks/$(basename $h); done; "
                         "pacman -Syu --noconfirm --ignore linux-aarch64 sudo")
            self.root_sh("systemctl reboot", check=False)
            time.sleep(30)
            self.wait_ssh(300)
        self.root_sh("mkdir -p /etc/sudoers.d; echo 'arch ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/arch; "
                     "chmod 440 /etc/sudoers.d/arch")

    def up(self, bios: bool) -> None:
        require_unprivileged()
        if self.arch == "aarch64":
            self.up_arm()
            return
        self.dir.mkdir(parents=True, exist_ok=True)
        if not BASE_IMAGE.is_file():
            note("downloading the Arch cloud image (checksum-verified)…")
            download_verified(IMAGE, BASE_IMAGE)
        if not VM_KEY.is_file():
            run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", VM_KEY])
        if not self.path("disk.qcow2").is_file():
            run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", BASE_IMAGE, "-F", "qcow2", self.path("disk.qcow2"), "40G"])
        if self.running():
            note("VM already running")
            return

        drives = ["-drive", f"file={self.path('disk.qcow2')},if=none,id=sys",
                  "-device", "virtio-blk-pci,drive=sys,bootindex=0", *self.disk_args(self.disks(), 1)]
        self.start([*self.firmware(bios), *self.seed(), *drives], ssh=True)
        self.wait_ssh()

    def boot_iso(self, iso: Path, bios: bool) -> None:
        require_unprivileged()
        if not iso.is_file():
            die(f"{iso} does not exist (build it with `ci/rot-dev.py iso-vm`)")
        self.dir.mkdir(parents=True, exist_ok=True)
        cd = ["-drive", f"file={iso},media=cdrom,if=none,id=cd,readonly=on",
              "-device", "virtio-scsi-pci", "-device", "scsi-cd,drive=cd,bootindex=0"]
        self.start([*self.firmware(bios), *cd, *self.disk_args(self.disks(), 1),
                    *SERIAL_CREDENTIALS], ssh=False)
        note(f"booting {iso.name}; drive it with `vm console`, `vm serial`, `vm keys` and `vm shot` "
             f"(serial log: {self.path('serial.log')})")

    def boot_disk(self, disk: Path, bios: bool) -> None:
        if not disk.is_file():
            die(f"{disk} does not exist")
        self.start([*self.firmware(bios), *self.disk_args([disk], 0), *SERIAL_CREDENTIALS],
                   ssh=False)
        note(f"booting {disk.name}; serial log: {self.path('serial.log')}")

    def down(self) -> None:
        if self.running():
            if self.arch == "aarch64" or self.path("seed.pid").is_file():
                attempt([*self.ssh_base("root" if self.arch == "aarch64" else "arch"),
                         *([] if self.arch == "aarch64" else ["sudo"]), "systemctl", "poweroff"],
                        quiet=True, timeout=30)
            else:
                self.monitor("system_powerdown")
            for _ in range(120 if self.arch == "aarch64" else 30):
                if not self.running():
                    break
                time.sleep(1)
            if self.running():
                self.monitor("quit")
                time.sleep(1)
            if self.running():
                os.kill(int(self.path("qemu.pid").read_text().strip()), 15)
        self.stop_seed_server()
        self.path("qemu.pid").unlink(missing_ok=True)

    def monitor(self, command: str) -> str:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(10)
            s.connect(str(self.path("monitor.sock")))
            s.sendall(f"{command}\n".encode())
            time.sleep(0.3)
            try:
                return s.recv(65536).decode(errors="replace")
            except TimeoutError:
                return ""

    def wait_login(self, timeout: int) -> None:
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            log = self.path("serial.log")
            if log.is_file() and b"login: " in log.read_bytes():
                note("login prompt on the serial console")
                return
            if not self.running():
                die(f"the VM stopped; see {self.path('serial.log')}")
            time.sleep(2)
        die(f"no login prompt within {timeout} s; see {self.path('serial.log')}")

    def keys(self, text: str, delay: float) -> None:
        for k in sendkey_names(text):
            self.monitor(f"sendkey {k}")
            time.sleep(delay)

    def console(self, user: str, password: str, command: str, timeout: float) -> int:
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(str(self.path("serial.sock")))
            buf = b""

            def expect(patterns: Sequence[bytes], within: float, poke: bool = False) -> bytes:
                nonlocal buf
                end = time.monotonic() + within
                while True:
                    for p in patterns:
                        i = buf.find(p)
                        if i >= 0:
                            got, buf = buf[:i + len(p)], buf[i + len(p):]
                            return got
                    left = end - time.monotonic()
                    if left <= 0:
                        die(f"serial console: none of {[p.decode() for p in patterns]} within {within:.0f} s; "
                            f"last output: {buf[-400:].decode(errors='replace')!r}")
                    s.settimeout(min(left, 2.0))
                    try:
                        chunk = s.recv(65536)
                    except TimeoutError:
                        if poke:
                            s.sendall(b"\r")
                        continue
                    if not chunk:
                        die("serial console closed")
                    buf += chunk

            s.sendall(b"\n")

            if not expect([b"login: ", b"$ ", b"# "], timeout, poke=True).endswith(b"login: "):
                s.sendall(b"exit\n")
                expect([b"login: "], 30)
            s.sendall(user.encode() + b"\r")
            if password:
                expect([b"assword: "], 30)
                s.sendall(password.encode() + b"\r")
            expect([b"$ ", b"# "], 60)
            s.sendall(b"export TERM=dumb PS1='rot$ '; unset PROMPT_COMMAND; bind 'set enable-bracketed-paste off' 2>/dev/null; stty -echo cols 200\n")
            expect([b"rot$ "], 30)
            buf = b""

            s.sendall(f"printf '%s\\n' '__ROT_''BEGIN__'; {command}; printf '\\n%s %s\\n' '__ROT_''END__' $?\n".encode())
            expect([b"__ROT_BEGIN__\r\n", b"__ROT_BEGIN__\n"], 30)
            out = expect([b"__ROT_END__ "], timeout)
            status = expect([b"\n"], 30)
            sys.stdout.write(out[:-len(b"__ROT_END__ ")].decode(errors="replace").replace("\r\n", "\n"))
            s.sendall(b"exit\n")
            try:
                return int(status.strip())
            except ValueError:
                return 1

def vm_trailing_options(args: argparse.Namespace) -> None:
    rest, i = [], 0
    flags = {"--bios"}
    valued = {"--port", "--seed-port", "--name", "--user", "--timeout", "--disk", "--arch"}
    while i < len(args.rest):
        a = args.rest[i]
        if a == "--":
            rest += args.rest[i + 1:]
            break
        name, eq, value = a.partition("=")
        if name in valued:
            if not eq:
                i += 1
                value = args.rest[i] if i < len(args.rest) else ""
            if name in ("--port", "--seed-port", "--timeout") and not value.isdigit():
                die(f"{name} needs a number")
            setattr(args, name[2:].replace("-", "_"), int(value) if value.isdigit() and name != "--name" else value)
        elif a in flags:
            setattr(args, a[2:], True)
        elif args.action in ("ssh", "console"):
            rest += args.rest[i:]
            break
        else:
            rest.append(a)
        i += 1
    args.rest = rest

def cmd_vm(args: argparse.Namespace) -> None:
    vm_trailing_options(args)
    arm = args.arch == "aarch64"
    vm = Vm(args.name or ("arm" if arm else ""), args.port or (ARM_PORT if arm else 2222), args.seed_port, args.arch)
    match args.action:
        case "up":
            vm.up(args.bios)
        case "ssh":
            sys.exit(attempt([*vm.ssh_base(), *args.rest]).returncode)
        case "copy":
            if not args.rest:
                die("vm copy <file>… (copied to /tmp/ in the VM)")
            vm.copy_in([Path(f) for f in args.rest])
        case "fetch":
            if len(args.rest) != 2:
                die("vm fetch <remote path> <local path>")
            vm.copy_out(args.rest[0], Path(args.rest[1]))
        case "install":
            cmd_packages(argparse.Namespace(allow_dirty=True, noconfirm=True, nocheck=True, arch=args.arch))
            pkgs = [p for p in sorted(pkg_root(args.arch).glob("*/*.pkg.tar.zst"))
                    if not (arm and p.name.startswith("rot-mirrors-"))]
            vm.copy_in(pkgs)
            vm.ssh("sudo", "pacman", "-Syu", "--noconfirm", *(["--ignore", "linux-aarch64"] if arm else []))
            ssh_rule = vm.dir / "rot-dev-ssh.nft"
            ssh_rule.write_text("add rule inet rot input tcp dport 22 accept\n")
            vm.copy_in([ssh_rule])
            vm.ssh("sudo", "install", "-Dm644", "/tmp/rot-dev-ssh.nft", "/etc/rot/firewall.d/rot-dev-ssh.nft")
            vm.ssh("sudo", "pacman", "-U", "--noconfirm", *[f"/tmp/{p.name}" for p in pkgs])
        case "disk":

            size = args.rest[0] if args.rest else "20G"
            name = args.rest[1] if len(args.rest) > 1 else "extra"
            if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", name) or name in ("disk", "base"):
                die(f"disk name {name!r}: lower-case letters, digits and '-', not disk/base")
            if vm.running():
                die("stop the VM first (`vm down`)")
            vm.dir.mkdir(parents=True, exist_ok=True)
            vm.path(f"{name}.qcow2").unlink(missing_ok=True)
            run(["qemu-img", "create", "-q", "-f", "qcow2", vm.path(f"{name}.qcow2"), size])
            print(f"{vm.path(name + '.qcow2')} (serial {Vm.serial_of(vm.path(name + '.qcow2'))})")
        case "boot-iso":
            iso = Path(args.rest[0]) if args.rest else latest_iso()
            vm.boot_iso(iso.resolve(), args.bios)
        case "boot-installed":
            disk = vm.path(f"{args.disk}.qcow2")
            vm.boot_disk(disk, args.bios)
        case "shot":
            out = Path(args.rest[0] if args.rest else str(vm.path("shot.png"))).resolve()
            out.parent.mkdir(parents=True, exist_ok=True)
            vm.monitor(f"screendump {out} -f png")
            time.sleep(1)
            if not out.is_file():
                die("screendump produced no file")
            print(out)
        case "keys":
            vm.keys(" ".join(args.rest), 0.05)
        case "serial":

            with socket.socket(socket.AF_UNIX) as s:
                s.connect(str(vm.path("serial.sock")))
                s.sendall(" ".join(args.rest).encode() + b"\n")
        case "console":
            if not args.rest:
                die("vm console [--user NAME] -- <command>  (password in ROT_VM_PASSWORD)")
            sys.exit(vm.console(args.user, os.environ.get("ROT_VM_PASSWORD", ""), " ".join(args.rest), args.timeout))
        case "wait-login":
            vm.wait_login(args.timeout)
        case "down":
            vm.down()
        case "reset":
            vm.down()
            for f in [vm.path("disk.qcow2"), *vm.disks(), vm.path("vars.fd")]:
                f.unlink(missing_ok=True)
        case _:
            die(f"unknown vm action {args.action}")

def latest_iso() -> Path:
    isos = sorted((TARGET / "iso" / "out").glob("*.iso"), key=lambda p: p.stat().st_mtime)
    if not isos:
        die("no ISO in target/iso/out: run `ci/rot-dev.py iso-vm` first")
    return isos[-1]

def cmd_iso_vm(args: argparse.Namespace) -> None:
    require_unprivileged()
    pkgs = sorted((TARGET / "pkg").glob("*/*.pkg.tar.zst"))
    if not pkgs:
        die("no packages in target/pkg: run `ci/rot-dev.py packages` first")
    rot = TARGET / "release" / "rot"
    if not rot.is_file():
        die("target/release/rot is missing: run `cargo build --release -p rot` first")
    if run(["git", "-C", ROOT, "status", "--porcelain"], capture=True).strip():
        warn("uncommitted changes are not included (the ISO profile comes from HEAD)")
    vm = Vm("isobuild", args.port, args.seed_port)
    with exclusive("iso-vm"):
        vm.down()
        remove_tree(vm.dir)
        vm.up(False)
        try:
            src = vm.path("src.tar")
            run(["git", "-C", ROOT, "archive", "--format=tar", "--prefix=rot/", "-o", src, "HEAD"])
            vm.copy_in([src, rot, *pkgs])
            tools = ["archiso", "librsvg", *runtime_depends(pkgs, "rot-cli")]
            script = " && ".join([
                "set -e",
                "sudo pacman -Sy --noconfirm --needed archlinux-keyring",
                "sudo pacman -Su --noconfirm --needed -- " + " ".join(shlex_quote(t) for t in tools),
                "rm -rf ~/rot && tar -xf /tmp/src.tar -C ~",
                "mkdir -p ~/rot/target/pkg/rot ~/rot/target/release",
                "mv /tmp/*.pkg.tar.zst ~/rot/target/pkg/rot/",
                "mv /tmp/rot ~/rot/target/release/rot",
                f"sudo env {ISO_VM_MARKER}=1 python3 -I ~/rot/ci/rot-dev.py iso",
                "ls ~/rot/target/iso/out/",
            ])
            names = vm.ssh("bash", "-c", shlex_quote(script), capture=True).split()
            isos = sorted({Path(n).name for n in names if n.endswith(".iso")})
            if len(isos) != 1:
                die(f"expected one ISO in the build VM, found {isos}")
            out = TARGET / "iso" / "out"
            out.mkdir(parents=True, exist_ok=True)
            vm.copy_out(f"/home/arch/rot/target/iso/out/{isos[0]}", out / isos[0])
            print(out / isos[0])
        finally:
            vm.down()
            remove_tree(vm.dir)

def shlex_quote(s: str) -> str:
    return "'" + s.replace("'", "'\"'\"'") + "'"

ARCH_DB = "https://geo.mirror.pkgbuild.com/{0}/os/x86_64/{0}.db"
ALARM_DB = "http://mirror.archlinuxarm.org/aarch64/{0}/{0}.db"
ASAHI_DB = "https://github.com/asahi-alarm/asahi-alarm/releases/download/aarch64/asahi-alarm.db"
PLATFORM_DBS: dict[str, list[str]] = {
    "pc": [ARCH_DB.format(r) for r in ("core", "extra", "multilib")],
    "arm64": [ALARM_DB.format(r) for r in ("core", "extra", "alarm")],
}
PLATFORM_DBS["apple-silicon"] = PLATFORM_DBS["arm64"] + [ASAHI_DB]

def repo_names(url: str, cache: Path) -> set[str]:
    path = cache / urllib.parse.quote(url, safe="")
    if not path.exists():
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

def rot_package_names() -> set[str]:
    out: set[str] = set()
    for pkgbuild in (ROOT / "arch" / "pkgbuilds").glob("*/PKGBUILD"):
        m = re.search(r"^pkgname=\((.*?)\)", pkgbuild.read_text(), re.M | re.S)
        if m:
            out |= set(m.group(1).split())
    return out

def catalog_problems(catalog: dict[str, Any], avail: dict[str, set[str]], ours: set[str]) -> tuple[list[str], set[str]]:
    errors: list[str] = []
    aur: set[str] = set()
    for kind in ("group", "desktop"):
        for item in catalog.get(kind, []):
            only: dict[str, list[str]] = item.get("only", {})
            names: list[str] = item.get("packages", []) + item.get("external", []) + item.get("headers", [])
            for plat in item.get("platforms") or list(PLATFORM_DBS):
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

def cmd_check_catalog(args: argparse.Namespace) -> None:
    cache = Path(args.cache).resolve() if args.cache else TARGET / "repo-cache"
    cache.mkdir(parents=True, exist_ok=True)
    catalog = tomllib.loads((ROOT / "arch" / "catalog.toml").read_text())
    avail: dict[str, set[str]] = {}
    for plat, urls in PLATFORM_DBS.items():
        names: set[str] = set()
        for u in urls:
            names |= repo_names(u, cache)
        avail[plat] = names
    errors, aur = catalog_problems(catalog, avail, rot_package_names())

    hardware = tomllib.loads((ROOT / "arch" / "hardware.toml").read_text())
    for rule in hardware.get("gpu", []):
        aur |= set(rule.get("aur", []))
    if aur and not args.no_aur:
        q = "&".join("arg[]=" + urllib.parse.quote(n) for n in sorted(aur))
        with urllib.request.urlopen("https://aur.archlinux.org/rpc/v5/info?" + q, timeout=60) as r:
            data: dict[str, Any] = json.load(r)
        found = {str(x["Name"]) for x in data["results"]}
        errors += [f"AUR package {n} does not exist" for n in sorted(aur - found)]
    for e in errors:
        print(e)
    if errors:
        die(f"{len(errors)} catalog problem(s)")
    print("catalog: 0 problems")

def catalog_rot_packages(catalog: dict[str, Any]) -> set[str]:
    out: set[str] = set()
    for kind in ("group", "desktop"):
        for item in catalog.get(kind, []):
            out |= set(item.get("rot", []))
    return out

def packaging_problems(pkgbuild: str, catalog: dict[str, Any], ui_apps: set[str]) -> list[str]:
    problems: list[str] = []
    m = re.search(r"^pkgname=\((.*?)\)", pkgbuild, re.M | re.S)
    names = set(m.group(1).split()) if m else set()
    wanted = catalog_rot_packages(catalog) | {"rot-keyring"}
    problems += [f"{n} is in the catalog but not in the PKGBUILD pkgname" for n in sorted(wanted - names)]
    problems += [f"{n} is in the PKGBUILD pkgname but in no catalog rot list" for n in sorted(names - wanted)]
    for name in sorted(ui_apps):
        body = re.search(rf"^package_{re.escape(name)}\(\) \{{(.*?)^\}}", pkgbuild, re.M | re.S)
        if body is None:
            problems.append(f"package_{name}() is missing from the PKGBUILD")
        elif not re.search(rf"^\s*_rot_ui_app {re.escape(name)} ", body.group(1), re.M):
            problems.append(f"package_{name}() does not call _rot_ui_app {name} <Name>")
    if CHECKSUMS.search(pkgbuild):
        problems.append("the PKGBUILD has a checksum array; `rot-dev packages` writes the real sha256 of the source it builds")
    problems += codec_link_problems(pkgbuild)
    return problems

CODEC_LIBS = {"libheif.so", "liblcms2.so"}
CODEC_REQUIRED = {"libheif.so"}

def codec_users() -> set[str]:
    meta = json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT, capture=True))
    names = {p["id"]: p["name"] for p in meta["packages"]}
    deps = {n["id"]: [d["pkg"] for d in n["deps"]] for n in meta["resolve"]["nodes"]}
    memo: dict[str, bool] = {}
    def links(pid: str) -> bool:
        if pid not in memo:
            memo[pid] = False
            memo[pid] = names[pid] == "rot-codec" or any(links(d) for d in deps.get(pid, []))
        return memo[pid]
    return {names[m] for m in meta["workspace_members"] if links(m)}

def codec_link_problems(pkgbuild: str) -> list[str]:
    problems: list[str] = []
    users = codec_users()
    shared = re.search(r"^_ui_depends=\((.*?)\)", pkgbuild, re.M | re.S)
    ui_depends = shared.group(1).split() if shared else []
    for manifest in sorted((ROOT / "apps").glob("*/Cargo.toml")):
        name = re.search(r'^name = "([^"]+)"', manifest.read_text(), re.M)
        pkg = manifest.parent.name
        body = re.search(rf"^package_{re.escape(pkg)}\(\) \{{(.*?)^\}}", pkgbuild, re.M | re.S)
        if name is None or body is None:
            continue
        deps = re.search(r"^\s*depends=\((.*?)\)", body.group(1), re.M | re.S)
        have = {d for word in (deps.group(1).split() if deps else [])
                for d in (ui_depends if word == '"${_ui_depends[@]}"' else [word])}
        user = name.group(1) in users
        wanted = CODEC_REQUIRED if user else set()
        allowed = CODEC_LIBS if user else set()
        problems += [f"package_{pkg}() links {lib} through rot-codec but does not depend on it" for lib in sorted(wanted - have)]
        problems += [f"package_{pkg}() depends on {lib} but its binary does not link it" for lib in sorted(CODEC_LIBS & have - allowed)]
    return problems

def cmd_vendor(args: argparse.Namespace) -> None:
    require_unprivileged()
    out = Path(args.dir).resolve() if args.dir else TARGET / "vendor"
    with exclusive("vendor"):
        remove_tree(out)
        config = run(["cargo", "vendor", "--locked", "--versioned-dirs", out], cwd=ROOT, capture=True)
        config = re.sub(r'^directory = ".*"$', f'directory = "{out}"', config, flags=re.M)
        (out / "config.toml").write_text(config)
    print(f"vendored crate sources in {out}")
    note(f"offline build: cargo build --locked --offline --config {out / 'config.toml'} --release --workspace --bins")

def sync_provides(sync_dir: Path) -> set[str]:
    dbs = sorted(sync_dir.glob("*.db"))
    if not dbs:
        die(f"no package databases in {sync_dir}")
    provided: set[str] = set()
    for db in dbs:
        for fields in read_db(db, db.stem).values():
            provided |= set(fields.get("PROVIDES", []))
    return provided

def pkginfo(package: Path, key: str) -> list[str]:
    info = run(["bsdtar", "-xOqf", package, ".PKGINFO"], capture=True)
    return [line.split(" = ", 1)[1] for line in info.splitlines() if line.startswith(f"{key} = ")]

def soname_depends(package: Path) -> list[str]:
    return [d for d in pkginfo(package, "depend") if re.search(r"\.so=", d)]

def runtime_depends(pkgs: list[Path], name: str) -> list[str]:
    found = [p for p in pkgs if pkginfo(p, "pkgname") == [name]]
    if len(found) != 1:
        die(f"expected one {name} package in target/pkg, found {len(found)}")
    return sorted({dep_name(d) for p in found for d in pkginfo(p, "depend")
                   if not dep_name(d).startswith("rot-")})

def cmd_rebuild_check(args: argparse.Namespace) -> None:
    pkgs = sorted(pkg_root(args.arch).glob("*/*.pkg.tar.zst"))
    if not pkgs:
        die(f"no packages in {pkg_root(args.arch)}: run `ci/rot-dev.py packages` first")
    provided = sync_provides(Path(args.sync_dir))
    by_name: dict[str, list[str]] = {}
    for spec in provided:
        by_name.setdefault(dep_name(spec), []).append(spec)
    stale = 0
    for p in pkgs:
        gone = [d for d in soname_depends(p) if d not in provided]
        if not gone:
            continue
        stale += 1
        now = [f"{d} (now {', '.join(sorted(by_name.get(dep_name(d), []))) or 'none'})" for d in gone]
        print(f"{p.name}: rebuild, links {'; '.join(now)}")
    if stale:
        die(f"{stale} package(s) link libraries the repositories no longer provide")
    print(f"{len(pkgs)} packages: every linked library is provided by {args.sync_dir}")

def schema_files() -> list[Path]:
    return sorted([*ROOT.glob("apps/*/data/*.schema.toml"), *ROOT.glob("crates/*/data/*.schema.toml")])

def rot_cli(*args: str) -> None:
    run(["cargo", "run", "--quiet", "--locked", "-p", "rot", "--bin", "rot", "--", *args], cwd=ROOT)

UnitText = dict[str, list[str]]

SYSTEMD_USER_UNITS: dict[str, UnitText] = {
    "default.target": {"Requires": ["basic.target"], "After": ["basic.target"]},
    "basic.target": {"Wants": ["sockets.target", "timers.target", "paths.target"],
                     "After": ["sockets.target", "timers.target", "paths.target"]},
    "sockets.target": {},
    "timers.target": {},
    "paths.target": {},
    "shutdown.target": {"DefaultDependencies": ["no"]},
    "exit.target": {},
    "graphical-session.target": {"Requires": ["basic.target"]},
    "graphical-session-pre.target": {"Requires": ["basic.target"], "Before": ["graphical-session.target"]},
    "xdg-desktop-autostart.target": {},
    "app.slice": {},
    "session.slice": {},
    "background.slice": {},
    "xdg-autostart-generated.service": {"PartOf": ["graphical-session.target"], "After": ["graphical-session.target"],
                                        "WantedBy": ["xdg-desktop-autostart.target"]},
}
UNIT_SUFFIXES = (".service", ".target", ".timer", ".path", ".socket", ".slice", ".scope")
REQUIRING = ("Wants", "Requires", "Requisite", "BindsTo")
REFERENCING = (*REQUIRING, "PartOf", "Upholds", "Conflicts", "After", "Before", "OnFailure", "OnSuccess",
               "Slice", "Unit", "WantedBy", "RequiredBy", "UpheldBy")

def parse_unit(text: str) -> UnitText:
    out: UnitText = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith(("#", ";", "[")) or "=" not in line:
            continue
        key, value = (s.strip() for s in line.split("=", 1))
        out.setdefault(key, []).extend(value.split())
    return out

def expand_braces(word: str) -> list[str]:
    m = re.search(r"\{([^{}]*,[^{}]*)\}", word)
    if m is None:
        return [word]
    return [x for alt in m.group(1).split(",") for x in expand_braces(word[:m.start()] + alt + word[m.end():])]

def shipped_user_units(pkgbuild: str) -> tuple[dict[str, Path], list[tuple[str, str]], list[Path]]:
    units: dict[str, Path] = {}
    wants: list[tuple[str, str]] = []
    dbus: list[Path] = []
    for line in pkgbuild.splitlines():
        words = [w for raw in line.split() for w in expand_braces(raw.strip('"'))]
        if words[:1] == ["_session_unit"] and len(words) >= 3:
            path = ROOT / words[2] / words[1]
            units[words[1]] = path
            wants.append(("rot-session.target", words[1]))
            continue
        if "install" not in words[:1]:
            continue
        files = [ROOT / w for w in words if "$" not in w and (ROOT / w).is_file()]
        if "systemd/user" in line:
            units.update({f.name: f for f in files if f.name.endswith(UNIT_SUFFIXES)})
        elif "dbus-1/services" in line:
            dbus += files
    return units, wants, dbus

def unit_graph_problems(pkgbuild: str) -> list[str]:
    paths, static_wants, dbus = shipped_user_units(pkgbuild)
    problems = [f"{name}: {path.relative_to(ROOT)} does not exist" for name, path in paths.items() if not path.is_file()]
    units: dict[str, UnitText] = {n: dict(u) for n, u in SYSTEMD_USER_UNITS.items()}
    units.update({n: parse_unit(p.read_text()) for n, p in paths.items() if p.is_file()})

    def known(name: str) -> bool:
        template = re.sub(r"@[^.]+(\.[a-z]+)$", r"@\1", name)
        return name in units or template in units

    for name, u in sorted(units.items()):
        for key in REFERENCING:
            problems += [f"{name}: {key}={ref} names a unit that does not exist" for ref in u.get(key, []) if not known(ref)]
    for f in dbus:
        for ref in parse_unit(f.read_text()).get("SystemdService", []):
            if not known(ref):
                problems.append(f"{f.relative_to(ROOT)}: SystemdService={ref} names a unit that does not exist")

    pulls: dict[str, set[str]] = {n: set() for n in units}
    after: dict[str, set[str]] = {n: set() for n in units}

    def order(first: str, then: str) -> None:
        if first in units and then in units:
            after[then].add(first)

    for name, u in units.items():
        for key in REQUIRING:
            pulls[name].update(r for r in u.get(key, []) if r in units)
        for key in ("WantedBy", "RequiredBy"):
            for r in u.get(key, []):
                if r in pulls:
                    pulls[r].add(name)
        for r in u.get("After", []):
            order(r, name)
        for r in u.get("Before", []):
            order(name, r)
    for target, wanted in static_wants:
        if target in pulls:
            pulls[target].add(wanted)

    def defaults(name: str) -> bool:
        return units[name].get("DefaultDependencies", ["yes"]) != ["no"]

    for name, u in units.items():
        if not defaults(name):
            continue
        kind = name.rsplit(".", 1)[-1]
        if kind == "service":
            order("basic.target", name)
        elif kind in ("timer", "path"):
            order(name, f"{kind}s.target")
            for triggered in u.get("Unit", [name.rsplit(".", 1)[0] + ".service"]):
                order(name, triggered)
    explicit = {n: set(a) for n, a in after.items()}
    for name in units:
        if not name.endswith(".target") or not defaults(name):
            continue
        for dep in pulls[name]:
            if defaults(dep) and name not in explicit[dep]:
                order(dep, name)

    state: dict[str, int] = {}
    stack: list[str] = []
    cycles: list[str] = []

    def visit(n: str) -> None:
        state[n] = 1
        stack.append(n)
        for m in sorted(after[n]):
            if state.get(m) == 1:
                cycles.append(" -> ".join([*stack[stack.index(m):], m]))
            elif m not in state:
                visit(m)
        stack.pop()
        state[n] = 2

    for n in sorted(units):
        if n not in state:
            visit(n)
    problems += [f"ordering cycle (each unit starts after the next): {c}" for c in cycles]
    return problems

def unit_graph(pkgbuild: str) -> list[str]:
    paths, _, _ = shipped_user_units(pkgbuild)
    lines = []
    for name, path in sorted(paths.items()):
        u = parse_unit(path.read_text()) if path.is_file() else {}
        deps = "; ".join(f"{k}={' '.join(u[k])}" for k in ("PartOf", "BindsTo", "Wants", "After", "Before", "WantedBy") if k in u)
        lines.append(f"  {name}: {deps}")
    return lines

def check_unit_graph(pkgbuild: str) -> list[str]:
    problems = unit_graph_problems(pkgbuild)
    if not problems:
        print("user units: no ordering cycle, every referenced unit exists")
        print("\n".join(unit_graph(pkgbuild)))
    return problems

def cmd_check_packaging(_: argparse.Namespace) -> None:
    rot_cli("config", "check", *[arg for f in schema_files() for arg in ("--schema", str(f))])
    rot_cli("catalog", "check", str(ROOT / "arch" / "catalog.toml"))
    pkgbuild = (ROOT / "arch" / "pkgbuilds" / "rot" / "PKGBUILD").read_text()
    catalog = tomllib.loads((ROOT / "arch" / "catalog.toml").read_text())
    ui_apps = {d.parent.name for d in (ROOT / "apps").glob("*/Cargo.toml")
               if re.search(r"^rot-ui\b", d.read_text(), re.M)}
    problems = packaging_problems(pkgbuild, catalog, ui_apps) + check_unit_graph(pkgbuild)
    for p in problems:
        print(p)
    if problems:
        die(f"{len(problems)} packaging problem(s)")
    print(f"packaging: PKGBUILD and catalog agree, {len(ui_apps)} rot-ui apps use _rot_ui_app")

def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="rot-dev", description=__doc__.split("\n\n")[0] if __doc__ else None)
    sub = ap.add_subparsers(dest="command", required=True)
    p = sub.add_parser("packages", help="build Arch packages from HEAD into target/pkg")
    p.add_argument("--noconfirm", action="store_true", help="pass --noconfirm to makepkg")
    p.add_argument("--allow-dirty", action="store_true", help="do not mention uncommitted changes")
    p.add_argument("--nocheck", action="store_true", help="skip the PKGBUILD's check() (tests)")
    p.add_argument("--arch", choices=ARCHES, default="x86_64",
                   help="target architecture; aarch64 packages the cross-built binaries (see sysroot)")
    p.add_argument("--release", action="store_true",
                   help="build the tag v<pkgver> signed by the release key in ci/release.toml; without it the packages are marked as development builds")
    p.set_defaults(fn=cmd_packages)
    p = sub.add_parser("vendor", help="vendor the locked crate sources for an offline build (target/vendor)")
    p.add_argument("--dir", help="destination (default target/vendor)")
    p.set_defaults(fn=cmd_vendor)
    p = sub.add_parser("rebuild-check", help="list built packages whose linked libraries the sync databases no longer provide")
    p.add_argument("--arch", choices=ARCHES, default="x86_64")
    p.add_argument("--sync-dir", default="/var/lib/pacman/sync", help="pacman sync databases to compare with (read only)")
    p.set_defaults(fn=cmd_rebuild_check)
    p = sub.add_parser("sysroot", help="fetch the Arch Linux ARM build dependencies into target/sysroot-<arch>")
    p.add_argument("--arch", choices=["aarch64"], default="aarch64")
    p.set_defaults(fn=cmd_sysroot)
    p = sub.add_parser("key", help="Rot signing key: init | export | show | extend")
    p.add_argument("action", choices=["init", "export", "show", "passwd", "extend"])
    p.set_defaults(fn=cmd_key)
    p = sub.add_parser("repo", help="sign built packages into target/repo with the managed key")
    p.set_defaults(fn=cmd_repo)
    p = sub.add_parser("publish", help="upload target/repo to GitHub releases repo-<arch> (publishes!)")
    p.set_defaults(fn=cmd_publish)
    p = sub.add_parser("iso", help="build the live ISO (root; needs archiso)")
    p.add_argument("--out", help="output directory (default target/iso/out)")
    p.set_defaults(fn=cmd_iso)
    p = sub.add_parser("iso-vm", help="build the live ISO inside a disposable Arch VM (no root on the host)")
    p.add_argument("--port", type=int, default=int(os.environ.get("ROT_VM_PORT", "2222")))
    p.add_argument("--seed-port", type=int, default=int(os.environ.get("ROT_VM_SEED_PORT", "8642")))
    p.set_defaults(fn=cmd_iso_vm)
    p = sub.add_parser("vm", help="disposable VMs: up|ssh|copy|fetch|install|disk|boot-iso|boot-installed|"
                       "console|wait-login|keys|serial|shot|down|reset")
    p.add_argument("action", choices=["up", "ssh", "copy", "fetch", "install", "disk", "boot-iso", "boot-installed",
                                      "console", "wait-login", "keys", "serial", "shot", "down", "reset"])
    p.add_argument("rest", nargs=argparse.REMAINDER,
                   help="command (ssh, console), size and name (disk), ISO (boot-iso), text (keys) or file (shot)")
    p.add_argument("--name", default="", help="VM directory target/vm/<name> (default target/vm)")
    p.add_argument("--bios", action="store_true", help="legacy BIOS (SeaBIOS) instead of UEFI")
    p.add_argument("--disk", default="extra", help="boot-installed: the disk <name>.qcow2 to boot")
    p.add_argument("--user", default="root", help="console: account to log in as")
    p.add_argument("--timeout", type=int, default=300, help="console, wait-login: seconds")
    p.add_argument("--arch", choices=ARCHES, default="x86_64",
                   help="aarch64: an Arch Linux ARM VM under qemu-system-aarch64 (TCG), in target/vm/arm")
    p.add_argument("--port", type=int, default=int(os.environ["ROT_VM_PORT"]) if "ROT_VM_PORT" in os.environ else None)
    p.add_argument("--seed-port", type=int, default=int(os.environ.get("ROT_VM_SEED_PORT", "8642")))
    p.set_defaults(fn=cmd_vm)
    p = sub.add_parser("check-catalog", help="verify catalog names against live repositories and the AUR")
    p.add_argument("--cache", help="repository database cache (default target/repo-cache)")
    p.add_argument("--no-aur", action="store_true")
    p.set_defaults(fn=cmd_check_catalog)
    p = sub.add_parser("check-packaging", help="PKGBUILD packages match the catalog; rot-ui apps use _rot_ui_app")
    p.set_defaults(fn=cmd_check_packaging)
    args = ap.parse_args(argv)
    try:
        args.fn(args)
    except Failure as e:
        print(f"rot-dev: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("rot-dev: interrupted", file=sys.stderr)
        return 130
    except OSError as e:
        print(f"rot-dev: {e.strerror or e}: {e.filename or ''}".rstrip(": "), file=sys.stderr)
        return 1
    return 0

if __name__ == "__main__":
    sys.exit(main())
