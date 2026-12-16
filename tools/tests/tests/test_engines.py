"""Integration test suite for the pure-Rush AOT airbug-rush multi-framework engine."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "build" / "tests"


def run(args, cwd=ROOT, check=True):
    return subprocess.run(
        [str(BIN), *args],
        cwd=str(cwd),
        text=True,
        capture_output=True,
        check=check,
        timeout=60,
    )


def test_list():
    res = run(["list", "--root", str(ROOT)])
    for name in ("rush", "cargo", "nextest", "pytest", "vitest", "jest", "go", "dotnet", "tap", "custom"):
        assert name in res.stdout, f"missing engine {name} in list output:\n{res.stdout}"
    assert "Detected default engine" in res.stdout
    print("[ok] list")


def test_rush_engine_and_artifacts():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        run_dir = tmp / "run_rush"
        junit = tmp / "junit.xml"
        rep_json = tmp / "report.json"
        rep_html = tmp / "report.html"

        # First pass with --update-snapshots creates baseline snapshot
        res1 = run([
            "--engine", "rush",
            "--root", str(ROOT),
            "--out", str(run_dir),
            "--junit", str(junit),
            "--json", str(rep_json),
            "--html", str(rep_html),
            "--title", "rush-lib-suite",
            "--update-snapshots",
        ])
        assert res1.returncode == 0, res1.stdout + res1.stderr

        # Second pass without --update-snapshots verifies baseline snapshot comparison
        run_dir2 = tmp / "run_rush_verify"
        res2 = run([
            "--engine", "rush",
            "--root", str(ROOT),
            "--out", str(run_dir2),
            "--junit", str(junit),
            "--json", str(rep_json),
            "--html", str(rep_html),
        ])
        assert res2.returncode == 0, res2.stdout + res2.stderr
        assert "[PASS] [rush]" in res2.stdout
        assert "[BENCH] sum_1k" in res2.stdout

        manifest = json.loads((run_dir2 / "manifest.json").read_text())
        assert manifest["schema"] == "airbug.run/1"
        assert manifest["runner"] == "rush"
        progress = json.loads((run_dir2 / "progress.json").read_text())
        assert progress["state"] == "passed"

        report = json.loads(rep_json.read_text())
        assert report["schema"] == "airbug.test-report/1"
        assert report["totals"]["passed"] == 9
        assert report["totals"]["failed"] == 0
        assert report["totals"]["ignored"] == 1
        assert len(report["benchmarks"]) == 1
        assert report["benchmarks"][0]["name"] == "sum_1k"
        assert report["tests"][0]["meta"]["epic"] == "TestOps"
        assert len(report["tests"][0]["steps"]) >= 2

        tree = ET.fromstring(junit.read_text())
        assert int(tree.attrib["tests"]) == 10
        assert int(tree.attrib["failures"]) == 0
        assert int(tree.attrib["skipped"]) == 1
        assert "airbug-rush" in rep_html.read_text()

        # Filter & tag test
        run_flt = tmp / "run_filter"
        res_flt = run([
            "--engine", "rush",
            "--root", str(ROOT),
            "--out", str(run_flt),
            "--filter", "virtual_clock",
            "--tag", "unit",
        ])
        assert res_flt.returncode == 0
        rep_flt = json.loads((run_flt / "report.json").read_text())
        assert rep_flt["totals"]["total"] == 1
        assert rep_flt["tests"][0]["name"] == "virtual_clock"
    print("[ok] rush engine + snapshots + filter/tag + artifacts")


def test_tap_flaky_and_defect_classification():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        marker = tmp / "attempt.txt"
        script = tmp / "tap_flaky.sh"
        script.write_text(f"""#!/bin/sh
echo "TAP version 14"
echo "1..3"
echo "ok 1 - stable_case"
echo "ok 2 - skip_case # SKIP pending hardware"
if [ ! -f "{marker}" ]; then
  touch "{marker}"
  echo "not ok 3 - flaky_case"
  echo "  # connection timeout on first attempt"
  exit 1
fi
echo "ok 3 - flaky_case"
exit 0
""")
        script.chmod(0o755)

        run_dir = tmp / "run_flaky"
        res = run([
            "--engine", "tap",
            "--root", str(tmp),
            "--cmd", str(script),
            "--retries", "1",
            "--out", str(run_dir),
        ])
        assert res.returncode == 0, res.stdout + res.stderr
        assert "[FLKY] [tap]" in res.stdout
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["flaky"] == 1
        assert rep["totals"]["failed"] == 0
        flaky_case = [t for t in rep["tests"] if t["name"] == "flaky_case"][0]
        assert flaky_case["defect"]["category"] == "flaky"

        # Persistent failure classified as product_bug / test_bug
        bad_script = tmp / "tap_fail.sh"
        bad_script.write_text("""#!/bin/sh
echo "1..2"
echo "not ok 1 - bad_mock"
echo "  # [mock] sequence 'checkout' mismatch"
echo "not ok 2 - bad_assert"
echo "  # assertion failed: got 1 want 2"
exit 1
""")
        bad_script.chmod(0o755)
        run_bad = tmp / "run_bad"
        res_bad = run([
            "--engine", "tap",
            "--root", str(tmp),
            "--cmd", str(bad_script),
            "--out", str(run_bad),
        ], check=False)
        assert res_bad.returncode != 0
        rep_bad = json.loads((run_bad / "report.json").read_text())
        by_name = {t["name"]: t for t in rep_bad["tests"]}
        assert by_name["bad_mock"]["defect"]["category"] == "test_bug"
        assert by_name["bad_assert"]["defect"]["category"] == "product_bug"
    print("[ok] tap flaky retry + defect classification")


def test_cargo_and_multi_engine():
    rush_bench_rust = Path("/Users/themoretheless/Documents/Sources/rush/bench/rust")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        if shutil.which("cargo") and rush_bench_rust.is_dir():
            run_cargo = tmp / "run_cargo"
            res = run([
                "--engine", "cargo",
                "--root", str(rush_bench_rust),
                "--filter", "bytes",
                "--out", str(run_cargo),
            ])
            assert res.returncode == 0, res.stdout + res.stderr
            rep = json.loads((run_cargo / "report.json").read_text())
            assert rep["totals"]["passed"] >= 5
            assert any(t["engine"] == "cargo" for t in rep["tests"])
            print("[ok] cargo engine (real bytes suite)")

        # Combined multi-engine run: rush + tap
        tap_ok = tmp / "ok.sh"
        tap_ok.write_text("#!/bin/sh\necho '1..1'\necho 'ok 1 - tap_probe'\n")
        tap_ok.chmod(0o755)
        run_multi = tmp / "run_multi"
        res_m = run([
            "--engines", "rush,tap",
            "--root", str(ROOT),
            "--cmd", str(tap_ok),
            "--out", str(run_multi),
        ])
        assert res_m.returncode == 0, res_m.stdout + res_m.stderr
        rep_m = json.loads((run_multi / "report.json").read_text())
        engines_seen = {t["engine"] for t in rep_m["tests"]}
        assert "rush" in engines_seen and "tap" in engines_seen
    print("[ok] multi-engine (--engines rush,tap)")


def test_init_and_plugins_cli():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        res_init = run(["init", "--root", str(tmp)])
        assert res_init.returncode == 0, res_init.stdout + res_init.stderr
        cfg_file = tmp / "airbug.toml"
        assert cfg_file.is_file()
        assert "[profile.ci]" in cfg_file.read_text()

        res_plg = run(["plugins", "--root", str(tmp)])
        assert res_plg.returncode == 0, res_plg.stdout + res_plg.stderr
        assert "airbug.toml" in res_plg.stdout
        assert "ci" in res_plg.stdout

        res_lst = run(["list", "--root", str(tmp)])
        assert res_lst.returncode == 0
    print("[ok] init + plugins + list")


def test_custom_engine_plugin_and_autodetect():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        pdir = tmp / ".airbug" / "plugins"
        pdir.mkdir(parents=True)
        (tmp / "myfw.marker").write_text("1\n")

        runner = tmp / "myfw_run.sh"
        runner.write_text("""#!/bin/sh
