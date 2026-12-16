// Test framework registry, auto-detection, execution, hooks, retries/flaky detection, and multi-engine dispatch.

fn is_valid_engine_cfg(cfg: ExtConfig, name: str) -> int {
  if str_eq(name, "auto") { return 1 }
  return find_engine_cfg(cfg, name) >= 0
}

fn find_rush_tests(dir_path: str) -> Bytes {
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
      if is_file(full) && (str_begins(fname, "test_") || has_attr_tag(full, "[test")) {
        argv_push(out, full)
      }
    }
    i += 1
  }
  return out
}

fn find_csproj(dir_path: str) -> int {
  if !is_dir(dir_path) { return 0 }
  mut buf = u8_buf(65536)
  let sz = io_listdir(dir_path, buf)
  if sz <= 0 { return 0 }
  mut i = 0
  while i < sz {
    i += 1
    let start = i
    while i < sz && buf[i] != 0 { i += 1 }
    let fname = io_string(buf, start, i - start)
    if str_ends(fname, ".csproj") || str_ends(fname, ".sln") { return 1 }
    i += 1
  }
  return 0
}

fn detect_engine(root: str) -> str {
  if is_file(root) && str_ends(root, ".r") { return "rush" }
  let rtests = find_rush_tests(path_join(root, "tests"))
  if rtests.n > 0 { return "rush" }
  let rsrc = find_attr_files(path_join(root, "src"), "[test")
  if rsrc.n > 0 { return "rush" }
  let rroot = find_rush_tests(root)
  if rroot.n > 0 { return "rush" }
  let rg1 = find_attr_files(path_join(root, "tests"), "[test_gen")
  if rg1.n > 0 { return "rush" }
  let rg2 = find_attr_files(path_join(root, "src"), "[test_gen")
  if rg2.n > 0 { return "rush" }
  if is_file(path_join(root, "Cargo.toml")) { return "cargo" }
  if is_file(path_join(root, "pyproject.toml")) || is_file(path_join(root, "pytest.ini")) { return "pytest" }
  if is_file(path_join(root, "vitest.config.ts")) || is_file(path_join(root, "vitest.config.js")) { return "vitest" }
  if is_file(path_join(root, "jest.config.js")) || is_file(path_join(root, "jest.config.ts")) { return "jest" }
  if is_file(path_join(root, "go.mod")) { return "go" }
  if find_csproj(root) { return "dotnet" }
  if is_file(path_join(root, "package.json")) { return "vitest" }
  return "rush"
}

fn detect_engine_cfg(cfg: ExtConfig, root: str) -> str {
  if len(cfg.default_engine) > 0 && !str_eq(cfg.default_engine, "auto") {
    return cfg.default_engine
  }
  for i in irange(0, cfg.engines.n) {
    let det = cfg_str(cfg, cfg.engines.e_detect[i])
    if len(det) > 0 {
      let cand = path_join(root, det)
      if is_file_or_link(cand) || is_dir(cand) {
        return cfg_str(cfg, cfg.engines.e_name[i])
      }
    }
  }
  if cfg.codegens.n > 0 { return "rush" }
  return detect_engine(root)
}

fn push_nul_env(mut argv: Bytes, b: Bytes) {
  mut start = 0
  for i in irange(0, b.n) {
    if b.data[i] == 0 {
      if i > start {
        argv_push(argv, io_string(b.data, start, i - start))
      }
      start = i + 1
    }
  }
}

fn push_semi_env(mut argv: Bytes, s: str) {
  if len(s) == 0 { return 0 }
  let b = data(s)
  mut start = 0
  for i in irange(0, b.n + 1) {
    if i == b.n || b.data[i] == 59 {
      if i > start {
        let tok = str_trim(io_string(b.data, start, i - start))
        if len(tok) > 0 { argv_push(argv, tok) }
      }
      start = i + 1
    }
  }
  return 1
}

