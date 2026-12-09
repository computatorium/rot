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


def note(msg: str) -> None:
    """Progress and status: stderr. Results (fingerprints, paths) go to stdout."""
    print(msg, file=sys.stderr)


def warn(msg: str) -> None:
    """A warning that does not stop the command."""
    print(f"rot-dev: warning: {msg}", file=sys.stderr)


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
        warn("uncommitted changes are not included (packages build from HEAD)")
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
        flags = ["--cleanbuild", "--force"] + (["--noconfirm"] if args.noconfirm else []) + \
            (["--nocheck"] if getattr(args, "nocheck", False) else [])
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
    elif args.action == "extend":
        fpr = managed_fingerprint()
        gpg("--passphrase", "", "--quick-set-expire", fpr, "2y")
        note(f"{fpr} now expires in 2 years; run `key export` and rebuild rot-keyring")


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
        note(f"clients: pacman-key --add rot.asc && pacman-key --lsign-key {key}")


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
    note("then set `published = true` for the rot repository in arch/catalog.toml")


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
BASE_IMAGE = VM / "base.qcow2"
VM_KEY = VM / "id"
OVMF_CODE = Path("/usr/share/edk2/x64/OVMF_CODE.4m.fd")
OVMF_VARS = Path("/usr/share/edk2/x64/OVMF_VARS.4m.fd")
IMAGE = "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2"
# Installed systems: a login prompt on the serial console (systemd-getty-generator
# credential) and the kernel's messages there too (systemd-boot appends this
# SMBIOS string to the command line; GRUB ignores it).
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


# QEMU `sendkey` names for the characters `vm keys` types.
KEY_NAMES = {" ": "spc", "\n": "ret", "\t": "tab", "-": "minus", "=": "equal", ".": "dot",
             ",": "comma", "/": "slash", ";": "semicolon", "'": "apostrophe", "[": "bracket_left",
             "]": "bracket_right", "\\": "backslash", "`": "grave_accent"}
SHIFTED = {"_": "minus", "+": "equal", ">": "dot", "<": "comma", "?": "slash", ":": "semicolon",
           '"': "apostrophe", "{": "bracket_left", "}": "bracket_right", "|": "backslash", "~": "grave_accent",
           "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9", ")": "0"}


