// Benchmarking engine: native Rush benches (benches/bench_*.r), native shell command runner, cargo/criterion/go/airbug/plugin runners, baselines & regression gating.

fn find_rush_benches(dir_path: str) -> Bytes {
  mut out = bytes(1024)
  if !is_dir(dir_path) { return out }
  mut buf = u8_buf(131072)
  let sz = io_listdir(dir_path, buf)
  if sz <= 0 { return out }
  mut i = 0
  while i < sz {
    i += 1
    let start = i
    while i < sz && buf[i] != 0 { i += 1 }
    let fname = io_string(buf, start, i - start)
    if str_ends(fname, ".r") {
      let full = path_join(dir_path, fname)
      if is_file(full) && (str_begins(fname, "bench_") || has_attr_tag(full, "[bench")) {
        argv_push(out, full)
      }
    }
    i += 1
  }
  return out
}

fn is_valid_bench_engine_cfg(cfg: ExtConfig, name: str) -> int {
  if str_eq(name, "auto") || str_eq(name, "shell") || str_eq(name, "hyperfine") || str_eq(name, "airbug") || str_eq(name, "criterion") {
    return 1
  }
  return find_engine_cfg(cfg, name) >= 0
}

fn detect_bench_engine_cfg(cfg: ExtConfig, root: str) -> str {
  if is_file(root) && str_ends(root, ".r") { return "rush" }
  if find_rush_benches(path_join(root, "benches")).n > 0 { return "rush" }
  if find_attr_files(path_join(root, "src"), "[bench").n > 0 { return "rush" }
  if find_rush_benches(root).n > 0 { return "rush" }
  for i in irange(0, cfg.engines.n) {
    let det = cfg_str(cfg, cfg.engines.e_detect[i])
    if len(det) > 0 {
      let cand = path_join(root, det)
      if is_file_or_link(cand) || is_dir(cand) {
        return cfg_str(cfg, cfg.engines.e_name[i])
      }
    }
  }
  if is_file(path_join(root, "Cargo.toml")) { return "cargo" }
  if is_file(path_join(root, "go.mod")) { return "go" }
  return "shell"
}

fn run_bench_rush_file(mut r: RunData, cfg: ExtConfig, file_path: str, work_dir: str, file_idx: int, opts: CliOpts) -> int {
  let rush_bin = resolve_bin("rush-asm")
  if len(rush_bin) == 0 {
    let tid = upsert_test(r, "rush", file_path, "rush")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, "cannot start rush-asm: not found in PATH")
    }
    return 127
  }
  mut target_path = file_path
  mut plat = opts.platform
  if len(plat) == 0 { plat = detect_host_platform() }
  let attr_merged = preprocess_attr_file(file_path, 1, plat, opts.group_filter)
  if attr_merged.n > 0 {
    let prep_p = path_join(work_dir, str_join3("bench_prep_", int_str(file_idx), ".r"))
    if write_file_bytes(prep_p, attr_merged) {
      target_path = prep_p
    }
  } else {
    let fbytes = read_file_bytes(file_path)
    if !fbytes.bad {
      let ftxt = bstr(fbytes)
      if (str_has(ftxt, "ab_bench_new(") || str_has(ftxt, "ab_suite(")) && !str_has(ftxt, "fn ab_suite(") && !str_has(ftxt, "use airbug") {
        let lib_p = resolve_airbug_lib()
        if len(lib_p) > 0 {
          let lbytes = read_file_bytes(lib_p)
          if !lbytes.bad {
            mut merged = bytes(lbytes.n + fbytes.n + 8)
            add_span(merged, lbytes.data, 0, lbytes.n)
            byte(merged, 10)
            add_span(merged, fbytes.data, 0, fbytes.n)
            let prep_p = path_join(work_dir, str_join3("bench_prep_", int_str(file_idx), ".r"))
            if write_file_bytes(prep_p, merged) {
              target_path = prep_p
            }
          }
        }
      }
    }
  }

  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, "rush", work_dir)
  argv_push(argv, str_cat("AIRBUG_BENCH_WARMUP=", int_str(opts.bench.warmup)))
  argv_push(argv, str_cat("AIRBUG_BENCH_RUNS=", int_str(opts.bench.runs)))
  argv_push(argv, str_cat("AIRBUG_BENCH_OUTLIERS=", opts.bench.outlier_mode))
  argv_push(argv, rush_bin)
  argv_push(argv, "--io")
  argv_push(argv, target_path)
  push_extra_args(argv, opts)

  let log_p = path_join(work_dir, str_join3("bench_rush_", int_str(file_idx), ".log"))
  let t0 = clock_ns()
  let code = run_capture(argv, log_p)
  let wall_us = int((clock_ns() - t0) / 1000)
  let log = read_file_bytes(log_p)
  mut eff_parser = opts.parser_override
  if len(eff_parser) == 0 { eff_parser = "bench" }
  parse_output_ctx(r, ParseCtx {
    engine: "rush", parser: eff_parser, suite: file_path, work_dir: work_dir, exit_code: code, wall_us: wall_us,
  }, log)
  return code
}

