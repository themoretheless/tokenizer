// Console live reporter, Airbug Hub .airbug/runs/<id>/ exporter, JUnit XML, JSON, and standalone HTML dashboard.

fn status_label(st: int) -> str {
  if st == 0 { return "passed" }
  if st == 1 { return "failed" }
  if st == 2 { return "ignored" }
  return "flaky"
}

fn fmt_time_ns(ns: num) -> str {
  mut b = bytes(32)
  if ns >= 1000000000.0 {
    add_f64_3(b, ns / 1000000000.0); add(b, " s")
  } else {
    if ns >= 1000000.0 {
      add_f64_3(b, ns / 1000000.0); add(b, " ms")
    } else {
      if ns >= 1000.0 {
        add_f64_3(b, ns / 1000.0); add(b, " us")
      } else {
        add_f64_3(b, ns); add(b, " ns")
      }
    }
  }
  return bstr(b)
}

fn fmt_alloc_bytes(bytes_v: int) -> str {
  if bytes_v < 0 { return "-" }
  if bytes_v == 0 { return "0 B" }
  mut b = bytes(32)
  if bytes_v >= 1048576 {
    add_f64_3(b, float(bytes_v) / 1048576.0); add(b, " MB")
  } else {
    if bytes_v >= 1024 {
      add_f64_3(b, float(bytes_v) / 1024.0); add(b, " KB")
    } else {
      add_int(b, bytes_v); add(b, " B")
    }
  }
  return bstr(b)
}

fn _fmt_ratio_str(ratio: num) -> str {
  if ratio <= 0.0 { return "-" }
  mut b = bytes(16)
  add_f64_3(b, ratio)
  return bstr(b)
}

fn build_bench_markdown(r: RunData) -> Bytes {
  mut md = bytes(4096)
  add(md, "| Method | Params | Mean | Error | StdDev | Median | P95 | Ratio | Rank | Allocated |"); add_nl(md)
  add(md, "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"); add_nl(md)
  for bi in irange(0, r.benches.n) {
    let nm = get_str(r, r.benches.b_name[bi])
    mut pr = get_str(r, r.benches.st.b_params[bi])
    if len(pr) == 0 { pr = "-" }
    mut rk = "-"
    if r.benches.st.b_rank[bi] > 0 { rk = int_str(r.benches.st.b_rank[bi]) }
    add(md, "| "); add(md, nm)
    add(md, " | "); add(md, pr)
    add(md, " | "); add(md, fmt_time_ns(r.benches.b_mean[bi]))
    add(md, " | "); add(md, fmt_time_ns(r.benches.st.b_err[bi]))
    add(md, " | "); add(md, fmt_time_ns(r.benches.b_sd[bi]))
    add(md, " | "); add(md, fmt_time_ns(r.benches.b_med[bi]))
    add(md, " | "); add(md, fmt_time_ns(r.benches.st.b_p95[bi]))
    add(md, " | "); add(md, _fmt_ratio_str(r.benches.st.b_ratio[bi]))
    add(md, " | "); add(md, rk)
    add(md, " | "); add(md, fmt_alloc_bytes(r.benches.st.b_alloc_b[bi]))
    add(md, " |"); add_nl(md)
  }
  return md
}

fn _add_csv_cell(mut b: Bytes, s: str) {
  if str_has(s, ",") || str_has(s, " ") {
    byte(b, 34); add(b, str_replace_all(s, _dq_str(), "'")); byte(b, 34)
  } else {
    add(b, s)
  }
}

