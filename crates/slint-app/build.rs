use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(desktop_updater)");
    if cfg!(feature = "desktop-updater")
        && !cfg!(feature = "mac-app-store")
        && matches!(
            env::var("CARGO_CFG_TARGET_OS").as_deref(),
            Ok("windows" | "macos")
        )
    {
        println!("cargo:rustc-cfg=desktop_updater");
    }
    println!("cargo:rerun-if-changed=../../src-tauri/tauri.conf.json");
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let base: serde_json::Value =
        serde_json::from_str(include_str!("../../src-tauri/tauri.conf.json")).unwrap();
    let overrides: serde_json::Value = env::var("TAURI_CONFIG")
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    println!("cargo:rustc-check-cfg=cfg(dev_updater)");
    println!("cargo:rerun-if-env-changed=BODO_DEV_BUILD");
    if let Ok(build) = env::var("BODO_DEV_BUILD") {
        assert_eq!(
            overrides["identifier"], "com.bododownload.client.dev",
            "Only the Dev bundle may opt into the development channel"
        );
        let number: u64 = build.parse().expect("Invalid development build number");
        assert!(number > 0 && !cfg!(feature = "mac-app-store"));
        println!("cargo:rustc-cfg=dev_updater");
        println!("cargo:rustc-env=BODO_DEV_BUILD={number}");
    }
    for (key, var) in [
        ("identifier", "BODO_APP_ID"),
        ("productName", "BODO_PRODUCT_NAME"),
        ("version", "BODO_APP_VERSION"),
    ] {
        let value = overrides[key]
            .as_str()
            .unwrap_or_else(|| base[key].as_str().unwrap());
        assert!(
            !value.is_empty()
                && value.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || b".-+".contains(&b)
                        || (key == "productName" && b == b' ')
                })
        );
        println!("cargo:rustc-env={var}={value}");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=mobile/ios/conditions.m");
        println!("cargo:rustc-link-lib=framework=Network");
        println!("cargo:rustc-link-lib=framework=IOKit");
        println!("cargo:rerun-if-changed=desktop/macos/menu.m");
        println!("cargo:rerun-if-changed=desktop/macos/notifications.m");
        println!("cargo:rustc-link-lib=framework=UserNotifications");
        println!("cargo:rerun-if-changed=desktop/macos/file_icon.m");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        cc::Build::new()
            .file("mobile/ios/conditions.m")
            .file("desktop/macos/menu.m")
            .file("desktop/macos/notifications.m")
            .file("desktop/macos/file_icon.m")
            .flag("-fobjc-arc")
            .compile("bodo_tray");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=CoreServices");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=mobile/ios/conditions.m");
        println!("cargo:rerun-if-changed=mobile/ios/background.m");
        println!("cargo:rustc-link-lib=framework=Network");
        println!("cargo:rerun-if-changed=mobile/ios/export.m");
        println!("cargo:rerun-if-changed=mobile/ios/scan.m");
        println!("cargo:rustc-link-lib=framework=QuickLook");
        println!("cargo:rustc-link-lib=framework=AVFoundation");
        cc::Build::new()
            .file("mobile/ios/conditions.m")
            .file("mobile/ios/background.m")
            .file("mobile/ios/export.m")
            .file("mobile/ios/scan.m")
            .flag("-fobjc-arc")
            .compile("bodo_export");
        println!("cargo:rustc-link-lib=framework=UIKit");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_icon(&out);
    }
    let python = env::var_os("PYTHON").unwrap_or_else(|| "python3".into());
    println!("cargo:rerun-if-env-changed=PYTHON");
    for path in [
        "resources.py",
        "ui",
        "../../design",
        "../../src/lib/design/fonts",
        "../../src/lib/icons.ts",
        "../../node_modules/@tabler/icons-svelte-runes/dist/icons",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let status = Command::new(python)
        .arg("resources.py")
        .arg(&out)
        .status()
        .expect("Python 3 is needed to prepare Flow fonts and icons");
    assert!(
        status.success(),
        "See crates/slint-app/README.md for resource prerequisites"
    );
    // Register a file so that @flow has a single public entry point.
    let design = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../design");
    let mut libraries =
        std::collections::HashMap::from([("flow".into(), design.join("flow/index.slint"))]);
    if cfg!(feature = "gallery") {
        libraries.insert("catalog".into(), design.join("catalog/catalog.slint"));
    }
    let config = slint_build::CompilerConfiguration::new()
        .with_include_paths(vec![out])
        .with_library_paths(libraries);
    // Let interaction tests find controls by their accessible labels.
    #[cfg(debug_assertions)]
    let config = config.with_debug_info(true);
    let entry = if cfg!(feature = "gallery") {
        "ui/gallery.slint"
    } else {
        "ui/app.slint"
    };
    slint_build::compile_with_config(entry, config).unwrap();
}

fn windows_icon(out: &std::path::Path) {
    println!("cargo:rerun-if-changed=desktop/windows.rc");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let target = env::var("TARGET").unwrap();
    let resource = if target.ends_with("msvc") {
        let dest = out.join("icon.res");
        let mut rc =
            cc::windows_registry::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
        let result = rc
            .arg("/nologo")
            .arg("/fo")
            .arg(&dest)
            .arg("desktop/windows.rc")
            .status()
            .expect("Install the Windows SDK");
        assert!(result.success(), "Could not compile the Windows app icon");
        dest
    } else {
        let dest = out.join("icon.o");
        let program = env::var_os("WINDRES").unwrap_or_else(|| {
            if cfg!(windows) {
                "windres".into()
            } else {
                "x86_64-w64-mingw32-windres".into()
            }
        });
        let result = Command::new(program)
            .args(["-O", "coff", "-i", "desktop/windows.rc", "-o"])
            .arg(&dest)
            .status()
            .expect("Install windres or set WINDRES");
        assert!(result.success(), "Could not compile the Windows app icon");
        dest
    };
    println!(
        "cargo:rustc-link-arg-bin=bododownload-slint={}",
        resource.display()
    );
}
