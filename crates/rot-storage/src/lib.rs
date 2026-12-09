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
pub mod request;
pub mod safety;
pub mod steps;
pub mod units;

pub use discover::{DiscoverOptions, Firmware, Snapshot, discover};
pub use execute::{
    ExecError, Executor, Outcome, Report, Runner, SystemRunner, execute, revalidate,
};
pub use plan::{Plan, Role, plan};
pub use receipt::{OwnedResource, Receipt, ownership_check};
pub use refusal::Refusal;
pub use request::{AlongsideTarget, EspChoice, Filesystem, Ids, Mode, Request, Swap};
pub use steps::{Step, StepInput, steps};