fn push_env_wrapper_cfg(mut argv: Bytes, cfg: ExtConfig, opts: CliOpts, engine: str, run_dir: str) {
  let env_bin = resolve_bin("env")
  if len(env_bin) == 0 { return 0 }
  argv_push(argv, env_bin)
  if len(engine) > 0 { argv_push(argv, str_cat("AIRBUG_ENGINE=", engine)) }
  if len(run_dir) > 0 { argv_push(argv, str_cat("AIRBUG_RUN_DIR=", run_dir)) }
  if len(opts.filter) > 0 { argv_push(argv, str_cat("AIRBUG_FILTER=", opts.filter)) }
  if len(opts.tag) > 0 { argv_push(argv, str_cat("AIRBUG_TAG=", opts.tag)) }
  if opts.update_snaps { argv_push(argv, "AIRBUG_UPDATE_SNAPS=1") }
  let rb_env = resolve_bin("rush-asm")
  if len(rb_env) > 0 { argv_push(argv, str_cat("AIRBUG_RUSH_BIN=", rb_env)) }
  push_nul_env(argv, cfg.env_pairs)
  if len(engine) > 0 {
    let ei = find_engine_cfg(cfg, engine)
    if ei >= 0 {
      push_semi_env(argv, cfg_str(cfg, cfg.engines.e_env[ei]))
    }
  }
  push_nul_env(argv, opts.env_extra)
  return 1
}

fn push_extra_args(mut argv: Bytes, opts: CliOpts) {
  mut start = 0
  for i in irange(0, opts.extra.n) {
    if opts.extra.data[i] == 0 {
      if i > start {
        argv_push(argv, io_string(opts.extra.data, start, i - start))
      }
      start = i + 1
    }
  }
}

fn run_hook_cmd(r: RunData, cfg: ExtConfig, opts: CliOpts, engine: str, run_dir: str, hook_name: str, hook_tmpl: str) -> int {
  if len(hook_tmpl) == 0 { return 0 }
  let sh_bin = resolve_bin("sh")
  if len(sh_bin) == 0 { return 127 }
  let expanded = expand_template(hook_tmpl, r, opts, engine, run_dir)
  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, engine, run_dir)
  argv_push(argv, sh_bin)
  argv_push(argv, "-c")
  argv_push(argv, str_join3("cd ", sh_quote(r.root), str_cat(" && ", expanded)))
  let log_p = path_join(run_dir, str_join3("hook_", hook_name, ".log"))
  return run_capture(argv, log_p)
}

fn _prepare_rush_target(file_path: str, work_dir: str, file_idx: int, opts: CliOpts) -> str {
  mut target_path = file_path
  mut plat = opts.platform
  if len(plat) == 0 { plat = detect_host_platform() }
  let attr_merged = preprocess_attr_file(file_path, 0, plat, opts.group_filter)
  if attr_merged.n > 0 {
    let prep_p = path_join(work_dir, str_join3("prep_", int_str(file_idx), ".r"))
    if write_file_bytes(prep_p, attr_merged) {
      target_path = prep_p
    }
  } else {
    let fbytes = read_file_bytes(file_path)
    if !fbytes.bad {
      let ftxt = bstr(fbytes)
      if str_has(ftxt, "ab_suite(") && !str_has(ftxt, "fn ab_suite(") && !str_has(ftxt, "use airbug") {
        let lib_p = resolve_airbug_lib()
        if len(lib_p) > 0 {
          let lbytes = read_file_bytes(lib_p)
          if !lbytes.bad {
            mut merged = bytes(lbytes.n + fbytes.n + 8)
            add_span(merged, lbytes.data, 0, lbytes.n)
            byte(merged, 10)
            add_span(merged, fbytes.data, 0, fbytes.n)
            let prep_p = path_join(work_dir, str_join3("prep_", int_str(file_idx), ".r"))
            if write_file_bytes(prep_p, merged) {
              target_path = prep_p
            }
          }
        }
      }
    }
  }
  return target_path
}

