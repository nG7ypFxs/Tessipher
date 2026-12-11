#!/usr/bin/env python3
"""Regression checks for QEMU report validation; no SDK or emulator required."""
from __future__ import annotations

import copy
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

import cortex_bench as bench


CASES = [
    {"name": "symbol", "expected_hex": "54455354"},
    {"name": "blank", "expected_hex": None},
]


def sample(case, decoder, round_=0, ticks=10):
    negative = case["expected_hex"] is None
    not_found = 17 if decoder.startswith("tessipher-") else -1
    return {"type": "sample", "case": case["name"], "decoder": decoder,
            "round": round_, "ticks": ticks, "status": not_found if negative else 0,
            "found": not negative, "correct": True, "budget_exhausted": False}


def guest_rows(cases=CASES, samples=2, variant="double"):
    decoders = ("tessipher-direct", "tessipher-fast", f"quirc-{variant}", "zxing-cpp")
    return [{"type": "boot"}, {"type": "calibration", "passed": True}] + [
        sample(case, decoder, round_)
        for case in cases for round_ in range(samples) for decoder in decoders
    ] + [{"type": "complete"}]


def encode(rows):
    return "\n".join(map(json.dumps, rows)) + "\n"


class CorpusTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("clang++"), "ARM-targeting clang++ required")
    def test_incbin_preserves_path_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            generated = Path(directory) / 'quote" back\\slash 💠'
            pixels = b"unique embedded pixel data"
            case = {"name": "probe", "width": len(pixels), "height": 1, "pixels": pixels, "expected": None}
            bench.embed_corpus([case], generated)
            output = generated / "corpus.o"
            subprocess.run(["clang++", "--target=armv7m-none-eabi", "-ffreestanding", "-c",
                            generated / "corpus.cpp", "-o", output], check=True)
            self.assertIn(pixels, output.read_bytes())


