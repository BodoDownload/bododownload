#!/usr/bin/env python3
"""Benchmark two or three download probes against the same local HTTP fixture.

Bodo probes take URL STATE_DIR OUTPUT_DIR STREAMS TIMEOUT_SECONDS. Pass the
official Mister Download Manager CLI for a direct same-machine comparison.
Both programs atomically publish OUTPUT_DIR/payload.bin.
Each trial records the last HTTP write and publication, verifies SHA-256,
and deletes the download. The large profile uses a shared sparse fixture.
The slow-range profile throttles the first data connection. The late-pair
profile starts two ranges at full speed before throttling them.
"""

import argparse
from dataclasses import asdict, dataclass, replace
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from urllib.error import URLError
from urllib.request import ProxyHandler, Request, build_opener

MIB = 1024 * 1024
GIB = 1024 * MIB
GO_SOURCE = Path(__file__).with_name("bench-server.go")
PROGRESS_INTERVAL = 10
OPENER = build_opener(ProxyHandler({}))


@dataclass(frozen=True)
class Profile:
    name: str
    size: int
    rate: float = 0
    slow_rate: float = 0
    late_ranges: int = 0
    late_after_ms: int = 0

    def registration(self):
        return {
            "size": self.size, "rate": self.rate, "slow_rate": self.slow_rate,
            "late_ranges": self.late_ranges, "late_after_ms": self.late_after_ms,
        }


@dataclass(frozen=True)
class Adapter:
    label: str
    path: Path
    mister_cli: bool = False


@dataclass
class Result:
    name: str
    profile: str
    repeat: int
    wall_seconds: float
    process_seconds: float
    adapter_seconds: float | None
    peak_rss_mib: float | None
    counts: dict
    position: int
    first_request_seconds: float
    last_network_write_seconds: float
    network_to_publish_seconds: float
    verification_seconds: float
    disk: dict | None


def endpoint(base, path, data=None):
    body = None if data is None else json.dumps(data).encode()
    req = Request(base + path, data=body, headers={"Content-Type": "application/json"})
    with OPENER.open(req, timeout=3) as response:
        if response.status == 204:
            return None
        return json.load(response)


def read_stats(base, identifier):
    data = endpoint(base, "/stats/" + identifier)
    if not isinstance(data, dict) or not all(
        isinstance(data.get(key), int)
        for key in (
            "active_data", "active_ranges", "peak_data", "peak_ranges", "data", "ranges",
            "full", "probes", "slowed", "bytes_sent", "first_data_unix_ns", "last_data_unix_ns",
        )
    ):
        raise RuntimeError("the fixture returned invalid live transfer counters")
    return data


def fixture(path, sizes):
    """Create dissimilar offsets and record the SHA-256 of each used prefix."""
    digest = hashlib.sha256()
    expected = {}
    position = 0
    with path.open("wb") as source:
        for target in sorted(set(sizes)):
            while position < target:
                length = min(4 * MIB, target - position)
                seed = b"ByBodo benchmark bytes v1" + position.to_bytes(8, "big")
                payload = hashlib.shake_256(seed).digest(length)
                source.write(payload)
                digest.update(payload)
                position += length
            expected[target] = digest.hexdigest()
    return expected


def hash_prefixes(path, sizes, label):
    """Read each prefix once and report progress during large hashes."""
    digest = hashlib.sha256()
    expected = {}
    position = 0
    interval = time.monotonic() + PROGRESS_INTERVAL
    with path.open("rb") as source:
        for target in sorted(set(sizes)):
            while position < target:
                data = source.read(min(4 * MIB, target - position))
                if not data:
                    raise RuntimeError(f"{label} ended before {target} bytes")
                digest.update(data)
                position += len(data)
                now = time.monotonic()
                if now >= interval:
                    print(f"    {label}: hashed {position / GIB:.2f} GiB", flush=True)
                    interval = now + PROGRESS_INTERVAL
            expected[target] = digest.hexdigest()
    return expected


