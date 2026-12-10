use rot_install::config::{
    SecurityChoice, StorageChoice, check_passphrase as check_passphrase_rule,
};
use rot_install::secure::Firmware;
use rot_install::system::{grub_luks_keymap_warning, grub_pbkdf2_warning};
use rot_storage::units::{GIB, MIB};
use rot_storage::{Filesystem, Ids, Mode, Snapshot, Swap, alongside_bounds};
use rot_sys::secret::Secret;

use crate::engine::plan_choice;

pub const FILESYSTEMS: [Filesystem; 3] = [Filesystem::Btrfs, Filesystem::Ext4, Filesystem::Xfs];
pub const SWAPS: [(&str, Swap); 5] = [
    ("Compressed memory", Swap::Zram),
    ("None", Swap::None),
    ("4 GiB file", Swap::File { bytes: 4 * GIB }),
    ("8 GiB file", Swap::File { bytes: 8 * GIB }),
    ("16 GiB file", Swap::File { bytes: 16 * GIB }),
];

#[derive(Clone, Default)]
pub struct Form {
    pub fs: usize,
    pub encrypt: bool,
    pub secure_boot: bool,
    pub tpm2: bool,
    pub swap: usize,
    pub size: String,
}

impl Form {
    pub fn filesystem(&self) -> Filesystem {
        FILESYSTEMS.get(self.fs).copied().unwrap_or_default()
    }

    pub fn swap(&self) -> (&'static str, Swap) {
        SWAPS
            .get(self.swap)
            .copied()
            .unwrap_or(("None", Swap::None))
    }

    pub fn security(&self, firmware: &Firmware) -> SecurityChoice {
        SecurityChoice {
            secure_boot: self.secure_boot && firmware.setup_mode,
            tpm2_unlock: self.encrypt && self.tpm2 && firmware.tpm2,
        }
    }

    pub fn adopt(&mut self, c: &StorageChoice) {
        self.fs = FILESYSTEMS
            .iter()
            .position(|f| *f == c.filesystem)
            .unwrap_or(0);
    }

    pub fn choice(&self, base: Option<&StorageChoice>) -> Result<StorageChoice, String> {
        let mut c = base.cloned().ok_or("Choose a disk first.")?;
        c.filesystem = self.filesystem();
        c.encrypt = self.encrypt;
        c.swap = self.swap().1;
        c.size = match self.size.trim() {
            "" => None,
            v => {
                let g: f64 = v
                    .parse()
                    .map_err(|_| format!("{v:?} is not a size in GiB."))?;
                if !g.is_finite() || g <= 0.0 {
                    return Err("The size must be positive.".into());
                }
                Some(((g * GIB as f64) as u64) / MIB * MIB)
            }
        };
        Ok(c)
    }
}

pub fn takes_size(base: Option<&StorageChoice>) -> bool {
    matches!(
        base.map(|c| &c.mode),
        Some(Mode::Alongside { .. } | Mode::AppleFree { .. })
    )
}

pub struct Preview {
    pub detail: Vec<String>,
}

pub fn preview(
    choice: Result<StorageChoice, String>,
    ids: &Ids,
    snap: Option<&Snapshot>,
    keymap: &str,
) -> Result<Preview, String> {
    let snap = snap.ok_or("The disks could not be read.")?;
    let c = choice?;
    let plan = plan_choice(&c, ids, snap)?;
    let mut detail = plan.describe();
    if let Some(w) = grub_luks_keymap_warning(&plan, keymap) {
        detail.push(format!("Warning: {w}"));
    }
    if let Some(w) = grub_pbkdf2_warning(&plan) {
        detail.push(w);
    }
    Ok(Preview { detail })
}

pub fn check_passphrase(pass: &Secret, again: &Secret) -> Result<(), String> {
    check_passphrase_rule(pass)?;
    if pass != again {
        return Err("The passphrases do not match.".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: f64,
    pub auto: f64,
    pub max: f64,
}

pub fn gib(bytes: u64) -> f64 {
    (bytes as f64 / GIB as f64 * 10.0).floor() / 10.0
}

pub fn bounds(base: Option<&StorageChoice>, snap: Option<&Snapshot>) -> Option<Bounds> {
    let (c, snap) = base.zip(snap)?;
    let (min, auto, max) = alongside_bounds(snap, &c.esp, &c.mode).ok()?;
    Some(Bounds {
        min: gib(min),
        auto: gib(auto),
        max: gib(max),
    })
}