echo "1..2"
if [ "$MY_ENV" = "ok" ] && [ "$1" = "--only" ] && [ "$2" = "fast" ]; then
  echo "ok 1 - myfw_fast_env"
  echo "ok 2 - myfw_second # SKIP only fast"
  exit 0
fi
echo "not ok 1 - env_or_filter_mismatch"
exit 1
""")
        runner.chmod(0o755)

        (pdir / "myfw.toml").write_text(f"""[engine.myfw]
desc = "Custom drop-in test framework"
bin = "sh"
detect_file = "myfw.marker"
cmd = "{runner}"
parser = "tap"
filter_flag = "--only"
env = "MY_ENV=ok"
""")

        lst = run(["list", "--root", str(tmp)])
        assert "Detected default engine" in lst.stdout
        assert "myfw" in lst.stdout

        run_dir = tmp / "run_myfw"
        res = run([
            "--engine", "auto",
            "--root", str(tmp),
            "--filter", "fast",
            "--out", str(run_dir),
        ])
        assert res.returncode == 0, res.stdout + res.stderr
        assert "[PASS] [myfw]" in res.stdout
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["engines"] == "myfw"
        assert rep["totals"]["passed"] == 1
        assert rep["totals"]["ignored"] == 1
    print("[ok] custom engine plugin + auto-detect + env + filter_flag")


def test_junit_input_parser_and_external_parser_plugin():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)

        # 1) Inline JUnit XML stdout via --parser junit
        xml_inline = (
            '<?xml version="1.0"?>'
            '<testsuite name="api" tests="3">'
            '<testcase classname="ApiSuite" name="get_ok" time="0.012"/>'
            '<testcase classname="ApiSuite" name="post_fail" time="0.025">'
            '<failure message="status 500">traceback line</failure></testcase>'
            '<testcase classname="ApiSuite" name="old_skip" time="0.001">'
            '<skipped message="deprecated"/></testcase>'
            '</testsuite>'
        )
        emit_xml = tmp / "emit_xml.sh"
        emit_xml.write_text(f"#!/bin/sh\ncat <<'EOF'\n{xml_inline}\nEOF\nexit 1\n")
        emit_xml.chmod(0o755)

        r1_dir = tmp / "run_junit_inline"
        r1 = run([
            "--engine", "custom",
            "--root", str(tmp),
            "--cmd", str(emit_xml),
            "--parser", "junit",
            "--out", str(r1_dir),
        ], check=False)
        assert r1.returncode != 0
        rep1 = json.loads((r1_dir / "report.json").read_text())
        assert rep1["totals"]["passed"] == 1
        assert rep1["totals"]["failed"] == 1
        assert rep1["totals"]["ignored"] == 1

        # 2) junit_file + external parser plugin cmd:...
        parser_py = tmp / "prop_parser.py"
        parser_py.write_text("""import sys
for line in sys.stdin:
    line = line.strip()
    if line.startswith("OK "):
        name = line[3:]
        print(f"@@AIRBUG|TEST_START|CustomSuite|{name}||||normal|")
        print(f"@@AIRBUG|TEST_END|CustomSuite|{name}|pass|1200|")
    elif line.startswith("ERR "):
        parts = line[4:].split(":", 1)
        name = parts[0].strip()
        msg = parts[1].strip() if len(parts) > 1 else "failed"
        print(f"@@AIRBUG|TEST_START|CustomSuite|{name}||||normal|")
        print(f"@@AIRBUG|TEST_END|CustomSuite|{name}|fail|2500|{msg}")
""")

        prop_sh = tmp / "prop_run.sh"
        prop_sh.write_text("#!/bin/sh\necho 'OK case_alpha'\necho 'ERR case_beta: timeout reached'\nexit 1\n")
        prop_sh.chmod(0o755)

        jf_sh = tmp / "jf_run.sh"
        jf_sh.write_text(f"#!/bin/sh\ncat <<'EOF' > out.xml\n{xml_inline}\nEOF\nexit 1\n")
        jf_sh.chmod(0o755)

        cfg = tmp / "ext.toml"
        cfg.write_text(f"""[engine.my_custom]
cmd = "{prop_sh}"
parser = "cmd:python3 {parser_py}"

[engine.jf_eng]
cmd = "{jf_sh}"
junit_file = "out.xml"
""")

        r2_dir = tmp / "run_ext_parser"
        r2 = run([
            "--engine", "my_custom",
            "--root", str(tmp),
            "--config", str(cfg),
            "--out", str(r2_dir),
        ], check=False)
        assert r2.returncode != 0
        assert "[PASS] [my_custom] CustomSuite::case_alpha" in r2.stdout
        assert "[FAIL] [my_custom] CustomSuite::case_beta" in r2.stdout

        r3_dir = tmp / "run_jf"
        run([
            "--engine", "jf_eng",
            "--root", str(tmp),
            "--config", str(cfg),
            "--out", str(r3_dir),
        ], check=False)
        rep3 = json.loads((r3_dir / "report.json").read_text())
        assert rep3["totals"]["total"] == 3
        assert rep3["totals"]["passed"] == 1
    print("[ok] junit input parser + junit_file + external parser plugin")


def test_profiles_hooks_custom_defects_and_reporters():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        trace_file = tmp / "hooks.trace"
        cli_rep_out = tmp / "cli_rep.txt"

        target_sh = tmp / "svc_test.sh"
        target_sh.write_text("""#!/bin/sh
echo "1..2"
if [ "$CLI_TOKEN" != "xyz" ]; then
  echo "not ok 1 - token_check"
  exit 1
fi
echo "ok 1 - token_check"
echo "not ok 2 - api_call"
echo "  # upstream 429 Too Many Requests from gateway"
exit 1
""")
        target_sh.chmod(0o755)

        cli_rep = tmp / "cli_reporter.sh"
        cli_rep.write_text(f"""#!/bin/sh
echo "rep:$AIRBUG_PASSED/$AIRBUG_TOTAL:$1" > "{cli_rep_out}"
""")
        cli_rep.chmod(0o755)

        (tmp / "airbug.toml").write_text(f"""[airbug]
title = "configured-title"

[hooks]
before_run = "echo before_run >> {trace_file}"
after_run = "echo after_run >> {trace_file}"
before_engine = "echo before_engine:{{engine}} >> {trace_file}"
after_engine = "echo after_engine:{{engine}} >> {trace_file}"

[defect.rate_limit]
category = "infrastructure"
rule = "rate_limit_429"
contains = "429 Too Many Requests"

[reporter.summary]
enabled = true
cmd = "echo 'md:{{passed}}/{{total}}:{{failed}}' > {{run_dir}}/summary.md"

