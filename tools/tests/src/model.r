// Columnar in-memory store for test runs, suites, steps, metadata, defects, and benches.

struct BenchOpts {
  warmup: int,
  runs: int,
  save_baseline: str,
  compare_baseline: str,
  gate_pct: num,
  outlier_mode: str,
  job: str,
  md_path: str,
  csv_path: str,
}

struct CliOpts {
  cmd: str,
  engine: str,
  engines_csv: str,
  root: str,
  filter: str,
  tag: str,
  retries: int,
  fail_fast: int,
  junit_path: str,
  json_path: str,
  html_path: str,
  out_dir: str,
  title: str,
  update_snaps: int,
  custom_cmd: str,
  quiet: int,
  extra: Bytes,
  extra_count: int,
  config_path: str,
  profile: str,
  plugins_csv: str,
  reporters_csv: str,
  parser_override: str,
  env_extra: Bytes,
  bench: BenchOpts,
  otlp_endpoint: str,
  dashboard_port: int,
  debug_mode: int,
  group_filter: str,
  platform: str,
  jobs: int,
  allure_dir: str,
}

struct MetaCols {
  t_epic: i64_buf,
  t_feature: i64_buf,
  t_story: i64_buf,
  t_severity: i64_buf,
  t_tags: i64_buf,
  t_steps: i64_buf,
  t_owner: i64_buf,
  t_layer: i64_buf,
  t_links: i64_buf,
  t_params: i64_buf,
  t_attach: i64_buf,
}

struct BenchStatsCols {
  b_err: f64_buf,
  b_q1: f64_buf,
  b_q3: f64_buf,
  b_p95: f64_buf,
  b_p99: f64_buf,
  b_ratio: f64_buf,
  b_rank: i64_buf,
  b_is_base: i64_buf,
  b_samples: i64_buf,
  b_outliers: i64_buf,
  b_alloc_b: i64_buf,
  b_params: i64_buf,
  b_cat: i64_buf,
}

struct BenchCols {
  n: int,
  b_suite: i64_buf,
  b_name: i64_buf,
  b_med: f64_buf,
  b_min: f64_buf,
  b_max: f64_buf,
  b_mean: f64_buf,
  b_sd: f64_buf,
  b_ops: f64_buf,
  b_base_med: f64_buf,
  b_delta_pct: f64_buf,
  b_regressed: i64_buf,
  st: BenchStatsCols,
}

struct RunData {
  run_id: str,
  kind: str,
  title: str,
  root: str,
  started_ms: int,
  t0_ns: int,
  total_dur_us: int,
  pool: Bytes,
  cap: int,
  n_tests: int,
  t_suite: i64_buf,
  t_name: i64_buf,
  t_engine: i64_buf,
  t_status: i64_buf,      // 0=pass, 1=fail, 2=skip, 3=flaky
  t_start_us: i64_buf,
  t_dur_us: i64_buf,
  t_output: i64_buf,
  t_def_cat: i64_buf,
  t_def_rule: i64_buf,
  meta: MetaCols,
  benches: BenchCols,
  passed: int,
  failed: int,
  skipped: int,
  flaky: int,
  runners_used: str,
  raw_log: Bytes,
  otel: OtelCols,
}

struct OtelCols {
  n_logs: int,
  l_ts: i64_buf,
  l_lvl: i64_buf,
  l_src: i64_buf,
  l_msg: i64_buf,
  n_spans: int,
  s_trace: i64_buf,
  s_span: i64_buf,
  s_parent: i64_buf,
  s_name: i64_buf,
  s_t0: i64_buf,
  s_t1: i64_buf,
  s_status: i64_buf,
  n_metrics: int,
  m_name: i64_buf,
  m_val: f64_buf,
  m_unit: i64_buf,
  m_ts: i64_buf,
}