fn _spawn_rush_worker(cfg: ExtConfig, rush_bin: str, target_path: str, work_dir: str, opts: CliOpts) -> int {
  mut packed = bytes(1024)
  argv_push(packed, rush_bin)
  argv_push(packed, "--io")
  argv_push(packed, target_path)
  mut argc = 3
  mut st = 0
  for i in irange(0, opts.extra.n) {
    if opts.extra.data[i] == 0 {
      if i > st {
        argv_push(packed, io_string(opts.extra.data, st, i - st))
        argc += 1
      }
      st = i + 1
    }
  }
  let path_env = io_env("PATH")
  if len(path_env) > 0 { argv_push(packed, str_cat("PATH=", path_env)) }
  let home_env = io_env("HOME")
  if len(home_env) > 0 { argv_push(packed, str_cat("HOME=", home_env)) }
  argv_push(packed, "AIRBUG_ENGINE=rush")
  if len(work_dir) > 0 { argv_push(packed, str_cat("AIRBUG_RUN_DIR=", work_dir)) }
  if len(opts.filter) > 0 { argv_push(packed, str_cat("AIRBUG_FILTER=", opts.filter)) }
  if len(opts.tag) > 0 { argv_push(packed, str_cat("AIRBUG_TAG=", opts.tag)) }
  if opts.update_snaps { argv_push(packed, "AIRBUG_UPDATE_SNAPS=1") }
  let rb_env = resolve_bin("rush-asm")
  if len(rb_env) > 0 { argv_push(packed, str_cat("AIRBUG_RUSH_BIN=", rb_env)) }
  push_nul_env(packed, cfg.env_pairs)
  let ei = find_engine_cfg(cfg, "rush")
  if ei >= 0 {
    push_semi_env(packed, cfg_str(cfg, cfg.engines.e_env[ei]))
  }
  push_nul_env(packed, opts.env_extra)
  return io_spawn(packed.data, packed.n, argc)
}

fn run_rush_file(mut r: RunData, cfg: ExtConfig, file_path: str, work_dir: str, file_idx: int, opts: CliOpts) -> int {
  let rush_bin = resolve_bin("rush-asm")
  if len(rush_bin) == 0 {
    let tid = upsert_test(r, "rush", file_path, "rush")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, "cannot start rush-asm: not found in PATH")
    }
    return 127
  }
  let target_path = _prepare_rush_target(file_path, work_dir, file_idx, opts)

  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, "rush", work_dir)
  argv_push(argv, rush_bin)
  argv_push(argv, "--io")
  argv_push(argv, target_path)
  push_extra_args(argv, opts)

  let log_p = path_join(work_dir, str_join3("rush_", int_str(file_idx), ".log"))
  let t0 = clock_ns()
  let code = run_capture(argv, log_p)
  let wall_us = int((clock_ns() - t0) / 1000)
  let log = read_file_bytes(log_p)
  mut eff_parser = opts.parser_override
  if len(eff_parser) == 0 { eff_parser = "airbug" }
  parse_output_ctx(r, ParseCtx {
    engine: "rush", parser: eff_parser, suite: file_path, work_dir: work_dir, exit_code: code, wall_us: wall_us,
  }, log)
  return code
}