[profile.ci]
engines = "tap"
title = "ci-profile-title"
""")

        run_dir = tmp / "run_prof"
        res = run([
            "--root", str(tmp),
            "--profile", "ci",
            "--cmd", str(target_sh),
            "--env", "CLI_TOKEN=xyz",
            "--reporter", str(cli_rep),
            "--out", str(run_dir),
        ], check=False)
        assert res.returncode != 0

        # Verify hooks fired in exact order
        hooks_lines = trace_file.read_text().strip().splitlines()
        assert hooks_lines == [
            "before_run",
            "before_engine:tap",
            "after_engine:tap",
            "after_run",
        ], hooks_lines

        # Verify custom defect classification + profile title
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["passed"] == 1
        assert rep["totals"]["failed"] == 1
        api_case = [t for t in rep["tests"] if t["name"] == "api_call"][0]
        assert api_case["defect"]["category"] == "infrastructure"
        assert api_case["defect"]["rule"] == "rate_limit_429"
        manifest = json.loads((run_dir / "manifest.json").read_text())
        assert manifest["title"] == "ci-profile-title"

        # Verify both config reporter and CLI script reporter executed
        assert (run_dir / "summary.md").read_text().strip() == "md:1/2:1"
        assert f"rep:1/2:{run_dir / 'report.json'}" == cli_rep_out.read_text().strip()
    print("[ok] profiles + hooks + custom defect rules + custom reporters")


def test_bench_engine_baselines_and_gate():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)

        # 1) Native Rush benchmark runner + save baseline
        bench_file = ROOT / "benches" / "bench_sample.r"
        assert bench_file.is_file()
        run_rush = tmp / "bench_rush"
        # Copy sample bench into temp root so baseline stays isolated in tmp
        bdir = tmp / "benches"
        bdir.mkdir()
        (bdir / "bench_sample.r").write_text(bench_file.read_text())

        res1 = run([
            "bench",
            "--engine", "rush",
            "--root", str(tmp),
            "--runs", "5",
            "--save-baseline", "v1",
            "--out", str(run_rush),
        ])
        assert res1.returncode == 0, res1.stdout + res1.stderr
        man1 = json.loads((run_rush / "manifest.json").read_text())
        assert man1["kind"] == "bench"
        assert man1["runner"] == "rush"
        rep1 = json.loads((run_rush / "report.json").read_text())
        assert len(rep1["benchmarks"]) == 2
        names1 = {b["name"] for b in rep1["benchmarks"]}
        assert "sum_loop_1k" in names1 and "xor_mix_512" in names1
        base_file = tmp / ".airbug" / "baselines" / "v1.json"
        assert base_file.is_file()

        # 2) Native shell command benchmarker (--engine shell)
        run_sh = tmp / "bench_shell"
        res_sh = run([
            "bench",
            "--engine", "shell",
            "--root", str(tmp),
            "--cmd", "true",
            "--warmup", "1",
            "--runs", "4",
            "--out", str(run_sh),
        ])
        assert res_sh.returncode == 0, res_sh.stdout + res_sh.stderr
        rep_sh = json.loads((run_sh / "report.json").read_text())
        assert len(rep_sh["benchmarks"]) == 1
        assert rep_sh["benchmarks"][0]["median_ns"] > 0
        assert rep_sh["benchmarks"][0]["ops_per_sec"] > 0

        # 3) Regression gate failure vs fast synthetic baseline, and pass vs slow baseline
        fast_base = tmp / "fast_base.json"
        fast_base.write_text(json.dumps({
            "schema": "airbug.baseline/1",
            "benchmarks": [
                {"name": "true", "median_ns": 1.0},
            ],
        }))
        run_fail_gate = tmp / "bench_gate_fail"
        res_fg = run([
            "bench",
            "--engine", "shell",
            "--root", str(tmp),
            "--cmd", "true",
            "--warmup", "1",
            "--runs", "3",
            "--compare", str(fast_base),
            "--gate", "5.0",
            "--out", str(run_fail_gate),
        ], check=False)
        assert res_fg.returncode == 1, res_fg.stdout + res_fg.stderr
        assert "[REGRESSED]" in res_fg.stdout
        rep_fg = json.loads((run_fail_gate / "report.json").read_text())
        assert rep_fg["benchmarks"][0]["regressed"] == 1
        assert rep_fg["benchmarks"][0]["delta_pct"] > 5.0

        slow_base = tmp / "slow_base.json"
        slow_base.write_text(json.dumps({
            "schema": "airbug.baseline/1",
            "benchmarks": [
                {"name": "true", "median_ns": 999999999.0},
            ],
        }))
        run_ok_gate = tmp / "bench_gate_ok"
        res_og = run([
            "bench",
            "--engine", "shell",
            "--root", str(tmp),
            "--cmd", "true",
            "--warmup", "1",
            "--runs", "3",
            "--compare", str(slow_base),
            "--gate", "5.0",
            "--out", str(run_ok_gate),
        ])
        assert res_og.returncode == 0, res_og.stdout + res_og.stderr
        rep_og = json.loads((run_ok_gate / "report.json").read_text())
        assert rep_og["benchmarks"][0]["regressed"] == 0
        assert rep_og["benchmarks"][0]["delta_pct"] < 0.0

        # 4) External bench parser (cargo bench + go bench + criterion formats)
        ext_bench = tmp / "ext_bench.sh"
        ext_bench.write_text("""#!/bin/sh
echo "test bench_parse_bytes ... bench:       1,250 ns/iter (+/- 12)"
echo "BenchmarkTokenize-8   1000000   42.5 ns/op   0 B/op"
echo "crit_sum                time:   [10.0 ns 11.0 ns 12.0 ns]"
""")
        ext_bench.chmod(0o755)
        run_ext = tmp / "bench_ext"
        res_ext = run([
            "bench",
            "--engine", "custom",
            "--root", str(tmp),
            "--cmd", str(ext_bench),
            "--parser", "bench",
            "--out", str(run_ext),
        ])
        assert res_ext.returncode == 0, res_ext.stdout + res_ext.stderr
        rep_ext = json.loads((run_ext / "report.json").read_text())
        by_b = {b["name"]: b for b in rep_ext["benchmarks"]}
        assert abs(by_b["bench_parse_bytes"]["median_ns"] - 1250.0) < 0.1
        assert abs(by_b["BenchmarkTokenize-8"]["median_ns"] - 42.5) < 0.1
        assert abs(by_b["crit_sum"]["median_ns"] - 11.0) < 0.1
    print("[ok] bench engine (rush + shell + baselines + gate + external parsers)")


def test_bdn_statistics_ratios_and_exporters():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bdir = tmp / "benches"
        bdir.mkdir()
        (bdir / "bench_sample.r").write_text((ROOT / "benches" / "bench_sample.r").read_text())

        run_dir = tmp / "bench_bdn"
        md_out = tmp / "bdn.md"
        csv_out = tmp / "bdn.csv"
        res = run([
            "bench",
            "--engine", "rush",
            "--root", str(tmp),
            "--job", "short",
            "--outliers", "remove-upper",
            "--md", str(md_out),
            "--csv", str(csv_out),
            "--out", str(run_dir),
        ])
        assert res.returncode == 0, res.stdout + res.stderr

        # BDN Markdown table in stdout, run_dir/benchmarks.md, and --md file
        header = "| Method | Params | Mean | Error | StdDev | Median | P95 | Ratio | Rank | Allocated |"
        assert header in res.stdout, res.stdout
        md_text = md_out.read_text()
        assert header in md_text
        assert (run_dir / "benchmarks.md").read_text() == md_text
        assert "N=1000" in md_text
        assert "64 B" in md_text

        # CSV exporter
        csv_lines = csv_out.read_text().strip().splitlines()
        assert csv_lines[0].startswith("Suite,Method,Params,Category,Mean_ns,Error_ns,StdDev_ns,")
        assert len(csv_lines) == 3

        # JSON stats: error, quartiles, p95, p99, ratio, rank, alloc_bytes
        rep = json.loads((run_dir / "report.json").read_text())
        by_b = {b["name"]: b for b in rep["benchmarks"]}
        s1 = by_b["sum_loop_1k"]
        s2 = by_b["xor_mix_512"]
        assert s1["is_baseline"] == 1
        assert abs(s1["ratio"] - 1.0) < 0.01
        assert s2["ratio"] > 0.0
        assert s1["rank"] in (1, 2) and s2["rank"] in (1, 2)
        assert s1["alloc_bytes"] == 0 and s2["alloc_bytes"] == 64
        assert s1["samples"] >= 3 and s1["p95_ns"] >= s1["median_ns"] - 0.01
        assert s1["p99_ns"] >= s1["p95_ns"] - 0.01

        # Go -benchmem B/op parsing
        go_sh = tmp / "go_mem.sh"
        go_sh.write_text("#!/bin/sh\necho 'BenchmarkAlloc-8\t100000\t120.5 ns/op\t256 B/op\t2 allocs/op'\n")
        go_sh.chmod(0o755)
        run_go = tmp / "bench_go_mem"
        res_go = run([
            "bench",
            "--engine", "custom",
            "--root", str(tmp),
            "--cmd", str(go_sh),
            "--parser", "go-bench",
            "--out", str(run_go),
        ])
        assert res_go.returncode == 0
        rep_go = json.loads((run_go / "report.json").read_text())
        assert rep_go["benchmarks"][0]["alloc_bytes"] == 256
    print("[ok] BDN statistics, ratios/ranks, MemoryDiagnoser & MD/CSV exporters")


def test_otel_and_rush_hub_dashboard():
    import socket
    import time
    import urllib.request

    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "test_otel_smoke.r").write_text("""fn run_otel_smoke() -> int {
  mut s = ab_suite("otel_smoke")
  if ab_test(s, "emit_telemetry") {
    let sp = ab_span_start(s, "db_query")
    ab_log(s, "INFO", "executing sample query")
    ab_metric(s, "custom.latency_ms", 12.5, "ms")
    ab_ok(s, "ok", 1)
    ab_span_end(s, sp, 1)
    ab_end(s)
  }
  return ab_finish(s)
}
run_otel_smoke()
""")

        # 1) Offline OTLP JSON generation
        run_off = tmp / "run_off"
        res_off = run(["--engine", "rush", "--root", str(tmp), "--out", str(run_off)])
        assert res_off.returncode == 0, res_off.stdout + res_off.stderr
        tr_json = json.loads((run_off / "otel-traces.json").read_text())
        mt_json = json.loads((run_off / "otel-metrics.json").read_text())
        lg_json = json.loads((run_off / "otel-logs.json").read_text())
        spans = tr_json["resourceSpans"][0]["scopeSpans"][0]["spans"]
        assert any(sp["name"] == "db_query" for sp in spans)
        metrics = mt_json["resourceMetrics"][0]["scopeMetrics"][0]["metrics"]
        assert any(m["name"] == "custom.latency_ms" for m in metrics)
        assert any(m["name"] == "airbug.tests.passed" for m in metrics)
        logs = lg_json["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
        assert any("executing sample query" in lr["body"]["stringValue"] for lr in logs)

        # 2) Live Debug Rush Hub (`dev` / `hub`) + service/desktop orchestration + URL + OTLP + History
        bdir = tmp / "benches"
        bdir.mkdir()
        (bdir / "bench_sample.r").write_text((ROOT / "benches" / "bench_sample.r").read_text())

        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]

        (tmp / "airbug.toml").write_text("""[service.worker]
