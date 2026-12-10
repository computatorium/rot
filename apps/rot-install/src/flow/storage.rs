use rot_install::config::StorageChoice;
use rot_install::system::grub_luks_keymap_warning;
use rot_storage::units::{GIB, MIB};
use rot_storage::{Filesystem, Ids, Mode, Snapshot, Swap};
use rot_sys::secret::Secret;

use crate::engine::plan_choice;

pub const FILESYSTEMS: [Filesystem; 3] = [Filesystem::Btrfs, Filesystem::Ext4, Filesystem::Xfs];
pub const SWAPS: [(&str, Swap); 5] = [
    ("compressed RAM (zram)", Swap::Zram),
    ("none", Swap::None),
    ("4 GiB swap file", Swap::File { bytes: 4 * GIB }),
    ("8 GiB swap file", Swap::File { bytes: 8 * GIB }),
    ("16 GiB swap file", Swap::File { bytes: 16 * GIB }),
];

pub const MIN_PASSPHRASE: usize = 8;

#[derive(Clone, Default)]
pub struct Form {
    pub fs: usize,
    pub encrypt: bool,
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
            .unwrap_or(("none", Swap::None))
    }

    pub fn adopt(&mut self, c: &StorageChoice) {
        self.fs = FILESYSTEMS
            .iter()
            .position(|f| *f == c.filesystem)
            .unwrap_or(0);
    }

    pub fn choice(&self, base: Option<&StorageChoice>) -> Result<StorageChoice, String> {
        let mut c = base.cloned().ok_or("no place chosen")?;
        c.filesystem = self.filesystem();
        c.encrypt = self.encrypt;
        c.swap = self.swap().1;
        c.size = match self.size.trim() {
            "" => None,
            v => {
                let g: f64 = v
                    .parse()
                    .map_err(|_| format!("{v:?} is not a size in GiB"))?;
                if !g.is_finite() || g <= 0.0 {
                    return Err("the size must be positive".into());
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
    pub summary: String,
    pub warnings: Vec<String>,
    pub detail: Vec<String>,
}

pub fn preview(
    choice: Result<StorageChoice, String>,
    ids: &Ids,
    snap: Option<&Snapshot>,
    keymap: &str,
) -> Result<Preview, String> {
    let snap = snap.ok_or("the disks could not be read")?;
    let c = choice?;
    let plan = plan_choice(&c, ids, snap)?;
    let mut detail = plan.describe();
    let mut warnings = plan.warnings.clone();
    if let Some(w) = grub_luks_keymap_warning(&plan, keymap) {
        detail.push(format!("Warning: {w}"));
        warnings.push(w);
    }
    Ok(Preview {
        summary: plan.summary(),
        warnings,
        detail,
    })
}

pub fn check_passphrase(pass: &Secret, again: &Secret) -> Result<(), String> {
    if pass.len_chars() < MIN_PASSPHRASE {
        return Err(format!(
            "Use a passphrase of at least {MIN_PASSPHRASE} characters."
        ));
    }
    if pass != again {
        return Err("The two passphrases differ.".into());
    }
    Ok(())
}
