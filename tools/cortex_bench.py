#!/usr/bin/env python3
"""Compare QR decoders in QEMU M3/M33 guests, using instruction-derived virtual time."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import decoder_bench as host

ROOT = host.ROOT
SOURCES = ROOT / "tools/cortex_bench"
TARGETS = {
    "m3": {"cpu": "cortex-m3", "rust": "thumbv7m-none-eabi",
           "machine": "mps2-an385", "tick_ns": 40, "ram_base": "0x21000000", "flash_base": "0x0",
           "flags": ["-mcpu=cortex-m3", "-mfloat-abi=soft"]},
    "m33-fpu": {"cpu": "cortex-m33", "rust": "thumbv8m.main-none-eabihf",
                "machine": "mps2-an505", "tick_ns": 50, "ram_base": "0x80000000", "flash_base": "0x10000000",
                "flags": ["-mcpu=cortex-m33", "-mfpu=fpv5-sp-d16", "-mfloat-abi=hard",
                          "-DBENCH_M33"]},
}
DECODERS = ("tessipher-direct", "tessipher-fast", "quirc-double", "quirc-float", "zxing-cpp")
# ABI-1 qr_status values for finder capacity, candidate, retry, and pixel limits.
TESSIPHER_WORK_LIMITS = {14, 15, 16, 18}


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(command, **kwargs):
    print("+", " ".join(map(str, command)), file=sys.stderr, flush=True)
    subprocess.run(list(map(str, command)), cwd=ROOT, check=True, **kwargs)


def embed_corpus(cases: list[dict], directory: Path):
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "corpus.h").write_text(
        "#pragma once\n#include <stdint.h>\n"
        "struct BenchCase { const char *name; const uint8_t *pixels; uint32_t width, height; "
        "const uint8_t *expected; uint32_t expected_len; bool negative; };\n"
        "extern const BenchCase bench_cases[];\nextern const uint32_t bench_case_count;\n")
    cpp = ['#include "corpus.h"']
    rows, metadata = [], []
    for index, case in enumerate(cases):
        raw = directory / f"{index}.gray"
        raw.write_bytes(case["pixels"])
        # Encode path bytes for the assembler first, then quote the assembly as C++.
        filename = ''.join(chr(b) if 32 <= b <= 126 and b not in b'"\\' else f'\\{b:03o}'
                           for b in os.fsencode(raw.as_posix()))
        assembly = ('.section .rodata.bench_corpus,"a",%progbits\n.balign 4\n'
                    f'.global bench_pixels_{index}\nbench_pixels_{index}:\n'
                    f'.incbin "{filename}"\n.previous\n')
        cpp.append(f'asm({json.dumps(assembly)});')
        cpp.append(f'extern "C" const uint8_t bench_pixels_{index}[];')
        expected = case["expected"]
        cpp.append(f'static const uint8_t expected_{index}[] = {{' +
                   ','.join(map(str, expected or b"\0")) + '};')
        rows.append(f'{{{json.dumps(case["name"])},bench_pixels_{index},'
                    f'{case["width"]},{case["height"]},expected_{index},'
                    f'{len(expected or b"")},{str(expected is None).lower()}}}')
        metadata.append({"name": case["name"], "width": case["width"], "height": case["height"],
                         "sha256": sha(raw), "expected_hex": None if expected is None else expected.hex()})
    cpp.append('const BenchCase bench_cases[] = {' + ',\n'.join(rows) + '};')
    cpp.append(f'const uint32_t bench_case_count = {len(cases)};')
    (directory / "corpus.cpp").write_text('\n'.join(cpp) + '\n')
    return metadata


def toolchain_file(path: Path, compiler_dir: Path, target: dict):
    flags = ' '.join(["-mthumb", *target["flags"], "-ffunction-sections", "-fdata-sections"])
    path.write_text(
        'set(CMAKE_SYSTEM_NAME Generic)\nset(CMAKE_SYSTEM_PROCESSOR arm)\n'
        'set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)\n' +
        ''.join(f'set(CMAKE_{language}_COMPILER "{compiler_dir / executable}")\n'
                for language, executable in (("C", "arm-zephyr-eabi-gcc"),
                    ("CXX", "arm-zephyr-eabi-g++"), ("ASM", "arm-zephyr-eabi-gcc"))) +
        f'set(CMAKE_C_FLAGS_INIT "{flags}")\nset(CMAKE_CXX_FLAGS_INIT "{flags}")\n')


def build(args, label: str, run_dir: Path):
    target = TARGETS[label]
    generated = run_dir / "generated"
    directory = run_dir / label
    directory.mkdir()
    env = os.environ.copy()
    env["RUSTFLAGS"] = f'-C target-cpu={target["cpu"]}'
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    run(["cargo", "build", "-p", "tessipher-ffi", "--release", "--no-default-features",
         "--locked", "--target", target["rust"], "--target-dir", directory / "rust"], env=env)
    archive = directory / "rust" / target["rust"] / "release/libqr_ffi.a"
    compiler_dir = args.sdk_dir / "arm-zephyr-eabi/bin"
    toolchain = directory / "toolchain.cmake"
    toolchain_file(toolchain, compiler_dir, target)
    build_dir = directory / "build"
    run([args.cmake, "-S", SOURCES, "-B", build_dir, "-G", "Ninja",
         f"-DCMAKE_MAKE_PROGRAM={args.ninja}", f"-DCMAKE_TOOLCHAIN_FILE={toolchain}",
         "-DCMAKE_BUILD_TYPE=Release", f"-DTESSIPHER_ROOT={ROOT}",
         f"-DTESSIPHER_ARCHIVE={archive}", f"-DQUIRC_SOURCE={args.source_dir / 'quirc'}",
         f"-DZXING_SOURCE={args.source_dir / 'zxing-cpp'}", f"-DCORPUS_INCLUDE={generated}",
         f"-DCORPUS_SOURCE={generated / 'corpus.cpp'}", f"-DBENCH_SAMPLES={args.samples}",
         f"-DBENCH_WARMUP={args.warmup}", f"-DBENCH_RAM_BASE={target['ram_base']}",
         f"-DBENCH_FLASH_BASE={target['flash_base']}", "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON"])
    run([args.cmake, "--build", build_dir, "--parallel", args.jobs])
    metadata = {"target": target, "rustflags": env["RUSTFLAGS"], "archive_sha256": sha(archive),
                "toolchain": toolchain.read_text(), "cmake_cache_sha256": sha(build_dir / 'CMakeCache.txt'),
                "compile_commands_sha256": sha(build_dir / 'compile_commands.json'),
                "native_flags": {line.split('=', 1)[0]: line.split('=', 1)[1]
                                 for line in (build_dir / 'CMakeCache.txt').read_text().splitlines()
                                 if line.startswith(('CMAKE_C_FLAGS:', 'CMAKE_CXX_FLAGS:',
                                                     'CMAKE_C_FLAGS_RELEASE:', 'CMAKE_CXX_FLAGS_RELEASE:'))}}
    return build_dir, metadata


def parse_log(log: str, cases: list[dict], samples: int, variant: str) -> list[dict]:
    rows = []
    for line in log.splitlines():
        if line.strip():
            try:
                row = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(f"unexpected QEMU output: {line}") from error
            if not isinstance(row, dict):
                raise ValueError("QEMU output must contain JSON objects")
            rows.append(row)
    if len(rows) < 3 or rows[0] != {"type": "boot"} or \
            rows[1] != {"type": "calibration", "passed": True} or \
            type(rows[1].get("passed")) is not bool or rows[-1] != {"type": "complete"}:
        raise ValueError("QEMU boot, calibration, or completion is missing or out of order")
    names = ("tessipher-direct", "tessipher-fast", f"quirc-{variant}", "zxing-cpp")
    expected = {(case["name"], decoder, round_) for case in cases
                for decoder in names for round_ in range(samples)}
    negatives = {case["name"] for case in cases if case["expected_hex"] is None}
    seen, result = set(), []
    for row in rows[2:-1]:
        fields = {"case", "decoder", "round", "ticks", "found", "correct", "status", "budget_exhausted"}
        if row.get("type") != "sample" or not fields <= row.keys():
            raise ValueError(f"invalid QEMU sample: {row}")
        if not isinstance(row["case"], str) or not isinstance(row["decoder"], str) or type(row["round"]) is not int:
            raise ValueError(f"invalid QEMU sample key: {row}")
        key = (row["case"], row["decoder"], row["round"])
        if key not in expected or key in seen or type(row["ticks"]) is not int or not 0 < row["ticks"] <= 0xffffffff:
            raise ValueError(f"invalid or duplicate QEMU sample: {row}")
        if type(row["status"]) is not int or any(
            type(row[field]) is not bool for field in ("found", "correct", "budget_exhausted")
        ):
            raise ValueError(f"invalid QEMU outcome: {row}")
        found, correct, exhausted = row["found"], row["correct"], row["budget_exhausted"]
        limited_status = row["decoder"].startswith("tessipher-") and row["status"] in TESSIPHER_WORK_LIMITS
        if found != (row["status"] == 0) or exhausted != limited_status:
            raise ValueError(f"inconsistent QEMU status: {row}")
        if row["case"] in negatives:
            if correct != (not found and not exhausted):
                raise ValueError(f"inconsistent QEMU negative outcome: {row}")
        elif correct and not found:
            raise ValueError(f"missing payload for correct QEMU sample: {row}")
        seen.add(key)
        result.append(row)
    if seen != expected:
        raise ValueError(f"missing QEMU samples: {len(expected - seen)}")
    return result


def summarize(rows: list[dict], cases: list[dict], tick_ns: int):
    results = []
    # Both builds include Tessipher/ZXing. Keep their samples separately visible,
    # but combine the two identical configurations for the summary distributions.
    for case in cases:
        decoders = {}
        for decoder in DECODERS:
            selected = [row for row in rows if row["case"] == case["name"] and row["decoder"] == decoder]
            decoders[decoder] = {
                "correct": all(row["correct"] for row in selected),
                "found": any(row["found"] for row in selected),
                "budget_exhausted": any(row["budget_exhausted"] for row in selected),
                "samples": len(selected),
                "virtual_ns": host.distribution([row["ticks"] * tick_ns for row in selected]),
                "statuses": sorted({row["status"] for row in selected}),
            }
        results.append({"name": case["name"], "negative": case["expected_hex"] is None,
                        "decoders": decoders})
    positives = [case for case in results if not case["negative"]]
    common = [case for case in positives if all(value["correct"] for value in case["decoders"].values())]
    summary = {"common_images": [case["name"] for case in common], "decoders": {}}
    for decoder in DECODERS:
        values = [case["decoders"][decoder]["virtual_ns"]["p50"] for case in common]
        summary["decoders"][decoder] = {
            "correct_positive_images": sum(case["decoders"][decoder]["correct"] for case in positives),
            "positive_images": len(positives),
            "false_positive_images": sum(case["decoders"][decoder]["found"] for case in results if case["negative"]),
            "budget_exhausted_negative_images": [
                case["name"] for case in results if case["negative"] and case["decoders"][decoder]["budget_exhausted"]
            ],
            "common_p50_geomean_virtual_ns": math.exp(sum(map(math.log, values)) / len(values)) if values else None,
        }
    return results, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk-dir", type=Path, required=True, help="extracted hosttools + ARM GNU SDK directory")
    parser.add_argument("--source-dir", type=Path, default=ROOT / "target/decoder-bench-sources")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "target/cortex-bench/run")
    parser.add_argument("--cmake", type=Path, required=True)
    parser.add_argument("--ninja", type=Path, required=True)
    parser.add_argument("--samples", type=int, default=3)
    parser.add_argument("--warmup", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--timeout", type=int, default=600, help="seconds per QEMU process")
    parser.add_argument("--target", choices=TARGETS, action="append")
    parser.add_argument("--case", action="append", help="select default-corpus cases (repeatable)")
    args = parser.parse_args()
    if not 1 <= args.samples <= 1000 or not 0 <= args.warmup <= 1000 or args.jobs < 1 or args.timeout < 1:
        parser.error("invalid samples, warmup, jobs, or timeout")
    for key in ("sdk_dir", "source_dir", "out_dir", "cmake", "ninja"):
        setattr(args, key, getattr(args, key).resolve())
    for name, dependency in host.DEPENDENCIES.items():
        host.verify_source(args.source_dir / name, dependency)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    cases = host.corpus(None)
    if args.case:
        if set(args.case) - {case["name"] for case in cases}:
            parser.error("unknown corpus case")
        cases = [case for case in cases if case["name"] in args.case]
    run_dir = Path(tempfile.mkdtemp(prefix="run-", dir=args.out_dir))
    print(f"Run artifacts: {run_dir}", file=sys.stderr, flush=True)
    corpus_metadata = embed_corpus(cases, run_dir / "generated")
    qemu = args.sdk_dir / "opt/qemu/bin/qemu-system-arm"
    report = {"schema_version": 2, "created_utc": datetime.now(timezone.utc).isoformat(),
              "artifact_directory": run_dir.name,
              "metric": "instruction-derived QEMU virtual ns (-icount shift=0); NOT MCU time or cycles",
              "revision": host.command_output(["git", "rev-parse", "HEAD"]),
              "working_tree": host.command_output(["git", "status", "--short"]),
              "source_sha256": {p.relative_to(SOURCES).as_posix(): sha(p) for p in sorted(SOURCES.rglob('*')) if p.is_file()},
              "runner_sha256": sha(Path(__file__)),
              "cmake": host.command_output([str(args.cmake), "--version"]).splitlines()[0],
              "ninja": host.command_output([str(args.ninja), "--version"]),
              "qemu": host.command_output([str(qemu), "--version"]),
              "compiler": host.command_output([str(args.sdk_dir / "arm-zephyr-eabi/bin/arm-zephyr-eabi-g++"), "--version"]),
              "rustc": host.command_output(["rustc", "-vV"]),
              "dependencies": host.DEPENDENCIES, "corpus": corpus_metadata,
              "settings": {"samples_per_variant": args.samples, "warmup_per_variant": args.warmup,
                           "sampling": "Center", "pixel_budget": 64000000,
                           "segments": 64, "payload_capacity": 7089, "stack_reservation_bytes": 512 * 1024,
                           "guest_ram_bytes": 16 * 1024 * 1024, "memory_usage_measured": False,
                           "zxing_formats_built": "QR family only; other readers disabled",
                           "zxing": {"format": "QRCodeModel2", "max_symbols": 1, "try_harder": True,
                                     "try_rotate": True, "try_invert": True, "try_downscale": True,
                                     "binarizer": "LocalAverage", "is_pure": False},
                           "quirc": {"copy_included": True, "flip_retry": True,
                                     "float_variant": "QUIRC_FLOAT_TYPE=float, QUIRC_USE_TGMATH"}},
              "targets": {}}
    for label in dict.fromkeys(args.target or TARGETS):
        build_dir, metadata = build(args, label, run_dir)
        rows = []
        metadata["binaries"] = {}
        for variant in ("double", "float"):
            binary = build_dir / f"cortex-bench-{variant}"
            command = [str(qemu), "-M", TARGETS[label]["machine"], "-nographic", "-monitor", "none",
                       "-serial", "none", "-semihosting-config", "enable=on,target=native",
                       "-icount", "shift=0,align=off,sleep=off", "-kernel", str(binary)]
            print(f"Measuring {label} / quirc-{variant} ...", file=sys.stderr, flush=True)
            log_path = run_dir / label / f"{variant}.jsonl"
            with log_path.open("wb") as stream:
                output = subprocess.run(command, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT, timeout=args.timeout)
            log = log_path.read_text(encoding="utf-8")
            if output.returncode:
                raise RuntimeError(f"QEMU failed ({output.returncode}): {log[-4000:]}")
            variant_rows = parse_log(log, corpus_metadata, args.samples, variant)
            rows.extend({**row, "variant": variant} for row in variant_rows)
            metadata["binaries"][variant] = {"sha256": sha(binary), "command": command}
        per_case, summary = summarize(rows, corpus_metadata, TARGETS[label]["tick_ns"])
        report["targets"][label] = {"build": metadata, "samples": rows, "cases": per_case, "summary": summary}
        print(label, json.dumps(summary), flush=True)
    destination = args.out_dir / "report.json"
    staged = run_dir / ".report.tmp"
    archived = run_dir / destination.name
    staged.write_text(json.dumps(report, indent=2) + '\n', encoding="utf-8")
    staged.replace(archived)
    shutil.copyfile(archived, staged)
    staged.replace(destination)
    print(f"Report: {destination}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"Cortex benchmark failed: {error}", file=sys.stderr)
        sys.exit(1)
