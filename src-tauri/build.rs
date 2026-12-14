fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_UPDATER_PUBLIC_KEY");
    println!("cargo:rerun-if-env-changed=BODODOWNLOAD_STORE_URL");
    println!("cargo:rerun-if-env-changed=MAC_APP_STORE_ID");
    println!("cargo:rustc-check-cfg=cfg(desktop_updater)");
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if cfg!(feature = "desktop-updater")
        && !cfg!(feature = "mac-app-store")
        && matches!(target.as_str(), "macos" | "windows")
    {
        println!("cargo:rustc-cfg=desktop_updater");
    }
    tauri_build::build();
}