cmd = "python3 -c 'import os, time; print(\"worker_ready\", os.environ.get(\"OTEL_SERVICE_NAME\"), os.environ.get(\"MY_SVC_FLAG\"), os.environ.get(\"AIRBUG_DEBUG\"), os.environ.get(\"AIRBUG_RESOURCE_KIND\"), flush=True); time.sleep(30)'"
port = "9091"
url = "http://127.0.0.1:9091"
env = "MY_SVC_FLAG=yes"

[app.gui]
cmd = "python3 -c 'import os, time; print(\"gui_ready\", os.environ.get(\"AIRBUG_RESOURCE_KIND\"), os.environ.get(\"AIRBUG_DEBUG\"), flush=True); time.sleep(30)'"
depends_on = "worker"

[cli.migrate]
cmd = "python3 -c 'import os; print(\"cli_migrated_ok\", os.environ.get(\"AIRBUG_RESOURCE_KIND\"), flush=True)'"
autostart = false
""")

        proc = subprocess.Popen(
            [str(BIN), "dev", "--port", str(port), "--root", str(tmp)],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        try:
            base_url = f"http://127.0.0.1:{port}"
            ready = False
            for _ in range(40):
                try:
                    with urllib.request.urlopen(f"{base_url}/api/health", timeout=0.5) as resp:
                        if resp.status == 200:
                            hl = json.loads(resp.read().decode("utf-8"))
                            assert hl.get("debug") == 1, hl
                            ready = True
                            break
                except Exception:
                    time.sleep(0.1)
            assert ready, "Rush Hub did not become ready in time"

            # Wait briefly for worker stdout log to stream
            time.sleep(0.3)

            res_live = run([
                "run",
                "--engine", "rush",
                "--root", str(tmp),
                "--otlp-endpoint", base_url,
            ])
            assert res_live.returncode == 0, res_live.stdout + res_live.stderr

            res_bench = run([
                "bench",
                "--engine", "rush",
                "--root", str(tmp),
                "--runs", "3",
                "--warmup", "1",
                "--otlp-endpoint", base_url,
            ])
            assert res_bench.returncode == 0, res_bench.stdout + res_bench.stderr

            with urllib.request.urlopen(f"{base_url}/", timeout=2) as r_ui:
                ui_html = r_ui.read().decode("utf-8")
                assert "Rush Hub" in ui_html
                assert "Test History" in ui_html
                assert "Bench History" in ui_html
                assert "Test Manager" in ui_html
            with urllib.request.urlopen(f"{base_url}/api/runs/latest", timeout=2) as r_lat:
                lat = json.loads(r_lat.read().decode("utf-8"))
                assert any(t["name"] == "emit_telemetry" for t in lat["tests"]), lat
            with urllib.request.urlopen(f"{base_url}/api/resources", timeout=2) as r_res:
                resources = json.loads(r_res.read().decode("utf-8"))
                assert any(
                    r["name"] == "worker" and r["kind"] == "service" and r["state"] == "Running" and r["url"] == "http://127.0.0.1:9091"
                    for r in resources
                ), resources
                assert any(
                    r["name"] == "gui" and r["kind"] == "desktop" and r["state"] == "Running"
                    for r in resources
                ), resources
                assert any(
                    r["name"] == "migrate" and r["kind"] == "cli" and r["state"] == "Stopped"
                    for r in resources
                ), resources

            req_cli = urllib.request.Request(f"{base_url}/api/resources/migrate/start", data=b"", method="POST")
            with urllib.request.urlopen(req_cli, timeout=2) as r_cli:
                assert json.loads(r_cli.read().decode("utf-8")).get("status") == "ok"
            time.sleep(0.3)

            with urllib.request.urlopen(f"{base_url}/api/traces", timeout=2) as r_tr:
                live_spans = json.loads(r_tr.read().decode("utf-8"))
                assert any(sp["name"] == "db_query" for sp in live_spans), live_spans
            with urllib.request.urlopen(f"{base_url}/api/metrics", timeout=2) as r_mt:
                live_mt = json.loads(r_mt.read().decode("utf-8"))
                assert any(m["name"] == "custom.latency_ms" for m in live_mt), live_mt
            with urllib.request.urlopen(f"{base_url}/api/logs", timeout=2) as r_lg:
                live_lg = json.loads(r_lg.read().decode("utf-8"))
                assert any("executing sample query" in l["body"] for l in live_lg), live_lg
                assert any("worker_ready worker yes 1 service" in l["body"] for l in live_lg), live_lg
                assert any("gui_ready desktop 1" in l["body"] for l in live_lg), live_lg
                assert any("cli_migrated_ok cli" in l["body"] for l in live_lg), live_lg
            with urllib.request.urlopen(f"{base_url}/api/history/tests", timeout=2) as r_ht:
                test_hist = json.loads(r_ht.read().decode("utf-8"))
                assert len(test_hist) >= 1 and test_hist[0]["passed"] == 1, test_hist
            with urllib.request.urlopen(f"{base_url}/api/history/benches", timeout=2) as r_hb:
                bench_hist = json.loads(r_hb.read().decode("utf-8"))
                assert len(bench_hist) >= 1 and any(b["name"] == "sum_loop_1k" for b in bench_hist[0]["benchmarks"]), bench_hist

            req_act = urllib.request.Request(f"{base_url}/api/actions/run-tests", data=b"", method="POST")
            with urllib.request.urlopen(req_act, timeout=2) as r_act:
                act_res = json.loads(r_act.read().decode("utf-8"))
                assert act_res.get("status") in ("started", "busy"), act_res
            time.sleep(0.5)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
    print("[ok] OpenTelemetry (logs/traces/metrics + OTLP) & local Debug Rush Hub")


def test_use_airbug_native_module():
    rush_asm = Path("/Users/themoretheless/Documents/Sources/rush/build/rush")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        tfile = tdir / "test_native_mod.r"
        tfile.write_text("""use airbug

