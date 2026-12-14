#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod controller;
#[cfg(windows)]
mod desktop;

#[cfg(windows)]
fn main() {
    desktop::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("BodoDownload Native requires Windows.");
}