def sparse_offsets(sizes):
    return sorted(set(range(0, max(sizes), 16 * MIB)) | {max(0, size - 4096) for size in sizes})


def sparse_fixture(path, sizes):
    """Use a few MiB of blocks to distinguish offsets across a large file."""
    size = max(sizes)
    with path.open("wb") as source:
        source.truncate(size)
        for offset in sparse_offsets(sizes):
            source.seek(offset)
            seed = b"ByBodo sparse benchmark marker v1" + offset.to_bytes(8, "big")
            source.write(hashlib.shake_256(seed).digest(min(4096, size - offset)))
    return hash_prefixes(path, sizes, "Sparse source SHA-256")


def disk_counters(disk):
    """Read macOS whole-device counters without disrupting other processes."""
    output = subprocess.check_output(
        ["ioreg", "-a", "-l", "-r", "-c", "IOBlockStorageDriver", "-d", "2"], timeout=3,
    )
    for driver in plistlib.loads(output):
        if any(media.get("BSD Name") == disk for media in driver.get("IORegistryEntryChildren", [])):
            stats = driver.get("Statistics", {})
            names = {
                "read_bytes": "Bytes (Read)", "write_bytes": "Bytes (Write)",
                "read_operations": "Operations (Read)", "write_operations": "Operations (Write)",
            }
            if all(isinstance(stats.get(counter), int) for counter in names.values()):
                return {name: stats[counter] for name, counter in names.items()}
    raise RuntimeError(f"IORegistry did not report read/write counters for {disk}")


def disk_delta(before, after):
    return {key: after[key] - count for key, count in before.items()}


def cooldown(seconds, disk):
    if not seconds:
        return None
    print(f"    Waiting {seconds:g}s before the next run", flush=True)
    start = time.monotonic()
    before = disk_counters(disk) if disk else None
    delta = disk_delta(before, before) if disk else None
    while True:
        elapsed = time.monotonic() - start
        if elapsed >= seconds:
            break
        time.sleep(min(PROGRESS_INTERVAL, seconds - elapsed))
        if disk:
            end = disk_counters(disk)
            delta = disk_delta(before, end)
            print(
                f"    Cooldown {time.monotonic() - start:.1f}s: "
                f"device read {delta['read_bytes'] / MIB:.1f} MiB, wrote {delta['write_bytes'] / MIB:.1f} MiB",
                flush=True,
            )
        else:
            print(f"    Cooldown {time.monotonic() - start:.1f}s of {seconds:g}s", flush=True)
    return delta if disk else None


def stop_group(process):
    if process.poll() is None:
        try:
            if os.name == "posix":
                os.killpg(process.pid, signal.SIGTERM)
            else:
                process.terminate()
            process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            if os.name == "posix":
                os.killpg(process.pid, signal.SIGKILL)
            else:
                process.kill()
            process.wait()
        except ProcessLookupError:
            process.wait()


def program(command, limit, on_progress=None, **kwargs):
    start = time.monotonic()
    child = subprocess.Popen(
        command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        text=True, start_new_session=os.name == "posix", **kwargs,
    )
    try:
        while True:
            remaining = limit - (time.monotonic() - start)
            if remaining <= 0:
                raise RuntimeError(f"{Path(command[0]).name} exceeded its {limit:g}s wall-time limit")
            try:
                stdout, stderr = child.communicate(timeout=min(remaining, PROGRESS_INTERVAL))
                return child.returncode, stdout, stderr, time.monotonic() - start
            except subprocess.TimeoutExpired:
                if on_progress:
                    on_progress(time.monotonic() - start)
    finally:
        stop_group(child)


