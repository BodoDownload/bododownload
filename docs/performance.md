# BodoDownload performance comparison

**BodoDownload beat Mister Download Manager v0.5.2 in all four local profiles at eight requests.** The median for the 1 GiB file was 0.474 s for BodoDownload and 1.386 s for Mister Download Manager. [Mister Download Manager v0.5.2 release](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.5.2)

## Eight requested connections

These are the medians and full ranges from five runs per engine on the same Apple M5 Pro Mac running macOS 27.2 and APFS. Lower times are better.

| HTTP/1.1 profile | BodoDownload | Mister Download Manager |
| --- | ---: | ---: |
| 512 MiB, uncapped | **0.343 s** (0.292–0.537 s) | 0.405 s (0.285–1.162 s) |
| 1 GiB, uncapped | **0.474 s** (0.460–1.402 s) | 1.386 s (0.756–1.851 s) |
| 256 MiB, capped at 24 MiB/s per connection | **1.705 s** (1.639–1.719 s) | 1.731 s (1.663–1.907 s) |
| 256 MiB, first data connection slowed to 3 MiB/s | **1.833 s** (1.701–1.874 s) | 1.873 s (1.870–1.968 s) |

At eight requests, BodoDownload’s median peak RSS across the four profiles ranged from 40.9 to 43.5 MiB. Mister Download Manager ranged from 31.5 to 41.3 MiB. These figures cover the headless programs. They exclude both graphical interfaces.

Before tuning the slow-request retry threshold, the first eight-request comparison measured 0.654 s versus 0.941 s for 1 GiB, and 1.931 s versus 1.857 s on the slowed-connection profile. A separate check after tuning gave 1.859 s versus 1.907 s on the slowed-connection profile. Both series use the same fixture and retain all trials.

## Four requested connections

Before the final slow-request timing adjustment, each profile also ran five times per engine at four requests. BodoDownload beat the median in three profiles. Its median peak RSS ranged from 23.9 to 31.8 MiB. Mister Download Manager ranged from 28.3 to 56.2 MiB.

| HTTP/1.1 profile | BodoDownload | Mister Download Manager |
| --- | ---: | ---: |
| 512 MiB, uncapped | **0.209 s** (0.204–0.292 s) | 0.217 s (0.201–1.216 s) |
| 1 GiB, uncapped | **0.339 s** (0.337–0.628 s) | 0.362 s (0.356–0.418 s) |
| 256 MiB, capped at 24 MiB/s per connection | 2.974 s (2.777–3.211 s) | **2.803 s** (2.781–4.847 s) |
| 256 MiB, first data connection slowed to 3 MiB/s | **3.474 s** (3.240–3.882 s) | 4.612 s (3.275–7.457 s) |

The original BodoDownload engine took a 21.393 s median on the four-request slow-connection fixture in a separate three-trial run. The current 3.474 s median is roughly six times faster on that fixture.

## Engine changes for the Mister Download Manager comparison

