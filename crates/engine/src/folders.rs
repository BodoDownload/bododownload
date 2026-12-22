//! The same categories drive destination selection and the Ready filters.
use crate::{Error, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// File rows can use a specific icon even when several formats share a folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileCategory {
    pub kind: &'static str,
    pub folder: &'static str,
}

impl FileCategory {
    pub fn filter_icon(self) -> &'static str {
        if self.folder == "General" {
            "Other"
        } else {
            self.kind
        }
    }
}

pub fn file_category(name: &str) -> FileCategory {
    let (_, suffix) = split_name(name);
    let ext = suffix.trim_start_matches('.').to_ascii_lowercase();
    let (kind, folder) = match ext.as_str() {
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "ts" | "m2ts" | "mts"
        | "m2v" | "mpg" | "mpeg" | "mpv" | "vob" | "ogv" | "3gp" | "3g2" | "asf" | "divx"
        | "f4v" | "rm" | "rmvb" | "qt" => ("Video", "Video"),
        "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "qcow2" | "nrg" | "cso"
        | "sparseimage" => ("Disk image", "General"),
        "dmg" | "appimage" | "msi" | "msix" | "msixbundle" | "exe" | "pkg" | "deb" | "rpm"
        | "apk" | "apks" | "aab" | "xapk" | "ipa" | "appx" | "appxbundle" | "msp" | "msu"
        | "com" | "run" | "flatpak" | "snap" | "jar" | "crx" | "xpi" => ("App", "Programs"),
        "parquet" | "json" | "jsonl" | "sqlite" | "sqlite3" | "db" | "safetensors" | "gguf"
        | "bin" | "h5" | "npy" | "npz" | "onnx" | "pt" | "ckpt" => ("Data", "General"),
        "flac" | "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "aiff" | "aif" | "wma"
        | "oga" | "amr" | "alac" | "m4b" | "m4r" | "ape" | "ac3" | "dts" | "mid" | "midi"
        | "mp2" | "weba" | "au" | "ra" => ("Audio", "Music"),
        "pdf" | "doc" | "docx" | "docm" | "epub" | "txt" | "md" | "rtf" | "odt" | "xls"
        | "xlsx" | "xlsm" | "xlsb" | "csv" | "tsv" | "ppt" | "pptx" | "pptm" | "pps" | "ppsx"
        | "pages" | "numbers" | "key" | "mobi" | "odf" | "odg" | "ods" | "odp" | "azw" | "azw3"
        | "fb2" | "djvu" | "xps" | "chm" | "ps" | "tex" => ("Document", "Documents"),
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" | "xz" | "bz2" | "bz" | "tbz"
        | "tbz2" | "txz" | "tzst" | "gzip" | "bzip2" | "lz" | "lzma" | "lz4" | "z" | "cab"
        | "arj" | "ace" | "lzh" | "lha" | "cpio" | "zipx" | "sit" | "sitx" | "cbz" | "cbr" => {
            ("Archive", "Compressed")
        }
        part if part.contains('.')
            || matches!(
                part.as_bytes(),
                [b'r' | b'z', b'0'..=b'9', b'0'..=b'9']
                    | [b'r' | b'z', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9']
            ) =>
        {
            ("Archive", "Compressed")
        }
        "jpg" | "jpeg" | "png" | "gif" | "heic" | "webp" | "avif" | "tif" | "tiff" | "raw"
        | "svg" | "psd" | "bmp" | "ico" | "heif" | "jpe" | "jfif" | "jxl" | "apng" | "dng"
        | "cr2" | "cr3" | "nef" | "arw" | "orf" | "raf" | "tga" | "eps" => ("Image", "Images"),
        _ => ("Other", "General"),
    };
    FileCategory { kind, folder }
}

pub fn file_kind(name: &str) -> &'static str {
    file_category(name).kind
}

pub fn file_folder(name: &str) -> &'static str {
    file_category(name).folder
}