fn run_bench_shell(mut r: RunData, cfg: ExtConfig, work_dir: str, opts: CliOpts, bench_name: str, cmd_tmpl: str) -> int {
  if len(cmd_tmpl) == 0 {
    let tid = upsert_test(r, "shell", str_cat(bench_name, "::missing_cmd"), "shell")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, "missing --cmd for shell bench")
    }
    return 1
  }
  let sh_bin = resolve_bin("sh")
  if len(sh_bin) == 0 { return 127 }
  let expanded = expand_template(cmd_tmpl, r, opts, "shell", work_dir)
  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, "shell", work_dir)
  argv_push(argv, sh_bin)
  argv_push(argv, "-c")
  argv_push(argv, str_join3("cd ", sh_quote(opts.root), str_cat(" && ", expanded)))

  let log_p = path_join(work_dir, "bench_shell.log")
  mut warm = opts.bench.warmup
  if warm < 0 { warm = 0 }
  for w in irange(0, warm) {
    let wrc = run_capture(argv, log_p)
    if wrc != 0 {
      let tid = upsert_test(r, "bench", bench_name, "shell")
      if tid >= 0 {
        r.t_status[tid] = 1
        append_output(r, tid, str_cat("shell warmup failed with exit ", int_str(wrc)))
      }
      return wrc
    }
  }

  mut samples = opts.bench.runs
  if samples < 3 { samples = 3 }
  if samples > 100 { samples = 100 }
  mut times = f64_buf(samples)
  for k in irange(0, samples) {
    let t0 = clock_ns()
    let rc = run_capture(argv, log_p)
    let dt = float(clock_ns() - t0)
    if rc != 0 {
      let tid = upsert_test(r, "bench", bench_name, "shell")
      if tid >= 0 {
        r.t_status[tid] = 1
        append_output(r, tid, str_cat("shell bench run failed with exit ", int_str(rc)))
      }
      return rc
    }
    times[k] = dt
  }

  for i in irange(0, samples) {
    mut j = i
    while j > 0 && times[j - 1] > times[j] {
      let tmp = times[j - 1]
      times[j - 1] = times[j]
      times[j] = tmp
      j -= 1
    }
  }

  let raw_q1 = times[int(samples / 4)]
  let raw_q3 = times[int((3 * samples) / 4)]
  let iqr = raw_q3 - raw_q1
  let lo_f = raw_q1 - 1.5 * iqr
  let hi_f = raw_q3 + 1.5 * iqr
  let rm_up = str_eq(opts.bench.outlier_mode, "remove-upper")
  let rm_lo = str_eq(opts.bench.outlier_mode, "remove-lower")
  let rm_all = str_eq(opts.bench.outlier_mode, "remove-all")

  mut kept_buf = f64_buf(samples)
  mut kept = 0
  for i in irange(0, samples) {
    let v = times[i]
    mut drop = 0
    if rm_up && v > hi_f { drop = 1 }
    if rm_lo && v < lo_f { drop = 1 }
    if rm_all && (v < lo_f || v > hi_f) { drop = 1 }
    if !drop {
      kept_buf[kept] = v
      kept += 1
    }
  }
  mut n_out = samples - kept
  if kept < 3 {
    for i in irange(0, samples) { kept_buf[i] = times[i] }
    kept = samples
    n_out = 0
  }

  let min_ns = kept_buf[0]
  let max_ns = kept_buf[kept - 1]
  let q1_ns = kept_buf[int(kept / 4)]
  let med_ns = kept_buf[int(kept / 2)]
  let q3_ns = kept_buf[int((3 * kept) / 4)]
  let p95_ns = kept_buf[int(((kept - 1) * 95) / 100)]
  let p99_ns = kept_buf[int(((kept - 1) * 99) / 100)]

  mut sum = 0.0
  for i in irange(0, kept) { sum += kept_buf[i] }
  let mean_ns = sum / float(kept)
  mut var = 0.0
  for i in irange(0, kept) {
    let d = kept_buf[i] - mean_ns
    var += d * d
  }
  let sd_ns = sqrt(var / float(kept))
  let err_ns = 3.2905 * sd_ns / sqrt(float(kept))
  mut ops = 0.0
  if med_ns > 0.0 { ops = 1000000000.0 / med_ns }

  record_bench(r, BenchSample {
    suite: "shell", name: bench_name, med: med_ns, mn: min_ns, mx: max_ns, mean: mean_ns, sd: sd_ns, ops: ops,
    err: err_ns, q1: q1_ns, q3: q3_ns, p95: p95_ns, p99: p99_ns, is_base: 0, samples: kept,
    outliers: n_out, alloc_b: -1, params: "", cat: "",
  })
  return 0
}

