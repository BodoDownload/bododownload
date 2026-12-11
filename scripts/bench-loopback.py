#!/usr/bin/env python3
"""Compare one versus four ranges from the real Rust engine on a local capped origin."""

import argparse
import hashlib
import json
import math
import re
import subprocess
import sys
import tempfile
import threading
import time
from collections import defaultdict
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

MIB = 1024 * 1024
BLOCK_SIZE = 64 * 1024
ETAG = '"bododownload-bench-v1"'
BYTE_RANGE = re.compile(r"bytes=(\d+)-(\d*)")


def payload(start, end):
    while start < end:
        block, offset = divmod(start, BLOCK_SIZE)
        data = hashlib.shake_256(block.to_bytes(8, "big")).digest(BLOCK_SIZE)
        length = min(BLOCK_SIZE - offset, end - start)
        yield data[offset : offset + length]
        start += length


class FixtureServer(ThreadingHTTPServer):
    def __init__(self, size, rate):
        super().__init__(("127.0.0.1", 0), DownloadHandler)
        self.size = size
        self.rate = rate
        self.lock = threading.Lock()
        self.active = defaultdict(int)
        self.peak = defaultdict(int)

    def begin_range(self, route):
        with self.lock:
            self.active[route] += 1
            self.peak[route] = max(self.peak[route], self.active[route])

    def finish_range(self, route):
        with self.lock:
            self.active[route] -= 1

    def peak_ranges(self, route):
        with self.lock:
            return self.peak[route]


class DownloadHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass

    def do_GET(self):
        size = self.server.size
        start, end = 0, size - 1
        requested = self.headers.get("Range")
        ranged = requested is not None and self.headers.get("If-Range", ETAG) == ETAG
        if ranged:
            match = BYTE_RANGE.fullmatch(requested)
            if match:
                start = int(match[1])
                end = min(int(match[2]), end) if match[2] else end
            if not match or start > end:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.send_header("Content-Length", "0")
                self.send_header("Connection", "close")
                self.end_headers()
                return

        length = end + 1 - start
        counted = ranged and length > 1
        if counted:
            self.server.begin_range(self.path)
        try:
            self.send_response(206 if ranged else 200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("ETag", ETAG)
            self.send_header("Content-Length", str(length))
            self.send_header("Connection", "close")
            if ranged:
                self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            self.end_headers()
            started = time.monotonic()
            sent = 0
            for chunk in payload(start, end + 1):
                sent += len(chunk)
                if self.server.rate:
                    deadline = started + sent / self.server.rate
                    time.sleep(max(0.0, deadline - time.monotonic()))
                self.wfile.write(chunk)
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            if counted:
                self.server.finish_range(self.path)


def content_hash(path):
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(BLOCK_SIZE), b""):
            digest.update(chunk)
    return digest.hexdigest()


def run_probe(server, probe, directory, streams, timeout, expected):
    route = f"/{streams}/payload.bin"
    command = [str(probe), f"http://127.0.0.1:{server.server_port}{route}",
               str(directory / "state"), str(directory / "output"), str(streams), str(timeout)]
    if sys.platform == "darwin":
        command[:0] = ["/usr/bin/time", "-l"]
    result = subprocess.run(
        command,
        capture_output=True,
        text=True,
        timeout=timeout + 5,
        check=False,
    )
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or f"probe exited with {result.returncode}")
    record = json.loads(result.stdout)
    if record["state"] != "completed" or record["bytes"] != server.size:
        raise RuntimeError(f"unexpected completion record: {record}")
    if content_hash(Path(record["file"])) != expected:
        raise RuntimeError(f"download with {streams} requested stream(s) failed SHA-256 verification")
    elapsed = record["elapsed_seconds"]
    peak = server.peak_ranges(route)
    rss = re.search(r"(\d+)\s+maximum resident set size", result.stderr) if sys.platform == "darwin" else None
    memory = f", Rust process RSS peak {int(rss[1]) / MIB:.1f} MiB" if rss else ""
    print(f"{streams} stream(s): {elapsed:.2f} s, {server.size / MIB / elapsed:.2f} MiB/s, "
          f"peak {peak} overlapping data ranges, SHA-256 matched{memory}", flush=True)
    return elapsed, peak


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("probe", type=Path, help="path to the compiled transfer_probe executable")
    parser.add_argument("--size-mib", type=int, default=32)
    parser.add_argument("--rate-mib", type=float, default=8, help="per-request MiB/s, 0 for uncapped")
    parser.add_argument("--timeout", type=int, default=60, help="seconds per transfer")
    args = parser.parse_args()
    probe = args.probe.resolve()
    if not probe.is_file():
        parser.error("the probe executable does not exist")
    if args.size_mib < 16 or not math.isfinite(args.rate_mib) or args.rate_mib < 0 or args.timeout < 1:
        parser.error("provide at least 16 MiB, a nonnegative finite rate and a positive timeout")
    size = args.size_mib * MIB
    digest = hashlib.sha256()
    for chunk in payload(0, size):
        digest.update(chunk)
    expected = digest.hexdigest()
    with tempfile.TemporaryDirectory(prefix="bododownload-bench-") as directory:
        with FixtureServer(size, args.rate_mib * MIB) as server:
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                root = Path(directory)
                single_time, single_peak = run_probe(server, probe, root / "single", 1, args.timeout, expected)
                parallel_time, parallel_peak = run_probe(server, probe, root / "parallel", 4, args.timeout, expected)
            finally:
                server.shutdown()
                worker.join()
    if single_peak != 1 or parallel_peak > 4 or (args.rate_mib and parallel_peak != 4):
        raise RuntimeError(f"unexpected range overlap: single={single_peak}, parallel={parallel_peak}")
    print(f"Loopback speedup: {single_time / parallel_time:.2f}× under this fixture only.")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, subprocess.TimeoutExpired, ValueError) as error:
        raise SystemExit(f"Benchmark failed: {error}") from error