- BodoDownload batches up to 1 MiB per active HTTP request. On Unix the file writer uses vectored I/O, so each request can write multiple received chunks together.
- The engine sets the staging file’s logical length for a known-size range transfer, then records which byte ranges have been written. It flushes the staging file and persists offsets together every four seconds, at pause, and before publication. The final filename appears after all ranges complete. The initial implementation flushed on each range’s own schedule.
- When at least three comparable requests are running and one is far behind, the engine can reopen that request from its last acknowledged write. A connection that finishes its range takes over part of the range that would finish last. Both paths preserve the validator checks. See [Full speed until the end](#full-speed-until-the-end).
- The default cap is eight requests for eligible files. Smaller files and servers without safe byte ranges use fewer. The Add URL dialog and Settings accept 1 to 64.
- A server that caps connections per client and answers extra ranges with 429 or 503 does not fail the download. A refused range waits for one of its siblings to finish instead of spending a retry, so the download settles at whatever the server allows.

## Large files on a fast connection

Three runs per setting on an 8 Gbps line, over HTTPS and HTTP/2 from Google's servers, on the Mac mini that also runs CI. Times include connecting, the final flush to disk and publishing.

| File | v0.1.20, 32 connections | 32 connections | 64 connections |
| --- | ---: | ---: | ---: |
| 2.26 GB | 4.0–5.1 s | 3.6–4.3 s | 3.3–3.7 s |
| 1.78 GB | 2.6–2.7 s | 2.4–2.7 s | 2.6–2.9 s |
| 0.97 GB | 1.6–2.2 s | 1.6–1.9 s | 1.7 s |

In an earlier series, 5 of 18 downloads with v0.1.20 took 17 to 38 s, because the last few megabytes sat on a connection that had slowed down.

- Up to 16 HTTP/2 sessions share the requested connections, instead of 4. Eight connections still use four.
- A large file starts with half of the requested connections, instead of at most eight.
- Once connections are spare, a range that crawls at under a quarter of the usual speed asks for its remaining bytes on another connection, up to four times.

## Full speed until the end

Servers rarely give every connection the same speed. With fixed ranges, the fast connections finish first and the last few megabytes arrive over one or two slow ones. Now a connection that finishes takes over the far end of the range that would finish last, and no other request stops for it.

A local server gave each of the eight connections its own steady speed. The ideal time is the file size divided by all speeds together, plus the slower start that files of 256 MB and more get.

| File and speed per connection | v0.1.21 | Now |
| --- | ---: | ---: |
| 100 MB, 0.8–2 MB/s | 16.0 s | 9.3 s |
| 400 MB, 4.6–6 MB/s | 14.4 s | 11.9 s |
| 400 MB, 3–8 MB/s | 11.9 s | 11.1 s |

Three rounds each on public mirrors from the Mac mini, eight connections, for a 128 MB file. The table shows the time for the last fifth of the file.

| Mirror | v0.1.21 | Now |
| --- | ---: | ---: |
| Germany | 2.0–3.6 s | 0.8–1.0 s |
| Japan | 3.3–7.1 s | 3.0 s |
| Australia | 1.5–2.0 s | 1.5–1.8 s |

Ten rounds of an 836 MB file from Google took 2.2 s with both. Every file matched its checksum.

- The engine compares how long each range still needs, not how many bytes it has left. Both parts of a split should end together.
- A new request has to wait for the server's answer. The engine measures that delay and leaves a range alone when help would come too late.
- A split only moves the end of a range. Saved offsets stay valid, so nothing is flushed for it. Downloads that were killed and paused at random moments all matched their source byte for byte.

## Method and limits

The runner launched release-mode BodoDownload and the official Apple Silicon Mister Download Manager v0.5.2 CLI on the same machine and filesystem. It rotated the order of trials and served deterministic dense files from one HTTP/1.1 loopback fixture. Both apps received the same request limit. The capped profile allowed 24 MiB/s per connection. The slow profile limited the first data connection to 3 MiB/s and left other peers at 24 MiB/s.

The timer started at process launch and stopped when the final file first appeared at its expected size. It sampled the path every 2 ms. After timing, the runner checked the exit status and verified SHA-256. Every measured download matched the fixture. This avoids charging either engine for CLI progress polling. MDM’s CLI checks completion on a 500 ms interval. [MDM release source](https://github.com/anefzaoui/misterdownloadmanager/blob/605a0c74e50361afe77bf1721d7172636bd5c57e/crates/cli/src/lib.rs#L1135)

Loopback isolates local engine, OS and disk behavior. The overlap in uncapped trial ranges matters. WAN performance, HTTPS and HTTP/2 behavior, and Windows and Linux packaging have separate release checks.

## Large-file check

One end-to-end Rust engine transfer on montana wrote 20.125 GiB (21,609,054,208 bytes) to APFS in 48.41 s over HTTP/1.1 loopback, using eight concurrent ranges. That averaged 446 MB/s at 54.8 MiB peak RSS. The sparse test source included data at gigabyte boundaries and at the end of the file. The output matched SHA-256 `32a27d9a377b4bd3bbc4a03602205500838dea5c1f58ac88d4fb1d55674c2f8d`. The source and output were deleted after verification.

## Reproduce

Use Python 3.11 or newer, Go 1.22 or newer for the local fixture, Rust, and the official MDM CLI for your operating system. From the BodoDownload checkout:

```sh
cargo build --locked --release -p bododownload-engine --example transfer_probe
python3 scripts/bench-compare.py \
  --bodo target/release/examples/transfer_probe \
  --mdm-cli "/path/to/misterdownloadmanager-cli" \
  --streams 8 --runs 5 \
  --profile uncapped512 --profile uncapped1024 \
  --profile capped --profile slow-range
```

The runner uses a private temporary directory for fixtures and downloads. Add `--json /path/to/results.json` to keep run-level timings and request counts.

## Backend optimization pass

Measured on Apple Silicon macOS 27.2 and APFS with separate Rust 1.100.1 release builds. Each figure is the median of six alternating trials against the previous BodoDownload implementation.

| Operation | Before | After |
| --- | ---: | ---: |
| 30,000 download ID lookups in a 30,000-entry queue | 584.6 ms | 8.3 ms |
| Find a known 256 MiB file in completed downloads and verify its SHA-256 | 480.2 ms | 92.8 ms |
| Copy and verify 256 MiB over local TLS after lookup | 651.8 ms | 251.1 ms |

The lookup fixture timed successful reads after opening the queue. The copy fixture used dense deterministic data, a paired loopback receiver, and a local destination. Copy timing included final verification and file sync. Every published copy matched SHA-256. Median peak RSS for the combined receiver and sender probe rose from 9.1 to 9.5 MiB.

The improvements use an in-memory queue index, bounded candidate metadata, one read-and-hash worker per lookup, the existing ring crypto library for SHA-256, and 256 KiB batches for verified copies. Native commands reuse their paired-device HTTPS client between calls. The HTTP cancellation experiment produced similar uncapped and capped results and a slower median under the slow-range fixture, so the existing HTTP transfer path was retained.

The final release engine also published a 20.125 GiB sparse-source fixture in 10.378 s with eight HTTP/1.1 loopback ranges. The probe peaked at 64.0 MiB RSS and the output matched SHA-256 `e742e4ba14a6be8e8ad8f8dc2c76630e09b098faea1385fc042c57d8b7205676`. The fixture and output were deleted after verification. This was one local transfer used to check full-size correctness and memory usage.

## Transfer buffer and queue tuning

On Apple Silicon macOS 27.2 with APFS, 256 KiB write batches lowered peak engine memory compared with 1 MiB batches. The figures below use eight requested streams. They are medians of six alternating trials for the uncapped fixture and five for each paced fixture. Each downloaded file passed SHA-256.

| HTTP/1.1 loopback fixture | Publish time before | Publish time after | Peak RSS before | Peak RSS after |
| --- | ---: | ---: | ---: | ---: |
| 1 GiB uncapped | 0.386 s | 0.379 s | 32.5 MiB | 24.8 MiB |
| 256 MiB at 24 MiB/s per connection | 1.456 s | 1.458 s | 41.8 MiB | 21.7 MiB |
| 256 MiB with one slow connection | 1.603 s | 1.595 s | 38.7 MiB | 18.7 MiB |

Buffering queue JSON writes in 64 KiB batches preserves the existing file sync, atomic replacement, and directory sync. In five paired saves of the same synthetic 5,000-record queue, median save time dropped from 1,983 ms to 11 ms. Each snapshot matched byte for byte. This measures journal save latency for a large history.

The idle HTTP/1.1 pool now retains up to eight sockets per origin. Six consecutive range downloads from the same fixture opened 8 sockets, down from 38, while sending 54 requests in both configurations. With 12 ms of simulated setup time per socket, median time fell from 682 to 605 ms across five runs. With no added delay, the elapsed ranges overlapped.

A resumed transfer with one qualifying durable tail now splits the unfinished bytes before making requests. A regression fixture checked two contiguous suffix requests and byte-identical output. The original engine issued one request and hit the three-second deadline in the fixture, which intentionally stalled that request.

### Combined changes on a 20.125 GiB file

Two paired runs on montana used the same sparse source, APFS destination volume, and eight HTTP/1.1 loopback ranges. The run order was reversed for the second pair.

| Order | Before publish time | After publish time | Before peak RSS | After peak RSS |
| --- | ---: | ---: | ---: | ---: |
| Baseline first | 7.135 s | 17.851 s | 62.9 MiB | 39.9 MiB |
| Tuned first | 11.896 s | 6.965 s | 62.4 MiB | 43.2 MiB |

The first transfer in each pair published faster. Peak engine RSS fell by 31–37% across the pairs. All four outputs matched SHA-256 `e742e4ba14a6be8e8ad8f8dc2c76630e09b098faea1385fc042c57d8b7205676` and were deleted immediately after verification.

## Large-file slowdown investigation

Three 20.125 GiB transfers with the same BodoDownload build sent the same bytes in eight HTTP/1.1 ranges. The disk-backed fixture, engine and destination were on montana. Timing stopped when the final file appeared.

| Trial | Last server body write | Time to publish after last body write | Total publish time | Shared disk reads | Shared disk writes |
| --- | ---: | ---: | ---: | ---: | ---: |
| First | 4.804 s | 2.846 s | 7.650 s | 3.21 GiB | 20.21 GiB |
| Immediate repeat | 16.954 s | 8.520 s | 25.474 s | 9.24 GiB | 20.43 GiB |
| After 15 s | 23.213 s | 1.256 s | 24.469 s | 8.45 GiB | 20.71 GiB |

The immediate repeat took 17.8 seconds longer. About 12.2 seconds accumulated during the transfer as clients wrote the incoming data. The final file sync took 8.50 seconds on that run, up from 1.12 seconds on the first. On the third run most of the delay came before the last server write. Whole-device write latency rose during both slower transfers, and a separate sample on montana recorded other processes writing roughly 690 MiB/s together even as the benchmark engine was idle. The measurements show shared storage pressure and expensive flushes in the reproduction. They cannot identify the process that caused the historical slowdown.

On this Rust/macOS build both `sync_data` and `sync_all` call `F_FULLFSYNC`. The engine now schedules the next periodic checkpoint after the previous one returns. A fast flush keeps the four-second delay, and a slow flush backs off to four times its elapsed time, with a 16-second maximum delay. Forced pause checkpoints and the final sync still run before their respective state transitions. [Rust file sync implementation](https://github.com/rust-lang/rust/blob/1.100.1/library/std/src/sys/fs/unix.rs#L1266-L1299)

For a large-file comparison, use the memory-backed fixture so the origin generates the same bytes without reading the destination device. Each build occupies each position in a three-build rotation. The runner measures from launch to final path visibility, records the server's last body write, and times SHA-256 separately. It deletes each verified output immediately and requires at least 32 GiB available beyond the next output. Disk counters include other processes.

```sh
python3 scripts/bench-compare.py \
  --bodo target/release/examples/transfer_probe \
  --baseline /path/to/prior/transfer_probe \
  --mdm-cli /path/to/misterdownloadmanager-cli \
  --profile large --memory-source --streams 8 --runs 3 \
  --cooldown 8 --disk-device disk0
```

| 20.125 GiB over loopback, eight requested ranges | Median publish time | Publish time range | Median throughput | Median peak RSS |
| --- | ---: | ---: | ---: | ---: |
| BodoDownload before checkpoint backoff | 13.574 s | 7.747–16.341 s | 1,518 MiB/s | 35.4 MiB |
| BodoDownload with checkpoint backoff | 8.896 s | 7.086–13.058 s | 2,317 MiB/s | 33.7 MiB |
| Mister Download Manager 0.5.2 | 8.120 s | 6.995–8.886 s | 2,538 MiB/s | 2,354.3 MiB |

These are three trials per build on Apple Silicon macOS 27.2 and APFS. The backoff build's median publish time was 34% lower than the prior build's. Mister Download Manager had the best median and used more process memory. Its peak RSS ranged from 310.7 to 2,357.1 MiB, so the median does not characterize every run. The elapsed ranges overlapped. All nine outputs matched SHA-256 and were removed after verification. [Mister Download Manager 0.5.2](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.5.2)

Three trials per build on the dense, paced HTTP/1.1 fixture measured the download path below the disk's peak throughput. The engine used eight requested ranges throughout.

| Paced fixture | Prior BodoDownload median | BodoDownload median | Mister Download Manager median |
| --- | ---: | ---: | ---: |
| 1 GiB at up to 96 MiB/s per connection | 1.562 s | 1.566 s | 1.623 s |
| 256 MiB with one connection at 3 MiB/s and the others at 24 MiB/s | 1.582 s | 1.586 s | 1.622 s |

On a public HTTPS route from montana to `dl.google.com`, both clients fetched the same 68,196,737-byte archive with eight requested connections. Four paired trials alternated the order. BodoDownload's median was 1.023 s with a range of 0.549–1.116 s. Mister Download Manager's median was 1.254 s with a range of 0.917–1.507 s. Each archive matched the publisher's SHA-256 and was removed. These timings characterize that public route and file. The 20.125 GiB test used a controlled local origin. [Go release checksums](https://go.dev/dl/#go1.27.3)

## Reassigning idle streams to unfinished ranges

On montana, two release builds downloaded the same 256 MiB fixture over HTTP/1.1 loopback with eight requested streams. Each build ran four times in alternating order. The healthy profile capped each stream at 24 MiB/s. In the second profile, the first two ranges fell to 2.5 MiB/s after 500 ms. Replacement requests used the regular rate. The baseline was commit `9d75e0e`.

| Fixture | Baseline median | Redistributing idle streams | Baseline range | New range |
| --- | ---: | ---: | ---: | ---: |
| All streams healthy | 1.428 s | 1.450 s | 1.418–1.458 s | 1.429–1.549 s |
| Two streams slowed after 500 ms | 8.555 s | 1.659 s | 8.552–8.561 s | 1.649–1.672 s |

Each run observed eight peak active data streams and produced the expected SHA-256. The runner deleted each output immediately after verification. The improvement covers sustained slow ranges that replacement requests can serve faster.

```sh
python3 scripts/bench-compare.py \
  --bodo target/release/examples/transfer_probe \
  --baseline /path/to/prior/transfer_probe \
  --profile capped --profile late-pair --streams 8 --runs 4 --slow-rate-mib 2.5
```

## Up to 64 connections

On montana (macOS 27.2, APFS), the release `transfer_probe` example downloaded from a local Python range server over HTTP/1.1 loopback. Every output matched the source SHA-256 and was deleted.

| Server profile | File | 8 connections | 64 connections |
| --- | --- | --- | --- |
| 2 MiB/s per connection, no limit on connections | 256 MiB | 16.03 s | 2.08 s |
| 2 MiB/s per connection, 4 connections allowed, 503 + `Retry-After: 1` beyond that | 64 MiB | 9.0–10.0 s | 8.05 s |
| Unthrottled | 1 GiB | 0.41 s | 0.67 s |

Many connections pay off when a server throttles each one. Against a fast origin they only add overhead, so eight stays the default. Before this change, the capped server failed 64-connection downloads with `HTTP 503 after retrying`.

## Checksum verification

The file check uses `ring`, which has code for the SHA instructions of ARM chips. The `sha2` 0.10 crate it used before does not. Hashing alone on montana (Apple M5 Pro), 1.5 GiB from memory:

| Digest | `sha2` 0.10 | `ring` 0.17 |
| --- | --- | --- |
| SHA-256 | 595 MB/s | 3,290 MB/s |
| SHA-512 | 943 MB/s | 1,871 MB/s |

A 6.6 GB download with 32 connections and `--sha256` took 22.1 s before and 10.5–11.1 s after. Without a checksum it took 8.0–8.6 s.

## HTTP/2 session and startup checks

A desktop download can now use a second HTTP/2 connection when at least 128 MiB remain and at least four ranges are allowed. The limit grows to four connections at 256 MiB and eight ranges. A range still needs both its usual permits. Mobile, remote and speed-limited transfers keep one HTTP/2 pool. The secondary connections allow 16 MiB in flight each, with an 8 MiB limit per stream. A retryable failure sends future requests back to the original pool.

To distinguish connection limits from total bandwidth limits, run the local TLS fixture with Node and OpenSSL.

```sh
fixture=$(mktemp -d)
node scripts/bench-h2.mjs --cert-dir "$fixture" --size-mib 256 --port 0
```

The first JSON line gives the loopback URL, CA path and expected SHA-256. In an isolated test build only, add the generated CA to every reqwest client builder with `add_root_certificate`. Keep certificate verification enabled. Use a unique run label and fresh output and state directories for each transfer. Stop the fixture and remove its temporary directory afterwards.

| Query suffix | What to check with eight requested ranges |
| --- | --- |
| `?run=a&socket=64&latency=25` | Each HTTP/2 session gets its own 64 MiB/s budget. Check the number of distinct session IDs. |
| `?run=b&shared=128&latency=25` | The entire transfer gets 128 MiB/s. Extra sessions cannot bypass the aggregate limit. |
| `?run=c&socket=64&first=8` | Only the connection used for the initial probe is slow. Check that replacement requests start after the bytes already written. |
| `?run=d&socket=64&late=85` | Slow the first range after 85% by delaying each remaining 128 KiB block by 85 ms. Once all other ranges finish, the final worker can switch to an idle HTTP/2 session if at least 2 MiB remain. |
| `?run=e` | No artificial speed or latency limits. Compare CPU, peak resident memory and total time. |

Rotate the client order, time both builds to the same completion event and verify each file against the fixture digest. The transfer probe adds a URL directly. Test the desktop preview path separately with `cargo test -p bododownload-engine --test probe_link`. A verified direct URL can skip one redundant metadata request for five seconds. Changed validators still require a new probe.
