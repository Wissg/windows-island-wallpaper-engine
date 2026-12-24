//! The plugin's backend. The island starts it when an alarm fires, a shortcut
//! is pressed or the panel did something, and stops it a few seconds later.
//! `app` decides what to do, `timer` when; `island` is the bridge to the real
//! island, so the rest can be tested without it.

pub mod app;
#[cfg(target_family = "wasm")]
mod island;
pub mod timer;