fn run_native_std_test() -> int {
  mut s = ab_suite("native_std_module")
  if ab_test(s, "use_airbug_works") {
    ab_eq(s, "sum", 2 + 2, 4)
    ab_str_eq(s, "hello", "rush", "rush")
    ab_end(s)
  }
  return ab_finish(s)
}

run_native_std_test()
""")
        # 1) Direct execution via rush-asm --io without airbug-rush prepending
        res_direct = subprocess.run(
            [str(rush_asm), "--io", str(tfile)],
            cwd=str(tmp),
            text=True,
            capture_output=True,
            check=True,
            timeout=30,
        )
        assert "@@AIRBUG|TEST_END|native_std_module|use_airbug_works|pass|" in res_direct.stdout

        # 2) Orchestrated execution via airbug-rush --engine rush
        run_dir = tmp / "run_native"
        res_ab = run(["--engine", "rush", "--root", str(tmp), "--out", str(run_dir)])
        assert res_ab.returncode == 0, res_ab.stdout + res_ab.stderr
        assert "[PASS] [rush] native_std_module::use_airbug_works" in res_ab.stdout
    print("[ok] native Rush compiler module (`use airbug`)")


def test_bracket_test_bench_and_group_attributes():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        sdir = tmp / "src"
        sdir.mkdir()
        (sdir / "math_ops.r").write_text("""[group("arith")]
[test]
fn add_works(mut s: AbSuite) {
  ab_eq(s, "add", 10 + 5, 15)
}

[test(skip)]
fn skipped_case() {
  let x = 1
}

[test(group="edge", tag="fast")]
fn edge_case() {
  let y = 2 + 2
}

[group("perf_sum")]
[bench(baseline)]
fn sum_fast() -> int {
  mut acc = 0
  for i in irange(0, 100) { acc += i }
  return acc
}

[bench(iters=50, alloc=32, params="N=500")]
fn sum_alt() -> int {
  mut acc = 0
  for i in irange(0, 100) { acc += (i ^ 1) }
  return acc
}
""")

        # 1) Auto-discover src/*.r tests by [test] attribute & groups
        run_t = tmp / "run_attr_t"
        res_t = run(["--root", str(tmp), "--out", str(run_t)])
        assert res_t.returncode == 0, res_t.stdout + res_t.stderr
        assert "[PASS] [rush] arith::add_works" in res_t.stdout
        assert "[SKIP] [rush] arith::skipped_case" in res_t.stdout
        assert "[PASS] [rush] edge::edge_case" in res_t.stdout

        # Filter by per-test tag="fast"
        run_tag = tmp / "run_attr_tag"
        res_tag = run(["--root", str(tmp), "--tag", "fast", "--out", str(run_tag)])
        assert res_tag.returncode == 0
        rep_tag = json.loads((run_tag / "report.json").read_text())
        assert rep_tag["totals"]["total"] == 1
        assert rep_tag["tests"][0]["name"] == "edge_case"

        # 2) Auto-discover src/*.r benchmarks by [bench] attribute & [group]
        run_b = tmp / "run_attr_b"
        res_b = run(["bench", "--root", str(tmp), "--job", "short", "--out", str(run_b)])
        assert res_b.returncode == 0, res_b.stdout + res_b.stderr
        rep_b = json.loads((run_b / "report.json").read_text())
        by_b = {b["name"]: b for b in rep_b["benchmarks"]}
        assert by_b["sum_fast"]["suite"] == "perf_sum"
        assert by_b["sum_fast"]["is_baseline"] == 1
        assert abs(by_b["sum_fast"]["ratio"] - 1.0) < 0.01
        assert by_b["sum_alt"]["suite"] == "perf_sum"
        assert by_b["sum_alt"]["alloc_bytes"] == 32
        assert by_b["sum_alt"]["params"] == "N=500"
    print("[ok] [test], [bench], and [group] attributes")


def test_group_lifecycle_hooks():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        sdir = tmp / "src"
        sdir.mkdir()
        trace_t = tmp / "test_lifecycle.trace"
        trace_b = tmp / "bench_lifecycle.trace"

        (sdir / "db_suite.r").write_text(f"""fn _log_ev(path: str, ev: str) {{
  let fd = io_open(path, 5)
  if fd >= 0 {{
    io_seek(fd, 0, 2)
    mut b = _ab_buf(len(ev) + 2)
    _ab_add(b, ev)
    _ab_byte(b, 10)
    io_write(fd, b.data, 0, b.n)
    io_close(fd)
  }}
}}

[group("db")]
[before_all]
fn db_init() {{
  _log_ev("{trace_t}", "before_all")
}}

[before_each]
fn db_tx_start() {{
  _log_ev("{trace_t}", "before_each")
}}

[test]
fn t_insert(mut s: AbSuite) {{
  _log_ev("{trace_t}", "test1")
  ab_ok(s, "ok", 1)
}}

[test]
fn t_query(mut s: AbSuite) {{
  _log_ev("{trace_t}", "test2")
  ab_ok(s, "ok", 1)
}}

[after_each]
fn db_tx_rollback() {{
  _log_ev("{trace_t}", "after_each")
}}

[after_all]
fn db_cleanup() {{
  _log_ev("{trace_t}", "after_all")
}}

[group("perf")]
[before_all]
fn perf_init() {{
  _log_ev("{trace_b}", "b_before_all")
}}

[before_each]
fn perf_iter_setup() {{
  _log_ev("{trace_b}", "b_before_each")
}}

[bench(iters=5)]
fn perf_work() -> int {{
  mut x = 0
  for i in irange(0, 20) {{ x += i }}
  return x
}}

[after_each]
fn perf_iter_clean() {{
  _log_ev("{trace_b}", "b_after_each")
}}

[after_all]
fn perf_cleanup() {{
  _log_ev("{trace_b}", "b_after_all")
}}
""")

        run_t = tmp / "run_lc_t"
        res_t = run(["--root", str(tmp), "--out", str(run_t)])
        assert res_t.returncode == 0, res_t.stdout + res_t.stderr
        assert trace_t.read_text().strip().splitlines() == [
            "before_all",
            "before_each",
            "test1",
            "after_each",
            "before_each",
            "test2",
            "after_each",
            "after_all",
        ]

        run_b = tmp / "run_lc_b"
        res_b = run(["bench", "--root", str(tmp), "--runs", "3", "--out", str(run_b)])
        assert res_b.returncode == 0, res_b.stdout + res_b.stderr
        blines = trace_b.read_text().strip().splitlines()
        assert blines[0] == "b_before_all"
        assert blines[-1] == "b_after_all"
        assert blines.count("b_before_all") == 1
        assert blines.count("b_after_all") == 1
        assert blines.count("b_before_each") == 3
        assert blines.count("b_after_each") == 3
    print("[ok] group lifecycle hooks ([before_all]/[before_each]/[after_each]/[after_all])")


def test_parameterized_cases_params_timeout_and_warmup():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        sdir = tmp / "src"
        sdir.mkdir()
        (sdir / "data_driven.r").write_text("""[group("calc")]
