//! Exact contents of every file the installer writes. Pure functions:
//! the confirmation screen can show them and tests can pin them.
//!
//! Rot follows Arch conventions: drop-ins where the tool supports them
//! (`/etc/mkinitcpio.conf.d/`, `/etc/sudoers.d/`), the systemd mkinitcpio
//! hooks, systemd-boot on UEFI PCs, and `/etc/kernel/cmdline` as the one
//! place the kernel command line lives.

use rot_core::catalog::Repository;

/// One `/etc/fstab` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsEntry {
    /// `UUID=…`, `PARTUUID=…` or a device path.
    pub spec: String,
    pub target: String,
    pub fstype: String,
    pub options: String,
    /// fsck pass: 1 for root (ext4/xfs), 2 for others, 0 for btrfs/swap/vfat-less.
    pub pass: u8,
}

pub fn fstab(entries: &[FsEntry]) -> String {
    let mut out = String::from(
        "# /etc/fstab — written by the Rot installer.\n# <spec> <target> <type> <options> <dump> <pass>\n",
    );
    for e in entries {
        out.push_str(&format!(
            "{} {} {} {} 0 {}\n",
            e.spec, e.target, e.fstype, e.options, e.pass
        ));
    }
    out
}

/// How the root file system is found at boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSpec {
    /// File system UUID of root (inside LUKS when encrypted).
    pub fs_uuid: String,
    pub fstype: String,
    /// LUKS container UUID, when encrypted.
    pub luks_uuid: Option<String>,
    /// Btrfs subvolume mounted as `/`.
    pub subvol: Option<String>,
}

/// The kernel command line (`/etc/kernel/cmdline` and boot entries).
pub fn kernel_cmdline(root: &RootSpec, extra: &[&str]) -> String {
    let mut v = Vec::new();
    match &root.luks_uuid {
        Some(l) => {
            v.push(format!("rd.luks.name={l}=cryptroot"));
            v.push("root=/dev/mapper/cryptroot".to_string());
        }
        None => v.push(format!("root=UUID={}", root.fs_uuid)),
    }
    if let Some(s) = &root.subvol {
        v.push(format!("rootflags=subvol={s}"));
    }
    v.push("rw".into());
    v.extend(extra.iter().map(|s| s.to_string()));
    v.join(" ")
}

/// `/etc/mkinitcpio.conf.d/rot.conf`: systemd-based initramfs. The `kms`
/// hook is left out with the NVIDIA driver so nouveau is never loaded early.
pub fn mkinitcpio_dropin(encrypted: bool, nvidia: bool) -> String {
    let mut hooks = vec!["base", "systemd", "autodetect", "microcode", "modconf"];
    if !nvidia {
        hooks.push("kms");
    }
    hooks.extend(["keyboard", "sd-vconsole", "block"]);
    if encrypted {
        hooks.push("sd-encrypt");
    }
    hooks.extend(["filesystems", "fsck"]);
    format!(
        "# Rot installer: systemd-based initramfs. Edit or remove this drop-in;\n# mkinitcpio.conf itself is untouched.\nHOOKS=({})\n",
        hooks.join(" ")
    )
}

/// `/boot/loader/loader.conf` for systemd-boot. The editor is disabled:
/// editing the command line at boot would bypass the lock screen's purpose.
pub fn loader_conf(default_entry: &str) -> String {
    format!("default {default_entry}\ntimeout 3\nconsole-mode keep\neditor no\n")
}

/// An installed kernel package and the file names its mkinitcpio preset
/// produces in `/boot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kernel {
    /// Package name (`linux`, `linux-lts`, `linux-aarch64`, …).
    pub package: String,
    /// Kernel image, relative to `/boot` (`vmlinuz-linux`, `Image`).
    pub image: String,
    /// Initramfs base name without `.img` (`initramfs-linux`).
    pub initramfs: String,
}

impl Kernel {
    /// The file names Arch and Arch Linux ARM use for a kernel package;
    /// `None` for a package that is not a kernel Rot knows.
    pub fn for_package(package: &str) -> Option<Kernel> {
        let (image, initramfs) = match package {
            "linux" | "linux-lts" | "linux-zen" | "linux-hardened" | "linux-asahi" => {
                (format!("vmlinuz-{package}"), format!("initramfs-{package}"))
            }
            // ALARM's generic kernel keeps the upstream image name and the
            // `linux` preset.
            "linux-aarch64" => ("Image".to_string(), "initramfs-linux".to_string()),
            _ => return None,
        };
        Some(Kernel {
            package: package.into(),
            image,
            initramfs,
        })
    }

    /// The mkinitcpio preset name: `/etc/mkinitcpio.d/<name>.preset`.
    pub fn preset(&self) -> &str {
        self.initramfs
            .strip_prefix("initramfs-")
            .unwrap_or(&self.initramfs)
    }

