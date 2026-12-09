//! Everything the live pages ask of the system: worker threads that watch
//! a service and report through rot-ui's `Waker`, and the one-shot actions
//! that run on a worker thread too. Pure parsing and mapping sits next to
//! each backend so it is tested without a bus, a socket or a device.

pub mod audio;
pub mod bluez;
pub mod bus;
pub mod login;
pub mod mime;
pub mod nm;
pub mod outputs;
pub mod power;
pub mod users;
