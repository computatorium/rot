//! Storage discovery, pure planning, plan digests, revalidation, command
//! generation, execution and installation receipts. See docs/ARCHITECTURE.md,
//! "Storage safety".
//!
//! Flow: [`discover::discover`] -> [`plan::plan`] -> show [`plan::Plan::describe`]
//! and confirm [`plan::Plan::digest`] -> [`execute::execute`] (which calls
//! [`execute::revalidate`] on a fresh snapshot) -> [`receipt::Receipt`].

pub mod alongside;
pub mod discover;
pub mod execute;
pub mod inspect;
pub mod lsblk;
pub mod plan;
pub mod receipt;
pub mod refusal;
pub mod remove;
pub mod request;
pub mod safety;
pub mod snapshot;
pub mod steps;
pub mod textlog;
pub mod units;
pub mod verify;

pub use discover::{DiscoverOptions, Firmware, Snapshot, discover};
pub use execute::{
    ExecError, Executor, Outcome, Report, Runner, SystemRunner, execute, revalidate, run_steps,
};
pub use plan::{BootLocation, Plan, Role, plan};
pub use receipt::{OwnedResource, Receipt, ownership_check};
pub use refusal::Refusal;
pub use request::{AlongsideTarget, EspChoice, Filesystem, Ids, Mode, Request, Swap};
pub use steps::{LUKS_SECRET, Step, StepInput, steps, write_file_step};
pub use verify::{DeviceCheck, DeviceProbe, DiskCheck, PartCheck, verify_device};
