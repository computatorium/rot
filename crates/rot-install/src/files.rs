use rot_core::catalog::Repository;
use rot_core::greeter::Greeter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsEntry {
    pub spec: String,
    pub target: String,
    pub fstype: String,
    pub options: String,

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSpec {
    pub fs_uuid: String,
    pub fstype: String,

    pub luks_uuid: Option<String>,

    pub subvol: Option<String>,
}

pub const HARDENING: [&str; 5] = [
    "lsm=landlock,lockdown,yama,integrity,apparmor,bpf",
    "init_on_alloc=1",
    "page_alloc.shuffle=1",
    "randomize_kstack_offset=on",
    "slab_nomerge",
];

pub const HARDENING_X86: &str = "vsyscall=none";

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

pub fn mkinitcpio_dropin(encrypted: bool, nvidia: bool) -> String {
    let mut hooks = vec![
        "base",
        "systemd",
        "plymouth",
        "autodetect",
        "microcode",
        "modconf",
    ];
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

pub fn mkinitcpio_preset(kernel: &Kernel, unified: bool) -> String {
    let outputs = if unified {
        format!(
            "default_uki=\"{}\"\nfallback_uki=\"{}\"\n",
            crate::secure::uki_path(kernel, false),
            crate::secure::uki_path(kernel, true)
        )
    } else {
        format!(
            "default_image=\"/boot/{initramfs}.img\"\nfallback_image=\"/boot/{initramfs}-fallback.img\"\n",
            initramfs = kernel.initramfs
        )
    };
    format!(
        "# Rot installer: a default and a fallback initramfs for each kernel.\nALL_config=\"/etc/mkinitcpio.conf\"\nALL_kver=\"/boot/{image}\"\nPRESETS=('default' 'fallback')\n{outputs}fallback_options=\"-S autodetect\"\n",
        image = kernel.image
    )
}

pub fn plymouthd_conf() -> &'static str {
    "# Rot installer: boot splash theme (generated from the Rot palette).\n[Daemon]\nTheme=rot\nShowDelay=0\n"
}

pub fn loader_conf(default_entry: &str) -> String {
    format!("default {default_entry}\ntimeout 3\nconsole-mode keep\neditor no\n")
}

pub fn shared_loader_conf(default_entry: &str) -> String {
    format!("default {default_entry}\ntimeout 5\nconsole-mode keep\neditor no\n")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kernel {
    pub package: String,

    pub image: String,

    pub initramfs: String,
}

impl Kernel {
    pub fn for_package(package: &str) -> Option<Kernel> {
        let (image, initramfs) = match package {
            "linux" | "linux-lts" | "linux-zen" | "linux-hardened" | "linux-asahi" => {
                (format!("vmlinuz-{package}"), format!("initramfs-{package}"))
            }

            "linux-aarch64" => ("Image".to_string(), "initramfs-linux".to_string()),
            _ => return None,
        };
        Some(Kernel {
            package: package.into(),
            image,
            initramfs,
        })
    }

    pub fn preset(&self) -> &str {
        self.initramfs
            .strip_prefix("initramfs-")
            .unwrap_or(&self.initramfs)
    }

    pub fn uki_name(&self, fallback: bool) -> String {
        format!(
            "rot-{}{}.efi",
            self.package,
            if fallback { "-fallback" } else { "" }
        )
    }

    pub fn entry_name(&self, fallback: bool) -> String {
        format!(
            "rot-{}{}.conf",
            self.package,
            if fallback { "-fallback" } else { "" }
        )
    }
}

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

pub fn grub_cmdline(cmdline: &str) -> String {
    cmdline
        .split_whitespace()
        .filter(|w| !w.starts_with("root=") && !w.starts_with("rootflags=") && *w != "rw")
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn zram_generator() -> &'static str {
    "# Compressed swap in RAM (Rot installer).\n[zram0]\nzram-size = min(ram / 2, 8192)\ncompression-algorithm = zstd\n"
}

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

pub fn locale_gen(locales: &[(&str, &str)]) -> String {
    let mut out =
        String::from("# Locales generated by locale-gen (written by the Rot installer).\n");
    for (l, charset) in locales {
        out.push_str(&format!("{l} {charset}\n"));
    }
    out
}

pub fn guess_charset(locale: &str) -> &str {
    locale.rsplit_once('.').map_or("UTF-8", |(_, c)| c)
}

pub fn locale_conf(locale: &str) -> String {
    format!("LANG={locale}\n")
}

pub fn vconsole(keymap: &str, terminus: bool) -> String {
    let mut s = format!("KEYMAP={keymap}\n");
    if terminus {
        s.push_str("FONT=ter-v16n\n");
    }
    s
}

pub fn greetd_config(greeter: &Greeter, pam_service: Option<&str>) -> String {
    let general = pam_service.map_or_else(String::new, |service| {
        format!(
            "[general]\nservice = {}\n\n",
            toml::Value::String(service.into())
        )
    });
    format!(
        "# greetd (Rot installer). The greeter runs as the unprivileged `greeter` user.\n\
         {general}[terminal]\nvt = 1\n\n[default_session]\n\
         command = {}\n\
         user = \"greeter\"\n",
        toml::Value::String(greeter.render())
    )
}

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

pub fn sudoers_wheel() -> &'static str {
    "# Members of wheel may use sudo (Rot installer).\n%wheel ALL=(ALL:ALL) ALL\n"
}

pub const LOCAL_SIG_LEVEL: &str = "Optional TrustAll";

pub struct ConfRepo<'a> {
    pub repo: &'a Repository,
    pub sig_level: Option<&'static str>,
}

impl ConfRepo<'_> {
    fn render(&self) -> String {
        let mut out = format!("# {} (Rot)\n", self.repo.name);
        for line in self.repo.pacman_conf().lines() {
            out.push_str(line);
            out.push('\n');
            if let (true, Some(level)) = (line.starts_with('['), self.sig_level) {
                out.push_str(&format!("SigLevel = {level}\n"));
            }
        }
        out
    }
}

pub fn pacman_conf(stock: &str, repos: &[ConfRepo], multilib: bool) -> String {
    let first: String = repos
        .iter()
        .filter(|r| r.repo.first)
        .map(ConfRepo::render)
        .collect();
    let last: String = repos
        .iter()
        .filter(|r| !r.repo.first && r.repo.replaces_arch.is_empty())
        .map(ConfRepo::render)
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
