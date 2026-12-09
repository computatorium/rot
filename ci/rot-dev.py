#!/usr/bin/env python3
"""rot-dev: Rot's repository tooling (packages, ISO, VM, catalog and gap checks).

One typed program instead of shell scripts. Rules it enforces:

* External programs run as argument vectors, never through a shell.
* Every failure stops the command with a clear message; nothing continues
  after an error.
* Files are deleted only inside ``target/`` (``remove_tree`` refuses
  anything else, symlinks included).
* It refuses to run as root, except ``iso`` which needs mkarchiso.

Usage: ci/rot-dev.py <command> [options]   (``--help`` for details)
"""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import re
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
    """An expected failure: reported as one message, exit status 1."""


def die(msg: str) -> NoReturn:
    raise Failure(msg)


def run(argv: Sequence[str | Path], *, cwd: Path | None = None, capture: bool = False,
        input_text: str | None = None, env: dict[str, str] | None = None) -> str:
    """Run a program; raise Failure with its output if it fails."""
    args = [str(a) for a in argv]
    if shutil.which(args[0]) is None and not Path(args[0]).is_file():
        die(f"required program not found: {args[0]}")
    try:
        r = subprocess.run(args, cwd=cwd, check=False, text=True, input=input_text,
                           stdout=subprocess.PIPE if capture else None,
                           stderr=subprocess.PIPE if capture else None,
                           env={**os.environ, **env} if env else None)
    except OSError as e:
        die(f"could not start {args[0]}: {e}")
    if r.returncode != 0:
        detail = (r.stderr or "").strip().splitlines()[-12:] if capture else []
        die(f"`{' '.join(args)}` failed with exit status {r.returncode}" +
            ("\n" + "\n".join(detail) if detail else ""))
    return r.stdout or ""


def remove_tree(path: Path) -> None:
    """Delete ``path`` recursively, only if it lies strictly inside target/."""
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
    """Hold an exclusive lock so two runs never build into the same target/."""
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


# ── packages ────────────────────────────────────────────────────────────────

def pkgbuild_var(pkgbuild: Path, name: str) -> str:
    m = re.search(rf"^{name}=(.+)$", pkgbuild.read_text(), re.M)
    if not m:
        die(f"{pkgbuild}: no {name}=")
    return m.group(1).strip().strip("'\"")


def cmd_packages(args: argparse.Namespace) -> None:
    """Build every arch/pkgbuilds/* from `git archive HEAD` with makepkg."""
    require_unprivileged()
    with exclusive("packages"):
        build_packages(args)


def build_packages(args: argparse.Namespace) -> None:
    if run(["git", "-C", ROOT, "status", "--porcelain"], capture=True).strip() and not args.allow_dirty:
        print("note: uncommitted changes are not included (packages build from HEAD)", file=sys.stderr)
    out_root = TARGET / "pkg"
    for pkgdir in sorted((ROOT / "arch" / "pkgbuilds").iterdir()):
        pkgbuild = pkgdir / "PKGBUILD"
        if not pkgbuild.is_file():
            continue
        base, ver = pkgbuild_var(pkgbuild, "pkgbase"), pkgbuild_var(pkgbuild, "pkgver")
        work = out_root / pkgdir.name
        remove_tree(work)
        work.mkdir(parents=True)
        tarball = work / f"{base}-{ver}.tar.gz"
        run(["git", "-C", ROOT, "archive", "--format=tar.gz", f"--prefix={base}-{ver}/", "-o", tarball, "HEAD"])
        digest = hashlib.sha256(tarball.read_bytes()).hexdigest()
        text = re.sub(r"^sha256sums=.*$", f"sha256sums=('{digest}')", pkgbuild.read_text(), flags=re.M)
        (work / "PKGBUILD").write_text(text)
        # install scriptlets and other local files next to the PKGBUILD
        for extra in pkgdir.iterdir():
            if extra.is_file() and extra.name != "PKGBUILD":
                shutil.copy2(extra, work / extra.name)
        flags = ["--cleanbuild", "--force"] + (["--noconfirm"] if args.noconfirm else [])
        run(["makepkg", *flags], cwd=work)
        built = sorted(p.name for p in work.glob("*.pkg.tar.zst"))
        print(f"{pkgdir.name}: {' '.join(built)}")