def probe_program(command, root, expected_file, size, limit, on_progress, on_publish, environment):
    """Time publication independent of an adapter's exit or progress polling."""
    stdout_path, stderr_path = root / "stdout", root / "stderr"
    with stdout_path.open("wb") as stdout, stderr_path.open("wb") as stderr:
        start_ns = time.time_ns()
        start = time.monotonic()
        child = subprocess.Popen(
            command, stdout=stdout, stderr=stderr, start_new_session=os.name == "posix",
            cwd=root, env=environment,
        )
        observed = None
        published_ns = None
        check = start + PROGRESS_INTERVAL
        try:
            while True:
                stamp = time.monotonic()
                if observed is None:
                    try:
                        if expected_file.stat().st_size == size:
                            published_ns = time.time_ns()
                            observed = stamp - start
                            on_publish()
                    except FileNotFoundError:
                        pass
                status = child.poll()
                if status is not None:
                    process_time = stamp - start
                    break
                if stamp - start >= limit:
                    raise RuntimeError(f"the adapter exceeded its {limit:g}s wall-time limit")
                if stamp >= check:
                    on_progress(stamp - start)
                    check = stamp + PROGRESS_INTERVAL
                time.sleep(.002 if observed is None else .025)
        finally:
            stop_group(child)
    return status, stdout_path.read_text(), stderr_path.read_text(), observed, process_time, start_ns, published_ns


def server_start(root, path, marker_offsets=None):
    binary = root / "bench-server"
    cache = root / "go-cache"
    ready = root / "server-address"
    environment = {**os.environ, "GOCACHE": str(cache), "CGO_ENABLED": "0"}
    status, stdout, stderr, _ = program(
        ["go", "build", "-trimpath", "-o", str(binary), str(GO_SOURCE)], 180,
        lambda elapsed: print(f"  Compiling fixture for {elapsed:.0f}s", flush=True),
        env=environment,
    )
    if status:
        raise RuntimeError(stderr.strip() or stdout.strip() or "Go fixture compilation failed")
    shutil.rmtree(cache)
    log_path = root / "server.log"
    command = [str(binary), str(path), str(ready)]
    if marker_offsets is not None:
        manifest = root / "sparse-markers.json"
        manifest.write_text(json.dumps(marker_offsets), encoding="utf-8")
        command.append(str(manifest))
    with log_path.open("w") as log:
        server = subprocess.Popen(
            command, stdout=log, stderr=log,
            start_new_session=os.name == "posix",
        )
    try:
        deadline = time.monotonic() + 8
        while not ready.exists():
            if server.poll() is not None:
                raise RuntimeError("the fixture stopped: " + log_path.read_text().strip())
            if time.monotonic() >= deadline:
                raise RuntimeError("the fixture did not report a local address")
            time.sleep(.05)
        address = ready.read_text().strip()
        if not re.fullmatch(r"127\.0\.0\.1:[0-9]+", address):
            raise RuntimeError("the fixture reported an invalid listen address")
        return server, "http://" + address
    except BaseException:
        stop_group(server)
        raise


def timer_command():
    timer = Path("/usr/bin/time")
    if not timer.is_file():
        return [], None
    if sys.platform == "darwin":
        return [str(timer), "-l"], re.compile(r"^\s*(\d+)\s+maximum resident set size", re.MULTILINE)
    if sys.platform.startswith("linux"):
        return [str(timer), "-f", "BENCH_PEAK_KIB=%M"], re.compile(r"^BENCH_PEAK_KIB=(\d+)", re.MULTILINE)
    return [], None


def parse_completion(stdout, directory, size, mister_cli):
    for line in reversed(stdout.splitlines()):
        if not line.lstrip().startswith("{"):
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(record, dict):
            continue
        if mister_cli:
            if record.get("event") != "done":
                continue
            record = {
                "state": "completed", "file": record.get("path"),
                "bytes": record.get("size"), "elapsed_seconds": record.get("seconds"),
            }
        if record.get("state", "").lower() not in {"completed", "complete", "success", "succeeded"}:
            raise RuntimeError(f"the adapter did not complete the download: {record}")
        published = record.get("file")
        if not isinstance(published, str):
            raise RuntimeError("the adapter did not return a file path")
        path = Path(published).resolve()
        if not path.is_relative_to(directory.resolve()) or not path.is_file():
            raise RuntimeError("the completed file was not published in the trial output directory")
        if path.stat().st_size != size or record.get("bytes", size) != size:
            raise RuntimeError(f"published size disagrees with the expected {size} bytes")
        elapsed = record.get("elapsed_seconds")
        if not isinstance(elapsed, (int, float)) or not math.isfinite(elapsed) or elapsed <= 0:
            elapsed = None
        if path != (directory / "payload.bin").resolve():
            raise RuntimeError("the published file path differs from the timed path")
        return path, elapsed, record
    raise RuntimeError("the adapter did not emit a final JSON completion record")


