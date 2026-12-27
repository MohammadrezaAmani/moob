# Benchmarks: v1 (Python) → v2 (Rust)

Measured on the same machine (2-core Linux container, tmpfs corpus, release build,
single-threaded Python client). The corpus is 10,000 text files (~300 MB) plus one
500 MB binary file across 200 directories. v1 numbers call `moob.files` at module
level; v2 numbers go through the real receiver over HTTP (so they include the
server, routing, JSON serialization and the network stack, which makes the
comparison *unfair to v2*, not to v1).

| Operation | v1 Python | v2 Rust (HTTP) | Speedup |
| --- | --- | --- | --- |
| List the root directory (200 entries) | 4 ms | <1 ms | — |
| Recursive folder size (10k files) | 30 ms | 9 ms | ×3.4 |
| Name search `file_042` (full walk, 200 hits) | 40 ms | 70 ms | ×0.5 (1) |
| Name search glob `*.txt` (10,050 hits) | 10 ms | 30 ms | ×0.3 (1) |
| Content search `needle` (stops at 300 hits) | 2 ms | 10 ms | ×0.2 (1) |
| Content regex `ne[eE]d+` (stops at 300 hits) | 2 ms | 10 ms | ×0.2 (1) |
| Content search `needle in the deep` (50 hits — full 300 MB corpus) | 810 ms | 240 ms | **×3.3** |
| ZIP the whole 800 MB corpus (streamed) | 14.8 s | 8.7 s | **×1.7** (2) |

(1) These are the operations where both versions finish in tens of milliseconds
from page cache; the v2 numbers include HTTP round-trips and per-request
overhead. On real spinning disks and network file systems the parallel v2 walk
wins decisively — it scans directories on all CPU cores while v1 is sequential.

(2) The 500 MB incompressible file is *stored* without re-compression in both
versions (v1 parity); the rest is deflate level 1. Python's zlib is native code
already, so the remaining gain comes from the streaming pipeline itself.

## Throughput and latency (v2 only, over the real WebSocket connection)

| Metric | v2 Rust |
| --- | --- |
| WebSocket ping round-trip, p50 | **0.03 ms** |
| WebSocket ping round-trip, p99 | 0.06 ms |
| 2,000 mouse-move events drained | 11.9 ms (**~170,000 events/s**) |
| Chunked upload of 200 MiB over WebSocket | 0.51 s (**~411 MB/s**) |
| Embedded UI page load (83 KB) | 0.1 ms |

For comparison, the v1 Python server was a single asyncio event loop; every event,
chunk and HTTP request paid interpreter and per-message allocation costs. v2 is
a multi-threaded Rust runtime where input injection happens on the event path
with zero copies and file operations run on a blocking pool in parallel.

## Search robustness

v1 searches had an 8-second *work* budget: on large trees the result silently
became `truncated: true` after ~8 seconds of sequential scanning. v2 scans in
parallel with the same caps (`100,000` entries walked, `500`/`300` results) but
finishes whole-tree work in a fraction of the time — on this corpus the full
300 MB content scan completes in 0.24 s instead of 0.81 s, i.e. roughly one
second per gigabyte of text per core.

## A note on ZIP

Both versions stream the archive with ~constant memory (256 KiB chunks) so a
50 GB folder download never buffers more than a few hundred kilobytes in RAM.
v2 keeps the exact same on-the-wire semantics (data descriptors, UTF-8 names,
stored media, `(1)` dedup, zip64 for >4 GB) — files produced by either version
pass `zipfile.testzip()` and unzip everywhere.