# ── signing key ─────────────────────────────────────────────────────────────

KEY_HOME = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share") / "rot-dev" / "gnupg"
KEYRING_DIR = ROOT / "arch" / "keyring"
KEY_UID = "Rot Package Signing <packages@rot.invalid>"


def gpg(*a: str | Path, capture: bool = True, input_text: str | None = None) -> str:
    """gpg against Rot's dedicated keyring only (never the user's own)."""
    return run(["gpg", "--homedir", KEY_HOME, "--batch", *a], capture=capture, input_text=input_text)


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
        # Unattended signing: no passphrase; the key is protected by the
        # 0700 keyring directory, the user account and disk encryption.
        gpg("--passphrase", "", "--quick-generate-key", KEY_UID, "ed25519", "sign", "2y")
        fpr = managed_fingerprint()
        # GnuPG writes a revocation certificate at key creation.
        rev = KEY_HOME / "openpgp-revocs.d" / f"{fpr}.rev"
        if not rev.is_file():
            die(f"gpg did not write a revocation certificate ({rev})")
        print(f"created signing key {fpr}\nkeyring: {KEY_HOME}\nrevocation certificate: {rev}")
        print("back up the keyring directory somewhere offline; then run `ci/rot-dev.py key export`")
    elif args.action == "export":
        fpr = managed_fingerprint()
        KEYRING_DIR.mkdir(parents=True, exist_ok=True)
        (KEYRING_DIR / "rot.gpg").write_text(gpg("--armor", "--export", fpr))
        (KEYRING_DIR / "rot-trusted").write_text(f"{fpr}:4:\n")
        (KEYRING_DIR / "rot-revoked").write_text("")
        print(f"exported public key {fpr} to {KEYRING_DIR} (commit it; rot-keyring packages it)")
    elif args.action == "show":
        fpr = managed_fingerprint()
        print(gpg("--list-keys", fpr).strip())
        print(f"keyring: {KEY_HOME}\nrevocation certificate: {KEY_HOME / 'openpgp-revocs.d' / (fpr + '.rev')}")
    elif args.action == "extend":
        fpr = managed_fingerprint()
        gpg("--passphrase", "", "--quick-set-expire", fpr, "2y")
        print(f"{fpr} now expires in 2 years; run `key export` and rebuild rot-keyring")


# ── signed repository ───────────────────────────────────────────────────────

def cmd_repo(args: argparse.Namespace) -> None:
    """Sign the built packages and a repository database with Rot's managed
    key (`key init`). Output: target/repo/<arch>/ ready to upload, plus the
    public key (`rot.asc`)."""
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
        # `any` packages belong in every architecture's repository.
        arches = [a for a in by_arch if a != "any"] or ["x86_64"]
        for arch in arches:
            out = repo_root / arch
            out.mkdir(parents=True)
            for p in by_arch.get(arch, []) + by_arch.get("any", []):
                dst = out / p.name
                shutil.copy2(p, dst)
                gpg("--yes", "--detach-sign", "-u", key, "-o", f"{dst}.sig", dst)
            run(["repo-add", "-q", "--sign", "--key", key, "--verify", out / "rot.db.tar.gz",
                 *sorted(out.glob("*.pkg.tar.zst"))], env={"GNUPGHOME": str(KEY_HOME)})
        pub = gpg("--armor", "--export", key)
        (repo_root / "rot.asc").write_text(pub)
        print(f"signed repository in {repo_root} for {', '.join(arches)}; public key {repo_root / 'rot.asc'}")
        print(f"clients: pacman-key --add rot.asc && pacman-key --lsign-key {key}")


# ── publish (GitHub Releases) ───────────────────────────────────────────────