fn run_rush_files_parallel(mut r: RunData, cfg: ExtConfig, files: Bytes, work_dir: str, opts: CliOpts) -> int {
  let rush_bin = resolve_bin("rush-asm")
  if len(rush_bin) == 0 {
    let tid = upsert_test(r, "rush", opts.root, "rush")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, "cannot start rush-asm: not found in PATH")
    }
    return 127
  }

  let max_files = 1024
  mut f_off = i64_buf(max_files)
  mut f_len = i64_buf(max_files)
  mut n_files = 0
  mut st = 0
  for i in irange(0, files.n) {
    if files.data[i] == 0 {
      if i > st && n_files < max_files {
        f_off[n_files] = st
        f_len[n_files] = i - st
        n_files += 1
      }
      st = i + 1
    }
  }
  if n_files == 0 { return 0 }

  mut workers = opts.jobs
  if workers > n_files { workers = n_files }
  if workers > 32 { workers = 32 }
  if workers < 1 { workers = 1 }

  mut s_pid = i64_buf(workers)
  mut s_pfd = i64_buf(workers)
  mut s_ofd = i64_buf(workers)
  mut s_idx = i64_buf(workers)
  mut s_t0 = i64_buf(workers)
  for w in irange(0, workers) {
    s_pid[w] = 0
    s_pfd[w] = -1
    s_ofd[w] = -1
    s_idx[w] = -1
    s_t0[w] = 0
  }

  mut eff_parser = opts.parser_override
  if len(eff_parser) == 0 { eff_parser = "airbug" }
  mut tmp = u8_buf(4096)
  mut next_f = 0
  mut active = 0
  mut worst_code = 0
  mut stop_spawning = 0

  while next_f < n_files || active > 0 {
    if !stop_spawning && next_f < n_files {
      for w in irange(0, workers) {
        if next_f < n_files && s_pid[w] == 0 {
          let fi = next_f
          next_f += 1
          let fpath = io_string(files.data, f_off[fi], f_len[fi])
          let tpath = _prepare_rush_target(fpath, work_dir, fi, opts)
          let log_p = path_join(work_dir, str_join3("rush_", int_str(fi), ".log"))
          ensure_dir_p(path_parent(log_p))
          io_unlink(log_p)
          let ofd = io_open(log_p, 5)
          let res = _spawn_rush_worker(cfg, rush_bin, tpath, work_dir, opts)
          if res < 0 {
            if ofd >= 0 { io_close(ofd) }
            let tid = upsert_test(r, "rush", fpath, "rush")
            if tid >= 0 {
              r.t_status[tid] = 1
              append_output(r, tid, str_cat("io_spawn failed: ", int_str(res)))
            }
            if worst_code == 0 { worst_code = 1 }
            if opts.fail_fast { stop_spawning = 1 }
          } else {
            s_pid[w] = res >> 32
            s_pfd[w] = res & 4294967295
            s_ofd[w] = ofd
            s_idx[w] = fi
            s_t0[w] = clock_ns()
            active += 1
          }
        }
      }
    }

    for w in irange(0, workers) {
      if s_pid[w] > 0 {
        let pfd = s_pfd[w]
        let ofd = s_ofd[w]
        if pfd >= 0 {
          let nr = io_read(pfd, tmp, 0, 4096)
          if nr > 0 && ofd >= 0 { io_write(ofd, tmp, 0, nr) }
        }
        let code = io_reap(s_pid[w], 0)
        if code != -35 {
          if pfd >= 0 {
            mut dr = io_read(pfd, tmp, 0, 4096)
            while dr > 0 {
              if ofd >= 0 { io_write(ofd, tmp, 0, dr) }
              dr = io_read(pfd, tmp, 0, 4096)
            }
            io_close(pfd)
          }
          if ofd >= 0 { io_close(ofd) }
          let fi = s_idx[w]
          let fpath = io_string(files.data, f_off[fi], f_len[fi])
          let log_p = path_join(work_dir, str_join3("rush_", int_str(fi), ".log"))
          let wall_us = int((clock_ns() - s_t0[w]) / 1000)
          let log = read_file_bytes(log_p)
          parse_output_ctx(r, ParseCtx {
            engine: "rush", parser: eff_parser, suite: fpath, work_dir: work_dir, exit_code: code, wall_us: wall_us,
          }, log)
          if code != 0 { worst_code = code }
          s_pid[w] = 0
          s_pfd[w] = -1
          s_ofd[w] = -1
          s_idx[w] = -1
          active -= 1
          if opts.fail_fast && code != 0 {
            stop_spawning = 1
          }
        }
      }
    }
    if active > 0 { io_sleep(10) }
  }
  return worst_code
}

fn _resolve_cwd(root: str, sub: str) -> str {
  if len(sub) == 0 || str_eq(sub, ".") { return root }
  if str_begins(sub, "/") { return sub }
  return path_join(root, sub)
}