fn build_bench_csv(r: RunData) -> Bytes {
  mut c = bytes(4096)
  add(c, "Suite,Method,Params,Category,Mean_ns,Error_ns,StdDev_ns,Min_ns,Q1_ns,Median_ns,Q3_ns,P95_ns,P99_ns,Max_ns,OpsPerSec,Samples,Outliers,Ratio,Rank,Allocated_B,Baseline_ns,Delta_pct,Regressed")
  add_nl(c)
  for bi in irange(0, r.benches.n) {
    _add_csv_cell(c, get_str(r, r.benches.b_suite[bi])); byte(c, 44)
    _add_csv_cell(c, get_str(r, r.benches.b_name[bi])); byte(c, 44)
    _add_csv_cell(c, get_str(r, r.benches.st.b_params[bi])); byte(c, 44)
    _add_csv_cell(c, get_str(r, r.benches.st.b_cat[bi])); byte(c, 44)
    add_f64_3(c, r.benches.b_mean[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_err[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_sd[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_min[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_q1[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_med[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_q3[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_p95[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_p99[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_max[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_ops[bi]); byte(c, 44)
    add_int(c, r.benches.st.b_samples[bi]); byte(c, 44)
    add_int(c, r.benches.st.b_outliers[bi]); byte(c, 44)
    add_f64_3(c, r.benches.st.b_ratio[bi]); byte(c, 44)
    add_int(c, r.benches.st.b_rank[bi]); byte(c, 44)
    add_int(c, r.benches.st.b_alloc_b[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_base_med[bi]); byte(c, 44)
    add_f64_3(c, r.benches.b_delta_pct[bi]); byte(c, 44)
    add_int(c, r.benches.b_regressed[bi])
    add_nl(c)
  }
  return c
}

fn console_print(r: RunData, quiet: int) {
  if quiet { return 0 }
  let tty = io_isatty(1) == 1
  mut hdr = bytes(128)
  add(hdr, "airbug-rush ["); add(hdr, r.run_id); add(hdr, "] engines="); add(hdr, r.runners_used)
  add(hdr, " root="); add(hdr, r.root)
  out_line(bstr(hdr))

  for i in irange(0, r.n_tests) {
    let st = r.t_status[i]
    mut ln = bytes(192)
    if tty {
      byte(ln, 27)
      if st == 0 { add(ln, "[32mPASS") } else {
        if st == 1 { add(ln, "[31mFAIL") } else {
          if st == 2 { add(ln, "[33mSKIP") } else {
            add(ln, "[36mFLKY")
          }
        }
      }
      byte(ln, 27); add(ln, "[0m ")
    } else {
      if st == 0 { add(ln, "[PASS] ") } else {
        if st == 1 { add(ln, "[FAIL] ") } else {
          if st == 2 { add(ln, "[SKIP] ") } else {
            add(ln, "[FLKY] ")
          }
        }
      }
    }
    byte(ln, 91); add(ln, get_str(r, r.t_engine[i])); add(ln, "] ")
    add(ln, get_str(r, r.t_suite[i])); add(ln, "::"); add(ln, get_str(r, r.t_name[i]))
    add(ln, " ("); add_f64_3(ln, float(r.t_dur_us[i]) / 1000.0); add(ln, "ms)")
    let cat = get_str(r, r.t_def_cat[i])
    let rule = get_str(r, r.t_def_rule[i])
    if len(cat) > 0 {
      add(ln, " ["); add(ln, cat); byte(ln, 47); add(ln, rule); byte(ln, 93)
    }
    out_line(bstr(ln))
    if st == 1 {
      let msg = get_str(r, r.t_output[i])
      if len(msg) > 0 {
        out_line(str_cat("       -> ", msg))
      }
    }
  }

  for bi in irange(0, r.benches.n) {
    mut b = bytes(192)
    add(b, "[BENCH] "); add(b, get_str(r, r.benches.b_name[bi]))
    add(b, " median="); add_f64_3(b, r.benches.b_med[bi]); add(b, "ns")
    add(b, " min="); add_f64_3(b, r.benches.b_min[bi]); add(b, "ns")
    add(b, " max="); add_f64_3(b, r.benches.b_max[bi]); add(b, "ns")
    add(b, " ops/s="); add_f64_3(b, r.benches.b_ops[bi])
    if r.benches.b_base_med[bi] > 0.0 {
      add(b, " base="); add_f64_3(b, r.benches.b_base_med[bi]); add(b, "ns delta=")
      if r.benches.b_delta_pct[bi] >= 0.0 { byte(b, 43) }
      add_f64_3(b, r.benches.b_delta_pct[bi]); byte(b, 37)
      if r.benches.b_regressed[bi] == 1 { add(b, " [REGRESSED]") }
    }
    out_line(bstr(b))
  }

  if r.benches.n > 0 {
    out_line("")
    write_fd(1, build_bench_markdown(r))
  }

  mut sum = bytes(128)
  add(sum, "Summary: "); add_int(sum, r.n_tests); add(sum, " tests | ")
  add_int(sum, r.passed); add(sum, " passed | ")
  add_int(sum, r.failed); add(sum, " failed | ")
  add_int(sum, r.skipped); add(sum, " skipped | ")
  add_int(sum, r.flaky); add(sum, " flaky | ")
  add_f64_3(sum, float(r.total_dur_us) / 1000.0); add(sum, "ms")
  out_line(bstr(sum))
  return 1
}

fn build_manifest_json(r: RunData) -> Bytes {
  mut j = bytes(1024)
  byte(j, 123); add_nl(j)
  add_jkv_str(j, "  ", "schema", "airbug.run/1", 1); add_nl(j)
  add_jkv_str(j, "  ", "kind", r.kind, 1); add_nl(j)
  add_jkv_str(j, "  ", "run_id", r.run_id, 1); add_nl(j)
  add_jkv_str(j, "  ", "title", r.title, 1); add_nl(j)
  add_jkv_str(j, "  ", "runner", r.runners_used, 1); add_nl(j)
  add_jkv_str(j, "  ", "cwd", r.root, 1); add_nl(j)
  add_jkv_int(j, "  ", "started_at_ms", r.started_ms, 0); add_nl(j)
  byte(j, 125); add_nl(j)
  return j
}

fn build_progress_json(r: RunData) -> Bytes {
  mut state = "passed"
  if r.failed > 0 { state = "failed" }
  mut j = bytes(512)
  byte(j, 123); add_nl(j)
  add_jkv_str(j, "  ", "state", state, 1); add_nl(j)
  add_jkv_f64(j, "  ", "duration_s", float(r.total_dur_us) / 1000000.0, 1); add_nl(j)
  add_jkey(j, "  ", "totals"); byte(j, 123)
  add_jkv_int(j, "", "total", r.n_tests, 1)
  add_jkv_int(j, " ", "completed", r.n_tests, 1)
  add_jkv_int(j, " ", "passed", r.passed, 1)
  add_jkv_int(j, " ", "failed", r.failed, 1)
  add_jkv_int(j, " ", "ignored", r.skipped, 1)
  add_jkv_int(j, " ", "flaky", r.flaky, 1)
  add_jkv_int(j, " ", "not_run", 0, 0)
  byte(j, 125); add_nl(j); byte(j, 125); add_nl(j)
  return j
}

fn _add_json_kv_lines(mut j: Bytes, raw: str, k1: str, k2: str, sep: int) {
  let sb = data(raw)
  mut sp_start = 0
  mut first_sp = 1
  for k in irange(0, sb.n + 1) {
    if k == sb.n || sb.data[k] == 10 {
      if k > sp_start {
        let ln = io_string(sb.data, sp_start, k - sp_start)
        let lb = data(ln)
        mut split_i = -1
        for m in irange(0, lb.n) {
          if lb.data[m] == sep && split_i < 0 { split_i = m }
        }
        mut lhs = ln
        mut rhs = ""
        if split_i >= 0 {
          lhs = str_slice(ln, 0, split_i)
          rhs = str_slice(ln, split_i + 1, lb.n)
        }
        if !first_sp { add(j, ", ") }
        byte(j, 123)
        add_jkv_str(j, "", k1, lhs, 1)
        add_jkv_str(j, " ", k2, rhs, 0)
        byte(j, 125)
        first_sp = 0
      }
      sp_start = k + 1
    }
  }
}

fn build_report_json(r: RunData) -> Bytes {
  mut j = bytes(8192)
  byte(j, 123); add_nl(j)
  add_jkv_str(j, "  ", "schema", "airbug.test-report/1", 1); add_nl(j)
  add_jkv_str(j, "  ", "run_id", r.run_id, 1); add_nl(j)
  add_jkv_str(j, "  ", "engines", r.runners_used, 1); add_nl(j)
  add_jkv_f64(j, "  ", "duration_s", float(r.total_dur_us) / 1000000.0, 1); add_nl(j)
  add_jkey(j, "  ", "totals"); byte(j, 123)
  add_jkv_int(j, "", "total", r.n_tests, 1)
  add_jkv_int(j, " ", "passed", r.passed, 1)
  add_jkv_int(j, " ", "failed", r.failed, 1)
  add_jkv_int(j, " ", "ignored", r.skipped, 1)
  add_jkv_int(j, " ", "flaky", r.flaky, 0)
  byte(j, 125); byte(j, 44); add_nl(j)

  add_jkey(j, "  ", "tests"); byte(j, 91); add_nl(j)
  for i in irange(0, r.n_tests) {
    if i > 0 { byte(j, 44); add_nl(j) }
    let suite = get_str(r, r.t_suite[i])
    let name = get_str(r, r.t_name[i])
    let eng = get_str(r, r.t_engine[i])
    let st = r.t_status[i]
    mut st_json = status_label(st)
    if st == 3 { st_json = "passed" }
    add(j, "    {")
    add_jkv_str(j, "", "id", str_join3(suite, "::", name), 1)
    add_jkv_str(j, " ", "suite", suite, 1)
    add_jkv_str(j, " ", "name", name, 1)
    add_jkv_str(j, " ", "engine", eng, 1)
    add_jkv_str(j, " ", "status", st_json, 1)
    add_jkv_f64(j, " ", "duration_s", float(r.t_dur_us[i]) / 1000000.0, 1)
    add_jkv_int(j, " ", "start_us", r.t_start_us[i], 1)
    add_jkv_int(j, " ", "duration_us", r.t_dur_us[i], 0)
    if st == 3 {
      add_jkey(j, ", ", "flaky"); byte(j, 91)
      add_json_str(j, "retry-recovered"); byte(j, 93)
    }
    let out = get_str(r, r.t_output[i])
    if len(out) > 0 { add_jkv_str(j, ", ", "output", out, 0) }
    let steps_s = get_str(r, r.meta.t_steps[i])
    if len(steps_s) > 0 {
      add_jkey(j, ", ", "steps"); byte(j, 91)
      let sb = data(steps_s)
      mut sp_start = 0
      mut first_sp = 1
      for k in irange(0, sb.n + 1) {
        if k == sb.n || sb.data[k] == 10 {
          if k > sp_start {
            if !first_sp { add(j, ", ") }
            byte(j, 123)
            add_jkv_str(j, "", "name", io_string(sb.data, sp_start, k - sp_start), 1)
            add_jkv_str(j, " ", "status", "passed", 0)
            byte(j, 125)
            first_sp = 0
          }
          sp_start = k + 1
        }
      }
      byte(j, 93)
    }
    add_jkey(j, ", ", "meta"); byte(j, 123)
    add_jkv_str(j, "", "epic", get_str(r, r.meta.t_epic[i]), 1)
    add_jkv_str(j, " ", "feature", get_str(r, r.meta.t_feature[i]), 1)
    add_jkv_str(j, " ", "story", get_str(r, r.meta.t_story[i]), 1)
    add_jkv_str(j, " ", "severity", get_str(r, r.meta.t_severity[i]), 1)
    add_jkv_str(j, " ", "owner", get_str(r, r.meta.t_owner[i]), 1)
    add_jkv_str(j, " ", "layer", get_str(r, r.meta.t_layer[i]), 1)
    add_jkv_str(j, " ", "tags", get_str(r, r.meta.t_tags[i]), 0)
    byte(j, 125)
    let ow = get_str(r, r.meta.t_owner[i])
    if len(ow) > 0 { add_jkv_str(j, ", ", "owner", ow, 0) }
    let ly = get_str(r, r.meta.t_layer[i])
    if len(ly) > 0 { add_jkv_str(j, ", ", "layer", ly, 0) }
    let lks = get_str(r, r.meta.t_links[i])
    if len(lks) > 0 {
      add_jkey(j, ", ", "links"); byte(j, 91)
      _add_json_kv_lines(j, lks, "type", "url", 58)
      byte(j, 93)
    }
    let prs = get_str(r, r.meta.t_params[i])
    if len(prs) > 0 {
      add_jkey(j, ", ", "parameters"); byte(j, 91)
      _add_json_kv_lines(j, prs, "name", "value", 61)
      byte(j, 93)
    }
    let ats = get_str(r, r.meta.t_attach[i])
    if len(ats) > 0 {
      add_jkey(j, ", ", "attachments"); byte(j, 91)
      _add_json_kv_lines(j, ats, "name", "value", 61)
      byte(j, 93)
    }
    let cat = get_str(r, r.t_def_cat[i])
    let rule = get_str(r, r.t_def_rule[i])
    if len(cat) > 0 {
      add_jkey(j, ", ", "defect"); byte(j, 123)
      add_jkv_str(j, "", "category", cat, 1)
      add_jkv_str(j, " ", "rule", rule, 0)
      byte(j, 125)
    }
    byte(j, 125)
  }
  add_nl(j); add(j, "  ],"); add_nl(j)
  add_jkey(j, "  ", "benchmarks"); byte(j, 91); add_nl(j)
  for bi in irange(0, r.benches.n) {
    if bi > 0 { byte(j, 44); add_nl(j) }
    add(j, "    {")
    add_jkv_str(j, "", "suite", get_str(r, r.benches.b_suite[bi]), 1)
    add_jkv_str(j, " ", "name", get_str(r, r.benches.b_name[bi]), 1)
    add_jkv_str(j, " ", "params", get_str(r, r.benches.st.b_params[bi]), 1)
    add_jkv_str(j, " ", "category", get_str(r, r.benches.st.b_cat[bi]), 1)
    add_jkv_f64(j, " ", "median_ns", r.benches.b_med[bi], 1)
    add_jkv_f64(j, " ", "min_ns", r.benches.b_min[bi], 1)
    add_jkv_f64(j, " ", "max_ns", r.benches.b_max[bi], 1)
    add_jkv_f64(j, " ", "mean_ns", r.benches.b_mean[bi], 1)
    add_jkv_f64(j, " ", "sd_ns", r.benches.b_sd[bi], 1)
    add_jkv_f64(j, " ", "error_ns", r.benches.st.b_err[bi], 1)
    add_jkv_f64(j, " ", "q1_ns", r.benches.st.b_q1[bi], 1)
    add_jkv_f64(j, " ", "q3_ns", r.benches.st.b_q3[bi], 1)
    add_jkv_f64(j, " ", "p95_ns", r.benches.st.b_p95[bi], 1)
    add_jkv_f64(j, " ", "p99_ns", r.benches.st.b_p99[bi], 1)
    add_jkv_int(j, " ", "samples", r.benches.st.b_samples[bi], 1)
    add_jkv_int(j, " ", "outliers", r.benches.st.b_outliers[bi], 1)
    add_jkv_int(j, " ", "is_baseline", r.benches.st.b_is_base[bi], 1)
    add_jkv_f64(j, " ", "ratio", r.benches.st.b_ratio[bi], 1)
    add_jkv_int(j, " ", "rank", r.benches.st.b_rank[bi], 1)
    add_jkv_int(j, " ", "alloc_bytes", r.benches.st.b_alloc_b[bi], 1)
    if r.benches.b_base_med[bi] > 0.0 {
      add_jkv_f64(j, " ", "ops_per_sec", r.benches.b_ops[bi], 1)
      add_jkv_f64(j, " ", "baseline_ns", r.benches.b_base_med[bi], 1)
      add_jkv_f64(j, " ", "delta_pct", r.benches.b_delta_pct[bi], 1)
      add_jkv_int(j, " ", "regressed", r.benches.b_regressed[bi], 0)
    } else {
      add_jkv_f64(j, " ", "ops_per_sec", r.benches.b_ops[bi], 0)
    }
    byte(j, 125)
  }
  add_nl(j); add(j, "  ]"); add_nl(j); byte(j, 125); add_nl(j)
  return j
}

fn build_junit_xml(r: RunData) -> Bytes {
  mut x = bytes(4096)
  add(x, "<?xml"); add_xattr(x, "version", "1.0"); add_xattr(x, "encoding", "UTF-8"); add(x, "?>"); add_nl(x)
  add(x, "<testsuites")
  add_xattr(x, "tests", int_str(r.n_tests))
  add_xattr(x, "failures", int_str(r.failed))
  add_xattr(x, "skipped", int_str(r.skipped))
  mut tbuf = bytes(32); add_f64_3(tbuf, float(r.total_dur_us) / 1000000.0)
  add_xattr(x, "time", bstr(tbuf))
  add(x, ">"); add_nl(x)
  add(x, "  <testsuite")
  add_xattr(x, "name", r.title)
  add_xattr(x, "tests", int_str(r.n_tests))
  add_xattr(x, "failures", int_str(r.failed))
  add_xattr(x, "skipped", int_str(r.skipped))
  add(x, ">"); add_nl(x)
  for i in irange(0, r.n_tests) {
    let suite = get_str(r, r.t_suite[i])
    let name = get_str(r, r.t_name[i])
    let eng = get_str(r, r.t_engine[i])
    add(x, "    <testcase")
    add_xattr(x, "classname", str_join3(eng, ":", suite))
    add_xattr(x, "name", name)
    mut d_buf = bytes(32); add_f64_3(d_buf, float(r.t_dur_us[i]) / 1000000.0)
    add_xattr(x, "time", bstr(d_buf))
    add(x, ">")
    let st = r.t_status[i]
    if st == 1 {
      let msg = get_str(r, r.t_output[i])
      add(x, "<failure"); add_xattr(x, "message", msg); add(x, ">"); add_xml_esc(x, msg); add(x, "</failure>")
    } else {
      if st == 2 {
        add(x, "<skipped"); add_xattr(x, "message", get_str(r, r.t_output[i])); add(x, "/>")
      }
    }
    add(x, "</testcase>"); add_nl(x)
  }
  add(x, "  </testsuite>"); add_nl(x); add(x, "</testsuites>"); add_nl(x)
  return x
}

fn _html_bar_pct(part: int, whole: int) -> num {
  if whole <= 0 { return 0.0 }
  return float(part) * 100.0 / float(whole)
}

fn _html_render_infographic(mut h: Bytes, r: RunData) {
  let ok_cnt = r.passed + r.flaky
  mut pass_pct = 0
  if r.n_tests > 0 { pass_pct = int(ok_cnt * 100 / r.n_tests) }
  add(h, "<div class='cards'>")
  add(h, "<div class='card'><div>Total</div><div class='num'>"); add_int(h, r.n_tests); add(h, "</div></div>")
  add(h, "<div class='card'><div>Passed</div><div class='num' style='color:#86efac'>"); add_int(h, r.passed); add(h, "</div></div>")
  add(h, "<div class='card'><div>Failed</div><div class='num' style='color:#fca5a5'>"); add_int(h, r.failed); add(h, "</div></div>")
  add(h, "<div class='card'><div>Flaky</div><div class='num' style='color:#67e8f9'>"); add_int(h, r.flaky); add(h, "</div></div>")
  add(h, "<div class='card'><div>Skipped</div><div class='num' style='color:#fde68a'>"); add_int(h, r.skipped); add(h, "</div></div>")
  add(h, "<div class='card'><div>Pass Rate</div><div class='num' style='color:#93c5fd'>"); add_int(h, pass_pct); add(h, "%</div></div>")
  add(h, "<div class='card'><div>Wall Time</div><div class='num' style='font-size:20px'>"); add_f64_3(h, float(r.total_dur_us) / 1000.0); add(h, " ms</div></div>")
  add(h, "</div>")

  add(h, "<div class='pbar' title='Pass / Flaky / Failed / Skipped'>")
  add(h, "<div style='background:#22c55e;width:"); add_f64_3(h, _html_bar_pct(r.passed, r.n_tests)); add(h, "%'></div>")
  add(h, "<div style='background:#06b6d4;width:"); add_f64_3(h, _html_bar_pct(r.flaky, r.n_tests)); add(h, "%'></div>")
  add(h, "<div style='background:#ef4444;width:"); add_f64_3(h, _html_bar_pct(r.failed, r.n_tests)); add(h, "%'></div>")
  add(h, "<div style='background:#f59e0b;width:"); add_f64_3(h, _html_bar_pct(r.skipped, r.n_tests)); add(h, "%'></div>")
  add(h, "</div>")
}

fn _html_render_gantt(mut h: Bytes, r: RunData) {
  if r.n_tests <= 0 { return 0 }
  mut max_us = r.total_dur_us
  if max_us < 1 { max_us = 1 }
  for i in irange(0, r.n_tests) {
    let end_u = r.t_start_us[i] + r.t_dur_us[i]
    if end_u > max_us { max_us = end_u }
  }
  add(h, "<div class='panel'><h2>Gantt Timeline</h2>")
  add(h, "<div class='g-head'><span>Test</span><div class='g-ticks'><span>0 ms</span><span>")
  add_f64_3(h, float(max_us) / 2000.0); add(h, " ms</span><span>"); add_f64_3(h, float(max_us) / 1000.0); add(h, " ms</span></div><span>Duration</span></div>")

  mut limit = r.n_tests
  if limit > 250 { limit = 250 }
  for i in irange(0, limit) {
    let st = r.t_status[i]
    mut cls = "pass"
    if st == 1 { cls = "fail" } else {
      if st == 2 { cls = "skip" } else {
        if st == 3 { cls = "flaky" }
      }
    }
    mut lp = float(r.t_start_us[i]) * 100.0 / float(max_us)
    if lp < 0.0 { lp = 0.0 }
    if lp > 99.0 { lp = 99.0 }
    mut wp = float(r.t_dur_us[i]) * 100.0 / float(max_us)
    if wp < 1.0 { wp = 1.0 }
    if lp + wp > 100.0 { wp = 100.0 - lp }
    add(h, "<div class='g-row'><div class='g-lbl' title='"); add_html_esc(h, get_str(r, r.t_suite[i])); add(h, "'>")
    add_html_esc(h, get_str(r, r.t_name[i])); add(h, "</div><div class='g-track'><div class='g-bar "); add(h, cls)
    add(h, "' style='left:"); add_f64_3(h, lp); add(h, "%;width:"); add_f64_3(h, wp)
    add(h, "%'></div></div><div class='g-ms'>"); add_f64_3(h, float(r.t_dur_us[i]) / 1000.0); add(h, " ms</div></div>")
  }
  add(h, "</div>")
  return 1
}

fn _html_render_problems(mut h: Bytes, r: RunData) {
  let n_prob = r.failed + r.flaky
  add(h, "<div class='grid2'><div class='panel'><h2>Problems ("); add_int(h, n_prob); add(h, ")</h2>")
  if n_prob == 0 {
    add(h, "<div class='okbox'>No test failures or flaky tests detected.</div>")
  } else {
    for i in irange(0, r.n_tests) {
      let st = r.t_status[i]
      if st == 1 || st == 3 {
        mut cls = "fail"
        mut lbl = "FAILED"
        if st == 3 { cls = "flaky"; lbl = "FLAKY" }
        add(h, "<div class='prob-item'><div class='prob-top'><span class='pill "); add(h, cls); add(h, "'>"); add(h, lbl); add(h, "</span><b>")
        add_html_esc(h, get_str(r, r.t_name[i])); add(h, "</b>")
        let cat = get_str(r, r.t_def_cat[i])
        if len(cat) > 0 {
          add(h, " <code>"); add_html_esc(h, str_join3(cat, "/", get_str(r, r.t_def_rule[i]))); add(h, "</code>")
        }
        add(h, "</div><div class='prob-sub'>"); add_html_esc(h, get_str(r, r.t_suite[i])); add(h, " · ")
        add_f64_3(h, float(r.t_dur_us[i]) / 1000.0); add(h, " ms</div>")
        let out = get_str(r, r.t_output[i])
        if len(out) > 0 {
          add(h, "<pre class='prob-err'>"); add_html_esc(h, out); add(h, "</pre>")
        }
        add(h, "</div>")
      }
    }
  }
  add(h, "</div><div class='panel'><h2>Slowest Tests</h2>")
  mut used = i64_buf(r.n_tests + 1)
  mut top_k = 5
  if r.n_tests < top_k { top_k = r.n_tests }
  for rank in irange(0, top_k) {
    mut best = -1
    for i in irange(0, r.n_tests) {
      if used[i] == 0 {
        if best < 0 || r.t_dur_us[i] > r.t_dur_us[best] { best = i }
      }
    }
    if best >= 0 {
      used[best] = 1
      add(h, "<div class='slow-row'><span>"); add_html_esc(h, get_str(r, r.t_name[best]))
      add(h, "</span><b>"); add_f64_3(h, float(r.t_dur_us[best]) / 1000.0); add(h, " ms</b></div>")
    }
  }
  add(h, "</div></div>")
}

fn _html_render_lines_badges(mut h: Bytes, raw: str, cls: str) {
  if len(raw) == 0 { return 0 }
  let b = data(raw)
  mut st = 0
  for i in irange(0, b.n + 1) {
    if i == b.n || b.data[i] == 10 {
      if i > st {
        let ln = io_string(b.data, st, i - st)
        add(h, " <span class='tbadge "); add(h, cls); add(h, "'>"); add_html_esc(h, ln); add(h, "</span>")
      }
      st = i + 1
    }
  }
  return 1
}

fn _html_render_testops(mut h: Bytes, r: RunData) {
  add(h, "<div class='grid2'><div class='panel'><h2>Behaviors (Epic / Feature / Story)</h2>")
  mut any_beh = 0
  for i in irange(0, r.n_tests) {
    let ep = get_str(r, r.meta.t_epic[i])
    let ft = get_str(r, r.meta.t_feature[i])
    let st = get_str(r, r.meta.t_story[i])
    if len(ep) > 0 || len(ft) > 0 || len(st) > 0 {
      any_beh = 1
      mut path_b = bytes(64)
      if len(ep) > 0 { add(path_b, ep) } else { add(path_b, "-") }
      add(path_b, " / ")
      if len(ft) > 0 { add(path_b, ft) } else { add(path_b, "-") }
      if len(st) > 0 { add(path_b, " / "); add(path_b, st) }
      mut cls = "pass"
      if r.t_status[i] == 1 { cls = "fail" } else {
        if r.t_status[i] == 2 { cls = "skip" } else {
          if r.t_status[i] == 3 { cls = "flaky" }
        }
      }
      add(h, "<div class='slow-row'><span>"); add_html_esc(h, bstr(path_b))
      add(h, " · <b>"); add_html_esc(h, get_str(r, r.t_name[i]))
      add(h, "</b></span><span class='pill "); add(h, cls); add(h, "'>"); add(h, cls); add(h, "</span></div>")
    }
  }
  if !any_beh {
    add(h, "<div style='color:#94a3b8;font-size:13px'>No BDD epic/feature/story metadata reported.</div>")
  }

  add(h, "</div><div class='panel'><h2>Owners &amp; Layers</h2>")
  mut any_ol = 0
  for i in irange(0, r.n_tests) {
    let ow = get_str(r, r.meta.t_owner[i])
    let ly = get_str(r, r.meta.t_layer[i])
    if len(ow) > 0 || len(ly) > 0 {
      any_ol = 1
      add(h, "<div class='slow-row'><span>")
      if len(ow) > 0 { add(h, "@"); add_html_esc(h, ow) } else { add(h, "-") }
      add(h, " · ")
      if len(ly) > 0 { add(h, "["); add_html_esc(h, ly); add(h, "]") } else { add(h, "[-]") }
      add(h, "</span><span>"); add_html_esc(h, get_str(r, r.t_name[i])); add(h, "</span></div>")
    }
  }
  if !any_ol {
    add(h, "<div style='color:#94a3b8;font-size:13px'>No owner or layer annotations reported.</div>")
  }
  add(h, "</div></div>")
}

fn build_html(r: RunData) -> Bytes {
  mut h = bytes(16384)
  add(h, "<!doctype html><html><head><meta charset='utf-8'><title>Test Manager - ")
  add_html_esc(h, r.title)
  add(h, "</title><style>body{margin:0;font:14px/1.5 -apple-system,sans-serif;background:#0b1120;color:#e2e8f0;padding:24px}")
  add(h, ".cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(125px,1fr));gap:12px;margin:16px 0}")
  add(h, ".card{background:#111827;padding:14px;border-radius:10px;border:1px solid #1f2937}.num{font-size:24px;font-weight:700}")
  add(h, ".pbar{display:flex;height:10px;border-radius:999px;overflow:hidden;background:#1e293b;margin-bottom:18px}")
  add(h, ".panel{background:#111827;border:1px solid #1f2937;border-radius:10px;padding:16px;margin-bottom:16px}")
  add(h, ".panel h2{margin:0 0 12px;font-size:16px;color:#cbd5e1}.grid2{display:grid;grid-template-columns:2fr 1fr;gap:14px}")
  add(h, ".g-head,.g-row{display:grid;grid-template-columns:220px 1fr 84px;gap:10px;align-items:center;margin:5px 0;font-size:12px}")
  add(h, ".g-head{color:#94a3b8;font-weight:600;border-bottom:1px solid #1f2937;padding-bottom:6px}.g-ticks{display:flex;justify-content:space-between}")
  add(h, ".g-lbl{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.g-ms{text-align:right;color:#94a3b8}")
  add(h, ".g-track{position:relative;height:14px;background:#0f172a;border-radius:4px;overflow:hidden}")
  add(h, ".g-bar{position:absolute;top:2px;height:10px;border-radius:3px}")
  add(h, ".g-bar.pass{background:#22c55e}.g-bar.fail{background:#ef4444}.g-bar.skip{background:#f59e0b}.g-bar.flaky{background:#06b6d4}")
  add(h, ".prob-item{border-bottom:1px solid #1f2937;padding:10px 0}.prob-top{display:flex;align-items:center;gap:8px;flex-wrap:wrap}")
  add(h, ".prob-sub{font-size:12px;color:#94a3b8;margin-top:2px}.prob-err{background:#0f172a;padding:8px;border-radius:6px;margin:6px 0 0;font-size:12px;overflow:auto;color:#fca5a5}")
  add(h, ".okbox{color:#86efac;font-weight:600;padding:8px 0}.slow-row{display:flex;justify-content:space-between;padding:6px 0;border-bottom:1px solid #1f2937;font-size:13px}")
  add(h, "table{width:100%;border-collapse:collapse;margin-top:12px;background:#111827;border-radius:10px;overflow:hidden}")
  add(h, "th,td{padding:10px 12px;border-bottom:1px solid #1f2937;text-align:left;vertical-align:top}th{background:#1e293b;color:#94a3b8}")
  add(h, ".pill{padding:2px 8px;border-radius:999px;font-size:12px;font-weight:600}.tbadge{display:inline-block;padding:1px 7px;border-radius:6px;font-size:11px;background:#1e293b;color:#cbd5e1;border:1px solid #334155;margin:2px 4px 0 0}")
  add(h, ".pass{background:#14532d;color:#86efac}.fail{background:#7f1d1d;color:#fca5a5}.skip{background:#78350f;color:#fde68a}.flaky{background:#164e63;color:#67e8f9}")
  add(h, ".fbar{display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin:10px 0}.fbtn{background:#1e293b;color:#cbd5e1;border:1px solid #334155;padding:6px 12px;border-radius:8px;cursor:pointer}")
  add(h, ".fbtn.active{background:#2563eb;color:#fff;border-color:#3b82f6}input{background:#111827;color:#e2e8f0;border:1px solid #334155;padding:7px 12px;border-radius:8px;min-width:240px}</style></head><body>")
  add(h, "<h1>airbug-rush Test Manager: "); add_html_esc(h, r.title); add(h, "</h1>")
  add(h, "<p>Run: <code>"); add_html_esc(h, r.run_id); add(h, "</code> · Engines: <b>"); add_html_esc(h, r.runners_used)
  add(h, "</b> · Duration: "); add_f64_3(h, float(r.total_dur_us) / 1000.0); add(h, " ms</p>")

  _html_render_infographic(h, r)
  _html_render_gantt(h, r)
  _html_render_problems(h, r)
  _html_render_testops(h, r)

  add(h, "<div class='fbar'><input id='q' placeholder='Filter tests, suites, defects...' oninput='flt()'>")
  add(h, "<button class='fbtn active' onclick='setSt(this,0)'>All</button>")
  add(h, "<button class='fbtn' onclick='setSt(this,1)'>Problems</button>")
  add(h, "<button class='fbtn' onclick='setSt(this,2)'>Passed</button>")
  add(h, "<button class='fbtn' onclick='setSt(this,3)'>Skipped</button></div>")
  add(h, "<table id='tbl'><thead><tr><th>Status</th><th>Engine</th><th>Test</th><th>Details / Steps</th><th>Start</th><th>Duration</th></tr></thead><tbody>")
  for i in irange(0, r.n_tests) {
    let st = r.t_status[i]
    mut cls = "pass"
    if st == 1 { cls = "fail" } else {
      if st == 2 { cls = "skip" } else {
        if st == 3 { cls = "flaky" }
      }
    }
    add(h, "<tr data-st='"); add(h, cls); add(h, "'><td><span class='pill "); add(h, cls); add(h, "'>"); add(h, cls); add(h, "</span></td>")
    add(h, "<td>"); add_html_esc(h, get_str(r, r.t_engine[i])); add(h, "</td>")
    add(h, "<td><b>"); add_html_esc(h, get_str(r, r.t_name[i])); add(h, "</b><br><small>"); add_html_esc(h, get_str(r, r.t_suite[i])); add(h, "</small>")
    let ow = get_str(r, r.meta.t_owner[i])
    if len(ow) > 0 { add(h, " <span class='tbadge'>@"); add_html_esc(h, ow); add(h, "</span>") }
    let ly = get_str(r, r.meta.t_layer[i])
    if len(ly) > 0 { add(h, " <span class='tbadge'>"); add_html_esc(h, ly); add(h, "</span>") }
    let sv_m = get_str(r, r.meta.t_severity[i])
    if len(sv_m) > 0 && !str_eq(sv_m, "normal") { add(h, " <span class='tbadge'>"); add_html_esc(h, sv_m); add(h, "</span>") }
    add(h, "</td>")
    add(h, "<td>"); add_html_esc(h, get_str(r, r.t_output[i]))
    _html_render_lines_badges(h, get_str(r, r.meta.t_links[i]), "lnk")
    _html_render_lines_badges(h, get_str(r, r.meta.t_params[i]), "prm")
    _html_render_lines_badges(h, get_str(r, r.meta.t_steps[i]), "stp")
    _html_render_lines_badges(h, get_str(r, r.meta.t_attach[i]), "att")
    let cat = get_str(r, r.t_def_cat[i])
    if len(cat) > 0 { add(h, " <code>"); add_html_esc(h, str_join3(cat, "/", get_str(r, r.t_def_rule[i]))); add(h, "</code>") }
    add(h, "</td><td>+"); add_f64_3(h, float(r.t_start_us[i]) / 1000.0); add(h, " ms</td>")
    add(h, "<td>"); add_f64_3(h, float(r.t_dur_us[i]) / 1000.0); add(h, " ms</td></tr>")
  }
  add(h, "</tbody></table>")
  if r.benches.n > 0 {
    add(h, "<h2>Benchmarks</h2><table><thead><tr><th>Method</th><th>Params</th><th>Mean</th><th>Error</th><th>Median</th><th>P95</th><th>Ratio</th><th>Rank</th><th>Allocated</th><th>Baseline</th><th>Delta</th></tr></thead><tbody>")
    for bi in irange(0, r.benches.n) {
      mut pr = get_str(r, r.benches.st.b_params[bi])
      if len(pr) == 0 { pr = "-" }
      mut rk = "-"
      if r.benches.st.b_rank[bi] > 0 { rk = int_str(r.benches.st.b_rank[bi]) }
      add(h, "<tr><td><b>"); add_html_esc(h, get_str(r, r.benches.b_name[bi])); add(h, "</b></td><td>")
      add_html_esc(h, pr); add(h, "</td><td>"); add(h, fmt_time_ns(r.benches.b_mean[bi]))
      add(h, "</td><td>"); add(h, fmt_time_ns(r.benches.st.b_err[bi]))
      add(h, "</td><td>"); add(h, fmt_time_ns(r.benches.b_med[bi]))
      add(h, "</td><td>"); add(h, fmt_time_ns(r.benches.st.b_p95[bi]))
      add(h, "</td><td>"); add(h, _fmt_ratio_str(r.benches.st.b_ratio[bi]))
      add(h, "</td><td>"); add(h, rk)
      add(h, "</td><td>"); add(h, fmt_alloc_bytes(r.benches.st.b_alloc_b[bi])); add(h, "</td>")
      if r.benches.b_base_med[bi] > 0.0 {
        add(h, "<td>"); add(h, fmt_time_ns(r.benches.b_base_med[bi])); add(h, "</td>")
        mut dcol = "#86efac"
        if r.benches.b_regressed[bi] == 1 {
          dcol = "#fca5a5"
        } else {
          if r.benches.b_delta_pct[bi] > 0.0 { dcol = "#fde68a" }
        }
        add(h, "<td style='color:"); add(h, dcol); add(h, "'>")
        if r.benches.b_delta_pct[bi] >= 0.0 { byte(h, 43) }
        add_f64_3(h, r.benches.b_delta_pct[bi]); byte(h, 37)
        if r.benches.b_regressed[bi] == 1 { add(h, " [REGRESSED]") }
        add(h, "</td>")
      } else {
        add(h, "<td>-</td><td>-</td>")
      }
      add(h, "</tr>")
    }
    add(h, "</tbody></table>")
  }
  add(h, "<script>var curSt=0;function setSt(b,m){curSt=m;document.querySelectorAll('.fbtn').forEach(function(x){x.className='fbtn';});b.className='fbtn active';flt();}")
  add(h, "function flt(){var q=document.getElementById('q').value.toLowerCase();document.querySelectorAll('#tbl tbody tr').forEach(function(r){var s=r.dataset.st;var sm=(curSt===0)||(curSt===1&&(s==='fail'||s==='flaky'))||(curSt===2&&s==='pass')||(curSt===3&&s==='skip');var ok=sm&&r.textContent.toLowerCase().indexOf(q)>=0;r.style.display=ok?'':'none';});}</script></body></html>"); add_nl(h)
  return h
}

fn _add_allure_label(mut j: Bytes, first: int, nm: str, val: str) -> int {
  if len(val) == 0 { return first }
  if !first { add(j, ", ") }
  byte(j, 123); add_jkv_str(j, "", "name", nm, 1); add_jkv_str(j, " ", "value", val, 0); byte(j, 125)
  return 0
}

fn write_allure_results(r: RunData, out_dir: str) {
  ensure_dir_p(out_dir)

  // environment.properties
  mut envp = bytes(256)
  add(envp, "Framework=airbug-rush"); add_nl(envp)
  add(envp, "RunId="); add(envp, r.run_id); add_nl(envp)
  add(envp, "Title="); add(envp, r.title); add_nl(envp)
  add(envp, "Engines="); add(envp, r.runners_used); add_nl(envp)
  add(envp, "DurationMs="); add_f64_3(envp, float(r.total_dur_us) / 1000.0); add_nl(envp)
  write_file_bytes(path_join(out_dir, "environment.properties"), envp)

  // categories.json
  mut cats = bytes(512)
  byte(cats, 91)
  byte(cats, 123); add_jkv_str(cats, "", "name", "Product defects", 1)
  add_jkey(cats, " ", "matchedStatuses"); byte(cats, 91); add_json_str(cats, "failed"); byte(cats, 93); byte(cats, 125)
  add(cats, ", ")
  byte(cats, 123); add_jkv_str(cats, "", "name", "Test infrastructure defects", 1)
  add_jkey(cats, " ", "matchedStatuses"); byte(cats, 91); add_json_str(cats, "broken"); byte(cats, 93); byte(cats, 125)
  byte(cats, 93); add_nl(cats)
  write_file_bytes(path_join(out_dir, "categories.json"), cats)

  for i in irange(0, r.n_tests) {
    let uuid = str_join3(r.run_id, "-", int_str(i))
    let suite = get_str(r, r.t_suite[i])
    let name = get_str(r, r.t_name[i])
    let st = r.t_status[i]
    mut al_st = "passed"
    if st == 1 { al_st = "failed" } else {
      if st == 2 { al_st = "skipped" }
    }
    let st_ms = r.started_ms + int(r.t_start_us[i] / 1000)
    mut du_ms = int(r.t_dur_us[i] / 1000)
    if du_ms < 0 { du_ms = 0 }
    let sp_ms = st_ms + du_ms

    mut j = bytes(2048)
    byte(j, 123); add_nl(j)
    add_jkv_str(j, "  ", "uuid", uuid, 1); add_nl(j)
    add_jkv_str(j, "  ", "historyId", str_join3(suite, "::", name), 1); add_nl(j)
    add_jkv_str(j, "  ", "name", name, 1); add_nl(j)
    add_jkv_str(j, "  ", "fullName", str_join3(suite, "::", name), 1); add_nl(j)
    add_jkv_str(j, "  ", "status", al_st, 1); add_nl(j)
    add_jkv_str(j, "  ", "stage", "finished", 1); add_nl(j)
    add_jkv_int(j, "  ", "start", st_ms, 1); add_nl(j)
    add_jkv_int(j, "  ", "stop", sp_ms, 1); add_nl(j)

    let out_msg = get_str(r, r.t_output[i])
    if len(out_msg) > 0 || st == 3 {
      add_jkey(j, "  ", "statusDetails"); byte(j, 123)
      add_jkv_str(j, "", "message", out_msg, 1)
      byte(j, 34); add(j, "flaky"); byte(j, 34)
      if st == 3 { add(j, ":true") } else { add(j, ":false") }
      byte(j, 125); byte(j, 44); add_nl(j)
    }

    add_jkey(j, "  ", "labels"); byte(j, 91)
    mut fl = 1
    fl = _add_allure_label(j, fl, "suite", suite)
    fl = _add_allure_label(j, fl, "framework", "airbug-rush")
    fl = _add_allure_label(j, fl, "epic", get_str(r, r.meta.t_epic[i]))
    fl = _add_allure_label(j, fl, "feature", get_str(r, r.meta.t_feature[i]))
    fl = _add_allure_label(j, fl, "story", get_str(r, r.meta.t_story[i]))
    fl = _add_allure_label(j, fl, "severity", get_str(r, r.meta.t_severity[i]))
    fl = _add_allure_label(j, fl, "owner", get_str(r, r.meta.t_owner[i]))
    fl = _add_allure_label(j, fl, "layer", get_str(r, r.meta.t_layer[i]))
    fl = _add_allure_label(j, fl, "tag", get_str(r, r.meta.t_tags[i]))
    byte(j, 93); byte(j, 44); add_nl(j)

    add_jkey(j, "  ", "links"); byte(j, 91)
    let lks = get_str(r, r.meta.t_links[i])
    if len(lks) > 0 { _add_json_kv_lines(j, lks, "type", "url", 58) }
    byte(j, 93); byte(j, 44); add_nl(j)

    add_jkey(j, "  ", "parameters"); byte(j, 91)
    let prs = get_str(r, r.meta.t_params[i])
    if len(prs) > 0 { _add_json_kv_lines(j, prs, "name", "value", 61) }
    byte(j, 93); byte(j, 44); add_nl(j)

    add_jkey(j, "  ", "steps"); byte(j, 91)
    let steps_s = get_str(r, r.meta.t_steps[i])
    if len(steps_s) > 0 {
      let sb = data(steps_s)
      mut sp_start = 0
      mut first_sp = 1
      for k in irange(0, sb.n + 1) {
        if k == sb.n || sb.data[k] == 10 {
          if k > sp_start {
            if !first_sp { add(j, ", ") }
            byte(j, 123)
            add_jkv_str(j, "", "name", io_string(sb.data, sp_start, k - sp_start), 1)
            add_jkv_str(j, " ", "status", "passed", 1)
            add_jkv_str(j, " ", "stage", "finished", 0)
            byte(j, 125)
            first_sp = 0
          }
          sp_start = k + 1
        }
      }
    }
    byte(j, 93); byte(j, 44); add_nl(j)

    add_jkey(j, "  ", "attachments"); byte(j, 91)
    let ats = get_str(r, r.meta.t_attach[i])
    if len(ats) > 0 {
      let ab = data(ats)
      mut as_start = 0
      mut first_at = 1
      mut att_k = 0
      for k in irange(0, ab.n + 1) {
        if k == ab.n || ab.data[k] == 10 {
          if k > as_start {
            let ln = io_string(ab.data, as_start, k - as_start)
            let eqp = str_find(ln, "=", 0)
            mut aname = ln
            mut aval = ""
            if eqp >= 0 {
              aname = str_slice(ln, 0, eqp)
              aval = str_slice(ln, eqp + 1, len(ln))
            }
            let src_f = str_join3(uuid, "-att-", str_cat(int_str(att_k), ".txt"))
            mut afb = bytes(len(aval) + 2)
            add(afb, aval); add_nl(afb)
            write_file_bytes(path_join(out_dir, src_f), afb)
            if !first_at { add(j, ", ") }
            byte(j, 123)
            add_jkv_str(j, "", "name", aname, 1)
            add_jkv_str(j, " ", "source", src_f, 1)
            add_jkv_str(j, " ", "type", "text/plain", 0)
            byte(j, 125)
            first_at = 0
            att_k += 1
          }
          as_start = k + 1
        }
      }
    }
    byte(j, 93); add_nl(j)
    byte(j, 125); add_nl(j)
    write_file_bytes(path_join(out_dir, str_cat(uuid, "-result.json")), j)
  }
}

fn write_run_artifacts(r: RunData, run_dir: str, opts: CliOpts) {
  ensure_dir_p(run_dir)
  write_file_bytes(path_join(run_dir, "manifest.json"), build_manifest_json(r))
  write_file_bytes(path_join(run_dir, "progress.json"), build_progress_json(r))
  let rep = build_report_json(r)
  write_file_bytes(path_join(run_dir, "report.json"), rep)
  write_file_bytes(path_join(run_dir, "output.log"), r.raw_log)
  let html = build_html(r)
  write_file_bytes(path_join(run_dir, "index.html"), html)
  if len(opts.junit_path) > 0 {
    write_file_bytes(opts.junit_path, build_junit_xml(r))
  }
  if len(opts.json_path) > 0 {
    write_file_bytes(opts.json_path, rep)
  }
  if len(opts.html_path) > 0 {
    write_file_bytes(opts.html_path, html)
  }
  if len(opts.allure_dir) > 0 {
    write_allure_results(r, opts.allure_dir)
  }
  if r.benches.n > 0 {
    let md = build_bench_markdown(r)
    let csv = build_bench_csv(r)
    write_file_bytes(path_join(run_dir, "benchmarks.md"), md)
    write_file_bytes(path_join(run_dir, "benchmarks.csv"), csv)
    if len(opts.bench.md_path) > 0 { write_file_bytes(opts.bench.md_path, md) }
    if len(opts.bench.csv_path) > 0 { write_file_bytes(opts.bench.csv_path, csv) }
  }
}

fn _push_reporter_env(mut argv: Bytes, r: RunData, cfg: ExtConfig, run_dir: str, opts: CliOpts) {
  let env_bin = resolve_bin("env")
  if len(env_bin) == 0 { return 0 }
  argv_push(argv, env_bin)
  argv_push(argv, str_cat("AIRBUG_RUN_DIR=", run_dir))
  argv_push(argv, str_cat("AIRBUG_REPORT_JSON=", path_join(run_dir, "report.json")))
  argv_push(argv, str_cat("AIRBUG_MANIFEST_JSON=", path_join(run_dir, "manifest.json")))
  argv_push(argv, str_cat("AIRBUG_HTML_REPORT=", path_join(run_dir, "index.html")))
  argv_push(argv, str_cat("AIRBUG_TOTAL=", int_str(r.n_tests)))
  argv_push(argv, str_cat("AIRBUG_PASSED=", int_str(r.passed)))
  argv_push(argv, str_cat("AIRBUG_FAILED=", int_str(r.failed)))
  argv_push(argv, str_cat("AIRBUG_SKIPPED=", int_str(r.skipped)))
  argv_push(argv, str_cat("AIRBUG_FLAKY=", int_str(r.flaky)))
  push_nul_env(argv, cfg.env_pairs)
  push_nul_env(argv, opts.env_extra)
  return 1
}

fn run_custom_reporters(r: RunData, cfg: ExtConfig, run_dir: str, opts: CliOpts) -> int {
  let sh_bin = resolve_bin("sh")
  if len(sh_bin) == 0 { return 0 }

  for i in irange(0, cfg.reporters.n) {
    let name = cfg_str(cfg, cfg.reporters.r_name[i])
    let active = cfg.reporters.r_enabled[i] == 1 || csv_has(opts.reporters_csv, name)
    if active {
      let tmpl = cfg_str(cfg, cfg.reporters.r_cmd[i])
      if len(tmpl) > 0 {
        let cmd = expand_template(tmpl, r, opts, r.runners_used, run_dir)
        mut argv = bytes(512)
        _push_reporter_env(argv, r, cfg, run_dir, opts)
        argv_push(argv, sh_bin)
        argv_push(argv, "-c")
        argv_push(argv, str_join3("cd ", sh_quote(r.root), str_cat(" && ", cmd)))
        let rc = run_capture(argv, path_join(run_dir, str_join3("reporter_", name, ".log")))
        if rc != 0 {
          err_line(str_join3("airbug-rush: reporter '", name, str_cat("' failed with exit ", int_str(rc))))
        }
      }
    }
  }

  if len(opts.reporters_csv) > 0 {
    let rb = data(opts.reporters_csv)
    mut st = 0
    for i in irange(0, rb.n + 1) {
      if i == rb.n || rb.data[i] == 44 {
        if i > st {
          let tok = str_trim(io_string(rb.data, st, i - st))
          if find_reporter_cfg(cfg, tok) < 0 {
            if is_file_or_link(tok) {
              mut argv = bytes(512)
              _push_reporter_env(argv, r, cfg, run_dir, opts)
              argv_push(argv, tok)
              argv_push(argv, path_join(run_dir, "report.json"))
              argv_push(argv, run_dir)
              let rc = run_capture(argv, path_join(run_dir, str_join3("reporter_cli_", int_str(i), ".log")))
              if rc != 0 {
                err_line(str_join3("airbug-rush: reporter script '", tok, str_cat("' failed with exit ", int_str(rc))))
              }
            } else {
              err_line(str_cat("airbug-rush: unknown reporter: ", tok))
            }
          }
        }
        st = i + 1
      }
    }
  }
  return 1
}
