//! Windows queue window and the shared projection used by its renderer.
#[cfg(any(windows, test))]
mod controller;
#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod draw_queue;
#[cfg(any(windows, test))]
mod layout;
pub mod native_view;
#[cfg(windows)]
pub use desktop::{keep_in_tray, run, start, NativeWindow, Panel};

#[cfg(windows)]
mod win_text;

#[cfg(test)]
mod layout_tests;
