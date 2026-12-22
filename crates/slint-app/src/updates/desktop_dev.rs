//! Windows and macOS install on quit. Only an explicit restart relaunches.
//! Linux leaves authorization to the desktop after user confirmation.
use std::{io, path::Path, process::Command};

pub(super) fn install(
    path: &Path,
    #[cfg(any(windows, target_os = "macos"))] restart: bool,
) -> io::Result<()> {
    if !crate::platform::tester_build() || cfg!(feature = "mac-app-store") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Not a Dev build",
        ));
    }
    #[cfg(windows)]
    {
        package(path, "BodoDownload-Dev-setup.exe")?;
        // NSIS waits for this process to exit, then relaunches only on success.
        windows_setup(path, restart).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        package(path, "BodoDownload-Dev.dmg")?;
        macos::install(path, restart)
    }
    #[cfg(target_os = "linux")]
    {
        package(path, "BodoDownload-Dev.deb")?;
        let identity = Command::new("/usr/bin/dpkg-deb")
            .arg("--field")
            .arg(path)
            .args(["Package", "Architecture"])
            .output()?;
        if !identity.status.success()
            || !linux_dev_package(&identity.stdout, std::env::consts::ARCH)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected Dev package or architecture",
            ));
        }
        // The desktop's package handler owns authorization and cancellation.
        // Never run a shell, sudo, or a privileged package manager here.
        crate::platform::open_file(path)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    Err(io::ErrorKind::Unsupported.into())
}

// dpkg-deb includes the field names when querying multiple fields.
#[cfg(any(target_os = "linux", test))]
fn linux_dev_package(fields: &[u8], arch: &str) -> bool {
    let architecture = match arch {
        "aarch64" => "Architecture: arm64",
        "x86_64" => "Architecture: amd64",
        _ => return false,
    };
    let Ok(fields) = std::str::from_utf8(fields) else {
        return false;
    };
    fields.lines().count() == 2
        && fields
            .lines()
            .any(|line| line == "Package: bodo-download-dev")
        && fields.lines().any(|line| line == architecture)
}

fn package(path: &Path, name: &str) -> io::Result<()> {
    if !path.is_absolute() || path.file_name() != Some(name.as_ref()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unexpected Dev package",
        ));
    }
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing Dev package",
        ));
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn windows_setup(path: &Path, restart: bool) -> Command {
    let mut setup = Command::new(path);
    setup.args(["/UPDATE", "/S"]);
    if restart {
        setup.arg("/R");
    }
    setup
}

