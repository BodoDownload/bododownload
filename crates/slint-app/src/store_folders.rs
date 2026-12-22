//! The sandbox grants Downloads directly. A folder chosen in the system
//! picker needs its own security-scoped bookmark to survive a relaunch.
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use bododownload_engine::Engine;
use objc2::{rc::Retained, runtime::Bool};
use objc2_foundation::{
    NSData, NSString, NSURLBookmarkCreationOptions as Create,
    NSURLBookmarkResolutionOptions as Resolve, NSURL,
};

type Bookmarks = BTreeMap<String, Vec<u8>>;

struct Access(Retained<NSURL>);

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: Each instance owns exactly one successful start call.
        unsafe { self.0.stopAccessingSecurityScopedResource() };
    }
}

pub(crate) struct Folders {
    file: PathBuf,
    saved: Mutex<Bookmarks>,
    active: BTreeMap<String, Access>,
}

fn bookmark(folder: &NSURL) -> Option<Vec<u8>> {
    folder
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            Create::WithSecurityScope,
            None,
            None,
        )
        .ok()
        .map(|data| data.to_vec())
}

impl Folders {
    // Restore before opening the engine. Journal recovery may need the files.
    pub(crate) fn restore(state: &Path) -> Self {
        let file = state.join("folder-bookmarks.json");
        let mut saved: Bookmarks = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut active = BTreeMap::new();
        for (name, data) in &mut saved {
            let mut stale = Bool::NO;
            // SAFETY: stale points to live, writable storage for the call.
            let resolved = unsafe {
                NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
                    &NSData::with_bytes(data),
                    Resolve::WithSecurityScope | Resolve::WithoutUI | Resolve::WithoutMounting,
                    None,
                    &mut stale,
                )
            };
            let Ok(folder) = resolved else { continue };
            // SAFETY: This URL came from an app-scoped bookmark. Access owns
            // the URL until it balances the successful start with a stop.
            if unsafe { folder.startAccessingSecurityScopedResource() } {
                if stale.as_bool() {
                    if let Some(fresh) = bookmark(&folder) {
                        *data = fresh;
                    }
                }
                active.insert(name.clone(), Access(folder));
            }
        }
        Self {
            file,
            saved: Mutex::new(saved),
            active,
        }
    }

    /// Keep access to the folders of listed downloads and to the chosen receiving folder.
    pub(crate) fn for_queue(mut self, engine: &Engine, receiving: Option<PathBuf>) -> Self {
        let used: HashSet<_> = engine
            .list()
            .into_iter()
            .map(|download| download.directory)
            .chain(receiving.map(|folder| folder.to_string_lossy().into_owned()))
            .collect();
        self.active.retain(|path, _| used.contains(path));
        if let Ok(mut saved) = self.saved.lock() {
            if !saved.is_empty() {
                saved.retain(|path, _| used.contains(path));
                if let Err(error) = self.persist(&saved) {
                    eprintln!("Could not refresh folder bookmarks: {error}");
                }
            }
        }
        self
    }

    pub(crate) fn remember(&self, path: &str) -> Result<(), String> {
        let folder = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), true);
        let data = bookmark(&folder)
            .ok_or("Choose the destination with the folder picker to allow access.")?;
        let mut saved = self
            .saved
            .lock()
            .map_err(|_| "Folder access unavailable.")?;
        saved.insert(path.to_owned(), data);
        self.persist(&saved)
            .map_err(|_| "Could not save permission to resume in this folder.".into())
    }

    fn persist(&self, saved: &Bookmarks) -> std::io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(self.file.parent().unwrap())?;
        serde_json::to_writer(&mut temp, saved)?;
        temp.persist(&self.file)?;
        Ok(())
    }
}
