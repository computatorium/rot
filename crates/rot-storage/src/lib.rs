#![forbid(unsafe_code)]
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
pub mod risk;
pub mod safety;
pub mod snapshot;
pub mod steps;
pub mod textlog;
pub mod units;
pub mod verify;

pub use discover::{DiscoverOptions, Firmware, Snapshot, discover};
pub use execute::{
    ExecError, Executor, Outcome, Report, Runner, SystemRunner, Unwound, execute, revalidate,
    run_steps, unwind,
};
pub use plan::{BootLocation, Plan, Role, alongside_bounds, plan};
pub use receipt::{OwnedResource, Receipt, ownership_check};
pub use refusal::Refusal;
pub use request::{AlongsideTarget, EspChoice, Filesystem, Ids, Mode, Request, Swap};
pub use risk::Risk;
pub use steps::{LUKS_SECRET, Step, StepInput, steps, write_file_step};
pub use verify::{DeviceCheck, DeviceProbe, DiskCheck, PartCheck, verify_device};
