# Tessipher

An allocation-free QR and linear barcode reader for embedded Rust and C. The Rust runtime is
`no_std` with no external dependencies. Decode sampled module matrices or find
one symbol in a borrowed Gray8 image, using buffers supplied by your application.
Requires Rust 1.85 or later.

## Performance

Choose Direct for lower memory use, or Fast for lower latency. In this host
comparison, **Fast took 27.9% less decode time than ZXing-C++** on the nine
images all decoders handled correctly.

| Decoder | Correct images | Host latency (µs) | Host accounted memory (KiB) | M3 QEMU (M instr. equiv.) | M33 + FPU QEMU (M instr. equiv.) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Tessipher Direct (default) | 12/12 | 160.2 | **20.50** | 12.776 | 4.153 |
| Tessipher Fast (with optional cache) | 12/12 | **72.5** | 95.70 | **6.869** | **2.093** |
| quirc 1.2 (default double) | 9/12 | 607.3 | 334.45 | 213.379 | 216.942 |
| quirc 1.2 (float) | 9/12 | — | — | 206.916 | 11.046 |
| ZXing-C++ 3.1.1 | 12/12 | 100.5 | 437.33 | 9.756 | 9.882 |

Host measurements used macOS arm64 on 2026-10-16 with a development snapshot,
release builds, Center sampling, 100 calls and 10 warmups per synthetic image. Latency
is the geometric mean of per-image p50 times over the same nine successful
inputs. Memory is peak requested heap plus caller-owned scratch and output
storage across the full corpus; input images, stack, code, static data, and
allocator overhead are excluded.

QEMU columns are **millions of guest instructions equivalent, not MCU time or
cycles**; lower means fewer instructions. They use the same common-nine p50
geometric mean, derived from a calibrated virtual timer with fixed `icount`.
Measured on 2026-10-18 JST at library revision `b981c8e`, using QEMU 10.0.2,
Zephyr SDK 1.0.1 / GCC 14.3.0, rustc 1.99.0, release builds, Center sampling,
three measured calls and one warmup per executable, image, and decoder.
Tessipher and ZXing samples combine both quirc executable runs. M3 uses
soft-float; M33 uses a single-precision FPU and hard-float ABI. quirc's float
variant enables its supported `QUIRC_FLOAT_TYPE=float` / `QUIRC_USE_TGMATH`
configuration; its host latency and memory were not measured (—).

Correct-image counts agree across the measured environments. Both quirc
configurations failed V32, V40, and lighting. All configurations returned no
false positives on the three negatives; Tessipher's noise search stopped at
its candidate budget and was incomplete. These synthetic inputs do not
establish real-camera accuracy, and QEMU results do not establish MCU speed
or RAM requirements.

See [methods and reproduction commands](docs/benchmarks.md).
Measure your workload on the target hardware when choosing modes and buffers.

## Getting started

To use a published crates.io release, run in your project:

```sh
cargo add tessipher@0.3.0
```

To try decoding from the repository root:

```sh
cargo run -p tessipher --example read_pgm --locked -- fixtures/v1.pgm
```

This prints the payload bytes for `TEST`. Follow the [Rust guide](docs/api.md)
for buffer sizing and decoding, or the [C/firmware guide](docs/ffi.md) to build
and link the C library.

## Supported formats

QR Model 2 supports versions 1–40, ECC L/M/Q/H, and Numeric, Alphanumeric,
Byte, Kanji, ECI, FNC1, and Structured Append modes. Micro QR M1–M4 is optional.

| Cargo feature | Effect |
| --- | --- |
| `detect` (default) | Model 2 Gray8 image detection |
| `micro-qr` | Micro QR matrix decoding |
| `micro-qr-detect` | Micro QR image detection; enables `detect` and `micro-qr` |
| `linear` | EAN-13, EAN-8 and Codabar (NW-7) image detection, plus automatic QR/linear selection |

Use `default-features = false` for matrix-only builds. Output is bytes:
Byte mode stays raw and Kanji mode returns Shift_JIS. Text conversion,
Structured Append reassembly, camera capture, and image-file loading belong
to the application. Image detection returns at most one symbol.

With `linear` enabled in this checkout, use `linear::decode` to read products
and shipping labels or `auto::decode` to also accept QR in the same frame.
Aim at the intended symbol when several are visible. See the
[Rust integration guide](docs/api.md#read-linear-barcodes-or-automatically-select-a-format).

## Guides

- [Rust integration](docs/api.md): storage, results, tuning, and tracking.
- [C and firmware integration](docs/ffi.md): builds, headers, and call contracts.
- [Development](docs/development.md): checks, Zephyr/QEMU, and releases.

For the complete Rust API reference, run
`cargo doc -p tessipher --all-features --no-deps --locked --open`.
Release notes are on [GitHub Releases](https://github.com/nG7ypFxs/Tessipher/releases).

Licensed under MIT OR Apache-2.0. See [third-party notices](THIRD_PARTY.md)
for reference-code licenses.
