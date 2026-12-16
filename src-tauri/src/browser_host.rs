use serde::{Deserialize, Serialize};
use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

// Chrome assigns its own ID when the extension is first uploaded. Keep the bundled
// extension working for people who installed it directly from the app.
pub(crate) const STORE_ORIGIN: &str = "chrome-extension://kkeibjlcjfamjfmbkabdkfihmlebfkjc/";
pub(crate) const ALLOWED_ORIGINS: [&str; 2] = [
    STORE_ORIGIN,
    "chrome-extension://gjjjikammdocmkfdbahglcnoidlbfbbb/",
];
const MANIFEST_NAME: &str = "offer.json";
const RESULT_NAME: &str = "result";
const HOST_LOCK: &str = "host.lock";
const OFFER_PREFIX: &str = "offer-";
const MAX_FRAME: usize = 64 * 1024;
// A capture holds a live Chrome request. A manual link can wait in the inbox.
const OFFER_LIFETIME: Duration = Duration::from_secs(10 * 60);
const CAPTURE_LIFETIME: Duration = Duration::from_secs(13);
type BrowserInput = Receiver<io::Result<Option<Vec<u8>>>>;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Request {
    Probe,
    Offer {
        url: String,
        #[serde(rename = "fileName")]
        file_name: Option<String>,
        #[serde(rename = "totalBytes")]
        total_bytes: Option<u64>,
        #[serde(default)]
        captured: bool,
        #[serde(rename = "expiresAtMs")]
        expires_at_ms: Option<u64>,
        // Newer extensions keep Chrome's request paused for as long as the person takes.
        #[serde(default, rename = "untilDecided")]
        until_decided: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    id: String,
    url: String,
    file_name: Option<String>,
    total_bytes: Option<u64>,
    #[serde(default)]
    captured: bool,
    expires_at_ms: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) file_name: Option<String>,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) captured: bool,
    /// None: the offer stays open until the person decides or the browser goes away.
    pub(crate) expires_at_ms: Option<u64>,
    result_path: PathBuf,
    #[cfg(test)]
    fixture_host: Option<std::sync::Arc<File>>,
}

fn offer_expiry(
    now: u64,
    captured: bool,
    requested: Option<u64>,
    until_decided: bool,
) -> Option<u64> {
    if until_decided {
        return None;
    }
    Some(offer_limit(now, captured, requested))
}

// Older extensions give up on their own, so their offers must close first.
fn offer_limit(now: u64, captured: bool, requested: Option<u64>) -> u64 {
    if captured {
        let limit = now.saturating_add(CAPTURE_LIFETIME.as_millis() as u64);
        requested.unwrap_or(limit).min(limit)
    } else {
        now.saturating_add(OFFER_LIFETIME.as_millis() as u64)
    }
}

// The OS releases this lock even if Chrome kills its native host without giving
// it a chance to remove the temporary directory.
fn lock_host(directory: &Path) -> io::Result<File> {
    let file = File::create_new(directory.join(HOST_LOCK))?;
    file.try_lock()?;
    Ok(file)
}

fn host_alive(path: &Path) -> bool {
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_file())
    {
        return false;
    }
    // Shared probes never block one another, only the host's exclusive lock.
    File::open(path)
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

impl Offer {
    #[cfg(test)]
    pub(crate) fn fixture(directory: &Path) -> Self {
        fs::write(directory.join(MANIFEST_NAME), b"{}").unwrap();
        Self {
            id: directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            url: "http://127.0.0.1:1/file.bin".into(),
            file_name: Some("file.bin".into()),
            total_bytes: Some(512),
            captured: true,
            expires_at_ms: Some(clock_ms() + 60_000),
            result_path: directory.join(RESULT_NAME),
            fixture_host: Some(std::sync::Arc::new(lock_host(directory).unwrap())),
        }
    }

    pub(crate) fn remaining(&self) -> Duration {
        self.expires_at_ms.map_or(Duration::MAX, |expires| {
            Duration::from_millis(expires.saturating_sub(clock_ms()))
        })
    }