def cmd_publish(args: argparse.Namespace) -> None:
    """Upload target/repo/<arch>/ to the GitHub release `repo-<arch>`.

    pacman reads `Server = …/releases/download/repo-$arch`; GitHub serves
    assets through redirects pacman follows. Release assets cannot be
    symlinks, so the repo-add links (rot.db -> rot.db.tar.gz, …) are
    uploaded as real files under the link names. This publishes: run it
    only when you mean to.
    """
    require_unprivileged()
    repo_root = TARGET / "repo"
    arches = sorted(d.name for d in repo_root.iterdir() if d.is_dir()) if repo_root.is_dir() else []
    if not arches:
        die("no signed repository: run `ci/rot-dev.py repo` first")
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
            shutil.copyfile(f.resolve(), staging / f.name)  # resolves repo-add symlinks
        exists = subprocess.run(["gh", "release", "view", tag], cwd=ROOT, capture_output=True).returncode == 0
        if not exists:
            run(["gh", "release", "create", tag, "--title", f"Rot repository ({arch})",
                 "--notes", "pacman repository; see docs. Assets are replaced on every publish.",
                 "--latest=false"], cwd=ROOT)
        run(["gh", "release", "upload", tag, "--clobber", *sorted(staging.iterdir())], cwd=ROOT)
        print(f"published {tag}: {len(list(staging.iterdir()))} files")
    print("then set `published = true` for the rot repository in arch/catalog.toml")


# ── ISO ─────────────────────────────────────────────────────────────────────

def cmd_iso(args: argparse.Namespace) -> None:
    """Build the live ISO: archiso releng + arch/iso overlay + local Rot repo."""
    if os.geteuid() != 0:
        die("mkarchiso needs root: run `sudo ci/rot-dev.py iso` (or build inside a VM)")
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
    shutil.copytree(ROOT / "arch" / "iso" / "airootfs", profile / "airootfs", dirs_exist_ok=True)
    repo.mkdir(parents=True)
    for p in pkgs:
        shutil.copy2(p, repo)
    run(["repo-add", "-q", repo / "rot.db.tar.gz", *sorted(repo.glob("*.pkg.tar.zst"))])
    with open(profile / "pacman.conf", "a") as f:
        f.write(f"\n[rot]\nSigLevel = Optional TrustAll\nServer = file://{repo}\n")
    # The same repository on the live medium, for rot-install's pacstrap.
    shutil.copytree(repo, profile / "airootfs" / "opt" / "rot" / "repo")
    profiledef = profile / "profiledef.sh"
    text = profiledef.read_text()
    for key in ("iso_name", "iso_label", "iso_publisher", "iso_application"):
        value = str(overlay[key]).replace('"', "")
        text = re.sub(rf"^{key}=.*$", f'{key}="{value}"', text, flags=re.M)
    profiledef.write_text(text)
    rot = TARGET / "release" / "rot"
    if not rot.is_file():
        die("target/release/rot is missing: run `cargo build --release -p rot` as your user first")
    with_args: list[str] = []
    for g in overlay.get("extra_groups", []):
        with_args += ["--with", str(g)]
    resolved = run([rot, "catalog", "resolve", str(overlay["profile"]), "--platform", "pc",
                    "--catalog", ROOT / "arch" / "catalog.toml", *with_args], capture=True)
    listing = profile / "packages.x86_64"
    extra = {str(p) for p in overlay.get("extra_packages", [])}
    names = set(listing.read_text().split()) | set(resolved.split()) | extra
    listing.write_text("\n".join(sorted(names)) + "\n")
    out = Path(args.out).resolve() if args.out else iso / "out"
    run(["mkarchiso", "-v", "-w", work, "-o", out, profile])


# ── VM ──────────────────────────────────────────────────────────────────────

VM = TARGET / "vm"
OVMF_CODE = Path("/usr/share/edk2/x64/OVMF_CODE.4m.fd")
OVMF_VARS = Path("/usr/share/edk2/x64/OVMF_VARS.4m.fd")