fn run_external_once(mut r: RunData, cfg: ExtConfig, engine: str, work_dir: str, opts: CliOpts) -> int {
  let ei = find_engine_cfg(cfg, engine)
  mut e_cmd = ""
  mut e_parser = engine
  mut e_filter_flag = ""
  mut e_tag_flag = ""
  mut e_cwd = ""
  mut e_junit_file = ""
  if ei >= 0 {
    e_cmd = cfg_str(cfg, cfg.engines.e_cmd[ei])
    let ep = cfg_str(cfg, cfg.engines.e_parser[ei])
    if len(ep) > 0 { e_parser = ep }
    e_filter_flag = cfg_str(cfg, cfg.engines.e_filter_flag[ei])
    e_tag_flag = cfg_str(cfg, cfg.engines.e_tag_flag[ei])
    e_cwd = cfg_str(cfg, cfg.engines.e_cwd[ei])
    e_junit_file = cfg_str(cfg, cfg.engines.e_junit_file[ei])
  }
  mut eff_parser = opts.parser_override
  if len(eff_parser) == 0 { eff_parser = e_parser }
  let target_cwd = _resolve_cwd(opts.root, e_cwd)

  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, engine, work_dir)

  let is_builtin_direct = str_eq(engine, "cargo") || str_eq(engine, "nextest") || str_eq(engine, "pytest") || str_eq(engine, "go") || str_eq(engine, "dotnet")
  let use_shell = len(e_cmd) > 0 || len(opts.custom_cmd) > 0 || str_eq(engine, "vitest") || str_eq(engine, "jest") || str_eq(engine, "tap") || str_eq(engine, "custom") || !is_builtin_direct

  if !use_shell {
    if str_eq(engine, "cargo") {
      let bin = resolve_bin("cargo")
      if len(bin) == 0 {
        let tid = upsert_test(r, "cargo", "cargo::missing", engine)
        if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start cargo: not found") }
        return 127
      }
      argv_push(argv, bin)
      argv_push(argv, "test")
      let man = path_join(target_cwd, "Cargo.toml")
      if is_file(man) { argv_push(argv, "--manifest-path"); argv_push(argv, man) }
      if len(opts.filter) > 0 { argv_push(argv, opts.filter) }
      push_extra_args(argv, opts)
    } else {
      if str_eq(engine, "nextest") {
        let bin = resolve_bin("cargo")
        if len(bin) == 0 {
          let tid = upsert_test(r, "nextest", "nextest::missing", engine)
          if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start cargo nextest") }
          return 127
        }
        argv_push(argv, bin)
        argv_push(argv, "nextest"); argv_push(argv, "run")
        let man = path_join(target_cwd, "Cargo.toml")
        if is_file(man) { argv_push(argv, "--manifest-path"); argv_push(argv, man) }
        argv_push(argv, "--status-level"); argv_push(argv, "all")
        if len(opts.filter) > 0 { argv_push(argv, opts.filter) }
        push_extra_args(argv, opts)
      } else {
        if str_eq(engine, "pytest") {
          let bin = resolve_bin("pytest")
          if len(bin) == 0 {
            let tid = upsert_test(r, "pytest", "pytest::missing", engine)
            if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start pytest: not found") }
            return 127
          }
          argv_push(argv, bin)
          argv_push(argv, "-v"); argv_push(argv, "-rA")
          if len(opts.filter) > 0 { argv_push(argv, "-k"); argv_push(argv, opts.filter) }
          if len(opts.tag) > 0 { argv_push(argv, "-m"); argv_push(argv, opts.tag) }
          argv_push(argv, target_cwd)
          push_extra_args(argv, opts)
        } else {
          if str_eq(engine, "go") {
            let bin = resolve_bin("go")
            if len(bin) == 0 {
              let tid = upsert_test(r, "go", "go::missing", engine)
              if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start go: not found") }
              return 127
            }
            argv_push(argv, bin)
            argv_push(argv, "test"); argv_push(argv, "-C"); argv_push(argv, target_cwd); argv_push(argv, "-v")
            if len(opts.filter) > 0 { argv_push(argv, "-run"); argv_push(argv, opts.filter) }
            argv_push(argv, "./...")
            push_extra_args(argv, opts)
          } else {
            let bin = resolve_bin("dotnet")
            if len(bin) == 0 {
              let tid = upsert_test(r, "dotnet", "dotnet::missing", engine)
              if tid >= 0 { r.t_status[tid] = 1; append_output(r, tid, "cannot start dotnet: not found") }
              return 127
            }
            argv_push(argv, bin)
            argv_push(argv, "test"); argv_push(argv, target_cwd)
            argv_push(argv, "--logger"); argv_push(argv, "console;verbosity=normal")
            if len(opts.filter) > 0 { argv_push(argv, "--filter"); argv_push(argv, opts.filter) }
            push_extra_args(argv, opts)
          }
        }
      }
    }
  } else {
    let sh_bin = resolve_bin("sh")
    if len(sh_bin) == 0 { return 127 }
    argv_push(argv, sh_bin)
    argv_push(argv, "-c")
    mut sh_cmd = bytes(256)
    add(sh_cmd, "cd "); add(sh_cmd, sh_quote(target_cwd)); add(sh_cmd, " && ")
    mut tmpl = ""
    if len(opts.custom_cmd) > 0 && (str_eq(engine, "tap") || str_eq(engine, "custom") || len(e_cmd) == 0) {
      tmpl = opts.custom_cmd
    } else {
      tmpl = e_cmd
    }
    if len(tmpl) > 0 {
      add(sh_cmd, expand_template(tmpl, r, opts, engine, work_dir))
      if len(opts.filter) > 0 && len(e_filter_flag) > 0 && !str_has(tmpl, "{filter}") {
        byte(sh_cmd, 32); add(sh_cmd, e_filter_flag); byte(sh_cmd, 32); add(sh_cmd, sh_quote(opts.filter))
      }
      if len(opts.tag) > 0 && len(e_tag_flag) > 0 && !str_has(tmpl, "{tag}") {
        byte(sh_cmd, 32); add(sh_cmd, e_tag_flag); byte(sh_cmd, 32); add(sh_cmd, sh_quote(opts.tag))
      }
      if opts.extra_count > 0 && !str_has(tmpl, "{extra}") {
        byte(sh_cmd, 32); add(sh_cmd, nul_join_spaces(opts.extra))
      }
    } else {
      if str_eq(engine, "vitest") {
        add(sh_cmd, "npx --no-install vitest run --reporter=verbose")
        if len(opts.filter) > 0 { add(sh_cmd, " -t "); add(sh_cmd, sh_quote(opts.filter)) }
      } else {
        if str_eq(engine, "jest") {
          add(sh_cmd, "npx --no-install jest --verbose")
          if len(opts.filter) > 0 { add(sh_cmd, " -t "); add(sh_cmd, sh_quote(opts.filter)) }
        } else {
          add(sh_cmd, "echo 'not ok 1 - missing cmd for engine' && exit 1")
        }
      }
    }
    argv_push(argv, bstr(sh_cmd))
  }

  let log_p = path_join(work_dir, str_join3("ext_", engine, ".log"))
  let t0 = clock_ns()
  let code = run_capture(argv, log_p)
  let wall_us = int((clock_ns() - t0) / 1000)
  let log = read_file_bytes(log_p)

  mut parsed_from_junit = 0
  if len(e_junit_file) > 0 {
    mut jf = e_junit_file
    if !str_begins(jf, "/") { jf = path_join(target_cwd, jf) }
    let jb = read_file_bytes(jf)
    if !jb.bad {
      add_span(r.raw_log, log.data, 0, log.n)
      parsed_from_junit = parse_junit_xml_into_run(r, engine, engine, jb)
    }
  }
  if parsed_from_junit == 0 {
    parse_output_ctx(r, ParseCtx {
      engine: engine, parser: eff_parser, suite: engine, work_dir: work_dir, exit_code: code, wall_us: wall_us,
    }, log)
  }
  return code
}

