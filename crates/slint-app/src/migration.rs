//! The engine and LAN registry own their existing formats. Only UI preferences
//! and the list of remote jobs lived inside the webview.
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const PREVIOUS: &str = "com.bybodo.bododownload";
const KEYS: &[&str] = &[
    "bododownload.themeId",
    "bododownload.appearance",
    "bododownload.theme",
    "bododownload.connections",
    "bododownload.deleteFiles",
    "bodo.sent",
];
type Values = HashMap<String, String>;

fn lock(dir: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .write(true)
        .read(true)
        .create(true)
        .truncate(false)
        .open(dir.join("queue.lock"))?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "An older BodoDownload is still open. Quit it, then open this one again.",
        ),
        fs::TryLockError::Error(error) => error,
    })?;
    Ok(file)
}

// Both queues are locked before moving anything. A crash can be retried at
// any file boundary. Never combine two identities or overwrite a newer queue.
fn adopt(old: &Path, state: &Path) -> io::Result<()> {
    if !old.is_dir() || old == state || old.is_symlink() || state.join("queue.json").try_exists()? {
        return Ok(());
    }
    let _old = lock(old)?;
    for name in [
        "settings.json",
        "folder-bookmarks.json",
        "native-queue.json",
        "flow-preferences.json",
        "lan",
        "queue.json",
    ] {
        let src = old.join(name);
        let dst = state.join(name);
        if src.try_exists()? && !src.is_symlink() && !dst.try_exists()? && !dst.is_symlink() {
            fs::rename(src, dst)?;
        }
    }
    Ok(())
}

fn utf16(data: &[u8]) -> Option<String> {
    if !data.len().is_multiple_of(2) {
        return None;
    }
    String::from_utf16(
        &data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>(),
    )
    .ok()
}

// WebKit stores strings as either UTF-16 blobs or SQLite text. Only request
// our six known keys, opening the database read-only, without creating it.
fn webkit(path: &Path, values: &mut Values) -> rusqlite::Result<()> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(150))?;
    let mut q =
        db.prepare("SELECT value FROM ItemTable WHERE key=?1 AND length(value)<=1048576 LIMIT 1")?;
    for &key in KEYS {
        if let Some(row) = q.query([key])?.next()? {
            let value = match row.get_ref(0)? {
                rusqlite::types::ValueRef::Blob(bytes) => utf16(bytes),
                rusqlite::types::ValueRef::Text(bytes) => String::from_utf8(bytes.to_vec()).ok(),
                _ => None,
            };
            if let Some(value) = value {
                values.entry(key.into()).or_insert(value);
            }
        }
    }
    Ok(())
}

fn scan_webkit(root: &Path, depth: u8, values: &mut Values) -> bool {
    if depth == 0 || root.is_symlink() {
        return true;
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => return error.kind() == io::ErrorKind::NotFound,
    };
    let mut complete = true;
    for entry in entries.take(512) {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            complete = false;
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if kind.is_dir()
            && !matches!(
                name.as_str(),
                "downloads" | "cache" | "httpcache" | "indexeddb" | "serviceworkers"
            )
        {
            complete &= scan_webkit(&path, depth - 1, values);
        } else if kind.is_file()
            && (name == "localstorage.sqlite3"
                || (name.ends_with(".localstorage") && name.contains("localhost")))
        {
            if let Err(e) = webkit(&path, values) {
                complete = false;
                eprintln!("Could not read old WebKit preferences: {e}");
            }
        }
    }
    complete
}

