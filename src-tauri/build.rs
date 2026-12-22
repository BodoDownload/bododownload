fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_UPDATER_PUBLIC_KEY");
    println!("cargo:rerun-if-env-changed=BODODOWNLOAD_STORE_URL");
    println!("cargo:rerun-if-env-changed=MAC_APP_STORE_ID");
    println!("cargo:rustc-check-cfg=cfg(desktop_updater)");
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    // crates/slint-app/src/macos.rs defines these. An exported name still counts in App Review.
    if cfg!(feature = "mac-app-store") && target == "macos" {
        for name in ["CGSMainConnectionID", "CGSSetWindowBackgroundBlurRadius"] {
            println!("cargo:rustc-link-arg-bins=-Wl,-unexported_symbol,_{name}");
        }
    }
    #[cfg(feature = "desktop-updater")]
    if !cfg!(feature = "mac-app-store") && matches!(target.as_str(), "macos" | "windows") {
        println!("cargo:rustc-cfg=desktop_updater");
        tauri_build::build();
        return;
    }

    // The compatibility fixture uses these platform aliases even when the
    // bundle has no Tauri runtime or generated installer context.
    println!("cargo:rustc-check-cfg=cfg(desktop)");
    println!("cargo:rustc-check-cfg=cfg(mobile)");
    let mobile = matches!(target.as_str(), "android" | "ios");
    println!(
        "cargo:rustc-cfg={}",
        if mobile { "mobile" } else { "desktop" }
    );
}
