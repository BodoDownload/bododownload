//! Interactive Flow component gallery. No files, downloads or services are opened.
use slint::ComponentHandle;

fn main() -> Result<(), slint::PlatformError> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--flow")) {
        return bododownload_slint::FlowCatalog::new()?.run();
    }
    bododownload_slint::create_gallery()?.run()
}