    /// The systemd-boot entry file name, e.g. `rot-linux-lts-fallback.conf`.
    pub fn entry_name(&self, fallback: bool) -> String {
        format!(
            "rot-{}{}.conf",
            self.package,
            if fallback { "-fallback" } else { "" }
        )
    }
}

/// A systemd-boot entry for one installed kernel. Microcode is in the
/// initramfs (`microcode` hook).
pub fn loader_entry(kernel: &Kernel, cmdline: &str, fallback: bool) -> String {
    let (suffix, label) = if fallback {
        ("-fallback", " (fallback initramfs)")
    } else {
        ("", "")
    };
    format!(
        "title   Rot ({}){label}\nlinux   /{}\ninitrd  /{}{suffix}.img\noptions {cmdline}\n",
        kernel.package, kernel.image, kernel.initramfs
    )
}

/// `GRUB_CMDLINE_LINUX` for a kernel command line: grub-mkconfig adds
/// `root=`, `rootflags=` and `rw` itself from the probed root file system.
pub fn grub_cmdline(cmdline: &str) -> String {
    cmdline
        .split_whitespace()
        .filter(|w| !w.starts_with("root=") && !w.starts_with("rootflags=") && *w != "rw")
        .collect::<Vec<_>>()
        .join(" ")
}

/// `/etc/systemd/zram-generator.conf`: one zstd-compressed zram swap device
/// of half the memory, at most 8 GiB.
pub fn zram_generator() -> &'static str {
    "# Compressed swap in RAM (Rot installer).\n[zram0]\nzram-size = min(ram / 2, 8192)\ncompression-algorithm = zstd\n"
}

/// The command of a `.desktop` session file's `Exec=` key, with field codes
/// (`%U`, …) removed.
pub fn desktop_exec(desktop_file: &str) -> Option<String> {
    let mut in_entry = false;
    for line in desktop_file.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_entry = t == "[Desktop Entry]";
        } else if in_entry && let Some(v) = t.strip_prefix("Exec=") {
            let cmd: Vec<&str> = v
                .split_whitespace()
                .filter(|w| !(w.len() == 2 && w.starts_with('%')))
                .collect();
            return (!cmd.is_empty()).then(|| cmd.join(" "));
        }
    }
    None
}

/// `/etc/locale.gen`; each entry is `(locale, charset)` from the matching
/// `SUPPORTED` line (`de_DE@euro` is `ISO-8859-15`, which its name does
/// not say).
pub fn locale_gen(locales: &[(&str, &str)]) -> String {
    let mut out =
        String::from("# Locales generated by locale-gen (written by the Rot installer).\n");
    for (l, charset) in locales {
        out.push_str(&format!("{l} {charset}\n"));
    }
    out
}

/// The charset of `locale` when `SUPPORTED` does not list it: the part
/// after the dot, else UTF-8.
pub fn guess_charset(locale: &str) -> &str {
    locale.rsplit_once('.').map_or("UTF-8", |(_, c)| c)
}

/// The images a kernel's mkinitcpio preset builds: the names in its
/// `PRESETS=(...)` array (bash syntax: quotes, comments, line breaks); the
/// last assignment wins. Empty when there is none.
pub fn preset_names(preset: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in preset.lines() {
        let mut rest = line;
        if !inside {
            let Some(r) = line.trim_start().strip_prefix("PRESETS=(") else {
                continue;
            };
            out.clear();
            inside = true;
            rest = r;
        }
        let mut word = String::new();
        let mut quote: Option<char> = None;
        for c in rest.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => word.push(c),
                (None, '\'' | '"') => quote = Some(c),
                (None, '#') => break,
                (None, ')') => {
                    inside = false;
                    break;
                }
                (None, c) if c.is_whitespace() => {
                    if !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                }
                (None, c) => word.push(c),
            }
        }
        if !word.is_empty() {
            out.push(word);
        }
    }
    out
}

pub fn locale_conf(locale: &str) -> String {
    format!("LANG={locale}\n")
}

/// `/etc/vconsole.conf`; Terminus when installed (Rot's console face).
pub fn vconsole(keymap: &str, terminus: bool) -> String {
    let mut s = format!("KEYMAP={keymap}\n");
    if terminus {
        s.push_str("FONT=ter-v16n\n");
    }
    s
}

/// `/etc/greetd/config.toml`: tuigreet on the first VT, remembering the
/// last user and session; `session` is the catalog desktop's command.
pub fn greetd_config(session: &str) -> String {
    format!(
        "# greetd (Rot installer). The greeter runs as the unprivileged `greeter` user.\n\
         [terminal]\nvt = 1\n\n[default_session]\n\
         command = \"tuigreet --time --remember --remember-user-session --asterisks --cmd {}\"\n\
         user = \"greeter\"\n",
        session.replace(['"', '\\'], "")
    )
}