// The LevelDB reader recovers journals and writes a LOCK file. Never let it
// open the real Chromium profile. Copy just the local storage database.
fn chromium(state: &Path, path: &Path, values: &mut Values) -> io::Result<()> {
    if path.is_symlink() || !path.join("CURRENT").try_exists()? {
        return Ok(());
    }
    // Before version 13, Android names no temporary folder that an app can write to.
    let snapshot = tempfile::tempdir_in(state)?;
    let mut remaining = 64 * 1024 * 1024u64;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let filename = name.to_string_lossy();
        if !entry.file_type()?.is_file()
            || !(filename == "CURRENT"
                || filename.starts_with("MANIFEST-")
                || [".log", ".ldb", ".sst"]
                    .iter()
                    .any(|s| filename.ends_with(s)))
        {
            continue;
        }
        remaining = remaining
            .checked_sub(entry.metadata()?.len())
            .ok_or_else(|| io::Error::other("Local storage exceeds migration limit"))?;
        fs::copy(entry.path(), snapshot.path().join(&name))?;
    }
    let mut db = rusty_leveldb::DB::open(
        snapshot.path(),
        rusty_leveldb::Options {
            create_if_missing: false,
            ..Default::default()
        },
    )
    .map_err(|e| io::Error::other(e.to_string()))?;
    for origin in [
        "https://tauri.localhost",
        "http://tauri.localhost",
        "tauri://localhost",
    ] {
        for &key in KEYS {
            let id = format!("_{origin}\0\x01{key}");
            let Some(bytes) = db.get(id.as_bytes()) else {
                continue;
            };
            if bytes.len() > 1048576 {
                continue;
            }
            let value = match bytes.as_ref() {
                [1, data @ ..] => Some(data.iter().map(|b| char::from(*b)).collect()),
                [0, data @ ..] => utf16(data),
                _ => None,
            };
            if let Some(value) = value {
                values.entry(key.into()).or_insert(value);
            }
        }
    }
    Ok(())
}

fn read_profile(state: &Path, root: &Path, values: &mut Values) -> bool {
    let mut complete = true;
    for path in ["EBWebView/Default", "app_webview/Default", "Default"] {
        if let Err(e) = chromium(
            state,
            &root.join(path).join("Local Storage/leveldb"),
            values,
        ) {
            complete = false;
            eprintln!("Could not read old Chromium preferences: {e}");
        }
    }
    if cfg!(target_os = "linux") {
        complete &= scan_webkit(root, 8, values);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let library = home.join("Library");
        if cfg!(target_os = "macos") {
            if let Some(id) = root.file_name() {
                complete &= scan_webkit(&library.join("WebKit").join(id), 10, values);
            }
        } else if cfg!(target_os = "ios") {
            complete &= scan_webkit(&library.join("WebKit"), 10, values);
            complete &= scan_webkit(&library.join("Caches/WebKit"), 6, values);
        }
    }
    complete
}

fn persist(path: &Path, data: &Value) -> io::Result<()> {
    if path.try_exists()? {
        return Ok(());
    }
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    serde_json::to_writer(tmp.as_file_mut(), data)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

fn import(state: &Path, values: &Values) -> io::Result<()> {
    let fallback = fs::read(state.join("native-queue.json"))
        .ok()
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
        .unwrap_or_default();
    if !values.is_empty() || fallback.is_object() {
        let get = |key: &str| values.get(key).map(String::as_str);
        let theme = get("bododownload.themeId")
            .or(fallback["themeId"].as_str())
            .filter(|s| s.len() <= 64)
            .unwrap_or("lime");
        let appearance = get("bododownload.appearance")
            .or(get("bododownload.theme"))
            .or(fallback["appearance"].as_str())
            .filter(|s| matches!(*s, "auto" | "dark" | "light"))
            .unwrap_or("auto");
        let connections = get("bododownload.connections")
            .and_then(|v| v.parse::<u64>().ok())
            .or(fallback["connections"].as_u64())
            .filter(|n| (1..=64).contains(n))
            .unwrap_or(8);
        persist(
            &state.join("flow-preferences.json"),
            &json!({
                "theme":theme,"appearance":appearance,"connections":connections,
                "delete_files":get("bododownload.deleteFiles")==Some("1")
            }),
        )?;
    }
    if let Some(items) = values
        .get("bodo.sent")
        .and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok())
    {
        let jobs:Vec<_>=items.iter().filter_map(|v|{
            let id=v["downloadId"].as_str()?;
            let last=serde_json::from_value::<bododownload_lan::RemoteDownload>(v["last"].clone())
                .ok().filter(|d|d.id==id).unwrap_or_else(||bododownload_lan::RemoteDownload {
                    id:id.into(),file_name:v["fileName"].as_str().unwrap_or("Download").into(),
                    state:bododownload_engine::DownloadState::Queued,bytes_written:0,total_bytes:None,
                    speed_bps:0,connections:0,error:None
                });
            Some(json!({"peer":v["deviceId"].as_str()?,"name":v["deviceName"].as_str()?,"last":last}))
        }).collect();
        if !jobs.is_empty() {
            persist(&state.join("lan/sent.json"), &Value::Array(jobs))?;
        }
    }
    Ok(())
}

