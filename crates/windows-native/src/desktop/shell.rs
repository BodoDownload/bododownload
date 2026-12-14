use super::*;

pub(super) unsafe fn folder(id: &GUID) -> Result<PathBuf, String> {
    let mut path = null_mut();
    if SHGetKnownFolderPath(id, 0, null_mut(), &mut path) < 0 {
        return Err("Windows couldn’t locate your user folders.".into());
    }
    let mut len = 0;
    while *path.add(len) != 0 {
        len += 1;
    }
    let text = String::from_utf16(std::slice::from_raw_parts(path, len));
    CoTaskMemFree(path.cast());
    text.map(PathBuf::from)
        .map_err(|_| "Invalid folder name.".into())
}

// The engine keeps canonical paths. Explorer rejects verbatim drive and UNC
// prefixes, so translate those two forms only at the shell boundary.
fn explorer_name(path: &str) -> std::borrow::Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}").into();
    }
    if let Some(drive) = path.strip_prefix(r"\\?\") {
        if matches!(
            drive.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]
        ) {
            return drive.into();
        }
    }
    path.into()
}

#[test]
fn explorer_names_preserve_filenames_and_other_namespaces() {
    for (input, expected) in [
        (r"\\?\C:\Users\A B\résumé.zip", r"C:\Users\A B\résumé.zip"),
        (r"\\?\UNC\host\share\a.zip", r"\\host\share\a.zip"),
        (r"\\?\Volume{abc}\a.zip", r"\\?\Volume{abc}\a.zip"),
        (r"C:\Downloads\a.zip", r"C:\Downloads\a.zip"),
    ] {
        assert_eq!(explorer_name(input), expected);
    }
}

pub(super) unsafe fn reveal(hwnd: HWND, item: &Download) {
    // Ask Explorer to select the file. Never execute a downloaded path.
    let file = PathBuf::from(&item.directory).join(&item.file_name);
    if !file.is_file() {
        alert(hwnd, "The file is no longer in its download folder.");
        return;
    }
    let mut pidl = null_mut();
    let name = wide(&explorer_name(&file.to_string_lossy()));
    if SHParseDisplayName(name.as_ptr(), null_mut(), &mut pidl, 0, null_mut()) < 0 {
        alert(hwnd, "Explorer couldn’t locate this file.");
        return;
    }
    let status = SHOpenFolderAndSelectItems(pidl, 0, null(), 0);
    CoTaskMemFree(pidl.cast());
    if status < 0 {
        alert(hwnd, "Couldn’t show this file in Explorer.");
    }
}

pub(super) unsafe fn work_area(hwnd: HWND) -> RECT {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&mut info.rcWork as *mut RECT).cast(),
            0,
        );
    }
    info.rcWork
}

pub(super) unsafe fn logo() -> HICON {
    // The existing app icon includes a full-resolution PNG in its ICO directory.
    let data = include_bytes!("../../../../src-tauri/icons/icon.ico");
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    for entry in data[6..].as_chunks::<16>().0.iter().take(count) {
        if entry[0] == 0 {
            let size = u32::from_le_bytes(entry[8..12].try_into().unwrap());
            let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            if let Some(img) = data.get(start..start + size as usize) {
                return CreateIconFromResourceEx(
                    img.as_ptr(),
                    size,
                    1,
                    0x30000,
                    96,
                    96,
                    LR_DEFAULTCOLOR,
                );
            }
        }
    }
    null_mut()
}