fn new_run(run_id: str, title: str, root: str) -> RunData {
  let cap = 2048
  let bcap = 512
  let ocap = 512
  return RunData {
    run_id: run_id,
    kind: "test",
    title: title,
    root: root,
    started_ms: io_now_ms(),
    t0_ns: clock_ns(),
    total_dur_us: 0,
    pool: bytes(65536),
    cap: cap,
    n_tests: 0,
    t_suite: i64_buf(cap),
    t_name: i64_buf(cap),
    t_engine: i64_buf(cap),
    t_status: i64_buf(cap),
    t_start_us: i64_buf(cap),
    t_dur_us: i64_buf(cap),
    t_output: i64_buf(cap),
    t_def_cat: i64_buf(cap),
    t_def_rule: i64_buf(cap),
    meta: MetaCols {
      t_epic: i64_buf(cap),
      t_feature: i64_buf(cap),
      t_story: i64_buf(cap),
      t_severity: i64_buf(cap),
      t_tags: i64_buf(cap),
      t_steps: i64_buf(cap),
      t_owner: i64_buf(cap),
      t_layer: i64_buf(cap),
      t_links: i64_buf(cap),
      t_params: i64_buf(cap),
      t_attach: i64_buf(cap),
    },
    benches: BenchCols {
      n: 0,
      b_suite: i64_buf(bcap),
      b_name: i64_buf(bcap),
      b_med: f64_buf(bcap),
      b_min: f64_buf(bcap),
      b_max: f64_buf(bcap),
      b_mean: f64_buf(bcap),
      b_sd: f64_buf(bcap),
      b_ops: f64_buf(bcap),
      b_base_med: f64_buf(bcap),
      b_delta_pct: f64_buf(bcap),
      b_regressed: i64_buf(bcap),
      st: BenchStatsCols {
        b_err: f64_buf(bcap),
        b_q1: f64_buf(bcap),
        b_q3: f64_buf(bcap),
        b_p95: f64_buf(bcap),
        b_p99: f64_buf(bcap),
        b_ratio: f64_buf(bcap),
        b_rank: i64_buf(bcap),
        b_is_base: i64_buf(bcap),
        b_samples: i64_buf(bcap),
        b_outliers: i64_buf(bcap),
        b_alloc_b: i64_buf(bcap),
        b_params: i64_buf(bcap),
        b_cat: i64_buf(bcap),
      },
    },
    passed: 0,
    failed: 0,
    skipped: 0,
    flaky: 0,
    runners_used: "",
    raw_log: bytes(8192),
    otel: OtelCols {
      n_logs: 0,
      l_ts: i64_buf(ocap),
      l_lvl: i64_buf(ocap),
      l_src: i64_buf(ocap),
      l_msg: i64_buf(ocap),
      n_spans: 0,
      s_trace: i64_buf(ocap),
      s_span: i64_buf(ocap),
      s_parent: i64_buf(ocap),
      s_name: i64_buf(ocap),
      s_t0: i64_buf(ocap),
      s_t1: i64_buf(ocap),
      s_status: i64_buf(ocap),
      n_metrics: 0,
      m_name: i64_buf(ocap),
      m_val: f64_buf(ocap),
      m_unit: i64_buf(ocap),
      m_ts: i64_buf(ocap),
    },
  }
}

fn intern(mut r: RunData, s: str) -> int {
  let n = len(s)
  if n == 0 { return 0 }
  let off = r.pool.n
  add(r.pool, s)
  return (off << 32) + n
}

fn get_str(r: RunData, span: int) -> str {
  if span == 0 { return "" }
  let off = span >> 32
  let n = span & 4294967295
  if n <= 0 || off < 0 || off + n > r.pool.n { return "" }
  return io_string(r.pool.data, off, n)
}

fn find_test(r: RunData, suite: str, name: str, engine: str) -> int {
  for i in irange(0, r.n_tests) {
    if str_eq(get_str(r, r.t_name[i]), name) && str_eq(get_str(r, r.t_suite[i]), suite) && str_eq(get_str(r, r.t_engine[i]), engine) {
      return i
    }
  }
  return -1
}

fn upsert_test(mut r: RunData, suite: str, name: str, engine: str) -> int {
  let ex = find_test(r, suite, name, engine)
  if ex >= 0 { return ex }
  if r.n_tests >= r.cap { return -1 }
  let i = r.n_tests
  r.t_suite[i] = intern(r, suite)
  r.t_name[i] = intern(r, name)
  r.t_engine[i] = intern(r, engine)
  r.t_status[i] = 0
  mut su = int((clock_ns() - r.t0_ns) / 1000)
  if su < 0 { su = 0 }
  r.t_start_us[i] = su
  r.t_dur_us[i] = 0
  r.meta.t_epic[i] = 0
  r.meta.t_feature[i] = 0
  r.meta.t_story[i] = 0
  r.meta.t_severity[i] = intern(r, "normal")
  r.meta.t_tags[i] = 0
  r.meta.t_steps[i] = 0
  r.meta.t_owner[i] = 0
  r.meta.t_layer[i] = 0
  r.meta.t_links[i] = 0
  r.meta.t_params[i] = 0
  r.meta.t_attach[i] = 0
  r.t_output[i] = 0
  r.t_def_cat[i] = 0
  r.t_def_rule[i] = 0
  r.n_tests += 1
  return i
}

fn append_meta_line(mut r: RunData, mut col: i64_buf, idx: int, line: str) {
  if idx < 0 || idx >= r.n_tests || len(line) == 0 { return 0 }
  let cur = get_str(r, col[idx])
  if len(cur) == 0 {
    col[idx] = intern(r, line)
  } else {
    col[idx] = intern(r, str_join3(cur, nl_str(), line))
  }
  return 1
}