[test]
[case(2, 3, 5)]
[case(10, -4, 6)]
[case(0, 0, 0)]
fn add_cases(mut s: AbSuite, a: int, b: int, want: int) {
  ab_eq(s, "sum", a + b, want)
}

[test(repeat=3, timeout=5000)]
fn stress_fast(mut s: AbSuite) {
  ab_ok(s, "ok", 1)
}

[group("scale")]
[bench(baseline, warmup=2, iters=20)]
[params(50)]
[params(200)]
fn work_n(n: int) -> int {
  mut acc = 0
  for i in irange(0, n) { acc += i }
  return acc
}
""")

        run_t = tmp / "run_dd_t"
        res_t = run(["--root", str(tmp), "--out", str(run_t)])
        assert res_t.returncode == 0, res_t.stdout + res_t.stderr
        rep_t = json.loads((run_t / "report.json").read_text())
        assert rep_t["totals"]["total"] == 4
        assert rep_t["totals"]["passed"] == 4
        names_t = {t["name"] for t in rep_t["tests"]}
        assert "add_cases[2, 3, 5]" in names_t
        assert "add_cases[10, -4, 6]" in names_t
        assert "add_cases[0, 0, 0]" in names_t
        assert "stress_fast" in names_t

        run_b = tmp / "run_dd_b"
        res_b = run(["bench", "--root", str(tmp), "--job", "short", "--out", str(run_b)])
        assert res_b.returncode == 0, res_b.stdout + res_b.stderr
        rep_b = json.loads((run_b / "report.json").read_text())
        assert len(rep_b["benchmarks"]) == 2
        params_seen = {b["params"]: b for b in rep_b["benchmarks"]}
        assert "50" in params_seen and "200" in params_seen
        assert params_seen["50"]["is_baseline"] == 1
        assert abs(params_seen["50"]["ratio"] - 1.0) < 0.01
        assert params_seen["200"]["is_baseline"] == 1
        assert abs(params_seen["200"]["ratio"] - 1.0) < 0.01
    print("[ok] parameterized [case], [params], repeat/timeout & warmup")


def test_platform_and_group_filtering():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        sdir = tmp / "src"
        sdir.mkdir()
        (sdir / "platform_groups.r").write_text("""[group("macos_ui", platform="macos")]
[test]
fn mac_ok(mut s: AbSuite) {
  ab_ok(s, "mac", 1)
}

[group("linux_io", platform="linux")]
[test]
fn lin_ok(mut s: AbSuite) {
  ab_ok(s, "lin", 1)
}

[group("cross")]
[test]
fn cross_ok(mut s: AbSuite) {
  ab_ok(s, "cross", 1)
}

[test(platform="windows")]
fn win_only(mut s: AbSuite) {
  ab_ok(s, "win", 1)
}
""")

        run_mac = tmp / "run_mac"
        res_mac = run(["--root", str(tmp), "--platform", "macos", "--out", str(run_mac)])
        assert res_mac.returncode == 0, res_mac.stdout + res_mac.stderr
        rep_mac = json.loads((run_mac / "report.json").read_text())
        assert rep_mac["totals"]["passed"] == 2, rep_mac
        assert rep_mac["totals"]["ignored"] == 2, rep_mac
        assert rep_mac["totals"]["failed"] == 0, rep_mac
        by_name_mac = {t["name"]: t["status"] for t in rep_mac["tests"]}
        assert by_name_mac["mac_ok"] == "passed"
        assert by_name_mac["cross_ok"] == "passed"
        assert by_name_mac["lin_ok"] == "ignored"
        assert by_name_mac["win_only"] == "ignored"

        run_lin = tmp / "run_lin"
        res_lin = run(["--root", str(tmp), "--platform", "linux", "--out", str(run_lin)])
        assert res_lin.returncode == 0, res_lin.stdout + res_lin.stderr
        rep_lin = json.loads((run_lin / "report.json").read_text())
        assert rep_lin["totals"]["passed"] == 2, rep_lin
        assert rep_lin["totals"]["ignored"] == 2, rep_lin
        assert rep_lin["totals"]["failed"] == 0, rep_lin
        by_name_lin = {t["name"]: t["status"] for t in rep_lin["tests"]}
        assert by_name_lin["lin_ok"] == "passed"
        assert by_name_lin["cross_ok"] == "passed"
        assert by_name_lin["mac_ok"] == "ignored"
        assert by_name_lin["win_only"] == "ignored"

        run_grp = tmp / "run_grp"
        res_grp = run(["--root", str(tmp), "--group", "macos_ui", "--platform", "macos", "--out", str(run_grp)])
        assert res_grp.returncode == 0, res_grp.stdout + res_grp.stderr
        rep_grp = json.loads((run_grp / "report.json").read_text())
        assert rep_grp["totals"]["passed"] == 1, rep_grp
        assert rep_grp["totals"]["ignored"] == 0, rep_grp
        assert rep_grp["totals"]["failed"] == 0, rep_grp
        assert rep_grp["tests"][0]["suite"] == "macos_ui"
        assert rep_grp["tests"][0]["name"] == "mac_ok"
    print("[ok] platform groups ([group(..., platform=...)], --group & --platform)")


def test_testcontainers_lifecycle_and_env():
    import os
    import socket
    import threading

    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)
    srv_port = srv.getsockname()[1]
    stop_flag = False

    def accept_loop():
        srv.settimeout(0.2)
        while not stop_flag:
            try:
                conn, _ = srv.accept()
                conn.close()
            except socket.timeout:
                pass
            except OSError:
                break

    th = threading.Thread(target=accept_loop, daemon=True)
    th.start()
    try:
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            calls_log = tmp / "docker_calls.log"
            mock_docker = tmp / "mock_docker.sh"
            mock_docker.write_text(f"""#!/bin/sh
echo "$@" >> "{calls_log}"
if [ "$1" = "run" ]; then
  echo "cid_pg_123"
  exit 0
fi
if [ "$1" = "port" ]; then
  echo "127.0.0.1:{srv_port}"
  exit 0
fi
if [ "$1" = "rm" ]; then
  exit 0
fi
exit 0
""")
            mock_docker.chmod(0o755)

            (tmp / "airbug.toml").write_text("""[container.pg]
image = "postgres:16-alpine"
port = "5432"
env = "POSTGRES_USER=test; POSTGRES_DB=appdb"
wait_ms = "5000"
""")

            tdir = tmp / "tests"
            tdir.mkdir()
            (tdir / "test_pg_container.r").write_text(f"""[group("containers")]
[test]
fn connects_to_container(mut s: AbSuite) {{
  let host = ab_container_host("pg")
  let port = ab_container_port("pg")
  let addr = ab_container_addr("pg")
  let cid = ab_container_id("pg")
  ab_str_eq(s, "host", host, "127.0.0.1")
  ab_eq(s, "port", port, {srv_port})
  ab_str_eq(s, "addr", addr, "127.0.0.1:{srv_port}")
  ab_str_eq(s, "cid", cid, "cid_pg_123")
  let fd = io_net_dial(host, port, 1000)
  ab_ok(s, "tcp_connected", fd >= 0)
  if fd >= 0 {{ io_close(fd) }}
}}
""")

            env = os.environ.copy()
            env["AIRBUG_CONTAINER_RUNTIME"] = str(mock_docker)
            run_dir = tmp / "run_tc"
            res = subprocess.run(
                [str(BIN), "--root", str(tmp), "--out", str(run_dir)],
                cwd=str(ROOT),
                env=env,
                text=True,
                capture_output=True,
                timeout=60,
            )
            assert res.returncode == 0, res.stdout + res.stderr
            rep = json.loads((run_dir / "report.json").read_text())
            assert rep["totals"]["total"] == 1 and rep["totals"]["passed"] == 1, rep
            calls = calls_log.read_text().strip().splitlines()
            assert any(
                c == "run -d --rm -p 127.0.0.1::5432 -e POSTGRES_USER=test -e POSTGRES_DB=appdb postgres:16-alpine"
                for c in calls
            ), calls
            assert "port cid_pg_123 5432" in calls, calls
            assert "rm -f cid_pg_123" in calls, calls
    finally:
        stop_flag = True
        srv.close()
        th.join(timeout=2)
    print("[ok] testcontainers ([container.<name>], port discovery, wait & cleanup)")


def test_parallel_test_execution():
    import time

    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        for idx in range(4):
            (tdir / f"test_par_{idx}.r").write_text(f"""[group("par_{idx}")]