/// Set `KEY="value"` assignments in a shell-style config such as snapper's
/// `/usr/share/snapper/config-templates/default`, keeping comments and
/// every other line; missing keys are appended.
pub fn set_shell_vars(template: &str, vars: &[(&str, &str)]) -> String {
    let mut done = std::collections::BTreeSet::new();
    let mut out = String::new();
    for line in template.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim());
        match key.and_then(|k| vars.iter().enumerate().find(|(_, (n, _))| *n == k)) {
            Some((i, (name, value))) => {
                out.push_str(&format!("{name}=\"{value}\"\n"));
                done.insert(i);
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for (i, (k, v)) in vars.iter().enumerate() {
        if !done.contains(&i) {
            out.push_str(&format!("{k}=\"{v}\"\n"));
        }
    }
    out
}

/// Rot's snapper policy for `/`: pre/post pairs from snap-pac around every
/// pacman transaction, no hourly timeline, bounded count and space.
pub const SNAPPER_ROOT: &[(&str, &str)] = &[
    ("SUBVOLUME", "/"),
    ("FSTYPE", "btrfs"),
    ("ALLOW_GROUPS", "wheel"),
    ("SYNC_ACL", "yes"),
    ("TIMELINE_CREATE", "no"),
    ("NUMBER_CLEANUP", "yes"),
    ("NUMBER_LIMIT", "10"),
    ("NUMBER_LIMIT_IMPORTANT", "5"),
    ("SPACE_LIMIT", "0.3"),
    ("FREE_LIMIT", "0.2"),
];

pub fn hostname(h: &str) -> String {
    format!("{h}\n")
}

/// `/etc/sudoers.d/10-rot-wheel`, mode 0440, checked with `visudo -cf`.
pub fn sudoers_wheel() -> &'static str {
    "# Members of wheel may use sudo (Rot installer).\n%wheel ALL=(ALL:ALL) ALL\n"
}