fn append_step(mut r: RunData, idx: int, step_name: str) {
  if idx < 0 || idx >= r.n_tests || len(step_name) == 0 { return 0 }
  let cur = get_str(r, r.meta.t_steps[idx])
  if len(cur) == 0 {
    r.meta.t_steps[idx] = intern(r, step_name)
  } else {
    r.meta.t_steps[idx] = intern(r, str_join3(cur, nl_str(), step_name))
  }
  return 1
}

fn append_output(mut r: RunData, idx: int, msg: str) {
  if idx < 0 || idx >= r.n_tests || len(msg) == 0 { return 0 }
  let cur = get_str(r, r.t_output[idx])
  if len(cur) == 0 {
    r.t_output[idx] = intern(r, msg)
  } else {
    r.t_output[idx] = intern(r, str_join3(cur, nl_str(), msg))
  }
  return 1
}

struct BenchSample {
  suite: str,
  name: str,
  med: num,
  mn: num,
  mx: num,
  mean: num,
  sd: num,
  ops: num,
  err: num,
  q1: num,
  q3: num,
  p95: num,
  p99: num,
  is_base: int,
  samples: int,
  outliers: int,
  alloc_b: int,
  params: str,
  cat: str,
}

fn record_bench(mut r: RunData, bs: BenchSample) {
  if r.benches.n >= 512 { return 0 }
  let i = r.benches.n
  r.benches.b_suite[i] = intern(r, bs.suite)
  r.benches.b_name[i] = intern(r, bs.name)
  r.benches.b_med[i] = bs.med
  r.benches.b_min[i] = bs.mn
  r.benches.b_max[i] = bs.mx
  r.benches.b_mean[i] = bs.mean
  r.benches.b_sd[i] = bs.sd
  r.benches.b_ops[i] = bs.ops
  r.benches.b_base_med[i] = 0.0
  r.benches.b_delta_pct[i] = 0.0
  r.benches.b_regressed[i] = 0
  r.benches.st.b_err[i] = bs.err
  r.benches.st.b_q1[i] = bs.q1
  r.benches.st.b_q3[i] = bs.q3
  r.benches.st.b_p95[i] = bs.p95
  r.benches.st.b_p99[i] = bs.p99
  r.benches.st.b_ratio[i] = 0.0
  r.benches.st.b_rank[i] = 0
  r.benches.st.b_is_base[i] = bs.is_base
  r.benches.st.b_samples[i] = bs.samples
  r.benches.st.b_outliers[i] = bs.outliers
  r.benches.st.b_alloc_b[i] = bs.alloc_b
  r.benches.st.b_params[i] = intern(r, bs.params)
  r.benches.st.b_cat[i] = intern(r, bs.cat)
  r.benches.n += 1
  return 1
}

fn recompute_totals(mut r: RunData) {
  mut p = 0
  mut f = 0
  mut s = 0
  mut fl = 0
  for i in irange(0, r.n_tests) {
    let st = r.t_status[i]
    if st == 0 { p += 1 } else {
      if st == 1 { f += 1 } else {
        if st == 2 { s += 1 } else {
          if st == 3 { fl += 1; p += 1 }
        }
      }
    }
  }
  r.passed = p
  r.failed = f
  r.skipped = s
  r.flaky = fl
}

fn record_log(mut r: RunData, ts_ms: int, lvl: str, src: str, msg: str) {
  if r.otel.n_logs >= 512 { return 0 }
  let i = r.otel.n_logs
  r.otel.l_ts[i] = ts_ms
  r.otel.l_lvl[i] = intern(r, lvl)
  r.otel.l_src[i] = intern(r, src)
  r.otel.l_msg[i] = intern(r, msg)
  r.otel.n_logs += 1
  return 1
}

fn record_span(mut r: RunData, trace_id: str, span_id: str, parent_id: str, name: str, t0_ns: int, t1_ns: int, status: int) {
  if r.otel.n_spans >= 512 { return 0 }
  let i = r.otel.n_spans
  r.otel.s_trace[i] = intern(r, trace_id)
  r.otel.s_span[i] = intern(r, span_id)
  r.otel.s_parent[i] = intern(r, parent_id)
  r.otel.s_name[i] = intern(r, name)
  r.otel.s_t0[i] = t0_ns
  r.otel.s_t1[i] = t1_ns
  r.otel.s_status[i] = status
  r.otel.n_spans += 1
  return 1
}

fn record_metric(mut r: RunData, name: str, val: num, unit: str, ts_ms: int) {
  if r.otel.n_metrics >= 512 { return 0 }
  let i = r.otel.n_metrics
  r.otel.m_name[i] = intern(r, name)
  r.otel.m_val[i] = val
  r.otel.m_unit[i] = intern(r, unit)
  r.otel.m_ts[i] = ts_ms
  r.otel.n_metrics += 1
  return 1
}