#[cfg(target_os = "macos")]
pub(super) fn can_replace_bundle() -> bool {
    // Probe the same bundle and staging directory used during the swap.
    std::env::current_exe().is_ok_and(|exe| macos::destination(&exe).is_ok())
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::{ffi::CString, os::unix::fs::PermissionsExt, process::Stdio};
    use tempfile::TempDir;

    const APP: &str = "BodoDownload Dev.app";
    const BINARY: &str = "bododownload-dev";

    pub(super) fn destination(exe: &Path) -> io::Result<(&Path, TempDir)> {
        // Running from a DMG, App Translocation or a custom location must
        // never cause us to guess a different bundle to overwrite.
        if !installed(exe, dirs::home_dir().as_deref()) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let app = exe.ancestors().nth(3).ok_or(io::ErrorKind::InvalidInput)?;
        // Propagate installation failures without opening Finder or asking
        // for elevation. A failed update must still respect the user's Quit.
        let parent = app.parent().ok_or(io::ErrorKind::InvalidInput)?;
        check_bundle(app)?;
        let stage = tempfile::Builder::new()
            .prefix(".bododownload-dev-")
            .tempdir_in(parent)?;
        Ok((app, stage))
    }

    pub(super) fn install(image: &Path, restart: bool) -> io::Result<()> {
        use std::os::unix::process::CommandExt;
        let exe = std::env::current_exe()?;
        let (app, stage) = destination(&exe)?;
        stage_image(image, &stage)?;
        replace(stage, app, check_bundle)?;
        if restart {
            // exec releases the old queue and instance locks before the new
            // binary starts. Use the original path, now pointing at the swap.
            return Err(Command::new(exe).exec());
        }
        Ok(())
    }

    fn installed(exe: &Path, home: Option<&Path>) -> bool {
        let relative = Path::new(APP).join("Contents/MacOS").join(BINARY);
        exe == Path::new("/Applications").join(&relative)
            || home.is_some_and(|dir| exe == dir.join("Applications").join(relative))
    }

    fn run(cmd: &mut Command) -> io::Result<()> {
        let output = cmd.stdin(Stdio::null()).output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "{:?} failed: {}",
                cmd.get_program(),
                output.status
            )))
        }
    }

    fn check_bundle(app: &Path) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Not a BodoDownload Dev app");
        let contents = app.join("Contents");
        let mac = contents.join("MacOS");
        for dir in [app, &contents, &mac] {
            if !dir.symlink_metadata()?.is_dir() {
                return Err(invalid());
            }
        }
        let binary = mac.join(BINARY).symlink_metadata()?;
        let plist = contents.join("Info.plist");
        if !binary.is_file()
            || binary.len() == 0
            || binary.permissions().mode() & 0o111 == 0
            || !plist.symlink_metadata()?.is_file()
        {
            return Err(invalid());
        }
        for (key, expected) in [
            ("CFBundleIdentifier", "com.bododownload.client.dev"),
            ("CFBundleExecutable", BINARY),
        ] {
            let value = Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-n"])
                .arg(&plist)
                .output()?;
            if !value.status.success() || value.stdout != expected.as_bytes() {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn stage_image(image: &Path, stage: &TempDir) -> io::Result<()> {
        // Keep the mount private. The copy goes on the same filesystem as
        // the installed app so no partial replacement can become visible.
        let mount = tempfile::tempdir()?;
        let volume = mount.path().join("volume");
        let mut disk = Command::new("/usr/sbin/diskutil");
        if disk
            .args(["image", "attach", "--help"])
            .output()?
            .status
            .success()
        {
            run(Command::new("/usr/sbin/diskutil")
                .args([
                    "image",
                    "attach",
                    "--readOnly",
                    "--nobrowse",
                    "--mountPoint",
                ])
                .arg(&volume)
                .arg(image))?;
        } else {
            run(Command::new("/usr/bin/hdiutil")
                .args([
                    "attach",
                    "-readonly",
                    "-nobrowse",
                    "-noautoopen",
                    "-mountpoint",
                ])
                .arg(&volume)
                .arg(image))?;
        }
        let source = volume.join(APP);
        let copy = check_bundle(&source).and_then(|_| {
            run(Command::new("/usr/bin/ditto")
                .arg(&source)
                .arg(stage.path().join(APP)))
        });
        // Another process can still be reading the volume. The copy no longer
        // needs it, so a mounted image must not discard a complete one.
        let eject = || run(Command::new("/usr/sbin/diskutil").arg("eject").arg(&volume));
        let ejected = eject().or_else(|_| {
            std::thread::sleep(std::time::Duration::from_secs(1));
            eject()
        });
        if let Err(error) = ejected {
            eprintln!("Cannot eject the Dev disk image: {error}");
        }
        copy
    }

    fn swap(first: &Path, second: &Path) -> io::Result<()> {
        let first = CString::new(first.as_os_str().as_encoded_bytes())?;
        let second = CString::new(second.as_os_str().as_encoded_bytes())?;
        // SAFETY: both paths are live NUL-terminated strings. RENAME_SWAP
        // atomically exchanges two existing directory entries or changes neither.
        if unsafe { libc::renamex_np(first.as_ptr(), second.as_ptr(), libc::RENAME_SWAP) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn replace(
        stage: TempDir,
        app: &Path,
        validate: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let candidate = stage.path().join(APP);
        check_bundle(&candidate)?;
        check_bundle(app)?;
        swap(app, &candidate)?;
        if let Err(error) = validate(app) {
            if let Err(rollback) = swap(app, &candidate) {
                let saved = stage.keep();
                return Err(io::Error::other(format!(
                    "Could not restore Dev app from {}: {rollback}",
                    saved.display()
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;

        fn fixture(dir: &Path, id: &str, contents: &str) -> std::path::PathBuf {
            let app = dir.join(APP);
            let mac = app.join("Contents/MacOS");
            fs::create_dir_all(&mac).unwrap();
            let plist = format!(
                "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string>\
                 <key>CFBundleExecutable</key><string>{BINARY}</string></dict></plist>"
            );
            fs::write(app.join("Contents/Info.plist"), plist).unwrap();
            let exe = mac.join(BINARY);
            fs::write(&exe, contents).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            app
        }

        #[test]
        fn only_installed_dev_bundles_are_replaced() {
            let home = Some(Path::new("/Users/test"));
            for location in [
                "/Applications",
                "/Users/test/Applications",
                "/Volumes/Dev",
                "/tmp/AppTranslocation",
            ] {
                let path = Path::new(location)
                    .join(APP)
                    .join("Contents/MacOS")
                    .join(BINARY);
                assert_eq!(installed(&path, home), location.ends_with("/Applications"));
            }
            let stable = Path::new("/Applications/BodoDownload.app/Contents/MacOS/bododownload");
            assert!(!installed(stable, home));
        }

        #[test]
        fn a_link_to_another_executable_cannot_pass_as_dev() {
            let dir = tempfile::tempdir().unwrap();
            let app = fixture(dir.path(), "com.bododownload.client.dev", "original");
            let exe = app.join("Contents/MacOS").join(BINARY);
            let target = dir.path().join("elsewhere");
            fs::rename(&exe, &target).unwrap();
            std::os::unix::fs::symlink(&target, exe).unwrap();
            assert!(check_bundle(&app).is_err());
        }

        #[test]
        fn swap_checks_both_identities_and_rolls_back_on_validation_failure() {
            let dev = "com.bododownload.client.dev";
            let stable = "com.bododownload.client";
            for (old, new, fail) in [
                (stable, dev, false),
                (dev, stable, false),
                (dev, dev, true),
                (dev, dev, false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let app = fixture(dir.path(), old, "old");
                let stage = tempfile::tempdir_in(dir.path()).unwrap();
                fixture(stage.path(), new, "new");
                let read = || fs::read_to_string(app.join("Contents/MacOS").join(BINARY)).unwrap();
                let result = replace(stage, &app, |installed| {
                    check_bundle(installed)?;
                    assert_eq!((old, new), (dev, dev));
                    assert_eq!(read(), "new");
                    if fail {
                        Err(io::ErrorKind::Interrupted.into())
                    } else {
                        Ok(())
                    }
                });
                assert_eq!(result.is_ok(), !fail && old == dev && new == dev);
                assert_eq!(read(), if result.is_ok() { "new" } else { "old" });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_installer_checks_both_channel_and_architecture() {
        let arm = b"Package: bodo-download-dev\nArchitecture: arm64\n";
        let x64 = b"Architecture: amd64\nPackage: bodo-download-dev\n";
        assert!(linux_dev_package(arm, "aarch64"));
        assert!(linux_dev_package(x64, "x86_64"));
        assert!(!linux_dev_package(arm, "x86_64"));
        assert!(!linux_dev_package(x64, "aarch64"));
        assert!(!linux_dev_package(x64, "x86"));
        assert!(!linux_dev_package(
            b"Package: bodo-download-dev\n",
            "x86_64"
        ));
        assert!(!linux_dev_package(
            b"Package: bodo-download\nArchitecture: amd64\n",
            "x86_64"
        ));
    }

    #[test]
    fn rejects_unexpected_or_redirected_packages() {
        let dir = tempfile::tempdir().unwrap();
        let name = "BodoDownload-Dev-setup.exe";
        let path = dir.path().join(name);
        assert!(package(Path::new(name), name).is_err());
        std::fs::write(&path, []).unwrap();
        assert!(package(&path, name).is_err());
        std::fs::write(&path, b"fixture").unwrap();
        assert!(package(&path, "BodoDownload-Dev.dmg").is_err());
        package(&path, name).unwrap();
        #[cfg(unix)]
        {
            let other = dir.path().join("elsewhere");
            std::fs::rename(&path, &other).unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(package(&path, name).is_err());
        }
    }

    #[test]
    fn nsis_only_relaunches_after_an_explicit_restart() {
        let path = Path::new("staging with spaces/BodoDownload-Dev-setup.exe");
        let cmd = windows_setup(path, false);
        assert_eq!(cmd.get_program(), path);
        assert!(cmd.get_args().eq(["/UPDATE", "/S"]));
        assert!(windows_setup(path, true)
            .get_args()
            .eq(["/UPDATE", "/S", "/R"]));
    }
}