def wait_for_handlers(base, identifier):
    deadline = time.monotonic() + 3
    while True:
        stats = read_stats(base, identifier)
        if stats["active_data"] == 0:
            return stats
        if time.monotonic() >= deadline:
            raise RuntimeError(f"the fixture still has {stats['active_data']} data handlers after completion")
        time.sleep(.05)


def run_trial(base, plan, adapter, root, repeat, identifier, digest, args, position=0):
    endpoint(base, "/register/" + identifier, plan.registration())
    size = plan.size
    directory = root / "output"
    directory.mkdir()
    command_prefix, rss_pattern = timer_command()
    url = f"{base}/run/{identifier}/payload.bin"
    state = root / "state"
    output = directory / "payload.bin"
    environment = {**os.environ, "NO_PROXY": "127.0.0.1,localhost,::1", "no_proxy": "127.0.0.1,localhost,::1"}
    if adapter.mister_cli:
        state.mkdir()
        environment["MDM_DATA_DIR"] = str(state)
        command = command_prefix + [
            str(adapter.path), "get", "--json", "--direct", "--connections", str(args.streams),
            "--output", str(output), url,
        ]
    else:
        command = command_prefix + [
            str(adapter.path), url, str(state), str(directory), str(args.streams), str(args.timeout),
        ]

    print(f"  {plan.name} run {repeat}/{args.runs} {adapter.label} started", flush=True)
    disk = args.disk_device
    disk_phases = {} if disk else None
    disk_start = disk_counters(disk) if disk else None

    def published():
        if disk:
            disk_phases["spawn_to_publish"] = disk_delta(disk_start, disk_counters(disk))

    def live(elapsed):
        counts = read_stats(base, identifier)
        writes = ""
        if disk:
            written = (disk_counters(disk)["write_bytes"] - disk_start["write_bytes"]) / MIB
            writes = f", device wrote {written:.0f} MiB since spawn"
        print(
            f"    {adapter.label} at {elapsed:.0f}s, {counts['active_data']} active data requests, "
            f"{counts['active_ranges']} active ranges, {counts['data']} data requests started, "
            f"{counts['bytes_sent'] / MIB:.1f} MiB from finished responses{writes}",
            flush=True,
        )

    status, stdout, stderr, wall, process_time, start_ns, published_ns = probe_program(
        command, root, output, size, args.timeout + 10, live, published, environment,
    )
    if status:
        detail = stderr.strip() or stdout.strip()
        raise RuntimeError(f"{adapter.label} exited with {status}\n{detail[-3000:]}")

    if wall is None:
        raise RuntimeError(f"{adapter.label} exited before the timed output file appeared")
    completed, elapsed, _ = parse_completion(stdout, directory, size, adapter.mister_cli)
    before_verify = disk_counters(disk) if disk else None
    verify_start = time.monotonic()
    try:
        actual = hash_prefixes(completed, (size,), f"{adapter.label} SHA-256")[size]
    finally:
        completed.unlink()
    verification = time.monotonic() - verify_start
    if actual != digest:
        raise RuntimeError(f"{adapter.label} failed SHA-256 verification ({actual} != {digest})")
    if disk:
        disk_phases["verification_and_unlink"] = disk_delta(before_verify, disk_counters(disk))

    counts = wait_for_handlers(base, identifier)
    if counts["data"] == 0 or counts["bytes_sent"] < size:
        raise RuntimeError(f"{adapter.label} reported success without transferring all data from the fixture")
    first_ns, last_ns = counts["first_data_unix_ns"], counts["last_data_unix_ns"]
    if not start_ns <= first_ns <= last_ns <= published_ns + 50_000_000:
        raise RuntimeError(f"{adapter.label} reported invalid network or publication timing")
    first_request = (first_ns - start_ns) / 1e9
    last_write = (last_ns - start_ns) / 1e9
    after_write = (published_ns - last_ns) / 1e9

    peak = None
    if rss_pattern:
        match = rss_pattern.search(stderr)
        if match:
            peak = int(match[1]) / (MIB if sys.platform == "darwin" else 1024)

    details = [
        f"{wall:.3f}s to publish", f"{size / MIB / wall:.1f} MiB/s",
        f"last server write at {last_write:.3f}s, then {after_write:.3f}s to publish",
        f"peak {counts['peak_ranges']} ranges / {counts['peak_data']} data",
    ]
    if elapsed is not None:
        details.append(f"{elapsed:.3f}s adapter")
    if peak is not None:
        details.append(f"{peak:.1f} MiB peak RSS")
    if plan.slow_rate:
        details.append(f"{counts['slowed']} requests on slowed connection")
    if disk:
        phase = disk_phases["spawn_to_publish"]
        details.append(f"device read {phase['read_bytes'] / MIB:.0f} MiB, wrote {phase['write_bytes'] / MIB:.0f} MiB")
    details.append(f"SHA-256 matched in {verification:.3f}s and output deleted")
    print(f"  {plan.name} run {repeat}/{args.runs} {adapter.label}  " + " · ".join(details), flush=True)
    return Result(
        adapter.label, plan.name, repeat, wall, process_time, elapsed, peak, counts, position,
        first_request, last_write, after_write, verification, disk_phases,
    )