fn _preprocess_testgen_file(file_path: str) -> Bytes {
  let fb = read_file_bytes(file_path)
  if fb.bad || fb.n <= 0 { return bytes(0) }
  mut out = bytes(fb.n + 256)
  mut gen_fns = bytes(256)
  mut n_fns = 0
  mut pending = 0
  mut start = 0
  for i in irange(0, fb.n + 1) {
    if i == fb.n || fb.data[i] == 10 {
      let raw_ln = io_string(fb.data, start, i - start)
      let ln = str_trim(raw_ln)
      if (str_begins(ln, "[test_gen]") || str_begins(ln, "[test_gen(")) && str_ends(ln, "]") {
        pending = 1
      } else {
        add(out, raw_ln); add_nl(out)
        if pending && str_begins(ln, "fn ") {
          let lp = str_find(ln, "(", 3)
          if lp > 3 {
            let fnm = str_trim(str_slice(ln, 3, lp))
            if len(fnm) > 0 {
              argv_push(gen_fns, fnm)
              n_fns += 1
            }
          }
          pending = 0
        }
      }
      start = i + 1
    }
  }
  if n_fns == 0 { return bytes(0) }
  add_nl(out)
  mut fs = 0
  for i in irange(0, gen_fns.n) {
    if gen_fns.data[i] == 0 {
      if i > fs {
        let fnm = io_string(gen_fns.data, fs, i - fs)
        add(out, fnm); add(out, "()"); add_nl(out)
      }
      fs = i + 1
    }
  }
  return out
}

