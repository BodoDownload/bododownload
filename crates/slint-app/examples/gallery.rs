//! Interactive Flow component gallery. No files, downloads or services are opened.
use slint::ComponentHandle;

fn main() -> Result<(), slint::PlatformError> {
    bododownload_slint::create_gallery()?.run()
}
