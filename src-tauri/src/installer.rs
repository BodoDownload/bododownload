//! Only an idle relaunch can claim the installer staged by the Slint session.
mod desktop;

pub(super) fn startup() -> Option<tauri::App> {
    if !desktop::supported() || std::env::args_os().len() != 1 {
        return None;
    }
    bododownload_slint::CAN_INSTALL.set(true);
    let updates = bododownload_slint::update_directory()?;
    bododownload_update_policy::clean_leftovers(&updates);
    if !updates.join("pending").is_file() {
        return None;
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context);
    let restart = match result {
        Ok(app) => match desktop::install_pending(app.handle()) {
            Ok(true) => Some(app),
            Ok(false) => None,
            Err(error) => {
                eprintln!("Cannot install staged update: {error}");
                None
            }
        },
        Err(error) => {
            eprintln!("Cannot initialize installer: {error}");
            None
        }
    };
    // If the installer returned, relaunch once without re-reading pending.
    // The installer and Slint each need ownership of the native event loop.
    bododownload_slint::CAN_INSTALL.set(false);
    bododownload_slint::RESTART.set(true);
    restart
}
