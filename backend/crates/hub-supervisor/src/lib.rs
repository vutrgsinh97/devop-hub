//! Starts and stops process groups, keeps service logs, collects PID/port/CPU/RAM.

mod actions;
mod error;
mod logs;
mod metrics;
mod process;
mod state;
mod supervisor;

pub use actions::{Action, Refusal};
pub use error::{Error, Result};
pub use state::STATE_FILE;
pub use supervisor::{Config, Event, Supervisor};