def sendkey_names(text: str) -> list[str]:
    """`vm keys` text -> QEMU key names. `<name>` sends a key by its QEMU
    name (`<ret>`, `<esc>`, `<ctrl-c>`, `<down>`)."""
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
    """A disposable QEMU machine in target/vm (the default) or target/vm/<name>.

    The Arch cloud image and the SSH key in target/vm are shared. Disks are
    the directory's qcow2 files: `disk.qcow2` (the test system, cloud image
    overlay) and any other `<serial>.qcow2`, attached with that serial
    (`extra.qcow2` keeps its historical serial `rotextra`).
    """

    def __init__(self, name: str, port: int, seed_port: int) -> None:
        if name and not re.fullmatch(r"[a-z0-9][a-z0-9-]*", name):
            die(f"VM name {name!r}: use lower-case letters, digits and '-'")
        self.name = name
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

    def ssh_base(self) -> list[str]:
        return ["ssh", "-q", "-i", str(VM_KEY), "-o", "StrictHostKeyChecking=no",
                "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15",
                "-p", str(self.port), "arch@127.0.0.1"]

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

    def firmware(self, bios: bool, vars_name: str, fresh: bool) -> list[str]:
        """UEFI (edk2-ovmf, per-VM variable store) unless `bios` (SeaBIOS)."""
        if bios:
            return []
        if not OVMF_CODE.is_file():
            die("UEFI firmware missing: install edk2-ovmf")
        vars_file = self.path(vars_name)
        if fresh or not vars_file.is_file():
            shutil.copyfile(OVMF_VARS, vars_file)
        return ["-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_CODE}",
                "-drive", f"if=pflash,format=raw,file={vars_file}"]

    def seed(self) -> list[str]:
        """cloud-init NoCloud seed served over HTTP (cloud image and archiso)."""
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

    def start(self, args: list[str], *, ssh: bool, memory: str = "4096") -> None:
        """Start QEMU in the background: monitor socket, serial console on a
        socket (`vm console`) logged to serial.log, user networking."""
        if self.running():
            die(f"the VM {self.name or 'test'} is already running (`vm down` first)")
        fwd = f",hostfwd=tcp:127.0.0.1:{self.port}-:22" if ssh else ""
        self.path("serial.log").unlink(missing_ok=True)
        try:
            run(["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-smp", "4", "-m", memory, *args,
                 "-nic", f"user,model=virtio-net-pci{fwd}",
                 "-device", "virtio-vga", "-display", "none",
                 "-monitor", f"unix:{self.path('monitor.sock')},server,nowait",
                 "-chardev", f"socket,id=ser0,path={self.path('serial.sock')},server=on,wait=off,logfile={self.path('serial.log')}",
                 "-serial", "chardev:ser0", "-daemonize", "-pidfile", self.path("qemu.pid")])
        except Failure:
            self.stop_seed_server()
            raise

    def wait_ssh(self, tries: int = 100) -> None:
        for _ in range(tries):
            if subprocess.run([*self.ssh_base(), "true"], check=False).returncode == 0:
                note(f"VM {self.name or 'test'} up (ssh port {self.port})")
                return
            if not self.running():
                die(f"the VM stopped; see {self.path('serial.log')}")
            time.sleep(3)
        die(f"the VM did not come up; see {self.path('serial.log')}")

    def up(self, bios: bool) -> None:
        require_unprivileged()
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
        # The test system always boots first, even when an extra disk holds a
        # bootable installation from an earlier installer test.
        drives = ["-drive", f"file={self.path('disk.qcow2')},if=none,id=sys",
                  "-device", "virtio-blk-pci,drive=sys,bootindex=0", *self.disk_args(self.disks(), 1)]
        self.start([*self.firmware(bios, "vars.fd", False), *self.seed(), *drives], ssh=True)
        self.wait_ssh()

    def boot_iso(self, iso: Path, bios: bool) -> None:
        """Boot the live ISO (first) with the directory's disks; cloud-init
        on the medium gives SSH access as `arch`."""
        require_unprivileged()
        if not iso.is_file():
            die(f"{iso} does not exist (build it with `ci/rot-dev.py iso-vm`)")
        self.dir.mkdir(parents=True, exist_ok=True)
        if not VM_KEY.is_file():
            run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", VM_KEY])
        cd = ["-drive", f"file={iso},media=cdrom,if=none,id=cd,readonly=on",
              "-device", "virtio-scsi-pci", "-device", "scsi-cd,drive=cd,bootindex=0"]
        self.start([*self.firmware(bios, "vars.fd", True), *self.seed(), *cd, *self.disk_args(self.disks(), 1),
                    *SERIAL_CREDENTIALS], ssh=True)
        self.wait_ssh()

    def boot_disk(self, disk: Path, bios: bool) -> None:
        """Boot only `disk` as a fresh machine (installed-system test); the
        serial console gets a login prompt."""
        if not disk.is_file():
            die(f"{disk} does not exist")
        vars_name = f"vars-{disk.stem}.fd"
        self.start([*self.firmware(bios, vars_name, False), *self.disk_args([disk], 0), *SERIAL_CREDENTIALS],
                   ssh=False)
        note(f"booting {disk.name}; serial log: {self.path('serial.log')}")

    def down(self) -> None:
        if self.running():
            if self.path("seed.pid").is_file():
                subprocess.run([*self.ssh_base(), "sudo", "systemctl", "poweroff"], check=False,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
            else:
                self.monitor("system_powerdown")
            for _ in range(30):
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

    def keys(self, text: str, delay: float) -> None:
        for k in sendkey_names(text):
            self.monitor(f"sendkey {k}")
            time.sleep(delay)

    def console(self, user: str, password: str, command: str, timeout: float) -> int:
        """Log in on the serial console, run `command` with a shell, print its
        output, log out; returns the command's exit status."""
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
            # A shell left logged in by an interrupted run: log it out first.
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
            # The markers are split in the command so its echo never matches.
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
    """`vm up --port 2232` puts the options after the action into `rest`
    (REMAINDER), where they were ignored and the default ports (possibly
    another VM's) were used. Take the known options out of `rest`, except
    for `ssh` and `console` after `--`, whose remainder is the remote command."""
    rest, i = [], 0
    flags = {"--bios"}
    valued = {"--port", "--seed-port", "--name", "--user", "--timeout", "--disk"}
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
    vm = Vm(args.name, args.port, args.seed_port)
    match args.action:
        case "up":
            vm.up(args.bios)
        case "ssh":
            sys.exit(subprocess.run([*vm.ssh_base(), *args.rest], check=False).returncode)
        case "copy":
            if not args.rest:
                die("vm copy <file>… (copied to /tmp/ in the VM)")
            vm.copy_in([Path(f) for f in args.rest])
        case "fetch":
            if len(args.rest) != 2:
                die("vm fetch <remote path> <local path>")
            vm.copy_out(args.rest[0], Path(args.rest[1]))
        case "install":
            cmd_packages(argparse.Namespace(allow_dirty=True, noconfirm=True, nocheck=True))
            pkgs = sorted((TARGET / "pkg").glob("*/*.pkg.tar.zst"))
            vm.copy_in(pkgs)
            vm.ssh("sudo", "pacman", "-U", "--noconfirm", *[f"/tmp/{p.name}" for p in pkgs])
        case "disk":
            # vm disk [SIZE [NAME]]: a blank disk NAME.qcow2 (serial NAME), attached at the next start.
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
            vm.monitor(f"screendump {out} -f png")
            time.sleep(1)
            if not out.is_file():
                die("screendump produced no file")
            print(out)
        case "keys":
            vm.keys(" ".join(args.rest), 0.05)
        case "serial":
            # A line on the serial console (a passphrase prompt, a login).
            with socket.socket(socket.AF_UNIX) as s:
                s.connect(str(vm.path("serial.sock")))
                s.sendall(" ".join(args.rest).encode() + b"\n")
        case "console":
            if not args.rest:
                die("vm console [--user NAME] -- <command>  (password in ROT_VM_PASSWORD)")
            sys.exit(vm.console(args.user, os.environ.get("ROT_VM_PASSWORD", ""), " ".join(args.rest), args.timeout))
        case "wait-login":
            # Wait until the serial console shows a login prompt (a booted installed system).
            end = time.monotonic() + args.timeout
            while time.monotonic() < end:
                log = vm.path("serial.log")
                if log.is_file() and b"login: " in log.read_bytes():
                    note("login prompt on the serial console")
                    return
                if not vm.running():
                    die(f"the VM stopped; see {vm.path('serial.log')}")
                time.sleep(2)
            die(f"no login prompt within {args.timeout} s; see {vm.path('serial.log')}")
        case "down":
            vm.down()
        case "reset":
            vm.down()
            for f in [vm.path("disk.qcow2"), *vm.disks(), *vm.dir.glob("vars*.fd")]:
                f.unlink(missing_ok=True)
        case _:
            die(f"unknown vm action {args.action}")


def latest_iso() -> Path:
    isos = sorted((TARGET / "iso" / "out").glob("*.iso"), key=lambda p: p.stat().st_mtime)
    if not isos:
        die("no ISO in target/iso/out: run `ci/rot-dev.py iso-vm` first")
    return isos[-1]


def cmd_iso_vm(args: argparse.Namespace) -> None:
    """Build the live ISO inside a disposable Arch VM (mkarchiso needs root,
    which rot-dev never takes on the host): copy `git archive HEAD`, the
    built packages and target/release/rot in, run `rot-dev iso` there as
    root, copy the ISO back to target/iso/out, delete the VM."""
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
            script = " && ".join([
                "set -e",
                "sudo pacman -Sy --noconfirm --needed archlinux-keyring",
                "sudo pacman -Su --noconfirm --needed archiso",
                "rm -rf ~/rot && tar -xf /tmp/src.tar -C ~",
                "mkdir -p ~/rot/target/pkg/rot ~/rot/target/release",
                "mv /tmp/*.pkg.tar.zst ~/rot/target/pkg/rot/",
                "mv /tmp/rot ~/rot/target/release/rot",
                "sudo python3 -I ~/rot/ci/rot-dev.py iso",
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


# ── packaging check ─────────────────────────────────────────────────────────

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
    return problems


def cmd_check_packaging(_: argparse.Namespace) -> None:
    pkgbuild = (ROOT / "arch" / "pkgbuilds" / "rot" / "PKGBUILD").read_text()
    catalog = tomllib.loads((ROOT / "arch" / "catalog.toml").read_text())
    ui_apps = {d.parent.name for d in (ROOT / "apps").glob("*/Cargo.toml")
               if re.search(r"^rot-ui\b", d.read_text(), re.M)}
    problems = packaging_problems(pkgbuild, catalog, ui_apps)
    for p in problems:
        print(p)
    if problems:
        die(f"{len(problems)} packaging problem(s)")
    print(f"packaging: PKGBUILD and catalog agree, {len(ui_apps)} rot-ui apps use _rot_ui_app")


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
    p.add_argument("--nocheck", action="store_true", help="skip the PKGBUILD's check() (tests)")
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
    p.add_argument("--port", type=int, default=int(os.environ.get("ROT_VM_PORT", "2222")))
    p.add_argument("--seed-port", type=int, default=int(os.environ.get("ROT_VM_SEED_PORT", "8642")))
    p.set_defaults(fn=cmd_vm)
    p = sub.add_parser("check-catalog", help="verify catalog names against live repositories and the AUR")
    p.add_argument("--cache", help="repository database cache (default target/repo-cache)")
    p.add_argument("--no-aur", action="store_true")
    p.set_defaults(fn=cmd_check_catalog)
    p = sub.add_parser("check-packaging", help="PKGBUILD packages match the catalog; rot-ui apps use _rot_ui_app")
    p.set_defaults(fn=cmd_check_packaging)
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