    pub(crate) fn is_live(&self) -> bool {
        !self.remaining().is_zero()
            && self
                .result_path
                .with_file_name(MANIFEST_NAME)
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_file())
            && fs::symlink_metadata(&self.result_path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            && host_alive(&self.result_path.with_file_name(HOST_LOCK))
    }

    pub(crate) fn finish(&self, status: &str) -> io::Result<()> {
        if delivery_status(status).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid offer result",
            ));
        }
        if !self.is_live() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "offer is closed"));
        }
        let directory = self
            .result_path
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut result = tempfile::NamedTempFile::new_in(directory)?;
        result.write_all(status.as_bytes())?;
        if !self.is_live() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "offer is closed"));
        }
        result.persist_noclobber(&self.result_path)?;
        Ok(())
    }
}

fn accepts_origin(origin: &std::ffi::OsStr) -> bool {
    ALLOWED_ORIGINS.iter().any(|trusted| origin == *trusted)
}

pub(crate) fn run_native_host_from_args() -> Option<i32> {
    let origin = std::env::args_os().nth(1)?;
    if !origin.to_string_lossy().starts_with("chrome-extension://") {
        return None;
    }
    if !accepts_origin(&origin) {
        return Some(2);
    }
    let (sender, input) = mpsc::channel();
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let request = read_frame(&mut stdin);
        let has_request = matches!(&request, Ok(Some(_)));
        if sender.send(request).is_ok() && has_request {
            // Each port carries one request. EOF means the browser released the offer.
            let _ = stdin.read(&mut [0]);
        }
    });
    match serve(&input, io::stdout().lock()) {
        Ok(()) => Some(0),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Some(0),
        Err(_) => {
            eprintln!("BodoDownload browser messaging ended unexpectedly.");
            Some(1)
        }
    }
}

pub(crate) fn offer_from_args(args: &[String]) -> Option<Offer> {
    let value = args
        .windows(2)
        .find(|args| args[0] == "--browser-offer")?
        .get(1)?;
    let root = offer_root().ok()?;
    read_offer(Path::new(value), &root)
}

fn read_offer(path: &Path, root: &Path) -> Option<Offer> {
    let directory = path.parent()?;
    let directory_name = directory.file_name()?.to_str()?;
    if directory.parent()? != root
        || !is_offer_name(directory_name)
        || path.file_name()? != MANIFEST_NAME
        || !private_directory(directory).ok()?
        || !path.symlink_metadata().ok()?.file_type().is_file()
    {
        return None;
    }
    let mut data = Vec::new();
    File::open(path)
        .ok()?
        .take((MAX_FRAME + 1) as u64)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > MAX_FRAME {
        return None;
    }
    let manifest: Manifest = serde_json::from_slice(&data).ok()?;
    if manifest.id != directory_name
        || manifest
            .expires_at_ms
            .is_some_and(|expires| expires > offer_limit(clock_ms(), manifest.captured, None))
        || checked_url(&manifest.url).is_none()
    {
        return None;
    }
    let offer = Offer {
        id: manifest.id,
        url: manifest.url,
        file_name: manifest.file_name,
        total_bytes: manifest.total_bytes.filter(|size| *size > 0),
        captured: manifest.captured,
        expires_at_ms: manifest.expires_at_ms,
        result_path: directory.join(RESULT_NAME),
        #[cfg(test)]
        fixture_host: None,
    };
    offer.is_live().then_some(offer)
}

fn serve(input: &BrowserInput, mut output: impl Write) -> io::Result<()> {
    let Ok(data) = input.recv() else {
        return Ok(());
    };
    let Some(data) = data? else {
        return Ok(());
    };
    let status = match serde_json::from_slice(&data) {
        Ok(Request::Probe) => "ready",
        Ok(Request::Offer {
            url,
            file_name,
            total_bytes,
            captured,
            expires_at_ms,
            until_decided,
        }) => match checked_url(&url) {
            Some(url) => launch_offer(
                url.as_str(),
                file_name,
                total_bytes,
                captured,
                offer_expiry(clock_ms(), captured, expires_at_ms, until_decided),
                input,
            )
            .unwrap_or("unavailable"),
            None => "declined",
        },
        Err(_) => "unavailable",
    };
    let response = serde_json::to_vec(&serde_json::json!({ "status": status }))?;
    output.write_all(&(response.len() as u32).to_ne_bytes())?;
    output.write_all(&response)?;
    output.flush()
}

