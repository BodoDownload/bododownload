//! The bundle runs Slint. Only a staged desktop installer needs an updater handle.
#[cfg(test)]
include!("lib.rs");

#[cfg(all(desktop_updater, not(test)))]
#[allow(dead_code)]
mod installer {
    include!("updates/policy.rs");
    // Use the original install routine. It consumes the package once, checks
    // both signatures again and checks the installed version before replacing it.
    mod desktop {
        include!("updates/desktop.rs");
    }

    pub(super) fn startup() {
        if !desktop::supported() || std::env::args_os().len() != 1 {
            return;
        }
        bododownload_slint::CAN_INSTALL.set(true);
        if !bododownload_slint::update_directory().is_some_and(|dir| dir.join("pending").is_file())
        {
            return;
        }
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows.clear();
        let result = tauri::Builder::default()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context);
        match result {
            Ok(app) => {
                if let Err(error) = desktop::install_pending(app.handle()) {
                    eprintln!("Cannot install staged update: {error}");
                }
            }
            Err(error) => eprintln!("Cannot initialize installer: {error}"),
        }
        // If the installer returned, relaunch once without re-reading pending.
        // The installer and Slint each need ownership of the native event loop.
        bododownload_slint::CAN_INSTALL.set(false);
        bododownload_slint::RESTART.set(true);
    }
}

#[cfg(not(test))]
pub fn run_desktop() {
    if let Err(error) = bododownload_slint::run_with_startup(|| {
        #[cfg(desktop_updater)]
        installer::startup();
    }) {
        eprintln!("BodoDownload could not start: {error}");
        std::process::exit(1);
    }
    #[cfg(desktop_updater)]
    if bododownload_slint::RESTART.take() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let mut launch = std::process::Command::new(exe);
        if !bododownload_slint::CAN_INSTALL.get() {
            launch.arg("--skip-update");
        }
        if let Err(error) = launch.spawn() {
            eprintln!("Cannot restart BodoDownload: {error}");
        }
    }
}