/// Keep multipart archive suffixes intact when adding a collision number,
/// e.g. "backup (1).7z.002" remains recognizable to both the UI and the OS.
pub(crate) fn split_name(name: &str) -> (&str, &str) {
    let Some((stem, ext)) = name.rsplit_once('.').filter(|(s, _)| !s.is_empty()) else {
        return (name, "");
    };
    if let Some((base, prior)) = stem.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        let volume = (3..=4).contains(&ext.len())
            && ext.bytes().all(|b| b.is_ascii_digit())
            && matches!(
                prior.to_ascii_lowercase().as_str(),
                "7z" | "rar" | "zip" | "tar" | "gz" | "xz" | "bz2" | "zst"
            );
        let rar = ext.eq_ignore_ascii_case("rar")
            && prior
                .to_ascii_lowercase()
                .strip_prefix("part")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let tar = prior.eq_ignore_ascii_case("tar")
            && matches!(
                ext.to_ascii_lowercase().as_str(),
                "gz" | "xz" | "bz2" | "zst" | "lz" | "lzma" | "lz4"
            );
        if volume || rar || tar {
            return name.split_at(base.len());
        }
    }
    name.split_at(stem.len())
}

pub(crate) fn valid_folder(name: &str) -> bool {
    !name.starts_with('.') && name.trim() == name && crate::valid_file_name(name)
}

/// Create or reuse a folder directly inside `root` and return its real path.
pub fn own_folder(root: &Path, name: &str) -> Result<PathBuf> {
    child(root, name)
}

// Only append a single, application-chosen component. A link inside
// Downloads must never redirect an automatic write into another directory.
pub(crate) fn child(root: &Path, component: &str) -> Result<PathBuf> {
    if !valid_folder(component) {
        return Err(Error::InvalidDirectory);
    }
    let path = root.join(component);
    match fs::create_dir(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(Error::InvalidDirectory);
    }
    let canonical = path.canonicalize()?;
    // On a case-insensitive volume a request for "research" may find an
    // existing "Research". Use its real spelling for collision checks and
    // future opens, while still requiring a direct, non-link child.
    if canonical.parent() != Some(root)
        || !canonical
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name == component || name.to_lowercase() == component.to_lowercase()
            })
    {
        return Err(Error::InvalidDirectory);
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_and_folders_use_the_same_final_extension() {
        for (name, kind, folder) in [
            ("Movie.mKv", "Video", "Video"),
            ("recording.m2TS", "Video", "Video"),
            ("mix.m4a", "Audio", "Music"),
            ("talk.OPUS", "Audio", "Music"),
            ("Photo.HEIC", "Image", "Images"),
            ("guide.PDF", "Document", "Documents"),
            ("data.csV", "Document", "Documents"),
            ("table.TSV", "Document", "Documents"),
            ("model.7z.002", "Archive", "Compressed"),
            ("package.ZIP.0001", "Archive", "Compressed"),
            ("backup.PART02.rar", "Archive", "Compressed"),
            ("backup.r00", "Archive", "Compressed"),
            ("backup.Z10", "Archive", "Compressed"),
            ("source.tar.gz", "Archive", "Compressed"),
            ("image.jpg.zip", "Archive", "Compressed"),
            ("Installer.MSi", "App", "Programs"),
            ("Setup.apk", "App", "Programs"),
            ("update.dmg", "App", "Programs"),
            ("boot.iso", "Disk image", "General"),
            ("boot.img", "Disk image", "General"),
            ("dataset.jsonl", "Data", "General"),
            ("model.gguf", "Data", "General"),
            ("README", "Other", "General"),
            (".zip", "Other", "General"),
            ("invoice.001", "Other", "General"),
            ("file.zip.abc", "Other", "General"),
            ("file.7z.001.bak", "Other", "General"),
        ] {
            assert_eq!(file_kind(name), kind, "{name}");
            assert_eq!(file_folder(name), folder, "{name}");
            assert!(valid_folder(folder));
        }
    }

    #[test]
    fn existing_folders_follow_the_volume_case_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Research")).unwrap();
        let folder = child(&root, "research").unwrap();
        assert_eq!(folder, root.join("research").canonicalize().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_category_cannot_redirect_to_another_folder() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("Images")).unwrap();
        assert!(matches!(
            child(&root.path().canonicalize().unwrap(), "Images"),
            Err(Error::InvalidDirectory)
        ));
    }
}
