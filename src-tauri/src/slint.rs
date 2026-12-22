//! The bundle runs Slint. Only a staged desktop installer needs an updater handle.
#[cfg(desktop_updater)]
mod installer;

pub fn run_desktop() {
    #[cfg(desktop_updater)]
    let mut installed = None;
    if let Err(error) = bododownload_slint::run_with_startup(|| {
        #[cfg(desktop_updater)]
        {
            installed = installer::startup();
        }
    }) {
        eprintln!("BodoDownload could not start: {error}");
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        bododownload_slint::show_startup_error(&*error);
        std::process::exit(1);
    }
    // LaunchServices can start the replacement before this process exits.
    // Wait for run_with_startup to release the single-instance lock first.
    #[cfg(desktop_updater)]
    if let Some(app) = installed {
        app.handle().restart();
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