fn _run_bench_external(mut r: RunData, cfg: ExtConfig, engine: str, work_dir: str, opts: CliOpts) -> int {
  let ei = find_engine_cfg(cfg, engine)
  mut e_cmd = ""
  mut e_parser = "bench"
  mut e_cwd = ""
  if ei >= 0 {
    e_cmd = cfg_str(cfg, cfg.engines.e_cmd[ei])
    e_cwd = cfg_str(cfg, cfg.engines.e_cwd[ei])
    let ep = cfg_str(cfg, cfg.engines.e_parser[ei])
    if len(ep) > 0 && !str_eq(ep, engine) && !str_eq(ep, "auto") {
      e_parser = ep
    }
  }
  mut eff_parser = opts.parser_override
  if len(eff_parser) == 0 { eff_parser = e_parser }
  let target_cwd = _resolve_cwd(opts.root, e_cwd)

  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, engine, work_dir)
  mut used_direct = 0

  if len(e_cmd) == 0 && len(opts.custom_cmd) == 0 {
    if str_eq(engine, "cargo") || str_eq(engine, "criterion") {
      let bin = resolve_bin("cargo")
      if len(bin) == 0 {
        let tid = upsert_test(r, engine, str_cat(engine, "::missing"), engine)
        if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start cargo: not found") }
        return 127
      }
      argv_push(argv, bin); argv_push(argv, "bench")
      let man = path_join(target_cwd, "Cargo.toml")
      if is_file(man) { argv_push(argv, "--manifest-path"); argv_push(argv, man) }
      if len(opts.filter) > 0 { argv_push(argv, opts.filter) }
      push_extra_args(argv, opts)
      used_direct = 1
    } else {
      if str_eq(engine, "go") {
        let bin = resolve_bin("go")
        if len(bin) == 0 {
          let tid = upsert_test(r, "go", "go::missing", "go")
          if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start go: not found") }
          return 127
        }
        mut bpat = opts.filter
        if len(bpat) == 0 { bpat = "." }
        argv_push(argv, bin); argv_push(argv, "test"); argv_push(argv, "-C"); argv_push(argv, target_cwd)
        argv_push(argv, str_cat("-bench=", bpat)); argv_push(argv, "-benchmem"); argv_push(argv, "./...")
        push_extra_args(argv, opts)
        eff_parser = "go-bench"
        used_direct = 1
      } else {
        if str_eq(engine, "airbug") {
          let bin = resolve_bin("cargo")
          if len(bin) == 0 {
            let tid = upsert_test(r, "airbug", "airbug::missing", "airbug")
            if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start cargo airbug-bench") }
            return 127
          }
          argv_push(argv, bin); argv_push(argv, "airbug-bench")
          if len(opts.filter) > 0 { argv_push(argv, opts.filter) }
          push_extra_args(argv, opts)
          used_direct = 1
        }
      }
    }
  }

  if !used_direct {
    let sh_bin = resolve_bin("sh")
    if len(sh_bin) == 0 { return 127 }
    argv_push(argv, sh_bin)
    argv_push(argv, "-c")
    mut tmpl = opts.custom_cmd
    if len(tmpl) == 0 { tmpl = e_cmd }
    mut sh_cmd = bytes(256)
    add(sh_cmd, "cd "); add(sh_cmd, sh_quote(target_cwd)); add(sh_cmd, " && ")
    if len(tmpl) > 0 {
      add(sh_cmd, expand_template(tmpl, r, opts, engine, work_dir))
      if opts.extra_count > 0 && !str_has(tmpl, "{extra}") {
        byte(sh_cmd, 32); add(sh_cmd, nul_join_spaces(opts.extra))
      }
    } else {
      add(sh_cmd, "echo 'missing --cmd for bench engine' && exit 1")
    }
    argv_push(argv, bstr(sh_cmd))
  }

  let log_p = path_join(work_dir, str_join3("bench_", engine, ".log"))
  let t0 = clock_ns()
  let code = run_capture(argv, log_p)
  let wall_us = int((clock_ns() - t0) / 1000)
  let log = read_file_bytes(log_p)
  parse_output_ctx(r, ParseCtx {
    engine: engine, parser: eff_parser, suite: engine, work_dir: work_dir, exit_code: code, wall_us: wall_us,
  }, log)
  return code
}

