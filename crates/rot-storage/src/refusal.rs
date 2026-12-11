use rot_core::fmt;

use crate::risk::{Risk, unaccepted};
use crate::safety::Member;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("No disk matches {id}. Read the disks again and choose again.")]
    DiskNotFound { id: String },
    #[error(
        "Several disks match {id}, so the choice is ambiguous. Disconnect the disks you do not want to install on."
    )]
    AmbiguousDisk { id: String },
    #[error("No partition with PARTUUID {partuuid} exists. Read the disks again and choose again.")]
    PartitionNotFound { partuuid: String },
    #[error(
        "PARTUUID {partuuid} is carried by several devices ({devices}), probably because a disk was cloned. Rot cannot tell them apart safely; disconnect the copy or give it new identifiers (sgdisk -G), then read the disks again."
    )]
    DuplicatePartuuid { partuuid: String, devices: String },
    #[error(
        "The new {what} {id} is already used by {device} ({used_as}). Read the disks again so that new identifiers are chosen."
    )]
    IdCollision {
        what: String,
        id: String,
        device: String,
        used_as: String,
    },
    #[error(
        "{device} is not the device the plan was made for ({detail}). Stopped before changing it; read the disks again and review a new plan."
    )]
    DeviceChanged { device: String, detail: String },
    #[error("{device} is in use ({reason}). Unmount or deactivate it, or choose another device.")]
    InUse { device: String, reason: String },
    #[error("{device} is read-only.")]
    ReadOnly { device: String },
    #[error("{device} holds the system the installer was started from. Choose another disk.")]
    BootDevice { device: String },
    #[error(
        "{device} is a {what} member. Rot does not write to devices that belong to encrypted volumes, volume groups or arrays; remove it from the {what} setup first."
    )]
    ForeignMember { device: String, what: Member },
    #[error(
        "{device} is encrypted with BitLocker. Rot cannot resize or reuse it; decrypt it in Windows (or suspend and shrink it there) first."
    )]
    BitLocker { device: String },
    #[error(
        "{device}: Windows is hibernated or uses Fast Startup. Start Windows and shut it down fully (hold Shift while choosing Shut down), or turn off Fast Startup, then try again."
    )]
    WindowsHibernated { device: String },
    #[error("{device} is not in a clean state: {detail}.")]
    DirtyFilesystem { device: String, detail: String },
    #[error("{device} was not inspected ({detail}), so it is not safe to use.")]
    NotInspected { device: String, detail: String },
    #[error("{device} cannot be shrunk: {reason}.")]
    Unshrinkable { device: String, reason: String },
    #[error(
        "{device} belongs to macOS ({what}). Rot never modifies APFS or Apple system partitions."
    )]
    AppleProtected { device: String, what: String },
    #[error("{disk}: {detail}")]
    UnsupportedLayout { disk: String, detail: String },
    #[error("{0}")]
    NoSpace(String),
    #[error("{what} is {}; at least {} is needed.", fmt::bytes(*have), fmt::bytes(*need))]
    TooSmall { what: String, have: u64, need: u64 },
    #[error("{0}")]
    Firmware(String),
    #[error("{0}")]
    Platform(String),
    #[error("The EFI system partition {device} cannot be used: {detail}.")]
    Esp { device: String, detail: String },
    #[error("{0}")]
    TargetBusy(String),
    #[error(
        "{what} changed since the plan was reviewed ({detail}). Nothing was written; review the plan again."
    )]
    Changed { what: String, detail: String },
    #[error(
        "The confirmed plan ({confirmed}) is not the plan being executed ({actual}). Nothing was written; review the plan again."
    )]
    DigestMismatch { confirmed: String, actual: String },
    #[error("{}", unaccepted(risks))]
    Unaccepted { risks: Vec<Risk> },
    #[error(
        "This computer started the installer through 32-bit UEFI firmware. Rot installs a 64-bit boot loader, which this firmware cannot start; Rot cannot be installed here."
    )]
    Uefi32,
    #[error(
        "{device} holds {system}. Rot does not install over another operating system in a prepared partition; choose an empty partition, or erase the disk."
    )]
    HoldsSystem { device: String, system: String },
    #[error("Internal safety check failed: {0}. Nothing was written.")]
    Internal(String),
}
