# Windows download comparison

On December 13, 2026 we ran BodoDownload’s x64 release-mode transfer_probe (engine revision [c03b101](https://github.com/BodoDownload/bododownload/commit/c03b1010dfbcc43f50ae6371ccffc28f4d046011)) against the installed Internet Download Manager 6.43 build 20 trial. Both applications downloaded the same 256 MiB payload in an isolated Windows 11 Pro ARM64 guest with four virtual CPUs, 8 GiB of RAM and NTFS. The host was Apple silicon. The numbers describe this virtual machine, including its x86 translation and variable host load. They do not predict an internet connection’s speed.

## Results in seconds

| Server limit per connection | Application | Connection limit | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Median |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 2 MiB/s | BodoDownload | 64 | 4.1833 | 2.35909 | 2.54539 | 2.91358 | 4.53432 | 2.91358 |
| 2 MiB/s | IDM | 32 | 7.81495 | 8.91406 | 8.55099 | 8.42847 | 8.54467 | 8.54467 |
| 2 MiB/s | BodoDownload | 8 | 16.07127 | 16.05022 | 16.06597 | 16.05797 | 16.19006 | 16.06597 |
| 2 MiB/s | IDM | 8 | 17.09796 | 16.93666 | 16.91705 | 16.83483 | 16.769 | 16.91705 |
| None | BodoDownload | 64 | 1.04059 | 2.98543 | 17.94517 | 2.97538 | 0.52707 | 2.97538 |
| None | IDM | 32 | 0.93511 | 0.68082 | 0.50402 | 0.65568 | 0.70777 | 0.68082 |
| None | BodoDownload | 8 | 0.528 | 0.24468 | 0.42054 | 0.33644 | 0.22168 | 0.33644 |
| None | IDM | 8 | 0.51701 | 0.4318 | 0.44753 | 0.52885 | 0.46784 | 0.46784 |

The 2 MiB/s cap applies separately to each connection. At maximum settings BodoDownload finished in 2.91 s and IDM in 8.54 s. With the cap removed and the same maximum settings, IDM finished in 0.68 s and BodoDownload in 2.98 s. Our slowest uncapped run took 17.95 s. We kept this outlier in the sample. Host load varied during the run. Eight remains the default in both apps.

## Method

- The [fixture](../scripts/bench-windows.py) serves HTTP byte ranges on loopback with a stable ETag and SHA-256. Windows ran the server and both clients. Each trial had its own URL, output directory and new engine state. We alternated which application went first. No two clients ran concurrently.
- The timer starts on the first HTTP request and stops when the final file reaches its expected size. It excludes launch time and the checksum pass. Each run checked the saved file against SHA-256 `c639ffb58b66b3b1620f6df139f8b216a5653130ae8756fdc2165ffc6ba5260f`. All 40 measured files matched. A trial registration prompt prevented one request from starting. We dismissed it and resumed the remaining trials.
- These are **configured** connection limits. Each client decides how many ranges to request. At the capped maximum settings, the server saw peaks of 64, 64, 64, 64, 64 for BodoDownload and 32, 32, 32, 32, 32 for IDM.
- To reproduce, use an isolated Windows guest with the official IDM trial installed, Python 3.13 and a release build of the engine’s transfer_probe example. Point `BODO_PROBE` to that executable. Open IDM, select 8 connections and run `python scripts/bench-windows.py default`. Then select 32 in IDM and run `python scripts/bench-windows.py max`. Close IDM’s completion dialogs as needed. Use only a machine you control. Each run writes and removes temporary test files under Downloads.
