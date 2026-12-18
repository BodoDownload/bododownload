//! The same categories drive destination selection and the Ready filters.
use crate::{Error, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn file_kind(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .filter(|(base, _)| !base.is_empty())
        .map_or(String::new(), |(_, ext)| ext.to_ascii_lowercase());
    match ext.as_str() {
        "mkv" | "mp4" | "mov" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "ts" => "Video",
        "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "qcow2" => "Disk image",
        "dmg" | "appimage" | "msi" | "msix" | "msixbundle" | "exe" | "pkg" | "deb" | "rpm"
        | "apk" | "apks" | "aab" | "xapk" | "ipa" => "App",
        "parquet" | "csv" | "json" | "jsonl" | "tsv" | "sqlite" | "db" | "safetensors" | "gguf"
        | "bin" | "h5" | "npy" => "Data",
        "flac" | "mp3" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "aiff" => "Audio",
        "pdf" | "doc" | "docx" | "epub" | "txt" | "md" | "rtf" | "odt" | "xls" | "xlsx" | "ppt"
        | "pptx" | "pages" | "numbers" | "key" | "mobi" | "odf" | "odg" | "ods" | "odp" => {
            "Document"
        }
        part if part.len() == 3
            && part.bytes().all(|c| c.is_ascii_digit())
            && name.rsplit('.').nth(1).is_some_and(|s| {
                matches!(s.to_ascii_lowercase().as_str(), "7z" | "zip" | "rar")
            }) =>
        {
            "Archive"
        }
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "zst" | "xz" | "bz2" => "Archive",
        "jpg" | "jpeg" | "png" | "gif" | "heic" | "webp" | "avif" | "tif" | "tiff" | "raw"
        | "svg" | "psd" | "bmp" | "ico" | "heif" => "Image",
        _ => "Other",
    }
}

const CATEGORIES: &[(&str, &str)] = &[
    ("Video", "Videos"),
    ("Disk image", "Disk images"),
    ("App", "Apps"),
    ("Audio", "Music"),
    ("Document", "Documents"),
    ("Archive", "Archives"),
    ("Image", "Images"),
    ("Data", "Data"),
    ("Other", "Other"),
];

pub fn file_folder(name: &str) -> &'static str {
    let kind = file_kind(name);
    CATEGORIES
        .iter()
        .find(|entry| entry.0 == kind)
        .map_or("Other", |entry| entry.1)
}

pub(crate) fn is_category(folder: &str) -> bool {
    CATEGORIES.iter().any(|entry| entry.1 == folder)
}

// Only append a single, application-chosen component. A link inside
// Downloads must never redirect an automatic write into another directory.
pub(crate) fn child(root: &Path, component: &str) -> Result<PathBuf> {
    let path = root.join(component);
    match fs::create_dir(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    if !path.symlink_metadata()?.is_dir() || path.canonicalize()? != path {
        return Err(Error::InvalidDirectory);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_are_case_insensitive_and_include_split_archives() {
        for (name, folder) in [
            ("Movie.mKv", "Videos"),
            ("mix.m4a", "Music"),
            ("Photo.HEIC", "Images"),
            ("guide.PDF", "Documents"),
            ("model.7z.002", "Archives"),
            ("Installer.MSi", "Apps"),
            ("Setup.apk", "Apps"),
            ("boot.iso", "Disk images"),
            ("dataset.jsonl", "Data"),
            ("README", "Other"),
        ] {
            assert_eq!(file_folder(name), folder);
        }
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