fn read_frame(input: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut size = [0; 4];
    match input.read_exact(&mut size[..1]) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    input.read_exact(&mut size[1..])?;
    let size = u32::from_ne_bytes(size) as usize;
    if size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "browser message too large",
        ));
    }
    let mut data = vec![0; size];
    input.read_exact(&mut data)?;
    Ok(Some(data))
}

fn checked_url(raw: &str) -> Option<Url> {
    if raw.len() > 16 * 1024 || raw.chars().any(char::is_control) {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn launch_offer(
    url: &str,
    file_name: Option<String>,
    total_bytes: Option<u64>,
    captured: bool,
    expires_at_ms: Option<u64>,
    input: &BrowserInput,
) -> io::Result<&'static str> {
    let now = clock_ms();
    if expires_at_ms.is_some_and(|expires| expires <= now)
        || matches!(input.try_recv(), Err(TryRecvError::Disconnected))
    {
        return Ok("declined");
    }
    let deadline =
        expires_at_ms.map(|expires| Instant::now() + Duration::from_millis(expires - now));
    let left = || {
        deadline.map_or(Duration::MAX, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        })
    };
    let root = offer_root()?;
    remove_expired(&root);
    let directory = create_offer_directory(&root)?;
    let _host_lock = lock_host(directory.path())?;
    let path = directory.path().join(MANIFEST_NAME);
    let id = directory
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let manifest = Manifest {
        id: id.to_owned(),
        url: url.to_owned(),
        file_name: file_name.filter(|name| {
            !name.trim().is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
        }),
        total_bytes: total_bytes.filter(|size| *size > 0),
        captured,
        expires_at_ms,
    };
    serde_json::to_writer(File::create_new(&path)?, &manifest)?;
    if expires_at_ms.is_some_and(|expires| clock_ms() >= expires)
        || left().is_zero()
        || matches!(input.try_recv(), Err(TryRecvError::Disconnected))
    {
        return Ok("declined");
    }
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--browser-offer")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let result_path = directory.path().join(RESULT_NAME);
    loop {
        let remaining = left().min(expires_at_ms.map_or(Duration::MAX, |expires| {
            Duration::from_millis(expires.saturating_sub(clock_ms()))
        }));
        if let Some(status) = poll_result(&result_path, remaining.is_zero())? {
            return Ok(status);
        }
        // A warm launch exits after forwarding its arguments to the running instance.
        let _ = child.try_wait();
        if !matches!(
            input.recv_timeout(remaining.min(Duration::from_millis(100))),
            Err(RecvTimeoutError::Timeout)
        ) {
            return Ok("declined");
        }
    }
}

// A result published just before expiry wins over the next poll's timeout.
fn poll_result(path: &Path, expired: bool) -> io::Result<Option<&'static str>> {
    match read_result(path) {
        Ok(status) => Ok(Some(status)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(expired.then_some("declined")),
        Err(error) => Err(error),
    }
}

fn read_result(path: &Path) -> io::Result<&'static str> {
    let mut buffer = String::new();
    File::open(path)?.take(16).read_to_string(&mut buffer)?;
    delivery_status(&buffer)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid offer result"))
}

fn delivery_status(status: &str) -> Option<&'static str> {
    match status {
        "accepted" => Some("accepted"),
        "declined" => Some("declined"),
        "unavailable" => Some("unavailable"),
        "cancelled" => Some("cancelled"),
        _ => None,
    }
}

fn create_offer_directory(root: &Path) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(OFFER_PREFIX).rand_bytes(16);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(root)
}