pub fn prepare(state: &Path) -> io::Result<()> {
    fs::create_dir_all(state)?;
    let marker = state.join("slint-import-v1.json");
    if marker.try_exists()? {
        return Ok(());
    }
    let _lock = lock(state)?;
    let old = state.with_file_name(PREVIOUS);
    let use_old = !crate::platform::MOBILE
        && state.ends_with("com.bododownload.client")
        && old.is_dir()
        && !old.is_symlink();
    if use_old {
        adopt(&old, state)?;
    }
    let mut values = Values::new();
    let mut complete = read_profile(state, state, &mut values);
    // A separate previous queue owns its own remote jobs and preferences.
    if use_old && !old.join("queue.json").try_exists()? {
        complete &= read_profile(state, &old, &mut values);
    }
    if !complete {
        // Leave incomplete reads retryable. The user can still open the queue
        // and any settings saved before a retry take precedence over imports.
        eprintln!("Will retry the webview preference import at next launch");
        return Ok(());
    }
    import(state, &values)?;
    persist(&marker, &json!({"version":1}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn value(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn locked_queue_then_upgrade_and_repeat() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(PREVIOUS);
        let new = dir.path().join("com.bododownload.client");
        fs::create_dir_all(old.join("lan")).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("lan/receive.json"), br#"{"enabled":true}"#).unwrap();
        fs::write(old.join("settings.json"), b"old").unwrap();
        let current = serde_json::to_vec(&bododownload_engine::Settings::default()).unwrap();
        fs::write(new.join("settings.json"), &current).unwrap();
        fs::write(old.join("queue.json"), br#"{"version":1,"downloads":[]}"#).unwrap();
        let guard = lock(&old).unwrap();
        assert!(adopt(&old, &new).is_err());
        assert!(!new.join("queue.json").exists());
        drop(guard);
        adopt(&old, &new).unwrap();
        adopt(&old, &new).unwrap();
        assert_eq!(fs::read(new.join("settings.json")).unwrap(), current);
        assert_eq!(value(&new.join("lan/receive.json"))["enabled"], true);
        assert_eq!(value(&new.join("queue.json"))["version"], 1);
        bododownload_engine::Engine::open(new).unwrap();
    }

    #[test]
    fn paused_transfer_keeps_its_checkpoint_and_download_path() {
        use bododownload_engine::{DownloadState, Engine};
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join(PREVIOUS);
        let new = temp.path().join("com.bododownload.client");
        let downloads = temp.path().join("Downloads");
        for dir in [&old, &new, &downloads] {
            fs::create_dir_all(dir).unwrap();
        }
        let id = "156be4d1-0c54-4607-b46d-51b549b123bd";
        let part = downloads.join(format!(".bododownload-{id}.part"));
        fs::write(&part, b"abcd0000").unwrap();
        let url = "http://127.0.0.1:18781/sprint.zip";
        let queue = json!({"version":1, "downloads":[{
            "download":{"id":id, "url":url, "fileName":"sprint.zip", "directory": downloads,
              "state":"paused", "bytesWritten":4, "totalBytes":8, "speedBps":0, "connections":0,
              "segments":[{"start":0,"end":8,"written":4}]},
            "requested_connections":8, "validator":{"resource":url,"etag":"\"fixture\"","length":8},
            "preserve_on_resume":false, "ready_to_publish":false
        }]});
        fs::write(old.join("queue.json"), serde_json::to_vec(&queue).unwrap()).unwrap();
        adopt(&old, &new).unwrap();
        for _ in 0..2 {
            let engine = Engine::open(new.clone()).unwrap();
            let item = engine.download(id).unwrap();
            assert_eq!(item.state, DownloadState::Paused);
            assert_eq!(item.bytes_written, 4);
            assert_eq!(item.segments[0].end, 8);
            assert_eq!(item.segments[0].written, 4);
            assert_eq!(Path::new(&item.directory), downloads);
            assert_eq!(fs::read(&part).unwrap(), b"abcd0000");
        }
    }

    #[test]
    fn webkit_preferences_history_and_native_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = root.join("localstorage.sqlite3");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE ItemTable(key TEXT PRIMARY KEY,value BLOB);")
            .unwrap();
        for (key, value) in [
            ("bododownload.themeId", "mono"),
            ("bododownload.deleteFiles", "1"),
            (
                "bodo.sent",
                r#"[{"deviceId":"desk","deviceName":"Studio","downloadId":"1","fileName":"雪.zip"}]"#,
            ),
        ] {
            let bytes: Vec<_> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
            conn.execute(
                "INSERT INTO ItemTable VALUES(?,?)",
                rusqlite::params![key, bytes],
            )
            .unwrap();
        }
        drop(conn);
        fs::write(
            root.join("native-queue.json"),
            br#"{"appearance":"dark","connections":12}"#,
        )
        .unwrap();
        let mut values = Values::new();
        scan_webkit(root, 2, &mut values);
        import(root, &values).unwrap();
        import(root, &Values::new()).unwrap();
        assert_eq!(
            value(&root.join("flow-preferences.json")),
            json!({"appearance":"dark","theme":"mono","connections":12,"delete_files":true})
        );
        assert_eq!(
            value(&root.join("lan/sent.json"))[0]["last"]["fileName"],
            "雪.zip"
        );
    }

    #[test]
    fn preference_import_retries_and_respects_newer_choices() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let profile = root.join("EBWebView/Default/Local Storage/leveldb");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("CURRENT"), b"missing-manifest\n").unwrap();
        let prefs = root.join("flow-preferences.json");
        let marker = root.join("slint-import-v1.json");
        fs::write(
            root.join("native-queue.json"),
            br#"{"themeId":"mono","connections":12}"#,
        )
        .unwrap();
        prepare(root).unwrap();
        assert!(!marker.exists() && !prefs.exists());
        fs::remove_file(profile.join("CURRENT")).unwrap();
        prepare(root).unwrap();
        assert!(marker.exists());
        assert_eq!(value(&prefs)["theme"], "mono");
        assert_eq!(value(&prefs)["connections"], 12);
        fs::remove_file(&marker).unwrap();
        fs::write(&prefs, br#"{"connections":4}"#).unwrap();
        prepare(root).unwrap();
        assert_eq!(value(&prefs)["connections"], 4);
    }

    #[test]
    fn existing_queue_keeps_the_two_installations_separate() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir_all(old.join("lan")).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(old.join("queue.json"), b"old").unwrap();
        fs::write(new.join("queue.json"), b"new").unwrap();
        adopt(&old, &new).unwrap();
        assert!(old.join("lan").is_dir());
        assert_eq!(fs::read(old.join("queue.json")).unwrap(), b"old");
        assert_eq!(fs::read(new.join("queue.json")).unwrap(), b"new");
    }

    #[test]
    fn chromium_snapshot_uses_only_the_app_origin_and_keeps_original_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("leveldb");
        let mut db = rusty_leveldb::DB::open(&path, Default::default()).unwrap();
        db.put(
            b"_http://tauri.localhost\0\x01bododownload.themeId",
            b"\x01lime-night",
        )
        .unwrap();
        db.put(
            b"_https://example.com\0\x01bododownload.deleteFiles",
            b"\x011",
        )
        .unwrap();
        db.put(
            b"_http://tauri.localhost\0\x01bododownload.connections",
            b"\x001\x006\x00",
        )
        .unwrap();
        db.close().unwrap();
        drop(db);
        let before = fs::read(path.join("CURRENT")).unwrap();
        let mut values = Values::new();
        chromium(dir.path(), &path, &mut values).unwrap();
        assert_eq!(values["bododownload.themeId"], "lime-night");
        assert_eq!(values["bododownload.connections"], "16");
        assert!(!values.contains_key("bododownload.deleteFiles"));
        assert_eq!(fs::read(path.join("CURRENT")).unwrap(), before);
    }
}
