# Measuring performance

For developers comparing decoders or changing detection, sampling, and tracking.
Run from the repository root with Rust/Cargo, Python 3.10+, Git, a C/C++20
compiler, and [uv](https://docs.astral.sh/uv/getting-started/installation/).
Keep reports in `target/` with revision, compiler, corpus, budgets, and capacities.

## Compare native decoders

```sh
uv run tools/decoder_bench.py --memory --tessipher-mode direct --output target/direct.json
uv run tools/decoder_bench.py --memory --tessipher-mode fast --output target/fast.json
```

On macOS/Linux, the first run downloads pinned CMake 3.31.6, quirc 1.2, and
ZXing-C++ 3.1.1 and builds the harness. Defaults are 100 calls, 10 warmups, and
64,000,000 Tessipher pixel reads. Use `--help` for overrides and offline sources.

The default corpus is 12 positive PGM fixtures (`TEST`) and three negatives:
white, black, and deterministic noise. All decoders receive identical pixels.
Tessipher uses recommended mode scratch, 7089 payload bytes, and 64 segments;
Center and CenterThenMajority5 are measured separately. Fast includes its
optional `ceil(width * height / 4)`-byte cache. Decoder order rotates per iteration.

To use your own corpus, pass `--manifest corpus.json`:

```json
[
  {"name": "symbol", "path": "symbol.pgm", "expected_hex": "54455354"},
  {"name": "empty", "path": "empty.pgm", "expected_hex": null}
]
```

Paths are relative to the manifest. Use unique names and binary P5 PGM images
(maxval 255, dimensions 1–640). Reports retain settings, statuses, timing samples,
correctness, revisions, and input/binary hashes. Check correctness and coverage
before comparing latency: the summary geometric mean uses only positive images
correct in every call for every decoder. Per-image quantiles include failures.

Timing covers image detection through payload decoding, including internal
allocation, copies, retries, and FFI initialization. Input loading and validation
are excluded. Memory is measured in a separate process: requested heap plus
caller-owned storage, with input reported separately. Stack, code, static data,
allocator overhead, and RSS are excluded; this is not total RAM.

Harness checks after building:

```sh
python3 -m unittest discover -s tools -p test_decoder_bench.py
python3 tools/test_decoder_bench.py --executable target/decoder-bench/decoder-bench --memory-executable target/decoder-bench/decoder-bench-memory
ctest --test-dir target/decoder-bench --output-on-failure
```

## Sampling, tracking, and camera checks

```sh
cargo run -p tessipher --example sampling_bench --release --locked
python3 tools/c_sampling_bench.py
```

Check the printed `DEFAULT_GATE_PASSED=true` and `C_DEFAULT_GATE_PASSED=1`;
process success alone does not establish the gates passed. The harness compares
paired strategy timing, work counters, and tracking recovery. Repeat noisy
measurements on an idle host with identical settings.

For live frames on macOS, install Swift/Xcode command-line tools and run:

```sh
python3 tools/mac_camera_bench.py --duration-seconds 20 --max-frames 600 \
  --warmup-frames 30 --expected-payload TEST --output target/camera.json
```

Grant camera permission, position the symbol in the preview, and press
**Start measurement**. Use
`--fixture fixtures/v1.pgm --max-frames 8 --warmup-frames 2` for a camera-free
harness check. Reports compare stateless/tracked Center and
CenterThenMajority5 on the same frames. Decoder latency excludes image
preparation; success fraction is not recognition accuracy. Payload matching
requires `--expected-payload`. Frames and payloads are not saved.
Live runs save metrics to `<target>/camera.json` by default, including when
opening the built app directly. Each measurement replaces that report;
`--output` selects a different path.
Host and QEMU results do not establish real-camera accuracy, MCU timing, or stack usage.

## Compare Cortex-M guests in QEMU

[`tools/cortex_bench.py`](../tools/cortex_bench.py) runs the same 12 positive
images and three negatives on Cortex-M3 (`mps2-an385`) and Cortex-M33 with
single-precision FPU (`mps2-an505`). It compares Tessipher Direct/Fast with
Center sampling, quirc 1.2 in both its default double and supported float
configurations, and ZXing-C++ 3.1.1. Dependency commits match the native harness.

Use the ARM GNU toolchain and hosttools from
[Zephyr SDK 1.0.1](https://github.com/zephyrproject-rtos/sdk-ng/releases/tag/v1.0.1).
Verify the downloaded archives against the release's `sha256.sum`, then extract
`hosttools_<host>.tar.xz` and `toolchain_gnu_<host>_arm-zephyr-eabi.tar.xz`
into the same directory. This runner expects `arm-zephyr-eabi/bin/` and
`opt/qemu/bin/` beneath that directory. It uses the SDK's single-threaded
libstdc++ and picolibc; Zephyr itself is not required.

Prepare the pinned comparison sources with the native harness, or clone them
and check out the commits in `tools/decoder_bench.py` into
`target/decoder-bench-sources/{quirc,zxing-cpp}`. Both must be clean Git checkouts.
Install CMake 3.31.6 and Ninja 1.11.1.4, then run:

```sh
rustup target add thumbv7m-none-eabi thumbv8m.main-none-eabihf
python3 tools/cortex_bench.py --sdk-dir /path/to/extracted-sdk \
  --cmake /path/to/cmake --ninja /path/to/ninja \
  --out-dir target/cortex-bench/results --samples 3 --warmup 1
python3 -m unittest discover -s tools -p test_cortex_bench.py
```

Use `--target m3` or `--target m33-fpu` for one guest, and repeat `--case NAME`
to select fixtures. Each quirc configuration has its own executable; Tessipher
and ZXing are sampled in both, with those samples combined for the summary.
The JSON report retains individual samples, validation outcomes, corpus and
binary hashes, tool versions, build flags, and reproduction commands.
Each invocation prints its own artifact directory under `--out-dir`. It holds
the generated corpus, guest binaries, linker maps, compilation commands, and
raw guest logs, including partial output if QEMU times out.
After all selected targets finish, the runner saves a report in that directory
and atomically publishes a copy at `<out-dir>/report.json`. Its
`artifact_directory` field names the run relative to `--out-dir`.
A retry or concurrent run keeps its own artifacts. The last successful
publication updates the top-level report.

The guests disable interrupts and calibrate a CMSDK timer against 10,000 `nop`
instructions. QEMU runs with fixed `-icount shift=0,align=off,sleep=off`.
At this setting each guest instruction advances virtual time by one ns;
timer reads quantize measurements to 40 instructions on M3 and 50 on M33.
The interval includes timer-read overhead. These are **instruction-derived
virtual times, not hardware latency or cycle counts**. QEMU does not model
instruction timings or memory wait states faithfully enough to infer MCU speed.
See [QEMU's instruction-counting explanation](https://www.qemu.org/docs/master/devel/tcg-icount.html).

Input loading, scratch allocation, warmups, validation, and output are outside
measurement. Internal allocations, quirc's input copy and flip retry, and
ZXing's normal detection retries remain inside. Tessipher uses the native
harness's 64,000,000 pixel budget, recommended scratch, 7089 payload bytes, and
64 segments. ZXing uses the same image API options as the native comparison;
only its QR-family readers are built. quirc's float build enables
`QUIRC_FLOAT_TYPE=float` and `QUIRC_USE_TGMATH` without patching upstream.

Each guest reserves 16 MiB of addressable RAM and a 512 KiB stack to accommodate
all libraries and the synthetic corpus. These reservations are not measured
memory requirements and do not establish fit on a small MCU. Timing summaries
use the geometric mean of per-image p50 only over positive images that every
configuration decodes correctly in every measured call. In version 2 reports,
a search that reaches a work limit sets `budget_exhausted` to true and
`correct` to false. Each decoder's summary lists the affected negative images
in `budget_exhausted_negative_images`. In version 1 reports, a negative image
could be marked correct when Tessipher reached a work limit.

Retain the report and source snapshot when publishing a comparison. Include its
date, toolchain, settings, input and binary hashes, and measurement limitations
alongside the published results.
