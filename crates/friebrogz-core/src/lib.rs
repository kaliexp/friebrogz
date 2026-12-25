//! Engine-independent parts of Friebrogz: paths, settings, session, history, URL input,
//! system memory, and tab unloading policy. No Servo dependency.

#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

mod fsutil;

pub mod history;
pub mod paths;
pub mod session;
pub mod settings;
pub mod sysmem;
pub mod tab_policy;
pub mod url_input;
