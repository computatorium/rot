#![forbid(unsafe_code)]
pub mod mpris;
pub mod player;

pub use player::{Add, Gapless, Options, Player, ReplayGain};
