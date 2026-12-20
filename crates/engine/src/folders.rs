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

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchBy {
    Website,
    Extension,
    FileName,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FolderRule {
    pub by: MatchBy,
    pub pattern: String,
    pub folder: String,
}

pub(crate) fn valid_folder(name: &str) -> bool {
    !name.starts_with('.') && name.trim() == name && crate::valid_file_name(name)
}

pub(crate) fn validate(
    rules: &mut [FolderRule],
    already_saved: impl Fn(&FolderRule) -> bool,
) -> Result<()> {
    use crate::{Error::InvalidFolderRule as Invalid, Url};
    if rules.len() > 100 {
        return Err(Invalid);
    }
    for i in 0..rules.len() {
        let (earlier, rest) = rules.split_at_mut(i);
        let rule = &mut rest[0];
        let stored = already_saved(rule);
        rule.folder = rule.folder.trim().to_owned();
        let pattern = rule.pattern.trim().to_lowercase();
        if !valid_folder(&rule.folder)
            || pattern.len() > 253
            || pattern.chars().any(char::is_control)
        {
            return Err(Invalid);
        }
        rule.pattern = match rule.by {
            MatchBy::Extension => {
                // The input shorthand ".zip" is stored as "zip". Never strip
                // a second dot when reopening older, already-normalized rules.
                let ext = if stored {
                    pattern.as_str()
                } else {
                    pattern.strip_prefix('.').unwrap_or(&pattern)
                };
                if (!stored && ext.starts_with('.'))
                    || ext.contains(char::is_whitespace)
                    || !crate::valid_file_name(&format!("x.{ext}"))
                {
                    return Err(Invalid);
                }
                ext.to_owned()
            }
            MatchBy::FileName => pattern,
            MatchBy::Website => {
                if pattern.contains(['/', '\\', '@', ':', '#', '?', '%'])
                    || pattern.contains(char::is_whitespace)
                {
                    return Err(Invalid);
                }
                let url = Url::parse(&format!("https://{pattern}")).map_err(|_| Invalid)?;
                let host = url.host_str().ok_or(Invalid)?.trim_end_matches('.');
                if host.len() > 253 || host.split('.').any(str::is_empty) {
                    return Err(Invalid);
                }
                host.to_owned()
            }
        };
        if rule.pattern.is_empty()
            || earlier
                .iter()
                .any(|r| r.by == rule.by && r.pattern == rule.pattern)
        {
            return Err(Invalid);
        }
    }
    Ok(())
}

impl crate::Engine {
    pub fn folder_rules(&self) -> Vec<FolderRule> {
        self.inner
            .folder_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_folder_rules(&self, mut rules: Vec<FolderRule>) -> Result<()> {
        let mut current = self
            .inner
            .folder_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // The UI submits the whole list on every add and remove. An unchanged
        // legacy rule is already normalized, even if it starts with a dot.
        validate(&mut rules, |rule| current.contains(rule))?;
        self.inner.store.save_rules(&rules)?;
        *current = rules;
        Ok(())
    }

    pub(crate) fn automatic_folder(&self, url: &crate::Url, name: &str) -> String {
        let host = url.host_str().unwrap_or_default().trim_end_matches('.');
        let name = name.to_lowercase();
        let rules = self
            .inner
            .folder_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for rule in rules.iter() {
            let pattern = rule.pattern.as_str();
            let matches = match rule.by {
                MatchBy::Website => {
                    host == pattern || host.strip_suffix(pattern).is_some_and(|s| s.ends_with('.'))
                }
                MatchBy::Extension => name
                    .strip_suffix(pattern)
                    .is_some_and(|s| s.len() > 1 && s.ends_with('.')),
                MatchBy::FileName => name.contains(pattern),
            };
            if matches {
                return rule.folder.clone();
            }
        }
        file_folder(&name).to_owned()
    }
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
    // On a case-insensitive volume a rule for "research" may find an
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
    fn rules_are_portable_ordered_persistent_and_not_arbitrary_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let open = || crate::Engine::open(tmp.path().into()).unwrap();
        let engine = open();
        let rule = |by, p: &str, f: &str| FolderRule {
            by,
            pattern: p.into(),
            folder: f.into(),
        };
        use MatchBy::*;
        let rules = vec![
            rule(Website, "Example.COM", "Work"),
            rule(Extension, ".tar.gz", "Sources"),
            rule(FileName, "Movie", "Cinema"),
        ];
        engine.set_folder_rules(rules.clone()).unwrap();
        for invalid in [
            "..",
            "../up",
            "\\server",
            "D:",
            "CON",
            "NUL.zip",
            ".internal",
            "a/b",
        ] {
            assert!(engine
                .set_folder_rules(vec![rule(Extension, "txt", invalid)])
                .is_err());
        }
        assert!(engine
            .set_folder_rules(vec![rules[0].clone(), rule(Website, "example.com", "Else")])
            .is_err());
        drop(engine);
        let engine = open();
        let pick = |host: &str, name: &str| {
            engine.automatic_folder(
                &crate::Url::parse(&format!("https://{host}/x")).unwrap(),
                name,
            )
        };
        assert_eq!(pick("cdn.example.com", "Movie.TAR.GZ"), "Work");
        assert_eq!(pick("otherexample.com", "Movie.TAR.GZ"), "Sources");
        assert_eq!(pick("other.com", "a_mOvie.mp4"), "Cinema");
        assert_eq!(pick("example.com.evil.org", "notes.pdf"), "Documents");
    }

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