/// The target's `/etc/pacman.conf`, derived from the stock file: enables
/// `[multilib]` when asked, inserts platform repositories marked `first`
/// before `[core]` and appends the others. Everything else is untouched,
/// so the file still diffs cleanly against pacman's `.pacnew`.
pub fn pacman_conf(stock: &str, repos: &[&Repository], multilib: bool) -> String {
    let render = |r: &Repository| format!("# {} (Rot)\n{}", r.name, r.pacman_conf());
    let first: String = repos
        .iter()
        .filter(|r| r.first)
        .map(|r| render(r))
        .collect();
    let last: String = repos
        .iter()
        .filter(|r| !r.first && r.replaces_arch.is_empty())
        .map(|r| render(r))
        .collect();
    let mut out = String::new();
    let mut in_multilib = false;
    let mut inserted = false;
    for line in stock.lines() {
        let t = line.trim();
        if !inserted && !first.is_empty() && (t == "[core]" || t == "#[core-testing]") {
            out.push_str(&first);
            inserted = true;
        }
        if multilib && (t == "#[multilib]" || (in_multilib && t.starts_with("#Include"))) {
            in_multilib = t == "#[multilib]";
            out.push_str(&line.replacen('#', "", 1));
            out.push('\n');
            continue;
        }
        if t.starts_with('[') || (t.starts_with("#[") && t != "#[multilib]") {
            in_multilib = false;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !first.is_empty() && !inserted {
        out.push_str(&first);
    }
    if !last.is_empty() {
        out.push('\n');
        out.push_str(&last);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rot_core::catalog::{BUILTIN, Catalog};

    #[test]
    fn cmdline_and_entries() {
        let plain = RootSpec {
            fs_uuid: "u1".into(),
            fstype: "ext4".into(),
            luks_uuid: None,
            subvol: None,
        };
        assert_eq!(kernel_cmdline(&plain, &["quiet"]), "root=UUID=u1 rw quiet");
        let enc = RootSpec {
            fs_uuid: "u1".into(),
            fstype: "btrfs".into(),
            luks_uuid: Some("l1".into()),
            subvol: Some("@".into()),
        };
        let c = kernel_cmdline(&enc, &[]);
        assert_eq!(
            c,
            "rd.luks.name=l1=cryptroot root=/dev/mapper/cryptroot rootflags=subvol=@ rw"
        );
        let lts = Kernel::for_package("linux-lts").unwrap();
        let e = loader_entry(&lts, &c, true);
        assert!(
            e.contains("initrd  /initramfs-linux-lts-fallback.img")
                && e.contains("linux   /vmlinuz-linux-lts")
                && e.contains("(fallback initramfs)")
        );
        assert_eq!(lts.entry_name(true), "rot-linux-lts-fallback.conf");
        let arm = Kernel::for_package("linux-aarch64").unwrap();
        assert!(
            loader_entry(&arm, &c, false).contains("linux   /Image\ninitrd  /initramfs-linux.img")
        );
        assert_eq!(grub_cmdline(&c), "rd.luks.name=l1=cryptroot");
        assert_eq!(
            desktop_exec(
                "[Desktop Entry]\nName=Niri\nExec=niri-session %U\n[Desktop Action x]\nExec=y\n"
            ),
            Some("niri-session".into())
        );
        assert!(loader_conf("rot-linux.conf").contains("editor no"));
    }

    #[test]
    fn initramfs_hooks() {
        let h = mkinitcpio_dropin(true, true);
        assert!(h.contains("block sd-encrypt filesystems") && !h.contains(" kms "));
        assert!(mkinitcpio_dropin(false, false).contains("modconf kms keyboard"));
    }

    #[test]
    fn pacman_conf_transform() {
        let stock = "[options]\nArchitecture = auto\n\n#[core-testing]\n#Include = /etc/pacman.d/mirrorlist\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n\n[extra]\nInclude = /etc/pacman.d/mirrorlist\n\n#[multilib-testing]\n#Include = /etc/pacman.d/mirrorlist\n\n#[multilib]\n#Include = /etc/pacman.d/mirrorlist\n";
        let c = Catalog::parse(BUILTIN).unwrap();
        let pc = pacman_conf(stock, &c.repositories_for("pc"), true);
        assert!(
            pc.contains("\n[multilib]\nInclude = /etc/pacman.d/mirrorlist\n"),
            "{pc}"
        );
        assert!(
            pc.contains("#[multilib-testing]\n#Include"),
            "testing stays disabled: {pc}"
        );
        assert!(
            !pc.contains("[rot]"),
            "unpublished repositories are never configured"
        );
        let mut published = c
            .repositories
            .iter()
            .find(|r| r.id == "rot")
            .unwrap()
            .clone();
        published.published = true;
        let with_rot = pacman_conf(stock, &[&published], false);
        assert!(with_rot.trim_end().ends_with(
            "Server = https://github.com/computatorium/rot/releases/download/repo-$arch"
        ));
        let mac = pacman_conf(stock, &c.repositories_for("apple-silicon"), false);
        let asahi = mac.find("[asahi-alarm]").unwrap();
        assert!(
            asahi < mac.find("#[core-testing]").unwrap(),
            "asahi-alarm precedes Arch repos"
        );
        assert!(mac.contains("#[multilib]"));
    }

    #[test]
    fn greetd() {
        let g = greetd_config("sway");
        let v: toml::Table = toml::from_str(&g).unwrap();
        assert_eq!(v["default_session"]["user"].as_str(), Some("greeter"));
        assert!(
            v["default_session"]["command"]
                .as_str()
                .unwrap()
                .ends_with("--cmd sway")
        );
    }

    #[test]
    fn shell_vars() {
        let t = "# comment\nSUBVOLUME=\"/x\"\nNUMBER_LIMIT=\"50\"\nOTHER=\"keep\"\n";
        let o = set_shell_vars(
            t,
            &[("SUBVOLUME", "/"), ("NUMBER_LIMIT", "10"), ("NEW", "1")],
        );
        assert_eq!(
            o,
            "# comment\nSUBVOLUME=\"/\"\nNUMBER_LIMIT=\"10\"\nOTHER=\"keep\"\nNEW=\"1\"\n"
        );
    }

    #[test]
    fn small_files() {
        assert_eq!(
            locale_gen(&[("en_US.UTF-8", "UTF-8"), ("de_DE@euro", "ISO-8859-15")])
                .lines()
                .nth(2),
            Some("de_DE@euro ISO-8859-15")
        );
        assert_eq!(guess_charset("de_DE.ISO-8859-1"), "ISO-8859-1");
        assert_eq!(
            preset_names("# PRESETS=('x')\nPRESETS=('default' \"fallback\") # both\n"),
            ["default", "fallback"]
        );
        assert_eq!(
            preset_names("PRESETS=(\n  default # image\n  #fallback\n)\nfoo=1\n"),
            ["default"]
        );
        assert!(preset_names("PRESETS=()\n").is_empty());
        assert_eq!(
            vconsole("de-latin1", true),
            "KEYMAP=de-latin1\nFONT=ter-v16n\n"
        );
        let f = fstab(&[FsEntry {
            spec: "UUID=x".into(),
            target: "/".into(),
            fstype: "ext4".into(),
            options: "rw,relatime".into(),
            pass: 1,
        }]);
        assert!(f.ends_with("UUID=x / ext4 rw,relatime 0 1\n"));
    }
}