[test]
fn slow_task_{idx}(mut s: AbSuite) {{
  io_sleep(300)
  ab_str_eq(s, "env", io_env("CONC_TEST"), "ok")
}}
""")
        run_par = tmp / "run_par"
        t0 = time.monotonic()
        res = run(["--root", str(tmp), "--jobs", "4", "--env", "CONC_TEST=ok", "--out", str(run_par)])
        dt = time.monotonic() - t0
        assert res.returncode == 0, res.stdout + res.stderr
        rep = json.loads((run_par / "report.json").read_text())
        assert rep["totals"]["total"] == 4 and rep["totals"]["passed"] == 4, rep
        assert dt < 0.95, f"expected parallel run < 0.95s, took {dt:.3f}s"
    print(f"[ok] parallel test execution (--jobs 4 finished 4x300ms in {dt:.2f}s)")


def test_codegen_testing_primitives():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "test_codegen.r").write_text("""[group("codegen")]
[test]
fn codegen_check_and_run_pass(mut s: AbSuite) {
  let code = "fn add2(a: int, b: int) -> int { return a + b }
mut b = u8_buf(8)
let w = u8_write_int(b, 0, add2(19, 23))
io_write(1, b, 0, w)"
  ab_codegen_check(s, "syntax_ok", code)
  ab_codegen_run(s, "exec_42", code, "42")
}

[test]
fn codegen_compile_fail_catches_error(mut s: AbSuite) {
  let bad = "fn broken() -> int { return unknown_symbol_xyz }
broken()"
  ab_codegen_fail(s, "missing_sym", bad, "error[E010]")
}

[test]
fn codegen_golden_snapshot(mut s: AbSuite) {
  let generated = "fn greet() -> int { return 7 }
greet()"
  ab_codegen_snap(s, "gen_greet_v1", generated)
}
""")
        # First pass writes the snapshot and validates all codegen primitives
        run_upd = tmp / "run_cg_upd"
        res_upd = run(["--root", str(tmp), "--update-snapshots", "--out", str(run_upd)], cwd=tmp, check=False)
        assert res_upd.returncode == 0, res_upd.stdout + res_upd.stderr
        rep_upd = json.loads((run_upd / "report.json").read_text())
        assert rep_upd["totals"]["total"] == 3 and rep_upd["totals"]["passed"] == 3, rep_upd

        # Second pass verifies the saved golden snapshot + re-runs --check
        run_ver = tmp / "run_cg_ver"
        res_ver = run(["--root", str(tmp), "--out", str(run_ver)], cwd=tmp, check=False)
        assert res_ver.returncode == 0, res_ver.stdout + res_ver.stderr
        rep_ver = json.loads((run_ver / "report.json").read_text())
        assert rep_ver["totals"]["total"] == 3 and rep_ver["totals"]["passed"] == 3, rep_ver
    print("[ok] codegen testing (ab_codegen_check, ab_codegen_run, ab_codegen_fail, ab_codegen_snap)")


def test_codegen_driven_tests():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        (tmp / "gen_table.py").write_text("""print('[group("gen_table")]')
print('[test]')
print('fn tbl_sum_a(mut s: AbSuite) { ab_eq(s, "sum_a", 2 + 3, 5) }')
print('[test]')
print('fn tbl_sum_b(mut s: AbSuite) { ab_eq(s, "sum_b", 7 * 6, 42) }')
""")
        (tmp / "airbug.toml").write_text("""[codegen.table]
cmd = "python3 gen_table.py"
out = "table_tests.r"
""")

        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "gen_cases.r").write_text("""fn _out(s: str) {
  let n = len(s)
  mut b = u8_buf(n + 1)
  u8_write_str(b, 0, s)
  b[n] = 10
  io_write(1, b, 0, n + 1)
}

fn _out_str(s: str) {
  let n = len(s)
  mut b = u8_buf(n)
  u8_write_str(b, 0, s)
  io_write(1, b, 0, n)
}

fn _out_q(s: str) {
  let n = len(s)
  mut b = u8_buf(n + 2)
  b[0] = 34
  u8_write_str(b, 1, s)
  b[n + 1] = 34
  io_write(1, b, 0, n + 2)
}

fn _out_int(v: int) {
  mut b = u8_buf(24)
  let w = u8_write_int(b, 0, v)
  io_write(1, b, 0, w)
}

[test_gen]
fn emit_loop_tests() {
  _out_str("[group("); _out_q("gen_rush"); _out(")]")
  for i in irange(0, 3) {
    _out("[test]")
    _out_str("fn gen_case_")
    _out_int(i)
    _out("(mut s: AbSuite) {")
    _out_str("  ab_eq(s, "); _out_q("sq"); _out_str(", ")
    _out_int(i * i)
    _out_str(", ")
    _out_int(i)
    _out_str(" * ")
    _out_int(i)
    _out(")")
    _out("}")
  }
}
""")

        run_dir = tmp / "run_cg_gen"
        res = run(["--root", str(tmp), "--out", str(run_dir)], check=False)
        assert res.returncode == 0, res.stdout + res.stderr
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["total"] == 5, rep
        assert rep["totals"]["passed"] == 5, rep
        assert rep["totals"]["failed"] == 0, rep
        names = {t["name"] for t in rep["tests"]}
        assert {"tbl_sum_a", "tbl_sum_b", "gen_case_0", "gen_case_1", "gen_case_2"} <= names, names
    print("[ok] codegen-driven tests ([codegen.<name>] & [test_gen])")


def test_manager_gantt_and_problems():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "test_mgr.r").write_text("""[group("mgr")]
[test]
fn fast_ok(mut s: AbSuite) {
  ab_ok(s, "ok", 1)
}

[test]
fn slow_ok(mut s: AbSuite) {
  io_sleep(25)
  ab_ok(s, "ok", 1)
}

