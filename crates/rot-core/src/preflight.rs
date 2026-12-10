use rot_sys::fsutil;

use crate::boot;
use crate::fmt::bytes;
use crate::pacman::{self, LockState};

pub const MIN_ROOT_FREE: u64 = 2 << 30;
pub const MIN_BOOT_FREE: u64 = 64 << 20;

pub fn check() -> anyhow::Result<()> {
    match pacman::lock_state() {
        LockState::Free => {}
        LockState::Held(by) => crate::diagnosed!(
            "{by} is using the package database. Wait for it to finish, then run the upgrade again."
        ),
        LockState::Stale => crate::diagnosed!(
            "{} is left over from an interrupted package operation and no package manager is running. \
             Check with `pgrep -a pacman`, then remove it yourself with `sudo rm {}` and run the upgrade again.",
            pacman::DB_LOCK,
            pacman::DB_LOCK
        ),
    }
    let mut low = Vec::new();
    if let Ok(free) = fsutil::free_bytes(std::path::Path::new("/"))
        && free < MIN_ROOT_FREE
    {
        low.push(format!(
            "/ has {} free and needs {}",
            bytes(free),
            bytes(MIN_ROOT_FREE)
        ));
    }
    for s in boot::free_spaces() {
        if s.free < MIN_BOOT_FREE {
            low.push(format!(
                "{} has {} free and needs {}",
                s.mount.display(),
                bytes(s.free),
                bytes(MIN_BOOT_FREE)
            ));
        }
    }
    if !low.is_empty() {
        crate::diagnosed!(
            "not enough free space to upgrade safely: {}. Free space with `rot clean` or `rot orphans --remove`, \
             or remove kernels you do not use, and run the upgrade again.",
            low.join("; ")
        );
    }
    Ok(())
}
