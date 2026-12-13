"""Windows loopback benchmark. Run interactively in an isolated Windows VM.
Pass smoke, default (both 8) or max (IDM at 32, engine at 64). Set IDM manually.
Build the release transfer_probe for x86_64-pc-windows-msvc before starting.
"""

import hashlib, http.server, json, os, re, subprocess, sys, tempfile, threading, time
from pathlib import Path

idm = Path(os.environ["ProgramFiles(x86)"]) / "Internet Download Manager/IDMan.exe"
probe = Path(os.environ["BODO_PROBE"]).resolve()
M = 1024 * 1024
data = hashlib.shake_256(b"BodoDownload Windows range comparison").digest(M) * 2
now = time.perf_counter
lock = threading.Lock()
mode = sys.argv[1]
assert mode in ("smoke", "default", "max") and probe.exists() and idm.exists()
size = (32 if mode == "smoke" else 256) * M
digest = hashlib.sha256()
for _ in range(size // M):
    digest.update(data[:M])
expected = digest.hexdigest()


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 128


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        if self.path != path:
            return self.send_error(404)
        with lock:
            run.setdefault("start", now())
        a, b = 0, size - 1
        r = self.headers.get("Range")
        if r:
            m = re.fullmatch(r"bytes=(\d+)-(\d*)", r)
            if not m:
                return self.send_error(416)
            a = int(m[1])
            b = min(b, int(m[2] or b))
            if b < a:
                return self.send_error(416)
        self.send_response(206 if r else 200)
        if r:
            self.send_header("Content-Range", f"bytes {a}-{b}/{size}")
        self.send_header("Content-Length", str(b - a + 1))
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Last-Modified", "Fri, 11 Dec 2026 10:00:00 GMT")
        self.send_header("ETag", '"' + expected + '"')
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command == "HEAD":
            return
        state = run
        with lock:
            state["open"] += 1
            state["gets"] += 1
            state["peak"] = max(state["open"], state["peak"])
        began = now()
        pos = a
        try:
            while pos <= b:
                n = min(65536, b + 1 - pos)
                if rate:
                    time.sleep(max(0, began + (pos + n - a) / (rate * M) - now()))
                self.wfile.write(data[pos % M : pos % M + n])
                pos += n
                state["bytes"] += n
        except ConnectionError:
            pass
        finally:
            with lock:
                state["open"] -= 1


server = Server(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
print("SHA256", expected, mode, flush=True)
for rate in [4] if mode == "smoke" else [0, 2]:
    for i in range(1 if mode == "smoke" else 5):
        for app in ["IDM", "BodoDownload"] if i % 2 == 0 else ["BodoDownload", "IDM"]:
            streams = (32 if app == "IDM" else 64) if mode == "max" else 8
            run = dict(
                rate=rate,
                app=app,
                streams=streams,
                trial=i + 1,
                peak=0,
                gets=0,
                open=0,
                bytes=0,
            )
            with tempfile.TemporaryDirectory(dir=Path.home() / "Downloads") as folder:
                out = Path(folder) / "out"
                out.mkdir()
                dest = out / "payload.bin"
                path = f"/{out.parent.name}/payload.bin"
                url = f"http://127.0.0.1:{server.server_port}{path}"
                cmd = (
                    [idm, "/n", "/d", url, "/p", out, "/f", dest.name]
                    if app == "IDM"
                    else [probe, url, out.parent / "state", out, str(streams), "200"]
                )
                print("START", i + 1, rate, app, streams, flush=True)
                launched = now()
                p = subprocess.Popen(
                    cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT
                )
                report = launched + 4
                while True:
                    if dest.exists() and dest.stat().st_size == size:
                        finished = now()
                        break
                    if p.poll() not in [None, 0] and app != "IDM":
                        raise RuntimeError(p.stdout.read())
                    if now() > report:
                        print(
                            "MiB sent",
                            round(run["bytes"] / M, 2),
                            "open",
                            run["open"],
                            "requests",
                            run["gets"],
                            flush=True,
                        )
                        report += 4
                    if now() - launched > (200 if "start" in run else 20):
                        raise TimeoutError(run)
                    time.sleep(0.002)
                if app != "IDM":
                    if p.wait(10) != 0:
                        raise RuntimeError(p.stdout.read())
                with dest.open("rb") as f:
                    if hashlib.file_digest(f, "sha256").hexdigest() != expected:
                        raise ValueError("checksum mismatch")
                run["seconds"] = round(finished - run.pop("start"), 5)
                print("OK", json.dumps(run), flush=True)
                time.sleep(0.35)
print("DONE", mode, flush=True)