class ParseLogTests(unittest.TestCase):
    def parse(self, rows, variant="double"):
        return bench.parse_log(encode(rows), CASES, 2, variant)

    def test_valid_log_retains_each_sample_and_accepts_both_builds(self):
        for variant in ("double", "float"):
            with self.subTest(variant=variant):
                rows = guest_rows(variant=variant)
                expected = [row for row in rows if row["type"] == "sample"]
                self.assertEqual(self.parse(rows, variant), expected)

    def test_missing_sample_is_rejected(self):
        rows = guest_rows()
        del rows[2]
        with self.assertRaises(ValueError):
            self.parse(rows)

    def test_duplicate_sample_is_rejected_even_if_total_count_is_unchanged(self):
        rows = guest_rows()
        rows[3] = dict(rows[2])
        with self.assertRaises(ValueError):
            self.parse(rows)

    def test_unknown_case_decoder_and_round_are_rejected(self):
        for field, value in (("case", "not-in-corpus"), ("decoder", "quirc-float"),
                             ("round", -1), ("round", 2)):
            with self.subTest(field=field, value=value):
                rows = guest_rows()
                rows[2][field] = value
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_round_requires_integer_without_bool_or_float_aliases(self):
        # bool and float keys compare equal to 0/1 in Python dictionaries/sets.
        for value in (False, 0.0, "0", None, [], {}):
            with self.subTest(value=value):
                rows = guest_rows()
                rows[2]["round"] = value
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_ticks_require_positive_uint32(self):
        for value in (0, -1, True, 1.0, "10", None, 2**32):
            with self.subTest(value=value):
                rows = guest_rows()
                rows[2]["ticks"] = value
                with self.assertRaises(ValueError):
                    self.parse(rows)
        rows = guest_rows()
        rows[2]["ticks"] = 2**32 - 1
        self.assertEqual(self.parse(rows)[0]["ticks"], 2**32 - 1)

    def test_outcomes_require_bool_bool_and_integer_status(self):
        for field, value in (("found", 1), ("found", "false"), ("correct", 0),
                             ("correct", None), ("budget_exhausted", 1), ("status", False), ("status", 0.0)):
            with self.subTest(field=field, value=value):
                rows = guest_rows()
                rows[2][field] = value
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_missing_sample_field_is_a_validation_error(self):
        for field in ("case", "decoder", "round", "ticks", "status", "found", "correct", "budget_exhausted"):
            with self.subTest(field=field):
                rows = guest_rows()
                del rows[2][field]
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_contradictory_outcomes_are_rejected(self):
        for name, decoder, changes in (
            ("symbol", "tessipher-direct", {"found": False, "status": 17}),
            ("symbol", "tessipher-fast", {"status": 15}),
            ("symbol", "tessipher-fast", {"budget_exhausted": True}),
            ("blank", "tessipher-fast", {"found": True, "status": 0}),
            ("blank", "tessipher-fast", {"status": 15}),
            ("blank", "tessipher-fast", {"budget_exhausted": True, "correct": False}),
            ("blank", "tessipher-fast", {"budget_exhausted": True, "status": 18}),
            ("blank", "quirc-double", {"budget_exhausted": True, "correct": False}),
        ):
            with self.subTest(name=name, decoder=decoder, changes=changes):
                rows = guest_rows()
                next(row for row in rows if row.get("case") == name and row["decoder"] == decoder).update(changes)
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_wrong_payload_and_incomplete_search_are_valid_observations(self):
        rows = guest_rows()
        rows[2]["correct"] = False  # A positive symbol yielded the wrong payload.
        limited = next(row for row in rows if row.get("case") == "blank" and row["decoder"] == "tessipher-fast")
        for status in (14, 15, 16, 18):
            with self.subTest(status=status):
                limited.update(budget_exhausted=True, correct=False, status=status)
                self.assertEqual(self.parse(rows), rows[2:-1])

    def test_boot_calibration_and_completion_are_required_exactly_once(self):
        for kind in ("boot", "calibration", "complete"):
            for operation in ("remove", "duplicate"):
                with self.subTest(kind=kind, operation=operation):
                    rows = guest_rows()
                    selected = next(row for row in rows if row["type"] == kind)
                    if operation == "remove":
                        rows.remove(selected)
                    else:
                        rows.insert(rows.index(selected), dict(selected))
                    with self.assertRaises(ValueError):
                        self.parse(rows)

    def test_calibration_requires_literal_true(self):
        for value in (False, 0, 1, "passed", None):
            with self.subTest(value=value):
                rows = guest_rows()
                rows[1]["passed"] = value
                with self.assertRaises(ValueError):
                    self.parse(rows)

    def test_lifecycle_markers_must_enclose_measurements(self):
        arrangements = []
        rows = guest_rows()
        rows.insert(2, rows.pop())
        arrangements.append(rows)
        rows = guest_rows()
        rows[0], rows[1] = rows[1], rows[0]
        arrangements.append(rows)
        rows = guest_rows()
        rows[1], rows[2] = rows[2], rows[1]
        arrangements.append(rows)
        for rows in arrangements:
            with self.subTest(types=[row["type"] for row in rows]), self.assertRaises(ValueError):
                self.parse(rows)

    def test_malformed_json_is_rejected(self):
        with self.assertRaises(ValueError):
            bench.parse_log(encode(guest_rows()) + '{"type":', CASES, 2, "double")

    def test_non_json_diagnostics_and_non_object_rows_are_rejected(self):
        for extra in ("BENCH_ERROR: CPU fault\n", "[]\n", "null\n"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                bench.parse_log(encode(guest_rows()) + extra, CASES, 2, "double")


def combined_samples(cases, samples=2):
    return [{**row, "variant": variant}
            for variant in ("double", "float")
            for row in guest_rows(cases, samples, variant) if row["type"] == "sample"]


class SummaryTests(unittest.TestCase):
    def test_combines_repeated_builds_with_nearest_rank_quantiles(self):
        rows = combined_samples(CASES)
        selected = [row for row in rows if row["case"] == "symbol" and
                    row["decoder"] == "tessipher-direct"]
        for row, ticks in zip(selected, (100, 2, 10, 4)):
            row["ticks"] = ticks
        results, summary = bench.summarize(rows, CASES, tick_ns=40)
        result = results[0]["decoders"]
        self.assertEqual(result["tessipher-direct"]["samples"], 4)
        self.assertEqual(result["quirc-double"]["samples"], 2)
        self.assertEqual(result["quirc-float"]["samples"], 2)
        self.assertEqual(result["tessipher-direct"]["virtual_ns"],
                         {"count": 4, "min": 80, "p50": 160, "p95": 4000,
                          "p99": 4000, "max": 4000})
        self.assertAlmostEqual(summary["decoders"]["tessipher-direct"]
                               ["common_p50_geomean_virtual_ns"], 160)

    def test_one_failed_sample_excludes_whole_image_from_common_comparison(self):
        cases = [
            {"name": "common-small", "expected_hex": "01"},
            {"name": "common-large", "expected_hex": "02"},
            {"name": "fast-failure", "expected_hex": "03"},
            {"name": "negative", "expected_hex": None},
        ]
        rows = combined_samples(cases)
        for row in rows:
            row["ticks"] = {"common-small": 10, "common-large": 40,
                            "fast-failure": 1, "negative": 1}[row["case"]]
        failed = next(row for row in rows if row["case"] == "fast-failure" and
                      row["decoder"] == "quirc-double")
        failed.update(found=False, correct=False, status=-1)
        false_positive = next(row for row in rows if row["case"] == "negative" and
                              row["decoder"] == "zxing-cpp")
        false_positive.update(found=True, correct=False, status=0)
        _, summary = bench.summarize(rows, cases, tick_ns=50)
        self.assertEqual(summary["common_images"], ["common-small", "common-large"])
        for name, result in summary["decoders"].items():
            self.assertEqual(result["positive_images"], 3)
            self.assertEqual(result["correct_positive_images"], 2 if name == "quirc-double" else 3)
            self.assertEqual(result["false_positive_images"], int(name == "zxing-cpp"))
            self.assertAlmostEqual(result["common_p50_geomean_virtual_ns"], 1000)

    def test_successful_negative_is_never_part_of_common_positive_timing(self):
        rows = combined_samples(CASES)
        for row in rows:
            row["ticks"] = 100 if row["case"] == "symbol" else 1
        _, summary = bench.summarize(rows, CASES, tick_ns=40)
        self.assertEqual(summary["common_images"], ["symbol"])
        for result in summary["decoders"].values():
            self.assertAlmostEqual(result["common_p50_geomean_virtual_ns"], 4000)
            self.assertEqual(result["false_positive_images"], 0)

    def test_budget_limited_negative_search_is_distinct_from_false_positive(self):
        rows = combined_samples(CASES)
        next(row for row in rows if row["case"] == "blank" and row["decoder"] == "tessipher-fast").update(
            budget_exhausted=True, correct=False, status=15
        )
        cases, summary = bench.summarize(rows, CASES, tick_ns=40)
        self.assertFalse(cases[1]["decoders"]["tessipher-fast"]["correct"])
        for decoder, result in summary["decoders"].items():
            self.assertEqual(result["budget_exhausted_negative_images"], ["blank"] if decoder == "tessipher-fast" else [])
            self.assertEqual(result["false_positive_images"], 0)

    def test_no_common_success_has_no_timing_claim(self):
        rows = combined_samples(CASES)
        for row in rows:
            if row["case"] == "symbol" and row["decoder"] == "tessipher-fast":
                row.update(found=False, correct=False, status=-1)
        _, summary = bench.summarize(rows, CASES, tick_ns=40)
        self.assertEqual(summary["common_images"], [])
        for result in summary["decoders"].values():
            self.assertIsNone(result["common_p50_geomean_virtual_ns"])

    def test_missing_decoder_data_is_rejected_instead_of_all_empty_success(self):
        rows = [row for row in combined_samples(CASES) if row["decoder"] != "quirc-float"]
        with self.assertRaises(ValueError):
            bench.summarize(rows, CASES, tick_ns=40)

    def test_summary_preserves_failure_statuses_without_modifying_samples(self):
        rows = combined_samples(CASES)
        selected = [row for row in rows if row["case"] == "symbol" and
                    row["decoder"] == "quirc-float"]
        selected[0].update(found=False, correct=False, status=4)
        original = copy.deepcopy(rows)
        results, _ = bench.summarize(rows, CASES, tick_ns=50)
        self.assertEqual(results[0]["decoders"]["quirc-float"]["statuses"], [0, 4])
        self.assertFalse(results[0]["decoders"]["quirc-float"]["correct"])
        self.assertEqual(rows, original)


class ReportTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.latest = self.root / "report.json"
        self.case = {"name": "symbol", "width": 1, "height": 1, "pixels": b"A", "expected": b"TEST"}
        self.cmake = str(self.root / "custom-cmake")
        self.ninja = str(self.root / "custom-ninja")
        argv = ["cortex_bench.py", "--sdk-dir", str(self.root), "--cmake", self.cmake, "--ninja", self.ninja,
                "--out-dir", str(self.root), "--samples", "1", "--timeout", "1"]
        stack.enter_context(patch.object(bench.sys, "argv", argv))
        stack.enter_context(patch.object(bench.host, "corpus", return_value=[self.case]))
        stack.enter_context(patch.object(bench.host, "verify_source"))
        self.command_output = stack.enter_context(patch.object(bench.host, "command_output", return_value="test"))
        stack.enter_context(patch.object(bench, "build", side_effect=self.build))
        self.run_subprocess = bench.subprocess.run
        self.qemu = stack.enter_context(patch.object(bench.subprocess, "run", side_effect=self.simulate_guest))
        stack.enter_context(redirect_stdout(io.StringIO()))
        stack.enter_context(redirect_stderr(io.StringIO()))
        self.fail_m33 = False
        self.barrier = None

    def build(self, args, label, run_dir):
        if label == "m3" and self.barrier is not None:
            self.barrier.wait(timeout=5)
        if label == "m33-fpu" and self.fail_m33:
            raise RuntimeError("second target failed")
        build_dir = run_dir / label / "build"
        build_dir.mkdir(parents=True)
        pixels = (run_dir / "generated/0.gray").read_bytes()
        for variant in ("double", "float"):
            (build_dir / f"cortex-bench-{variant}").write_bytes(pixels)
        return build_dir, {}

    @staticmethod
    def simulate_guest(command, *, stdout, **kwargs):
        binary = Path(command[-1])
        ticks = binary.read_bytes()[0]
        variant = binary.name.rsplit("-", 1)[1]
        rows = guest_rows(CASES[:1], samples=1, variant=variant)
        for row in rows[2:-1]:
            row["ticks"] = ticks
        stdout.write(encode(rows).encode())
        return bench.subprocess.CompletedProcess(command, 0)

    def check_artifacts(self, report):
        run_dir = self.root / report["artifact_directory"]
        self.assertEqual(json.loads((run_dir / "report.json").read_bytes()), report)
        self.assertEqual(report["corpus"][0]["sha256"], bench.sha(run_dir / "generated/0.gray"))
        self.assertEqual(set(report["targets"]), {"m3", "m33-fpu"})
        for label, target in report["targets"].items():
            for variant, details in target["build"]["binaries"].items():
                binary = Path(details["command"][-1])
                self.assertEqual(binary.parent, run_dir / label / "build")
                self.assertEqual(bench.sha(binary), details["sha256"])
                log = (run_dir / label / f"{variant}.jsonl").read_text()
                parsed = bench.parse_log(log, report["corpus"], 1, variant)
                self.assertEqual([{**row, "variant": variant} for row in parsed],
                                 [row for row in target["samples"] if row["variant"] == variant])

    def test_records_versions_of_selected_build_tools(self):
        versions = {(self.cmake, "--version"): "cmake version 3.31.6\n\nSuite information",
                    (self.ninja, "--version"): "1.11.1"}
        self.command_output.side_effect = lambda command: versions.get(tuple(command), "test")
        bench.main()
        report = json.loads(self.latest.read_bytes())
        self.assertEqual(report["cmake"], "cmake version 3.31.6")
        self.assertEqual(report["ninja"], "1.11.1")

    def test_failed_rerun_and_retry_preserve_previous_report_artifacts(self):
        bench.main()
        original = self.latest.read_bytes()
        previous = json.loads(original)
        self.case["pixels"] = b"B"
        self.fail_m33 = True
        with self.assertRaisesRegex(RuntimeError, "second target failed"):
            bench.main()
        self.assertEqual(self.latest.read_bytes(), original)
        self.check_artifacts(previous)
        self.fail_m33 = False
        bench.main()
        current = json.loads(self.latest.read_bytes())
        self.assertNotEqual(current["artifact_directory"], previous["artifact_directory"])
        self.check_artifacts(current)
        self.check_artifacts(previous)

    def test_concurrent_runs_publish_reports_for_their_own_artifacts(self):
        self.barrier = threading.Barrier(2)
        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(bench.main) for _ in range(2)]
            for future in futures:
                future.result()
        reports = list(self.root.glob("run-*/report.json"))
        self.assertEqual(len(reports), 2)
        self.assertIn(self.latest.read_bytes(), [path.read_bytes() for path in reports])
        for path in reports:
            self.check_artifacts(json.loads(path.read_bytes()))

    def test_timeout_keeps_partial_guest_output(self):
        def timeout(command, **kwargs):
            program = "import sys,time; print('boot',flush=True); print('sample',file=sys.stderr); time.sleep(10)"
            return self.run_subprocess([bench.sys.executable, "-c", program], **kwargs)

        self.qemu.side_effect = timeout
        with self.assertRaises(bench.subprocess.TimeoutExpired):
            bench.main()
        log, = self.root.glob("run-*/m3/double.jsonl")
        self.assertEqual(log.read_text().splitlines(), ["boot", "sample"])
        self.assertFalse(self.latest.exists())


if __name__ == "__main__":
    unittest.main()
