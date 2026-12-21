//! Desktop GUI (`nagare-gui`).
//!
//! `state` is plain Rust (form validation, job building, queue rows) and is always
//! compiled and tested. The egui front end lives behind the `gui` cargo feature.

#[cfg(feature = "gui")]
mod app;
#[cfg(feature = "gui")]
mod theme;

pub mod state;

#[cfg(feature = "gui")]
pub use app::run;
