#[cfg(feature = "tauri")]
mod plugin;
pub mod pulls;

#[cfg(feature = "tauri")]
pub use plugin::{Needs, Row, init, row};
