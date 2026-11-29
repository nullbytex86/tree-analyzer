# Benchmarks

Measured with `scripts/benchmark.ps1` (which runs `examples/benchmark.rs`) on synthetic data: N files of 128 bytes each in a single flat directory, generated in a temporary directory. Nothing personal is scanned. Deep or wide real-world trees, large files and antivirus filters will behave differently.

**Test machine:** Windows 10 (build 19045), 16 logical CPUs, 31.5 GiB RAM, SSD (hardware RAID volume), NTFS, release build, warm file-system cache after fixture creation. Single run per size; your hardware will differ.

| Files | Scan time | Files / second | Peak working set | Max gap between progress updates |
|---:|---:|---:|---:|---:|
| 10,000 | 0.14 s | ~70,000 | 18 MiB | 40 ms |
| 100,000 | 1.6 s | ~62,000 | 116 MiB | 61 ms |
| 1,000,000 | 16.3 s | ~61,000 | 940 MiB | 60 ms |

Notes:

- "Scan time" covers walking the tree and writing the SQLite snapshot; it excludes fixture creation.
- "Max gap between progress updates" is a proxy for UI responsiveness (how long the UI could go without fresh progress). It is **not** a rendered frame-time measurement.
- Memory grows with file count (about 0.9 KiB per file at 1M files). Linux numbers have not been measured locally; run the benchmark example on your own system with `cargo run --release --example benchmark -- 100000`.
- We have not benchmarked other tools, so we make no comparative speed claims.