fn _run_one_rush_testgen(mut r: RunData, cfg: ExtConfig, gpath: str, gen_dir: str, gen_idx: int, opts: CliOpts, mut files: Bytes) -> int {
  let prep = _preprocess_testgen_file(gpath)
  if prep.n <= 0 { return 0 }
  let rush_bin = resolve_bin("rush-asm")
  if len(rush_bin) == 0 { return 127 }
  ensure_dir_p(gen_dir)
  let prep_p = path_join(gen_dir, str_join3("testgen_src_", int_str(gen_idx), ".r"))
  if !write_file_bytes(prep_p, prep) { return 1 }
  let out_p = path_join(gen_dir, str_join3("testgen_", int_str(gen_idx), ".r"))
  mut argv = bytes(512)
  push_env_wrapper_cfg(argv, cfg, opts, "codegen", gen_dir)
  argv_push(argv, rush_bin)
  argv_push(argv, "--io")
  argv_push(argv, prep_p)
  let rc = run_capture(argv, out_p)
  if rc != 0 {
    let tid = upsert_test(r, "codegen", gpath, "rush")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, str_cat("test_gen failed with exit ", int_str(rc)))
    }
    return rc
  }
  argv_push(files, out_p)
  return 0
}

fn _run_testgen_list(mut r: RunData, cfg: ExtConfig, gbuf: Bytes, gen_dir: str, base_idx: int, opts: CliOpts, mut files: Bytes) -> int {
  mut fail_rc = 0
  mut gen_idx = base_idx
  mut st = 0
  for j in irange(0, gbuf.n) {
    if gbuf.data[j] == 0 {
      if j > st {
        let gp = io_string(gbuf.data, st, j - st)
        let rc = _run_one_rush_testgen(r, cfg, gp, gen_dir, gen_idx, opts, files)
        gen_idx += 1
        if rc != 0 && fail_rc == 0 { fail_rc = rc }
      }
      st = j + 1
    }
  }
  return fail_rc
}

fn run_test_codegens(mut r: RunData, cfg: ExtConfig, work_dir: str, opts: CliOpts, mut files: Bytes) -> int {
  let gen_dir = path_join(work_dir, "generated")
  mut fail_rc = 0
  for i in irange(0, cfg.codegens.n) {
    let cname = cfg_str(cfg, cfg.codegens.cg_name[i])
    let cmd = cfg_str(cfg, cfg.codegens.cg_cmd[i])
    if len(cmd) > 0 {
      ensure_dir_p(gen_dir)
      mut out_rel = cfg_str(cfg, cfg.codegens.cg_out[i])
      if len(out_rel) == 0 { out_rel = str_join3("gen_", cname, ".r") }
      let cwd = _resolve_cwd(opts.root, cfg_str(cfg, cfg.codegens.cg_cwd[i]))
      let out_p = path_join(gen_dir, out_rel)
      let sh_bin = resolve_bin("sh")
      if len(sh_bin) == 0 { return 127 }
      mut argv = bytes(512)
      push_env_wrapper_cfg(argv, cfg, opts, "codegen", work_dir)
      argv_push(argv, sh_bin)
      argv_push(argv, "-c")
      argv_push(argv, str_join3("cd ", sh_quote(cwd), str_cat(" && ", cmd)))
      let rc = run_capture(argv, out_p)
      if rc != 0 {
        let tid = upsert_test(r, "codegen", cname, "rush")
        if tid >= 0 {
          r.t_status[tid] = 1
          append_output(r, tid, str_cat("codegen command failed with exit ", int_str(rc)))
        }
        if fail_rc == 0 { fail_rc = rc }
      } else {
        argv_push(files, out_p)
      }
    }
  }

  let r1 = _run_testgen_list(r, cfg, find_attr_files(path_join(opts.root, "tests"), "[test_gen"), gen_dir, 0, opts, files)
  if r1 != 0 && fail_rc == 0 { fail_rc = r1 }
  let r2 = _run_testgen_list(r, cfg, find_attr_files(path_join(opts.root, "src"), "[test_gen"), gen_dir, 1000, opts, files)
  if r2 != 0 && fail_rc == 0 { fail_rc = r2 }
  let r3 = _run_testgen_list(r, cfg, find_attr_files(opts.root, "[test_gen"), gen_dir, 2000, opts, files)
  if r3 != 0 && fail_rc == 0 { fail_rc = r3 }
  return fail_rc
}

