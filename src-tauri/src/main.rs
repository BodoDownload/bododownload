#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    bododownload_lib::run_desktop();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    bododownload_lib::run();
}