def describe(results, profiles, adapters):
    print("\nWall-clock results (spawn to publish, sampled every 2 ms)")
    for plan in profiles:
        baseline = [row.wall_seconds for row in results if row.name == adapters[0].label and row.profile == plan.name]
        first = statistics.median(baseline)
        for adapter in adapters:
            rows = [row for row in results if row.name == adapter.label and row.profile == plan.name]
            wall = [row.wall_seconds for row in rows]
            middle = statistics.median(wall)
            rss = [row.peak_rss_mib for row in rows if row.peak_rss_mib is not None]
            peaks = ", ".join(str(row.counts["peak_ranges"]) for row in rows)
            memory = f" · RSS median {statistics.median(rss):.1f} MiB" if rss else ""
            last_write = statistics.median(row.last_network_write_seconds for row in rows)
            after_write = statistics.median(row.network_to_publish_seconds for row in rows)
            print(
                f"  {plan.name:<12} {adapter.label:<13} median {middle:.3f}s "
                f"[{min(wall):.3f}–{max(wall):.3f}s] · {plan.size / MIB / middle:.1f} MiB/s "
                f"· {middle / first:.2f}× Bodo elapsed · peaks {peaks}{memory} "
                f"· last server write median {last_write:.3f}s · then {after_write:.3f}s to publish"
            )


def executable(parser, value):
    path = Path(value).expanduser().resolve()
    if not path.is_file() or not os.access(path, os.X_OK):
        parser.error(f"adapter is not an executable: {value}")
    return path