fn offer_root() -> io::Result<PathBuf> {
    #[cfg(unix)]
    let (base, name) = (
        std::env::temp_dir(),
        format!("bododownload-browser-{}", user_id()),
    );
    #[cfg(windows)]
    let (base, name) = (
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?),
        "BodoDownloadBrowserOffers",
    );
    let base = base.canonicalize()?;
    let path = base.join(name);
    let mut create = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        create.mode(0o700);
    }
    match create.create(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if private_directory(&path)? {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "offer directory is not private",
        ))
    }
}

fn private_directory(path: &Path) -> io::Result<bool> {
    let metadata = path.symlink_metadata()?;
    if !metadata.file_type().is_dir() {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return Ok(metadata.uid() == user_id() && metadata.mode() & 0o077 == 0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        Ok(metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
}

#[cfg(unix)]
fn user_id() -> libc::uid_t {
    // This reads the OS identity of the current process.
    unsafe { libc::geteuid() }
}

fn is_offer_name(name: &str) -> bool {
    name.strip_prefix(OFFER_PREFIX)
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

fn remove_expired(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.take(128).flatten() {
        let name = entry.file_name();
        let path = entry.path();
        if name.to_str().is_some_and(is_offer_name)
            && private_directory(&path).unwrap_or(false)
            && entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .and_then(|time| time.elapsed().map_err(io::Error::other))
                .is_ok_and(|age| age > OFFER_LIFETIME)
            && !host_alive(&path.join(HOST_LOCK))
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_store_and_bundled_extensions_can_connect() {
        use std::ffi::OsStr;

        for origin in ALLOWED_ORIGINS {
            assert!(accepts_origin(OsStr::new(origin)));
            assert!(!accepts_origin(OsStr::new(&format!("{origin}popup.html"))));
        }
        assert!(!accepts_origin(OsStr::new(
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        )));
    }

    #[test]
    fn probe_returns_a_native_endian_json_frame() {
        let message = br#"{"action":"probe"}"#;
        let mut input = (message.len() as u32).to_ne_bytes().to_vec();
        input.extend_from_slice(message);
        let mut output = Vec::new();

        let (sender, browser) = mpsc::channel();
        sender.send(read_frame(&mut input.as_slice())).unwrap();
        serve(&browser, &mut output).unwrap();

        assert_eq!(
            u32::from_ne_bytes(output[..4].try_into().unwrap()) as usize,
            output.len() - 4
        );
        assert_eq!(&output[4..], br#"{"status":"ready"}"#);
    }

    #[test]
    fn rejects_oversized_frame_before_reading_a_body() {
        let size = (MAX_FRAME as u32 + 1).to_ne_bytes();
        let error = read_frame(&mut size.as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn older_extensions_keep_their_deadlines_and_newer_ones_wait_for_the_person() {
        let now = 1_000;
        assert_eq!(offer_expiry(now, true, None, false), Some(14_000));
        assert_eq!(offer_expiry(now, true, Some(u64::MAX), false), Some(14_000));
        assert_eq!(offer_expiry(now, true, Some(3_000), false), Some(3_000));
        assert_eq!(offer_expiry(now, false, Some(1), false), Some(601_000));
        assert_eq!(offer_expiry(now, false, None, false), Some(601_000));
        assert_eq!(offer_expiry(now, true, None, true), None);
        assert_eq!(offer_expiry(now, true, Some(3_000), true), None);
        assert_eq!(offer_expiry(now, false, None, true), None);
    }

    #[test]
    fn an_offer_without_a_deadline_stays_live_and_reads_back() {
        let root = tempfile::tempdir().unwrap();
        let directory = create_offer_directory(root.path()).unwrap();
        let _host_lock = lock_host(directory.path()).unwrap();
        let manifest = Manifest {
            id: directory
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            url: "https://example.com/archive.zip".into(),
            file_name: None,
            total_bytes: None,
            captured: true,
            expires_at_ms: None,
        };
        let path = directory.path().join(MANIFEST_NAME);
        serde_json::to_writer(File::create_new(&path).unwrap(), &manifest).unwrap();
        let offer = read_offer(&path, root.path()).unwrap();
        assert_eq!(offer.expires_at_ms, None);
        assert_eq!(offer.remaining(), Duration::MAX);
        assert!(offer.is_live());
    }

    #[test]
    fn an_expired_capture_declines_without_launching_the_app() {
        let (sender, browser) = mpsc::channel();
        let data = br#"{"action":"offer","url":"https://example.com/archive.zip","captured":true,"expiresAtMs":1}"#;
        sender.send(Ok(Some(data.to_vec()))).unwrap();
        let mut output = Vec::new();
        serve(&browser, &mut output).unwrap();
        assert_eq!(&output[4..], br#"{"status":"declined"}"#);
    }

    #[test]
    fn a_published_result_wins_on_the_final_poll() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RESULT_NAME);
        assert_eq!(poll_result(&path, false).unwrap(), None);
        assert_eq!(poll_result(&path, true).unwrap(), Some("declined"));
        fs::write(&path, "accepted").unwrap();
        assert_eq!(poll_result(&path, true).unwrap(), Some("accepted"));
    }

    #[test]
    fn losing_the_host_lock_invalidates_an_offer_even_with_files_left_behind() {
        let directory = tempfile::tempdir().unwrap();
        let mut offer = Offer::fixture(directory.path());
        assert!(offer.is_live());
        drop(offer.fixture_host.take().unwrap());
        assert!(directory.path().join(MANIFEST_NAME).is_file());
        assert!(directory.path().join(HOST_LOCK).is_file());
        assert!(!offer.is_live());
        assert!(offer.finish("accepted").is_err());
        assert!(!directory.path().join(RESULT_NAME).exists());
    }

    #[test]
    fn a_disconnected_port_declines_before_launch() {
        let (sender, browser) = mpsc::channel();
        drop(sender);
        assert_eq!(
            launch_offer(
                "https://example.com/archive.zip",
                None,
                None,
                true,
                Some(clock_ms() + 60_000),
                &browser
            )
            .unwrap(),
            "declined"
        );
    }

    #[test]
    fn offer_preserves_the_file_metadata_and_can_only_be_finished_once() {
        let root = tempfile::tempdir().unwrap();
        let directory = create_offer_directory(root.path()).unwrap();
        let _host_lock = lock_host(directory.path()).unwrap();
        let manifest = Manifest {
            id: directory
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            url: "https://example.com/archive.zip".into(),
            file_name: Some("archive.zip".into()),
            total_bytes: Some(1234),
            captured: true,
            expires_at_ms: Some(clock_ms() + 5_000),
        };
        let path = directory.path().join(MANIFEST_NAME);
        serde_json::to_writer(File::create_new(&path).unwrap(), &manifest).unwrap();

        let offer = read_offer(&path, root.path()).unwrap();
        assert_eq!(offer.id, manifest.id);
        assert_eq!(offer.url, manifest.url);
        assert_eq!(offer.file_name, manifest.file_name);
        assert_eq!(offer.total_bytes, Some(1234));
        assert!(offer.captured);
        assert!(offer.is_live());
        offer.finish("accepted").unwrap();
        assert!(!offer.is_live());
        assert!(offer.finish("declined").is_err());
        assert_eq!(
            read_result(&directory.path().join(RESULT_NAME)).unwrap(),
            "accepted"
        );
    }

    #[test]
    fn link_menu_and_legacy_requests_default_to_uncaptured() {
        let request: Request =
            serde_json::from_str(r#"{"action":"offer","url":"https://example.com/archive.zip"}"#)
                .unwrap();
        assert!(matches!(
            request,
            Request::Offer {
                captured: false,
                ..
            }
        ));
    }

    #[test]
    fn offer_rejects_non_http_and_credentialed_urls_and_drops_fragments() {
        assert!(checked_url("file:///example").is_none());
        assert!(checked_url("https://user:pass@example.com/example").is_none());
        assert_eq!(
            checked_url("https://example.com/example#fragment")
                .unwrap()
                .as_str(),
            "https://example.com/example"
        );
    }
}