fn run_engine_once(mut r: RunData, cfg: ExtConfig, engine: str, work_dir: str, opts: CliOpts) -> int {
  if !str_eq(engine, "rush") {
    return run_external_once(r, cfg, engine, work_dir, opts)
  }
  mut files = bytes(512)
  if len(opts.custom_cmd) > 0 && str_ends(opts.custom_cmd, ".r") && is_file(opts.custom_cmd) {
    argv_push(files, opts.custom_cmd)
  } else {
    if is_file(opts.root) && str_ends(opts.root, ".r") {
      argv_push(files, opts.root)
    } else {
      mut tsub = find_rush_tests(path_join(opts.root, "tests"))
      if tsub.n > 0 {
        files = tsub
      } else {
        mut tsrc = find_attr_files(path_join(opts.root, "src"), "[test")
        if tsrc.n > 0 {
          files = tsrc
        } else {
          files = find_rush_tests(opts.root)
        }
      }
    }
  }
  let cgrc = run_test_codegens(r, cfg, work_dir, opts, files)
  if cgrc != 0 { return cgrc }
  if files.n <= 0 {
    let tid = upsert_test(r, "rush", "rush::discover", "rush")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, str_cat("no test_*.r found under ", opts.root))
    }
    return 1
  }
  if opts.jobs > 1 {
    return run_rush_files_parallel(r, cfg, files, work_dir, opts)
  }
  mut worst_code = 0
  mut start = 0
  mut fidx = 0
  for i in irange(0, files.n) {
    if files.data[i] == 0 {
      if i > start {
        let fpath = io_string(files.data, start, i - start)
        let rc = run_rush_file(r, cfg, fpath, work_dir, fidx, opts)
        if rc != 0 { worst_code = rc }
        fidx += 1
        if opts.fail_fast && rc != 0 { break }
      }
      start = i + 1
    }
  }
  return worst_code
}

fn run_engine(mut r: RunData, cfg: ExtConfig, engine: str, work_dir: str, opts: CliOpts) -> int {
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

  let ei = find_engine_cfg(cfg, engine)
  mut max_retries = opts.retries
  if max_retries <= 0 && ei >= 0 && cfg.engines.e_retries[ei] > 0 {
    max_retries = cfg.engines.e_retries[ei]
  }

  let start_idx = r.n_tests
  mut rc = run_engine_once(r, cfg, engine, work_dir, opts)

  mut retry = 0
  while retry < max_retries {
    mut any_fail = 0
    for i in irange(start_idx, r.n_tests) {
      if r.t_status[i] == 1 { any_fail = 1; break }
    }
    if !any_fail && rc == 0 { break }

    mut prev_fail = i64_buf(r.cap)
    for i in irange(start_idx, r.n_tests) {
      if r.t_status[i] == 1 { prev_fail[i] = 1 }
    }
    rc = run_engine_once(r, cfg, engine, work_dir, opts)
    for i in irange(start_idx, r.n_tests) {
      if prev_fail[i] == 1 && r.t_status[i] == 0 {
        r.t_status[i] = 3
      }
    }
    retry += 1
  }

  run_hook_cmd(r, cfg, opts, engine, work_dir, str_cat("after_", engine), cfg.hooks.after_engine)
  return rc
}
