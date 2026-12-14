#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    bododownload_native::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("BodoDownload Native requires Windows.");
}
