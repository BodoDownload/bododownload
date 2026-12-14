use serde::{Deserialize, Serialize};
use std::fs::{self, File};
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
const OFFER_PREFIX: &str = "offer-";
const MAX_FRAME: usize = 64 * 1024;
// An offer waits for the person, like IDM's dialog; offers queue in the app's window, one at a
// time, so each needs time to reach its turn. The extension waits a little longer than this.
const OFFER_LIFETIME: Duration = Duration::from_secs(10 * 60);
const HOST_WAIT: Duration = Duration::from_secs(10 * 60 + 5);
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
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    id: String,
    url: String,
    file_name: Option<String>,
    total_bytes: Option<u64>,
    expires_at_ms: u64,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub(crate) id: String,
    pub(crate) url: String,
    pub(crate) file_name: Option<String>,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) expires_at_ms: u64,
    result_path: PathBuf,
}

impl Offer {
    pub(crate) fn is_live(&self) -> bool {
        clock_ms() < self.expires_at_ms
            && self
                .result_path
                .with_file_name(MANIFEST_NAME)
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_file())
            && fs::symlink_metadata(&self.result_path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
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
        || manifest.expires_at_ms > clock_ms() + OFFER_LIFETIME.as_millis() as u64
        || checked_url(&manifest.url).is_none()
    {
        return None;
    }
    let offer = Offer {
        id: manifest.id,
        url: manifest.url,
        file_name: manifest.file_name,
        total_bytes: manifest.total_bytes.filter(|size| *size > 0),
        expires_at_ms: manifest.expires_at_ms,
        result_path: directory.join(RESULT_NAME),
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
        }) => match checked_url(&url) {
            Some(url) => {
                launch_offer(url.as_str(), file_name, total_bytes, input).unwrap_or("unavailable")
            }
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
    input: &BrowserInput,
) -> io::Result<&'static str> {
    if matches!(input.try_recv(), Err(TryRecvError::Disconnected)) {
        return Ok("declined");
    }
    let root = offer_root()?;
    remove_expired(&root);
    let directory = create_offer_directory(&root)?;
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
        expires_at_ms: clock_ms() + OFFER_LIFETIME.as_millis() as u64,
    };
    serde_json::to_writer(File::create_new(&path)?, &manifest)?;
    if matches!(input.try_recv(), Err(TryRecvError::Disconnected)) {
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
    let start = Instant::now();
    while start.elapsed() < HOST_WAIT {
        match read_result(&result_path) {
            Ok(status) => return Ok(status),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // A warm launch exits after forwarding its arguments to the running instance.
        let _ = child.try_wait();
        if !matches!(
            input.recv_timeout(Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        ) {
            return Ok("declined");
        }
    }
    // Nobody answered: like IDM, the download is dropped, not handed back to Chrome.
    Ok("cancelled")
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
                .is_ok_and(|age| age > Duration::from_secs(5 * 60))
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
    fn a_disconnected_port_declines_before_launch() {
        let (sender, browser) = mpsc::channel();
        drop(sender);
        assert_eq!(
            launch_offer("https://example.com/archive.zip", None, None, &browser).unwrap(),
            "declined"
        );
    }

    #[test]
    fn offer_preserves_the_file_metadata_and_can_only_be_finished_once() {
        let root = tempfile::tempdir().unwrap();
        let directory = create_offer_directory(root.path()).unwrap();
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
            expires_at_ms: clock_ms() + 5_000,
        };
        let path = directory.path().join(MANIFEST_NAME);
        serde_json::to_writer(File::create_new(&path).unwrap(), &manifest).unwrap();

        let offer = read_offer(&path, root.path()).unwrap();
        assert_eq!(offer.id, manifest.id);
        assert_eq!(offer.url, manifest.url);
        assert_eq!(offer.file_name, manifest.file_name);
        assert_eq!(offer.total_bytes, Some(1234));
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