fn run_bench_engine(mut r: RunData, cfg: ExtConfig, engine: str, work_dir: str, opts: CliOpts) -> int {
  if len(r.runners_used) == 0 {
    r.runners_used = engine
  } else {
    r.runners_used = str_join3(r.runners_used, ",", engine)
  }
  let hrc = run_hook_cmd(r, cfg, opts, engine, work_dir, str_cat("before_", engine), cfg.hooks.before_engine)
  if hrc != 0 {
    let tid = upsert_test(r, "hook", str_cat("before_", engine), engine)
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, str_cat("before_engine hook failed with exit ", int_str(hrc)))
    }
    return hrc
  }

  mut rc = 0
  if str_eq(engine, "rush") {
    mut files = bytes(512)
    if len(opts.custom_cmd) > 0 && str_ends(opts.custom_cmd, ".r") && is_file(opts.custom_cmd) {
      argv_push(files, opts.custom_cmd)
    } else {
      if is_file(opts.root) && str_ends(opts.root, ".r") {
        argv_push(files, opts.root)
      } else {
        mut bsub = find_rush_benches(path_join(opts.root, "benches"))
        if bsub.n > 0 {
          files = bsub
        } else {
          mut bsrc = find_attr_files(path_join(opts.root, "src"), "[bench")
          if bsrc.n > 0 {
            files = bsrc
          } else {
            files = find_rush_benches(opts.root)
          }
        }
      }
    }
    if files.n <= 0 {
      let tid = upsert_test(r, "rush", "rush::bench_discover", "rush")
      if tid >= 0 {
        r.t_status[tid] = 1
        append_output(r, tid, str_cat("no bench_*.r found under ", opts.root))
      }
      rc = 1
    } else {
      mut start = 0
      mut fidx = 0
      for i in irange(0, files.n) {
        if files.data[i] == 0 {
          if i > start {
            let fpath = io_string(files.data, start, i - start)
            let frc = run_bench_rush_file(r, cfg, fpath, work_dir, fidx, opts)
            if frc != 0 { rc = frc }
            fidx += 1
            if opts.fail_fast && frc != 0 { break }
          }
          start = i + 1
        }
      }
    }
  } else {
    if str_eq(engine, "shell") || str_eq(engine, "hyperfine") || (str_eq(engine, "custom") && len(opts.parser_override) == 0) {
      mut bname = opts.custom_cmd
      if len(bname) > 48 { bname = str_slice(bname, 0, 48) }
      if len(bname) == 0 { bname = "shell_cmd" }
      rc = run_bench_shell(r, cfg, work_dir, opts, bname, opts.custom_cmd)
    } else {
      rc = _run_bench_external(r, cfg, engine, work_dir, opts)
    }
  }

  run_hook_cmd(r, cfg, opts, engine, work_dir, str_cat("after_", engine), cfg.hooks.after_engine)
  return rc
}

fn _baseline_path(root_dir: str, name: str) -> str {
  if str_has(name, "/") || str_ends(name, ".json") { return name }
  return path_join(root_dir, path_join(".airbug/baselines", str_cat(name, ".json")))
}

fn save_bench_baseline(r: RunData, root_dir: str, name: str) -> int {
  let out_p = _baseline_path(root_dir, name)
  mut j = bytes(4096)
  byte(j, 123); add_nl(j)
  add_jkv_str(j, "  ", "schema", "airbug.baseline/1", 1); add_nl(j)
  add_jkv_str(j, "  ", "name", name, 1); add_nl(j)
  add_jkv_int(j, "  ", "saved_at_ms", io_now_ms(), 1); add_nl(j)
  add_jkey(j, "  ", "benchmarks"); byte(j, 91); add_nl(j)
  for bi in irange(0, r.benches.n) {
    if bi > 0 { byte(j, 44); add_nl(j) }
    add(j, "    {")
    add_jkv_str(j, "", "suite", get_str(r, r.benches.b_suite[bi]), 1)
    add_jkv_str(j, " ", "name", get_str(r, r.benches.b_name[bi]), 1)
    add_jkv_str(j, " ", "params", get_str(r, r.benches.st.b_params[bi]), 1)
    add_jkv_f64(j, " ", "median_ns", r.benches.b_med[bi], 1)
    add_jkv_f64(j, " ", "mean_ns", r.benches.b_mean[bi], 1)
    add_jkv_f64(j, " ", "error_ns", r.benches.st.b_err[bi], 1)
    add_jkv_f64(j, " ", "p95_ns", r.benches.st.b_p95[bi], 1)
    add_jkv_f64(j, " ", "min_ns", r.benches.b_min[bi], 1)
    add_jkv_f64(j, " ", "max_ns", r.benches.b_max[bi], 1)
    add_jkv_int(j, " ", "alloc_bytes", r.benches.st.b_alloc_b[bi], 1)
    add_jkv_f64(j, " ", "ops_per_sec", r.benches.b_ops[bi], 0)
    byte(j, 125)
  }
  add_nl(j); add(j, "  ]"); add_nl(j); byte(j, 125); add_nl(j)
  if write_file_bytes(out_p, j) { return 1 }
  return 0
}

