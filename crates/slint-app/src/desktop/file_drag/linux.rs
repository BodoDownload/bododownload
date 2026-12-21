//! Native, copy-only drag sources. Keep protocol traffic off the Slint loop.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{path::PathBuf, sync::Arc};
use url::Url;

mod wayland;
mod x11;

type Report = Arc<dyn Fn(String) + Send + Sync>;

pub(super) fn attach(
    window: &slint::Window,
    report: impl Fn(String) + Send + Sync + 'static,
) -> impl Fn(&[PathBuf]) -> Result<(), String> + 'static {
    let handle = window.window_handle();
    let report: Report = Arc::new(report);
    // Wayland needs a listener on the original press, before the drag threshold.
    let bridge = match handle.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Wayland(_)) => Some(wayland::Source::new(&handle, report.clone())),
        _ => None,
    };
    move |paths| {
        let uris = uri_list(paths)?;
        match &bridge {
            Some(source) => source.as_ref().map_err(Clone::clone)?.start(uris),
            None => x11::start(&handle, uris, report.clone()),
        }
    }
}

fn uri_list(paths: &[PathBuf]) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for path in paths {
        let uri = Url::from_file_path(path).map_err(|_| "A downloaded file has no local path.")?;
        bytes.extend_from_slice(uri.as_str().as_bytes());
        bytes.extend_from_slice(b"\r\n");
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list_preserves_file_boundaries_and_escapes_names() {
        let files = ["/tmp/1 #%.txt".into(), "/tmp/a\n雪.mkv".into()];
        assert_eq!(
            uri_list(&files).unwrap(),
            b"file:///tmp/1%20%23%25.txt\r\nfile:///tmp/a%0A%E9%9B%AA.mkv\r\n"
        );
        assert!(uri_list(&["unfinished.part".into()]).is_err());
    }
}
