# BodoDownload performance measurements

## Windows desktop preview · December 14, 2026

[Landing page](https://bododownload.com/#compare) · [Sessions 1 and 2](windows-preview.json) · [Session 3](windows-bodo-mister.json) · [CSV](https://bododownload.com/windows-benchmarks.csv)

The first session compared an unreleased native Windows build of BodoDownload with Internet Download Manager 6.43 build 20. The signed v0.1.1 results follow in a separate section. Both apps ran on the same Windows 11 Pro ARM64 virtual machine with four virtual CPUs, 8 GiB of RAM and NTFS. The x64 BodoDownload build ran under translation. Its SHA-256 was `8fe7962481944ddb8be69837cd3595843c4fc33fe2d11306a6f5784df6deb635`. IDM's was `8c7dd0642c2b8d5f3e12e762b718842ed54d26ae1567ad60a02c1b4fe7e8e099`.

We used the same two files, timing endpoints and eight-connection limit described below for v0.1.1. Both programs stayed open and IDM prefetch was off. Six pairs per file alternated which app started first. The local server saw eight concurrent responses for BodoDownload and four for IDM in each pair. Starting the local timer at the first HTTP request instead of submission gives medians of 0.645 s and 1.019 s. All 24 timed files passed SHA-256 verification. A permissions error prevented IDM from saving a file during setup. We discarded that incomplete pair and ran the full series with matching user privileges.

### Mister and Chrome

The second session used a disposable copy of the same Windows image. We ran [Mister Download Manager 0.6.0](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.6.0) and Chrome 159.0.8154.59 with the same local HTTP fixture and public HTTPS archive. Each app ran six times per file. We alternated which app went first and verified every recorded file against the same SHA-256 as in session one. The CSV identifies each session. A run number pairs results only within that session. Host and network conditions can differ between sessions.

We started the clock at the command to the running Mister desktop app (`add --silent`, including the launcher) or Enter in Chrome's address bar. Chrome had one blank tab, a fresh profile and no extensions. We measured the whole process tree, including browser processes that support other functions. The local server recorded up to eight concurrent responses for Mister and one for Chrome. Short-lived processes can escape sampling, and adding working sets can count shared pages twice.

We stopped the clock at exclusive access to the complete file. For HTTPS we also checked the adapter byte count. Verification time is outside the clock. We repeated the full local series when a Mister confirmation dialog blocked submission. We restarted the HTTPS series after file verification checks failed. When Chrome updated a timestamp after close, we repeated the hash and checked that the file stayed unchanged. No partial series contributes to the table.

### BodoDownload and Mister

The third session paired a fresh x64 build of BodoDownload (SHA-256 `ecf65cba869a1c76e5175a56f728e8a51dddb708c42201e007be1b214a659744`) with the same ARM64 Mister 0.6.0 desktop app on a fresh copy of the Windows 11 image. Both used up to eight connections. All 36 files passed SHA-256 verification. The data excludes the separate experimental buffer tests.

We alternated the two apps for local pairs 1–6, internet pairs 1–6 and local pairs 7–12, reversing the starting order for the last block. BodoDownload restarted for each block. Mister stayed open. Local median times in the first block were 0.4334 s and 0.5577 s respectively. The second block was close at 0.4345 s and 0.4304 s. BodoDownload finished first in eight of twelve local pairs and all six internet pairs.

The table uses session 3 for BodoDownload and Mister transfers, session 1 for IDM, session 2 for Chrome and sessions 1 and 2 for idle readings. Local medians for BodoDownload and Mister include both blocks. Median speed is the median of per-run rates. Blank comparisons use a dash when a trial was not run. The CSV retains all three sessions, including the original BodoDownload runs used in the overall score.

### Overall score against IDM

The preview in session 1 scored 48.8% better than IDM in our Windows benchmark. This is a custom comparison of the two applications on these workloads. The four categories each get 25% of the weight. We use the arithmetic mean of unrounded percentages. For each pair, download speed uses `100 × (BodoDownload / IDM − 1)` and resource use takes `100 × (1 − BodoDownload / IDM)`. IDM wins contribute negative percentages. Ties are included in full.

| Category | Average improvement | Input |
| --- | ---: | --- |
| Download speed | 72.1% | File bytes divided by elapsed seconds for each app in each of the 12 pairs |
| CPU time | 32.1% | User plus kernel seconds per file across the 12 pairs |
| Memory | 28.8% | Four equally weighted comparisons covering peak working set, peak private memory, idle working set and idle private memory |
| App I/O | 62.4% | Total logical bytes read plus written per file across the 12 pairs |

Each peak memory comparison averages the 12 paired percentage differences. The two idle comparisons use the five-minute readings. The score counts elapsed time through throughput and includes individual CPU and I/O counters through their totals. Operation counts, short idle samples and the other diagnostic breakdowns have no extra weight. Logical bytes cover process I/O and do not establish physical storage traffic.

Internet downloads averaged 45.4% better speed and local downloads averaged 98.8% better speed. The summary table reports each app’s medians per workload. Comparing two medians can give a different result from averaging paired percentages. Inline labels compare the top two measured values. Gaps within 5% are close.

The native preview used one process. IDM totals include the launcher and integration helper. Counting only IDM's main process reduces its HTTPS CPU time from 2.352 s to 2.234 s and its peak private memory from 37.70 to 32.05 MiB.

The CSV contains 84 transfers and 12 idle records. `afterLocal` and `afterInternet` give median memory during the first 12 seconds after each series. `fiveMinutes` gives the final reading in a separate five-minute observation after the internet series. The IDM trial prompt appeared during the short internet idle observation and was dismissed about 16 seconds after the downloads. Idle CPU is cumulative over the indicated interval. Windows recorded CPU in 15.625 ms increments. Shared host load, emulation and network conditions can change the outcome.

## BodoDownload 0.1.1 performance measurements

[Compare the results](https://bododownload.com/#compare) or [download the spreadsheet data](https://bododownload.com/benchmarks.csv). Each CSV row represents a completed transfer. Empty cells indicate an unmeasured quantity. The charts compare the medians of each metric separately, averaging the two middle values for even trial counts. Each percentage gives the winning client’s advantage divided by the other client’s median. Within 5% counts as a tie. This is a practical threshold, not a confidence interval. Throughput ratios divide the other client’s median time by BodoDownload’s median time for the same file.

### Windows desktop apps

[Individual desktop measurements](windows-apps.json) cover the installed, signed [BodoDownload 0.1.1](https://github.com/BodoDownload/bododownload/releases/tag/v0.1.1) x64 app and Internet Download Manager 6.43 build 20 trial. We used a disposable Windows 11 ARM64 virtual machine, NTFS and a limit of eight connections in each app. Emulation, other host activity and network conditions affect the results. The connection limit is a ceiling. The local fixture saw a median peak of eight body requests from BodoDownload and four from IDM.

Both programs were open. Each had six turns per workload, alternating which went first. We timed Enter in BodoDownload’s Quick Add field or command-line handoff to the resident IDM app until the full-size destination opened for exclusive reading. The local test also reports time from the first HTTP request to this same point. We checked each length and SHA-256 after timing. The local medians were 0.498 vs 1.011 seconds including handoff and 0.492 vs 0.857 seconds from the first request.

- Local HTTP/1.1 used a loopback server in the guest, no speed cap, byte ranges, strong ETags, 64 KiB writes, and 512 MiB generated with the same SHAKE-256 recipe as the engine test below. SHA-256 was `bf0eb94e5d763293f924dc99ada8031fb4b69a6e73bdd31f8506b2f659325525`.
- Public HTTPS used [the same Google archive](https://dl.google.com/android/repository/android-ndk-r27c-darwin.zip) with a new query string, 836,128,272 bytes. SHA-256 was `8c5685457c58a88527367d46d3f14e8c727d962c39f85344cff0c0768a73c3b7`. A new URL cannot guarantee an empty upstream cache. IDM won the third pair, 7.646 vs 8.400 seconds. We retained all six pairs.

Windows process counters include the resident apps, their descendants at submission and IDM’s launcher. BodoDownload includes WebView2. One WebView2 process exited in the first HTTPS trial. Its process handle was retained for CPU and I/O accounting. Processes started after enumeration may escape attribution. The fixture and checksum reader are excluded.

- CPU seconds add kernel and user time across cores using GetProcessTimes. Short transfers have coarse CPU accounting. We did not subtract any idle estimate.
- Working set and private commit were sampled together about every 5 ms using GetProcessMemoryInfo. We summed the processes at each sample before taking peaks. Brief peaks can escape sampling. Shared pages may count multiple times in a working-set sum. Private commit includes memory that Windows can page out. Added RAM takes the peak minus baseline within each trial, then the median. The difference between two separately reported medians may differ.
- GetProcessIoCounters measures logical I/O including non-file operations. Neither write bytes nor operation counts establish physical disk writes, energy use or SSD wear. HTTPS adapter counts include all traffic in the guest.

### Windows transfer engine

[Individual timings and Windows process counters](windows.json) drive the comparison at [bododownload.com](https://bododownload.com/#compare). The page uses the median of each five-run set. We kept the slow runs. The earlier [Windows measurements](../../docs/windows-comparison.md) remain available, including a run where IDM beat BodoDownload with the cap removed.

#### What we measured

The Windows 11 Pro ARM guest had four virtual CPUs, 8 GiB of memory and an NTFS volume on an Apple silicon host. We ran the [x64 release build of BodoDownload’s transfer_probe](https://github.com/BodoDownload/bododownload/tree/4a8869285b5f351c055dde2012d239bf9b55d094/crates/engine) and the installed Internet Download Manager 6.43 build 20 trial against the same HTTP/1.1 server on loopback. The server and clients shared the virtual machine. Host load and Windows emulation can affect the results. The BodoDownload probe runs the engine without the app interface. IDM ran with its interface.

Each client had five turns per condition, alternating which client went first. Every transfer used a fresh URL, directory and destination. The clock started at the first HTTP request and stopped when the final file reached the expected size. We checked each completed file separately with SHA-256. A trial registration prompt prevented some requests from starting. We dismissed it and restarted those unstarted tests. Application launch, prompts and checksum passes fall outside these timings.

Our fixture used the range protocol in [bench-windows.py](../../scripts/bench-windows.py), a strong ETag, a separate thread per connection, 64 KiB writes and a fresh, position-dependent payload generated by Python’s `hashlib.shake_256(b"Position-dependent BodoDownload comparison").digest(size)`. The standard script reproduces the original comparison. These follow-up runs added the following profiles and Windows process counters.

| File and server | BodoDownload limit | IDM limit |
| --- | ---: | ---: |
| 256 MiB, 2 MiB/s for each request | 64 | 32 |
| 256 MiB, 2 MiB/s for each request | 8 | 8 |
| 256 MiB, first response of at least 1 MiB limited to 256 KiB/s, others to 8 MiB/s | 64 | 32 |
| 256 MiB, 32 MiB/s shared across all requests | 64 | 32 |
| 256 MiB, no speed cap | 64 | 32 |
| 256 MiB, no speed cap | 8 | 8 |
| 1 GiB, no speed cap | 64 | 32 |

For a per-connection limit, each write waited until the elapsed time could account for the bytes sent on that request. For the shared limit all connections reserved successive slots on one clock. The limits in the table are configured maxima. The server recorded each client’s peak simultaneous body requests in `peakStreams`.

#### How to read the numbers

A fresh 256 MiB file takes at least 8 seconds on a 32 MiB/s link. Increasing the number of connections cannot increase that shared rate. A per-connection cap works differently. At 64 connections and 2 MiB/s each, the ideal minimum is 2 seconds. The server, disk and other activity determine how close a transfer gets.

For each profile, arrays in the JSON file are ordered by trial. Windows reported process CPU time and write bytes using GetProcessTimes and GetProcessIoCounters. We sampled each process’s working set about every 10 ms. Counters cover the newly launched probe or the existing IDM process. They exclude the fixture and other processes. Write volume includes process I/O and cannot establish physical SSD writes or wear. The working set can vary with operating system paging. The results describe this test machine and workload.

### macOS command-line programs

[Individual macOS measurements](macos.json) cover the release-mode 0.1.1 transfer probe and [Mister Download Manager 0.5.2](https://github.com/anefzaoui/misterdownloadmanager/releases/tag/v0.5.2) direct CLI. We ran six alternating pairs per profile on Apple silicon, macOS 27.2, APFS, with eight requested connections. All 48 files matched their fixture SHA-256. See the [fixture and earlier measurements](../../docs/performance.md).

From the v0.1.1 checkout, run the dense HTTP/1.1 loopback fixture with the following settings.

```sh
cargo build --release --locked -p bododownload-engine --example transfer_probe
python3 scripts/bench-compare.py --bodo target/release/examples/transfer_probe \
  --mdm-cli /path/to/misterdownloadmanager-cli --runs 6 --streams 8 \
  --profile uncapped512 --profile uncapped1024 --profile capped --profile slow-range
```

The uncapped cases used 512 MiB and 1 GiB. The two 256 MiB cases allowed 24 MiB/s per connection. The slow case limited the first data connection to 3 MiB/s. The clock ran from launch until the complete destination appeared, checked every 2 ms. Start time ends at the first data request. Finish time runs from the server’s final write to publication.

The script invokes `/usr/bin/time -l` on macOS. Along with its usual peak resident size, we retained the command’s stderr counters for user plus system CPU time in seconds and instructions retired. To reproduce those columns, save the stderr from `probe_program` in `run_trial` before temporary directories are removed. These counters cover each command through exit, including any final progress polling. The file timer excludes that polling. These CLI figures and the Windows desktop figures measure different processes.