[test]
fn broken_case(mut s: AbSuite) {
  ab_eq(s, "val", 1, 2)
}
""")
        run_dir = tmp / "run_mgr"
        res = run(["--root", str(tmp), "--out", str(run_dir)], check=False)
        assert res.returncode == 1, res.stdout + res.stderr
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["passed"] == 2 and rep["totals"]["failed"] == 1, rep
        for t in rep["tests"]:
            assert "start_us" in t and "duration_us" in t and t["start_us"] >= 0, t
        html = (run_dir / "index.html").read_text()
        assert "Test Manager" in html
        assert "Pass Rate" in html
        assert "Gantt Timeline" in html
        assert "Problems (1)" in html
        assert "Slowest Tests" in html
        assert "broken_case" in html
        assert "product_bug/assertion_failed" in html
    print("[ok] test manager (infographics, Gantt timeline & problems)")


def test_allure_and_testops_features():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "test_allure.r").write_text("""[group("payments")]
[test(owner="alice", layer="api", severity="critical", epic="payments", feature="checkout", story="card_charge", issue="PAY-42", tms="TC-901")]
fn checkout_card_ok(mut s: AbSuite) {
  ab_step(s, "create order")
  ab_param(s, "currency", "USD")
  ab_attach(s, "receipt", "order=1001 status=paid")
  ab_ok(s, "charged", 1)
}
""")
        run_dir = tmp / "run_al"
        al_dir = tmp / "allure-results"
        res = run(["--root", str(tmp), "--allure", str(al_dir), "--out", str(run_dir)], check=False)
        assert res.returncode == 0, res.stdout + res.stderr

        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["total"] == 1 and rep["totals"]["passed"] == 1, rep
        t0 = rep["tests"][0]
        assert t0["owner"] == "alice" and t0["layer"] == "api", t0
        assert t0["meta"]["epic"] == "payments" and t0["meta"]["feature"] == "checkout" and t0["meta"]["severity"] == "critical", t0
        assert any(l["type"] == "issue" and l["url"] == "PAY-42" for l in t0["links"]), t0
        assert any(l["type"] == "tms" and l["url"] == "TC-901" for l in t0["links"]), t0
        assert any(p["name"] == "currency" and p["value"] == "USD" for p in t0["parameters"]), t0
        assert any(a["name"] == "receipt" for a in t0["attachments"]), t0
        assert any(st["name"] == "create order" for st in t0["steps"]), t0

        assert (al_dir / "categories.json").is_file()
        assert (al_dir / "environment.properties").is_file()
        res_files = list(al_dir.glob("*-result.json"))
        assert len(res_files) == 1, list(al_dir.iterdir())
        al = json.loads(res_files[0].read_text())
        assert al["name"] == "checkout_card_ok" and al["status"] == "passed", al
        lbls = {(l["name"], l["value"]) for l in al["labels"]}
        assert ("owner", "alice") in lbls and ("layer", "api") in lbls, lbls
        assert ("epic", "payments") in lbls and ("feature", "checkout") in lbls and ("severity", "critical") in lbls, lbls
        assert len(al["attachments"]) == 1, al
        att_src = al["attachments"][0]["source"]
        assert "order=1001 status=paid" in (al_dir / att_src).read_text()

        html = (run_dir / "index.html").read_text()
        assert "Behaviors" in html and "Owners &amp; Layers" in html
        assert "alice" in html and "api" in html and "PAY-42" in html and "TC-901" in html
    print("[ok] Allure 2 exporter & TestOps metadata (owner/layer/links/params/attachments/behaviors)")


def test_fluent_assertions():
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        tdir = tmp / "tests"
        tdir.mkdir()
        (tdir / "test_fluent.r").write_text("""[group("fluent")]
[test]
fn fluent_chains_pass(mut s: AbSuite) {
  let t0 = clock_ns()
  assert(s, 42)
    | named("answer")
    | because("life constant must hold")
    | positive
    | non_negative
    | non_zero
    | even
    | equal(42)
    | not_equal(0)
    | divisible_by(6)
    | close_to(40, 3)
    | one_of(7, 42)
    | one_of_three(1, 2, 42)
    | greater_than(10)
    | greater_or_equal(42)
    | less_than(100)
    | less_or_equal(42)
    | between(1, 100)
    | between_exclusive(41, 43)
    | not_between(101, 200)
  assert(s, -5)
    | named("neg")
    | negative
    | non_positive
    | odd
  assert(s, 0)
    | named("zero_v")
    | zero
    | non_negative
    | non_positive
  assert(s, 3.14159)
    | named("pi")
    | finite
    | not_nan
    | positive_number
    | approximately(3.14159, 0.0001)
    | not_approximately(2.0, 0.5)
    | greater_than(3.0)
    | less_than(4.0)
    | between(3.0, 4.0)
    | between_exclusive(3.0, 4.0)
    | not_between(4.1, 5.0)
  assert(s, -2.5)
    | named("neg_f")
    | negative_number
  assert(s, 0.0)
    | named("zero_f")
    | zero_number
  assert(s, "rush-hub")
    | named("hub")
    | not_empty
    | not_blank
    | ascii_only
    | equal_string("rush-hub")
    | equal_ignore_case("RUSH-HUB")
    | not_equal_string("other")
    | contain("hub")
    | not_contain("xyz")
    | start_with("rush")
    | not_start_with("foo")
    | end_with("hub")
    | not_end_with("bar")
    | length_equal(8)
    | length_greater_than(5)
    | length_less_than(10)
    | length_between(4, 12)
  assert(s, "12345")
    | named("digits")
    | digits_only
    | length_equal(5)
  assert(s, "   \t")
    | named("spaces")
    | blank
  assert(s, "")
    | named("empty")
    | empty
    | blank
  assert(s, 1)
    | named("ok")
    | be_true
  assert(s, 0)
    | named("no")
    | be_false
  assert_elapsed(s, t0)
    | faster_than_us(500000)
    | faster_than_ms(500)
  mut a = i64_buf(4)
  mut b = i64_buf(4)
  a[0] = 2
  a[1] = 5
  a[2] = 9
  a[3] = 14
  b[0] = 2
  b[1] = 5
  b[2] = 9
  b[3] = 14
  assert_i64_sequence_equal(s, a, b, 4, "seq")
  assert_i64_contain(s, a, 4, 9, "has_9")
  assert_i64_not_contain(s, a, 4, 99, "no_99")
  assert_i64_sorted_ascending(s, a, 4, "asc")
  assert_i64_all_positive(s, a, 4, "pos")
  assert_i64_sum_equal(s, a, 4, 30, "sum")
  mut desc = i64_buf(3)
  desc[0] = 10
  desc[1] = 5
  desc[2] = 1
  assert_i64_sorted_descending(s, desc, 3, "desc")
}

[test]
fn fluent_failure_reports_label(mut s: AbSuite) {
  assert(s, 5)
    | named("bad_num")
    | because("must match expected count")
    | equal(10)
}
""")
        run_dir = tmp / "run_fluent"
        res = run(["--root", str(tmp), "--out", str(run_dir)], check=False)
        assert res.returncode == 1, res.stdout + res.stderr
        rep = json.loads((run_dir / "report.json").read_text())
        assert rep["totals"]["total"] == 2 and rep["totals"]["passed"] == 1 and rep["totals"]["failed"] == 1, rep
        by_name = {t["name"]: t for t in rep["tests"]}
        assert by_name["fluent_chains_pass"]["status"] == "passed"
        assert by_name["fluent_failure_reports_label"]["status"] == "failed"
        assert "bad_num" in by_name["fluent_failure_reports_label"]["output"], by_name["fluent_failure_reports_label"]
        assert "because must match expected count" in by_name["fluent_failure_reports_label"]["output"], by_name["fluent_failure_reports_label"]
    print("[ok] fluent assertions (comprehensive generic assert<T> + because + buffers + elapsed)")


if __name__ == "__main__":
    test_list()
    test_rush_engine_and_artifacts()
    test_tap_flaky_and_defect_classification()
    test_cargo_and_multi_engine()
    test_init_and_plugins_cli()
    test_custom_engine_plugin_and_autodetect()
    test_junit_input_parser_and_external_parser_plugin()
    test_profiles_hooks_custom_defects_and_reporters()
    test_bench_engine_baselines_and_gate()
    test_bdn_statistics_ratios_and_exporters()
    test_otel_and_rush_hub_dashboard()
    test_use_airbug_native_module()
    test_bracket_test_bench_and_group_attributes()
    test_group_lifecycle_hooks()
    test_parameterized_cases_params_timeout_and_warmup()
    test_platform_and_group_filtering()
    test_testcontainers_lifecycle_and_env()
    test_parallel_test_execution()
    test_codegen_testing_primitives()
    test_codegen_driven_tests()
    test_manager_gantt_and_problems()
    test_allure_and_testops_features()
    test_fluent_assertions()
    print("ALL airbug-rush tests passed!")