fn compute_bdn_ratios_and_ranks(mut r: RunData) {
  let n = r.benches.n
  for i in irange(0, n) {
    let su_i = get_str(r, r.benches.b_suite[i])
    let pr_i = get_str(r, r.benches.st.b_params[i])
    mut rank = 1
    mut base_mean = 0.0
    for j in irange(0, n) {
      let same_grp = str_eq(su_i, get_str(r, r.benches.b_suite[j])) && str_eq(pr_i, get_str(r, r.benches.st.b_params[j]))
      if same_grp {
        if r.benches.st.b_is_base[j] == 1 && base_mean <= 0.0 {
          base_mean = r.benches.b_mean[j]
        }
        if r.benches.b_med[j] > 0.0 && r.benches.b_med[j] < r.benches.b_med[i] {
          rank += 1
        }
      }
    }
    r.benches.st.b_rank[i] = rank
    if base_mean > 0.0 && r.benches.b_mean[i] > 0.0 {
      r.benches.st.b_ratio[i] = r.benches.b_mean[i] / base_mean
    } else {
      r.benches.st.b_ratio[i] = 0.0
    }
  }
}

fn _json_find_str(src: str, key: str, pos: int) -> int {
  mut pat = bytes(len(key) + 4)
  byte(pat, 34); add(pat, key); byte(pat, 34)
  return str_find(src, bstr(pat), pos)
}

fn _json_read_quoted_after(src: str, pos: int) -> str {
  let col = str_find(src, ":", pos)
  if col < 0 { return "" }
  let sb = data(src)
  mut i = col + 1
  while i < sb.n && sb.data[i] != 34 { i += 1 }
  if i >= sb.n { return "" }
  let st = i + 1
  mut en = st
  while en < sb.n && sb.data[en] != 34 { en += 1 }
  return str_slice(src, st, en)
}

fn _json_read_num_after(src: str, pos: int) -> num {
  let col = str_find(src, ":", pos)
  if col < 0 { return 0.0 }
  let sb = data(src)
  mut i = col + 1
  while i < sb.n && (sb.data[i] <= 32 || sb.data[i] == 34) { i += 1 }
  let st = i
  while i < sb.n && ((sb.data[i] >= 48 && sb.data[i] <= 57) || sb.data[i] == 46 || sb.data[i] == 45) {
    i += 1
  }
  if i <= st { return 0.0 }
  return parse_f64_str(str_slice(src, st, i))
}

fn compare_bench_baseline(mut r: RunData, root_dir: str, name: str, gate_pct: num) -> int {
  let p = _baseline_path(root_dir, name)
  let fb = read_file_bytes(p)
  if fb.bad {
    err_line(str_cat("airbug-rush: baseline not found: ", p))
    return -1
  }
  let s = bstr(fb)
  let sl = len(s)
  mut pos = str_find(s, "benchmarks", 0)
  if pos < 0 { pos = 0 }
  mut regressions = 0

  while pos < sl {
    let np = _json_find_str(s, "name", pos)
    if np < 0 { break }
    let bname = _json_read_quoted_after(s, np + 6)
    let mp = _json_find_str(s, "median_ns", np + 6)
    if mp < 0 { break }
    let base_med = _json_read_num_after(s, mp + 11)
    pos = mp + 11
    if len(bname) > 0 && base_med > 0.0 {
      for bi in irange(0, r.benches.n) {
        if str_eq(get_str(r, r.benches.b_name[bi]), bname) {
          let med = r.benches.b_med[bi]
          let delta = ((med - base_med) / base_med) * 100.0
          r.benches.b_base_med[bi] = base_med
          r.benches.b_delta_pct[bi] = delta
          if gate_pct > 0.0 && delta > gate_pct {
            r.benches.b_regressed[bi] = 1
            regressions += 1
          }
        }
      }
    }
  }
  return regressions
}
