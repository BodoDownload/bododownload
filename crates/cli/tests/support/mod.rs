//! Run the shipped executable with a fresh working directory, queue and loopback origin.
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub struct Fixture {
    pub root: tempfile::TempDir,
    address: SocketAddr,
    requests: Arc<AtomicUsize>,
    held: mpsc::Receiver<TcpStream>,
    server: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, held) = mpsc::channel();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let server = thread::spawn(move || {
            let mut hold_first = Some(sender);
            for incoming in listener.incoming() {
                let mut socket = incoming.unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&socket).lines();
                // Dropping the fixture connects once without sending a request.
                let Some(Ok(request)) = lines.next() else {
                    break;
                };
                for line in lines {
                    if line.unwrap_or_default().is_empty() {
                        break;
                    }
                }
                count.fetch_add(1, Ordering::Relaxed);
                let path = request.split_whitespace().nth(1).unwrap();
                let response = match path.split('?').next().unwrap() {
                    "/redirect.pdf" => {
                        "302 Found\r\nLocation: /report.pdf\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                    }
                    "/missing" | "/missing.pdf" => "404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                    "/held.txt" if hold_first.is_some() => {
                        // The test owns the socket until it pauses or terminates the CLI.
                        let _ = hold_first.take().unwrap().send(socket);
                        continue;
                    }
                    "/partial.bin" if hold_first.is_some() => {
                        // A body without a validator, cut off where it cannot be resumed.
                        let head = "HTTP/1.1 200 OK\r\nContent-Length: 4000000\r\n\r\n";
                        let _ = socket.write_all(head.as_bytes());
                        let _ = socket.write_all(&vec![7; 2_000_000]);
                        let _ = hold_first.take().unwrap().send(socket);
                        continue;
                    }
                    _ => "200 OK\r\nConnection: close\r\nContent-Length: 3\r\n\r\nabc",
                };
                let _ = write!(socket, "HTTP/1.1 {response}");
            }
        });
        Self {
            root: tempfile::tempdir().unwrap(),
            address,
            requests,
            held,
            server: Some(server),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}/{path}", self.address)
    }

    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::Relaxed)
    }

    pub fn wait_for_request(&self) -> TcpStream {
        self.held
            .recv_timeout(Duration::from_secs(15))
            .expect("CLI never requested held.txt")
    }

    pub fn start(&self, args: &[&str]) -> Process {
        self.spawn(args, true)
    }

    pub fn start_plain(&self, args: &[&str]) -> Process {
        self.spawn(args, false)
    }

    fn spawn(&self, args: &[&str], json: bool) -> Process {
        let child = Command::new(env!("CARGO_BIN_EXE_bododownload-cli"))
            .current_dir(self.root.path())
            .env(
                "BODODOWNLOAD_CLI_STATE_DIR",
                self.root.path().join("unused state"),
            )
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1")
            .args(["--state-dir", "queue state"])
            .args(json.then_some("--json"))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Process(Some(child))
    }

    pub fn run(&self, args: &[&str]) -> Vec<Value> {
        self.start(args).rows(0)
    }

    pub fn reject(&self, args: &[&str]) -> String {
        let out = self.start(args).finish();
        assert!(
            out.status.code().is_some_and(|code| code != 0) && !out.stderr.is_empty(),
            "{out:?}"
        );
        String::from_utf8(out.stderr).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.address);
        let _ = self.server.take().unwrap().join();
    }
}

pub struct Process(Option<Child>);

impl Process {
    #[cfg(unix)]
    pub fn interrupt(&self) {
        // Send the same signal as Ctrl+C to this test's child alone.
        let child_pid = self.0.as_ref().unwrap().id();
        assert!(Command::new("kill")
            .arg("-INT")
            .arg(child_pid.to_string())
            .status()
            .unwrap()
            .success());
    }

    pub fn finish(mut self) -> Output {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.0.as_mut().unwrap().try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "CLI did not exit");
            thread::sleep(Duration::from_millis(10));
        }
        let out = self.0.take().unwrap().wait_with_output().unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("private-query"));
        }
        out
    }

    pub fn rows(self, exit_code: i32) -> Vec<Value> {
        let out = self.finish();
        assert_eq!(out.status.code(), Some(exit_code), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{err} in {out:?}"))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