def parse_args():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bodo", required=True, help="compiled BodoDownload transfer probe")
    parser.add_argument("--mdm-cli", help="official Mister Download Manager CLI executable")
    parser.add_argument("--baseline", help="optional prior BodoDownload transfer probe")
    parser.add_argument("--profile", action="append", choices=[
        "uncapped512", "uncapped1024", "capped", "slow-range", "late-pair", "broadband", "large",
    ])
    parser.add_argument("--runs", type=int, default=3, help="repetitions of each adapter per profile")
    parser.add_argument("--streams", type=int, default=4, help="requested transfer streams per adapter")
    parser.add_argument("--timeout", type=int, default=120, help="seconds given to each adapter for completion")
    parser.add_argument("--size-mib", type=int, help="override profile size for a short local smoke test")
    parser.add_argument("--rate-mib", type=float, default=24, help="per-connection MiB/s in the paced profiles")
    parser.add_argument("--slow-rate-mib", type=float, default=3, help="throttled range MiB/s in slow-range and late-pair")
    parser.add_argument("--broadband-rate-mib", type=float, default=96, help="per-connection MiB/s in broadband")
    parser.add_argument("--temp-parent", type=Path, help="place temporary fixture and outputs on this filesystem")
    parser.add_argument("--cooldown", type=float, default=0, help="seconds to wait before each trial")
    parser.add_argument("--min-free-gib", type=float, help="free-space floor after allocating an output (large requires at least 32 GiB)")
    parser.add_argument("--disk-device", help="record shared macOS whole-device I/O counters, e.g. disk0")
    parser.add_argument("--memory-source", action="store_true", help="serve the sparse large fixture without origin disk reads")
    parser.add_argument("--json", type=Path, help="optional path for per-trial metrics, excluding output files")
    args = parser.parse_args()
    if not args.mdm_cli and not args.baseline:
        parser.error("supply --mdm-cli or --baseline")
    if not shutil.which("go"):
        parser.error("Go 1.22+ is required for the local fixture")
    if args.runs < 1 or args.streams < 1 or args.timeout < 1 or (args.size_mib is not None and args.size_mib < 1):
        parser.error("runs, streams, timeout and size must be positive")
    if not math.isfinite(args.rate_mib) or not math.isfinite(args.slow_rate_mib) or not 0 < args.slow_rate_mib < args.rate_mib:
        parser.error("the slow connection rate must be positive and below the regular connection rate")
    if not math.isfinite(args.broadband_rate_mib) or args.broadband_rate_mib <= 0:
        parser.error("the broadband connection rate must be positive")
    if not math.isfinite(args.cooldown) or args.cooldown < 0:
        parser.error("cooldown must be a finite nonnegative duration")
    if args.min_free_gib is not None and (not math.isfinite(args.min_free_gib) or args.min_free_gib < 0):
        parser.error("the free-space floor must be finite and nonnegative")
    if args.disk_device and (sys.platform != "darwin" or not re.fullmatch(r"disk\d+", args.disk_device)):
        parser.error("--disk-device needs a macOS whole-device name such as disk0")
    args.adapters = [Adapter("Bodo", executable(parser, args.bodo))]
    if args.mdm_cli:
        args.adapters.append(Adapter("MDM", executable(parser, args.mdm_cli), mister_cli=True))
    if args.baseline:
        args.adapters.append(Adapter("Bodo baseline", executable(parser, args.baseline)))
    pacing = args.rate_mib * MIB
    modes = {
        "uncapped512": Profile("uncapped512", 512 * MIB),
        "uncapped1024": Profile("uncapped1024", 1024 * MIB),
        "capped": Profile("capped", 256 * MIB, pacing),
        "slow-range": Profile("slow-range", 256 * MIB, pacing, args.slow_rate_mib * MIB),
        "late-pair": Profile("late-pair", 256 * MIB, pacing, args.slow_rate_mib * MIB, late_ranges=2, late_after_ms=500),
        "broadband": Profile("broadband", GIB, args.broadband_rate_mib * MIB),
        "large": Profile("large", 20 * GIB + 128 * MIB),
    }
    picks = args.profile if args.profile else ["uncapped512", "capped", "slow-range"]
    if len(set(picks)) != len(picks):
        parser.error("choose each profile at most once")
    args.sparse = "large" in picks
    if args.memory_source and not args.sparse:
        parser.error("--memory-source needs the sparse large profile")
    if "late-pair" in picks and args.streams < 4:
        parser.error("the late-pair profile needs at least four streams")
    args.profiles = [modes[pick] for pick in picks]
    if args.size_mib is not None:
        args.profiles = [replace(p, size=args.size_mib * MIB) for p in args.profiles]
    large_output = any(plan.size >= 20 * GIB for plan in args.profiles)
    args.min_free = max(32 * GIB if large_output else 0, int((args.min_free_gib or 0) * GIB))
    return args