def uefi_args(vars_name: str) -> list[str]:
    """UEFI firmware (edk2-ovmf) with a per-VM writable variable store."""
    if not OVMF_CODE.is_file():
        die("UEFI firmware missing: install edk2-ovmf")
    vars_file = VM / vars_name
    if not vars_file.is_file():
        shutil.copyfile(OVMF_VARS, vars_file)
    return ["-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
            "-drive", f"if=pflash,format=raw,file={vars_file}"]
IMAGE = "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2"


def vm_ssh_base(port: int) -> list[str]:
    return ["ssh", "-q", "-i", str(VM / "id"), "-o", "StrictHostKeyChecking=no",
            "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5",
            "-p", str(port), "arch@127.0.0.1"]


def vm_running() -> bool:
    pidfile = VM / "qemu.pid"
    if not pidfile.is_file():
        return False
    try:
        os.kill(int(pidfile.read_text().strip()), 0)
    except (ValueError, ProcessLookupError, PermissionError):
        return False
    return True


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


def vm_up(port: int, seed_port: int) -> None:
    require_unprivileged()
    seed = VM / "seed"
    seed.mkdir(parents=True, exist_ok=True)
    if not (VM / "base.qcow2").is_file():
        print("downloading the Arch cloud image (checksum-verified)…")
        download_verified(IMAGE, VM / "base.qcow2")
    if not (VM / "id").is_file():
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", VM / "id"])
    if not (VM / "disk.qcow2").is_file():
        run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", "base.qcow2", "-F", "qcow2", VM / "disk.qcow2", "30G"])
    key = (VM / "id.pub").read_text().strip()
    (seed / "user-data").write_text(
        "#cloud-config\nusers:\n  - name: arch\n    sudo: ALL=(ALL) NOPASSWD:ALL\n"
        f"    ssh_authorized_keys:\n      - {key}\n")
    (seed / "meta-data").write_text("instance-id: rot-vm\nlocal-hostname: rotvm\n")
    (seed / "vendor-data").write_text("")
    if vm_running():
        print("VM already running")
        return
    stop_seed_server()
    server = subprocess.Popen([sys.executable, "-I", "-m", "http.server", str(seed_port), "--bind", "127.0.0.1"],
                              cwd=seed, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    (VM / "seed.pid").write_text(str(server.pid))
    # The test system always boots first, even when the extra disk holds a
    # bootable installation from an earlier installer test.
    drives = ["-drive", f"file={VM / 'disk.qcow2'},if=none,id=sys",
              "-device", "virtio-blk-pci,drive=sys,bootindex=0"]
    if (VM / "extra.qcow2").is_file():
        drives += ["-drive", f"file={VM / 'extra.qcow2'},if=none,id=extra",
                   "-device", "virtio-blk-pci,drive=extra,serial=rotextra,bootindex=1"]
    try:
        run(["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", "4096",
             *uefi_args("vars.fd"), *drives,
             "-nic", f"user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:{port}-:22",
             "-smbios", f"type=1,serial=ds=nocloud;s=http://10.0.2.2:{seed_port}/",
             "-device", "virtio-vga", "-display", "none",
             "-monitor", f"unix:{VM / 'monitor.sock'},server,nowait",
             "-serial", f"file:{VM / 'serial.log'}", "-daemonize", "-pidfile", VM / "qemu.pid"])
    except Failure:
        stop_seed_server()
        raise
    for _ in range(60):
        if subprocess.run([*vm_ssh_base(port), "true"], check=False).returncode == 0:
            print(f"VM up (ssh port {port})")
            return
        time.sleep(3)
    die(f"the VM did not come up; see {VM / 'serial.log'}")


def stop_seed_server() -> None:
    seed_pid = VM / "seed.pid"
    if seed_pid.is_file():
        try:
            os.kill(int(seed_pid.read_text().strip()), 15)
        except (ValueError, ProcessLookupError):
            pass
        seed_pid.unlink()


def vm_down(port: int) -> None:
    if vm_running():
        subprocess.run([*vm_ssh_base(port), "sudo", "systemctl", "poweroff"], check=False)
        for _ in range(20):
            if not vm_running():
                break
            time.sleep(1)
        if vm_running():
            os.kill(int((VM / "qemu.pid").read_text().strip()), 15)
    stop_seed_server()
    (VM / "qemu.pid").unlink(missing_ok=True)


def vm_shot(out: Path) -> None:
    out = out.resolve()
    with socket.socket(socket.AF_UNIX) as s:
        s.connect(str(VM / "monitor.sock"))
        s.sendall(f"screendump {out} -f png\n".encode())
        time.sleep(1)
    if not out.is_file():
        die("screendump produced no file")
    print(out)


def vm_trailing_options(args: argparse.Namespace) -> None:
    """`vm up --port 2232` puts the options after the action into `rest`
    (REMAINDER), where they were ignored and the default ports (possibly
    another VM's) were used. Take them out of `rest`, except for `ssh`,
    whose remainder is the remote command."""
    if args.action == "ssh":
        return
    rest, i = [], 0
    while i < len(args.rest):
        a = args.rest[i]
        name, eq, value = a.partition("=")
        if name in ("--port", "--seed-port"):
            if not eq:
                i += 1
                value = args.rest[i] if i < len(args.rest) else ""
            if not value.isdigit():
                die(f"{name} needs a port number")
            setattr(args, name[2:].replace("-", "_"), int(value))
        else:
            rest.append(a)
        i += 1
    args.rest = rest


def cmd_vm(args: argparse.Namespace) -> None:
    vm_trailing_options(args)
    port, seed_port = args.port, args.seed_port
    match args.action:
        case "up":
            vm_up(port, seed_port)
        case "ssh":
            sys.exit(subprocess.run([*vm_ssh_base(port), *args.rest], check=False).returncode)
        case "install":
            cmd_packages(argparse.Namespace(allow_dirty=True, noconfirm=True))
            pkgs = sorted((TARGET / "pkg").glob("*/*.pkg.tar.zst"))
            run(["scp", "-q", "-i", VM / "id", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
                 "-P", str(port), *pkgs, "arch@127.0.0.1:/tmp/"])
            names = [f"/tmp/{p.name}" for p in pkgs]
            run([*vm_ssh_base(port), "sudo", "pacman", "-U", "--noconfirm", *names])
        case "disk":
            size = args.rest[0] if args.rest else "20G"
            vm_down(port)
            (VM / "extra.qcow2").unlink(missing_ok=True)
            run(["qemu-img", "create", "-q", "-f", "qcow2", VM / "extra.qcow2", size])
            vm_up(port, seed_port)
        case "shot":
            vm_shot(Path(args.rest[0] if args.rest else str(VM / "shot.png")))
        case "boot-installed":
            # Boot only the disk an installer test wrote, as a fresh UEFI
            # machine; watch it on the serial log / a screenshot.
            disk = VM / "extra.qcow2"
            if not disk.is_file():
                die("no installed disk: run `vm disk` and an install first")
            if vm_running():
                die("stop the test VM first (`vm down`): the disk must not be in use twice")
            (VM / "vars-installed.fd").unlink(missing_ok=True)
            run(["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", "4096",
                 *uefi_args("vars-installed.fd"), "-drive", f"file={disk},if=virtio",
                 "-nic", "user,model=virtio-net-pci", "-device", "virtio-vga", "-display", "none",
                 "-monitor", f"unix:{VM / 'monitor.sock'},server,nowait",
                 "-serial", f"file:{VM / 'serial-installed.log'}", "-daemonize", "-pidfile", VM / "qemu.pid"])
            print(f"booting the installed disk; serial log: {VM / 'serial-installed.log'}")
        case "down":
            vm_down(port)
        case "reset":
            vm_down(port)
            for f in ("disk.qcow2", "extra.qcow2", "vars.fd", "vars-installed.fd"):
                (VM / f).unlink(missing_ok=True)
        case _:
            die(f"unknown vm action {args.action}")


# ── catalog check ───────────────────────────────────────────────────────────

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
    # Hardware rules recommend AUR drivers (legacy NVIDIA) too.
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


# ── gap check ───────────────────────────────────────────────────────────────

GAP_MARK = re.compile(r"ROT-GAP\(([a-z0-9][a-z0-9-]*)\)")
GAP_ROW = re.compile(r"^\| ([a-z0-9][a-z0-9-]*) \|", re.M)
SOURCE_SUFFIXES = {".rs", ".py", ".toml", ".sh", ".lua", ".in"}


def gap_markers() -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    skip = {"target", ".git", ".claude"}
    for path in ROOT.rglob("*"):
        if any(part in skip for part in path.relative_to(ROOT).parts) or path.suffix not in SOURCE_SUFFIXES:
            continue
        if not path.is_file():
            continue
        for n, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
            for gid in GAP_MARK.findall(line):
                found.setdefault(gid, []).append(f"{path.relative_to(ROOT)}:{n}")
    return found


def gap_rows() -> set[str]:
    doc = (ROOT / "docs" / "ARCHITECTURE.md").read_text()
    head, sep, table = doc.partition("### Gaps")
    if not sep:
        die("docs/ARCHITECTURE.md has no '### Gaps' section")
    return {m for m in GAP_ROW.findall(table) if m not in ("id",)}


def cmd_check_gaps(_: argparse.Namespace) -> None:
    markers, rows = gap_markers(), gap_rows()
    problems = [f"ROT-GAP({g}) at {', '.join(markers[g])} has no row in the Gaps table" for g in sorted(set(markers) - rows)]
    problems += [f"Gaps table row {g!r} has no ROT-GAP marker in the code" for g in sorted(rows - set(markers))]
    for p in problems:
        print(p)
    if problems:
        die(f"{len(problems)} gap inconsistency(ies)")
    print(f"gaps: {len(rows)} recorded, all marked in code")


# ── main ────────────────────────────────────────────────────────────────────

def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="rot-dev", description=__doc__.split("\n\n")[0] if __doc__ else None)
    sub = ap.add_subparsers(dest="command", required=True)
    p = sub.add_parser("packages", help="build Arch packages from HEAD into target/pkg")
    p.add_argument("--noconfirm", action="store_true", help="pass --noconfirm to makepkg")
    p.add_argument("--allow-dirty", action="store_true", help="do not mention uncommitted changes")
    p.set_defaults(fn=cmd_packages)
    p = sub.add_parser("key", help="Rot signing key: init | export | show | extend")
    p.add_argument("action", choices=["init", "export", "show", "extend"])
    p.set_defaults(fn=cmd_key)
    p = sub.add_parser("repo", help="sign built packages into target/repo with the managed key")
    p.set_defaults(fn=cmd_repo)
    p = sub.add_parser("publish", help="upload target/repo to GitHub releases repo-<arch> (publishes!)")
    p.set_defaults(fn=cmd_publish)
    p = sub.add_parser("iso", help="build the live ISO (root; needs archiso)")
    p.add_argument("--out", help="output directory (default target/iso/out)")
    p.set_defaults(fn=cmd_iso)
    p = sub.add_parser("vm", help="disposable Arch VM: up|ssh|install|disk|shot|down|reset")
    p.add_argument("action", choices=["up", "ssh", "install", "disk", "boot-installed", "shot", "down", "reset"])
    p.add_argument("rest", nargs=argparse.REMAINDER, help="command (ssh), size (disk) or file (shot)")
    p.add_argument("--port", type=int, default=int(os.environ.get("ROT_VM_PORT", "2222")))
    p.add_argument("--seed-port", type=int, default=int(os.environ.get("ROT_VM_SEED_PORT", "8642")))
    p.set_defaults(fn=cmd_vm)
    p = sub.add_parser("check-catalog", help="verify catalog names against live repositories and the AUR")
    p.add_argument("--cache", help="repository database cache (default target/repo-cache)")
    p.add_argument("--no-aur", action="store_true")
    p.set_defaults(fn=cmd_check_catalog)
    p = sub.add_parser("check-gaps", help="ROT-GAP markers and the Gaps table agree")
    p.set_defaults(fn=cmd_check_gaps)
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