def main():
    args = parse_args()
    host = platform.platform()
    print(
        f"{host} · local HTTP/1.1 IPv4 · {args.streams} requested streams · {args.runs} trials per adapter",
        flush=True,
    )
    for plan in args.profiles:
        pace = f"{plan.rate / MIB:g} MiB/s per connection" if plan.rate else "uncapped"
        slow = ""
        if plan.late_ranges:
            slow = f", first {plan.late_ranges} ranges at {plan.slow_rate / MIB:g} MiB/s after {plan.late_after_ms} ms"
        elif plan.slow_rate:
            slow = f", first data range connection at {plan.slow_rate / MIB:g} MiB/s"
        print(f"  {plan.name}: {plan.size / MIB:g} MiB, {pace}{slow}", flush=True)
    if args.disk_device:
        disk_counters(args.disk_device)
        print(f"  Shared physical I/O counters for {args.disk_device}; includes other processes.", flush=True)
    results = []
    with tempfile.TemporaryDirectory(prefix="bododownload-compare-", dir=args.temp_parent) as temp:
        root = Path(temp)
        size = max(plan.size for plan in args.profiles)
        fixture_backing = min(size, 16 * MIB) if args.sparse else size
        if shutil.disk_usage(root).free < fixture_backing + size + max(args.min_free, 64 * MIB):
            raise RuntimeError("the temporary filesystem needs space for the fixture, one output and the free-space floor")
        payload = root / "fixture.bin"
        print(f"Preparing the shared {'sparse' if args.sparse else 'dense'} fixture and its SHA-256 values.", flush=True)
        create_fixture = sparse_fixture if args.sparse else fixture
        sizes = [plan.size for plan in args.profiles]
        hashes = create_fixture(payload, sizes)
        marker_offsets = sparse_offsets(sizes) if args.memory_source else None
        server, base = server_start(root, payload, marker_offsets)
        backing = "memory" if args.memory_source else "disk"
        print(f"Fixture ready at {base} with {backing} backing.", flush=True)
        try:
            counter = 0
            for profile_index, plan in enumerate(args.profiles):
                for repeat in range(1, args.runs + 1):
                    offset = (profile_index + repeat - 1) % len(args.adapters)
                    order = args.adapters[offset:] + args.adapters[:offset]
                    for position, adapter in enumerate(order, start=1):
                        quiescence = cooldown(args.cooldown, args.disk_device)
                        if shutil.disk_usage(root).free < plan.size + args.min_free:
                            raise RuntimeError("the next output would cross the filesystem's free-space floor")
                        counter += 1
                        with tempfile.TemporaryDirectory(prefix="trial-", dir=root) as location:
                            record = run_trial(
                                base, plan, adapter, Path(location), repeat, f"trial{counter}",
                                hashes[plan.size], args, position,
                            )
                        if quiescence is not None:
                            record.disk["pretrial_cooldown"] = quiescence
                        results.append(record)
        finally:
            stop_group(server)
    describe(results, args.profiles, args.adapters)
    if args.json:
        record = {
            "platform": host,
            "requested_streams": args.streams,
            "repeats": args.runs,
            "source": "sparse" if args.sparse else "dense",
            "source_backing": backing,
            "cooldown_seconds": args.cooldown,
            "disk_device": args.disk_device,
            "profiles": [asdict(profile) for profile in args.profiles],
            "fixture_sha256": {str(size): value for size, value in hashes.items()},
            "results": [asdict(result) for result in results],
        }
        args.json.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")


def on_terminate(signum, _):
    raise RuntimeError(f"received {signal.Signals(signum).name}")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, on_terminate)
    try:
        main()
    except (RuntimeError, OSError, URLError, ValueError) as error:
        raise SystemExit(f"Benchmark failed: {error}") from error
