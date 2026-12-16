// CLI entrypoint for airbug-rush: multi-framework test & bench orchestrator in 100% pure Rush.

fn print_help() {
  out_line("airbug-rush — fast extensible multi-framework test & bench runner (100% native Rush ARM64)")
  out_line("")
  out_line("Usage:")
  out_line("  airbug-rush [options] [-- <extra args to underlying runner>]")
  out_line("  airbug-rush run [options] [-- <extra args>]")
  out_line("  airbug-rush bench [options] [-- <extra args>]")
  out_line("  airbug-rush hub [--port N] [--root DIR] [--config FILE]")
  out_line("  airbug-rush dev [--port N] [--root DIR] [--config FILE]")
  out_line("  airbug-rush up [--port N] [--root DIR] [--config FILE]")
  out_line("  airbug-rush dashboard [--port N] [--root DIR]")
  out_line("  airbug-rush list [--root DIR] [--config FILE] [--plugin PATH]")
  out_line("  airbug-rush plugins [--root DIR] [--config FILE] [--plugin PATH]")
  out_line("  airbug-rush init [--root DIR]")
  out_line("  airbug-rush help")
  out_line("")
  out_line("Options:")
  out_line("  --engine, -e NAME       auto | rush | cargo | nextest | pytest | vitest | jest | go | dotnet | tap | custom | <plugin>")
  out_line("  --engines A,B,...       run multiple frameworks sequentially into one unified report")
  out_line("  --root PATH             target project directory or .r file (default: .)")
  out_line("  --config, -c FILE       load config file (default: airbug.toml / .airbug.toml)")
  out_line("  --profile, -p NAME      apply [profile.<NAME>] preset from config")
  out_line("  --plugin, --plugins P   load extra plugin .toml file(s) or dir(s), comma-separated")
  out_line("  --reporter, --reporters enable reporter(s) or executable script path(s)")
  out_line("  --parser NAME           override output parser (airbug|tap|junit|cargo|nextest|pytest|go|dotnet|vitest|jest|auto|cmd:<cmd>)")
  out_line("  --env KEY=VAL           inject environment variable into engines, hooks, and reporters (repeatable)")
  out_line("  --filter, -f PATTERN    test name filter passed to engine / AIRBUG_FILTER")
  out_line("  --group, -g NAME        run only the matching test/bench [group(\"NAME\")]")
  out_line("  --platform NAME         target platform filter (macos|linux|windows|all)")
  out_line("  --tag TAG               tag filter (AIRBUG_TAG / tag_flag)")
  out_line("  --retries N             retry failing suite up to N times and mark recovered tests flaky")
  out_line("  --jobs, -j N            run Rush test files concurrently across N workers (default: 1)")
  out_line("  --fail-fast             stop multi-file / multi-engine run on first failure")
  out_line("  --junit FILE            write JUnit XML report")
  out_line("  --json FILE             write Airbug report JSON (airbug.test-report/1)")
  out_line("  --html FILE             write standalone HTML report")
  out_line("  --allure DIR            write Allure 2 results JSON/attachments/categories into DIR")
  out_line("  --out, -o DIR           custom run directory (default: <root>/.airbug/runs/<id>)")
  out_line("  --title TEXT            run title in manifest and HTML report")
  out_line("  --update-snapshots      set AIRBUG_UPDATE_SNAPS=1 for Rush snapshot tests")
  out_line("  --cmd COMMAND           command line template for tap / custom (or target .r file for rush)")
  out_line("  --warmup N              warmup iterations for bench (default: 2)")
  out_line("  --runs N                measured samples for bench (default: 7)")
  out_line("  --job PRESET            BDN job preset: dry (0/3) | short (1/5) | default (2/11) | long (5/30)")
  out_line("  --outliers MODE         remove-upper (default) | remove-lower | remove-all | dont-remove")
  out_line("  --md FILE               write BenchmarkDotNet-style Markdown summary table")
  out_line("  --csv FILE              write full benchmark CSV stats")
  out_line("  --save-baseline NAME    save bench medians to .airbug/baselines/<NAME>.json")
  out_line("  --compare, --baseline   compare bench medians against baseline NAME or JSON path")
  out_line("  --gate PCT              fail with exit 1 if bench slows down by more than PCT%")
  out_line("  --otlp-endpoint URL     POST OTLP/JSON traces, metrics, logs to URL (or OTEL_EXPORTER_OTLP_ENDPOINT)")
  out_line("  --port N                HTTP/OTLP port for Rush Hub 'hub' / 'dev' / 'up' / 'dashboard' (default: 4318)")
  out_line("  --debug                 enable debug orchestrator mode (AIRBUG_DEBUG=1, DEBUG=1, RUST_LOG=debug)")
  out_line("  --quiet, -q             suppress per-test console output")
}

fn list_engines_cfg(cfg: ExtConfig, root: str) -> int {
  let detected = detect_engine_cfg(cfg, root)
  out_line(str_cat("Detected default engine for '", str_join3(root, "': ", detected)))
  out_line("")
  out_line("Available test frameworks:")
  for i in irange(0, cfg.engines.n) {
    let name = cfg_str(cfg, cfg.engines.e_name[i])
    let bin = cfg_str(cfg, cfg.engines.e_bin[i])
    let src = cfg_str(cfg, cfg.engines.e_source[i])
    let psr = cfg_str(cfg, cfg.engines.e_parser[i])
    mut resolved = ""
    if len(bin) > 0 { resolved = resolve_bin(bin) } else { resolved = resolve_bin("sh") }
    mut ln = bytes(160)
    add(ln, "  "); add(ln, name)
    for k in irange(len(name), 12) { byte(ln, 32) }
    if len(resolved) > 0 { add(ln, "[ready]   ") } else { add(ln, "[missing] ") }
    let d = cfg_str(cfg, cfg.engines.e_desc[i])
    if len(d) > 0 { add(ln, d) } else { add(ln, "Custom plugin engine") }
    if len(psr) > 0 {
      add(ln, " [parser="); add(ln, psr); byte(ln, 93)
    }
    if len(src) > 0 && !str_eq(src, "builtin") {
      add(ln, " [plugin: "); add(ln, src); byte(ln, 93)
    }
    if len(resolved) > 0 {
      add(ln, " ("); add(ln, resolved); byte(ln, 41)
    }
    out_line(bstr(ln))
  }
  return 0
}

fn list_plugins_cfg(cfg: ExtConfig) -> int {
  out_line("Loaded configs & plugins:")
  if cfg.n_loaded == 0 {
    out_line("  (none)")
  } else {
    mut start = 0
    for i in irange(0, cfg.loaded_files.n) {
      if cfg.loaded_files.data[i] == 0 {
        if i > start {
          out_line(str_cat("  - ", io_string(cfg.loaded_files.data, start, i - start)))
        }
        start = i + 1
      }
    }
  }
  out_line("")
  out_line("Custom / overridden engines:")
  mut n_ce = 0
  for i in irange(0, cfg.engines.n) {
    let src = cfg_str(cfg, cfg.engines.e_source[i])
    if !str_eq(src, "builtin") {
      out_line(str_join3("  - ", cfg_str(cfg, cfg.engines.e_name[i]), str_join3(" (parser=", cfg_str(cfg, cfg.engines.e_parser[i]), ")")))
      n_ce += 1
    }
  }
  if n_ce == 0 { out_line("  (none)") }

  out_line("")
  out_line("Profiles:")
  if cfg.profiles.n == 0 { out_line("  (none)") }
  for i in irange(0, cfg.profiles.n) {
    out_line(str_cat("  - ", cfg_str(cfg, cfg.profiles.p_name[i])))
  }

  out_line("")
  out_line("Custom defect rules:")
  if cfg.defects.n == 0 { out_line("  (none)") }
  for i in irange(0, cfg.defects.n) {
    out_line(str_join3("  - ", cfg_str(cfg, cfg.defects.d_name[i]), str_join3(" -> ", cfg_str(cfg, cfg.defects.d_category[i]), str_cat("/", cfg_str(cfg, cfg.defects.d_rule[i])))))
  }

  out_line("")
  out_line("Reporters:")
  if cfg.reporters.n == 0 { out_line("  (none)") }
  for i in irange(0, cfg.reporters.n) {
    mut st = "off"
    if cfg.reporters.r_enabled[i] == 1 { st = "on" }
    out_line(str_join3("  - ", cfg_str(cfg, cfg.reporters.r_name[i]), str_join3(" [", st, "]")))
  }

  out_line("")
  out_line("Hooks:")
  if len(cfg.hooks.before_run) > 0 { out_line(str_cat("  - before_run: ", cfg.hooks.before_run)) }
  if len(cfg.hooks.after_run) > 0 { out_line(str_cat("  - after_run: ", cfg.hooks.after_run)) }
  if len(cfg.hooks.before_engine) > 0 { out_line(str_cat("  - before_engine: ", cfg.hooks.before_engine)) }
  if len(cfg.hooks.after_engine) > 0 { out_line(str_cat("  - after_engine: ", cfg.hooks.after_engine)) }
  if len(cfg.hooks.before_run) == 0 && len(cfg.hooks.after_run) == 0 && len(cfg.hooks.before_engine) == 0 && len(cfg.hooks.after_engine) == 0 {
    out_line("  (none)")
  }

  out_line("")
  out_line("Hub services & apps:")
  if cfg.services.n == 0 { out_line("  (none)") }
  for i in irange(0, cfg.services.n) {
    out_line(str_join3("  - ", cfg_str(cfg, cfg.services.sv_name[i]), str_cat(": ", cfg_str(cfg, cfg.services.sv_cmd[i]))))
  }
  out_line("")
  out_line("Test containers:")
  if cfg.containers.n == 0 { out_line("  (none)") }
  for i in irange(0, cfg.containers.n) {
    out_line(str_join3("  - ", cfg_str(cfg, cfg.containers.c_name[i]), str_cat(": ", cfg_str(cfg, cfg.containers.c_image[i]))))
  }
  return 0
}

fn default_opts() -> CliOpts {
  return CliOpts {
    cmd: "run",
    engine: "auto",
    engines_csv: "",
    root: ".",
    filter: "",
    tag: "",
    retries: 0,
    fail_fast: 0,
    junit_path: "",
    json_path: "",
    html_path: "",
    out_dir: "",
    title: "airbug-rush",
    update_snaps: 0,
    custom_cmd: "",
    quiet: 0,
    extra: bytes(128),
    extra_count: 0,
    config_path: "",
    profile: "",
    plugins_csv: "",
    reporters_csv: "",
    parser_override: "",
    env_extra: bytes(128),
    bench: BenchOpts {
      warmup: 2,
      runs: 7,
      save_baseline: "",
      compare_baseline: "",
      gate_pct: 0.0,
      outlier_mode: "remove-upper",
      job: "default",
      md_path: "",
      csv_path: "",
    },
    otlp_endpoint: "",
    dashboard_port: 4318,
    debug_mode: 0,
    group_filter: "",
    platform: "",
    jobs: 1,
    allure_dir: "",
  }
}

fn parse_cli() -> CliOpts {
  mut opt = default_opts()
  let argc = io_argc()
  mut i = 0
  mut passthrough = 0
  mut seen_warmup = 0
  mut seen_runs = 0
  while i < argc {
    let a = io_arg(i)
    mut handled = 0
    if passthrough {
      argv_push(opt.extra, a)
      opt.extra_count += 1
      i += 1
      handled = 1
    }
    if !handled && str_eq(a, "--") { passthrough = 1; i += 1; handled = 1 }
    if !handled && i == 0 && (str_eq(a, "run") || str_eq(a, "bench") || str_eq(a, "hub") || str_eq(a, "up") || str_eq(a, "dev") || str_eq(a, "dashboard") || str_eq(a, "list") || str_eq(a, "plugins") || str_eq(a, "init") || str_eq(a, "help")) {
      if str_eq(a, "dev") {
        opt.cmd = "up"; opt.debug_mode = 1
      } else {
        if str_eq(a, "hub") { opt.cmd = "up" } else { opt.cmd = a }
      }
      i += 1; handled = 1
    }
    if !handled && (str_eq(a, "-h") || str_eq(a, "--help")) { opt.cmd = "help"; i += 1; handled = 1 }
    if !handled && (str_eq(a, "-q") || str_eq(a, "--quiet")) { opt.quiet = 1; i += 1; handled = 1 }
    if !handled && str_eq(a, "--debug") { opt.debug_mode = 1; i += 1; handled = 1 }
    if !handled && str_eq(a, "--fail-fast") { opt.fail_fast = 1; i += 1; handled = 1 }
    if !handled && str_eq(a, "--update-snapshots") { opt.update_snaps = 1; i += 1; handled = 1 }
    if !handled && (str_eq(a, "--engine") || str_eq(a, "-e")) && i + 1 < argc { opt.engine = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--engines") && i + 1 < argc { opt.engines_csv = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--root") && i + 1 < argc { opt.root = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--config") || str_eq(a, "-c")) && i + 1 < argc { opt.config_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--profile") || str_eq(a, "-p")) && i + 1 < argc { opt.profile = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--plugin") || str_eq(a, "--plugins")) && i + 1 < argc {
      opt.plugins_csv = csv_append(opt.plugins_csv, io_arg(i + 1)); i += 2; handled = 1
    }
    if !handled && (str_eq(a, "--reporter") || str_eq(a, "--reporters")) && i + 1 < argc {
      opt.reporters_csv = csv_append(opt.reporters_csv, io_arg(i + 1)); i += 2; handled = 1
    }
    if !handled && str_eq(a, "--parser") && i + 1 < argc { opt.parser_override = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--env") && i + 1 < argc { argv_push(opt.env_extra, io_arg(i + 1)); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--filter") || str_eq(a, "-f")) && i + 1 < argc { opt.filter = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--group") || str_eq(a, "-g")) && i + 1 < argc { opt.group_filter = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--platform") && i + 1 < argc { opt.platform = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--tag") && i + 1 < argc { opt.tag = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--retries") && i + 1 < argc { opt.retries = parse_int(io_arg(i + 1), 0); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--jobs") || str_eq(a, "-j")) && i + 1 < argc { opt.jobs = parse_int(io_arg(i + 1), 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--junit") && i + 1 < argc { opt.junit_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--json") && i + 1 < argc { opt.json_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--html") && i + 1 < argc { opt.html_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--allure") && i + 1 < argc { opt.allure_dir = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--out") || str_eq(a, "-o")) && i + 1 < argc { opt.out_dir = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--title") && i + 1 < argc { opt.title = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--cmd") && i + 1 < argc { opt.custom_cmd = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--warmup") && i + 1 < argc { opt.bench.warmup = parse_int(io_arg(i + 1), 2); seen_warmup = 1; i += 2; handled = 1 }
    if !handled && str_eq(a, "--runs") && i + 1 < argc { opt.bench.runs = parse_int(io_arg(i + 1), 7); seen_runs = 1; i += 2; handled = 1 }
    if !handled && str_eq(a, "--job") && i + 1 < argc {
      let j = io_arg(i + 1)
      opt.bench.job = j
      if str_eq(j, "dry") {
        if !seen_warmup { opt.bench.warmup = 0 }
        if !seen_runs { opt.bench.runs = 3 }
      } else {
        if str_eq(j, "short") {
          if !seen_warmup { opt.bench.warmup = 1 }
          if !seen_runs { opt.bench.runs = 5 }
        } else {
          if str_eq(j, "default") {
            if !seen_warmup { opt.bench.warmup = 2 }
            if !seen_runs { opt.bench.runs = 11 }
          } else {
            if str_eq(j, "long") {
              if !seen_warmup { opt.bench.warmup = 5 }
              if !seen_runs { opt.bench.runs = 30 }
            }
          }
        }
      }
      i += 2; handled = 1
    }
    if !handled && str_eq(a, "--outliers") && i + 1 < argc { opt.bench.outlier_mode = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--md") && i + 1 < argc { opt.bench.md_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--csv") && i + 1 < argc { opt.bench.csv_path = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--save-baseline") && i + 1 < argc { opt.bench.save_baseline = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && (str_eq(a, "--compare") || str_eq(a, "--baseline")) && i + 1 < argc {
      opt.bench.compare_baseline = io_arg(i + 1); i += 2; handled = 1
    }
    if !handled && str_eq(a, "--gate") && i + 1 < argc { opt.bench.gate_pct = parse_f64_str(io_arg(i + 1)); i += 2; handled = 1 }
    if !handled && str_eq(a, "--otlp-endpoint") && i + 1 < argc { opt.otlp_endpoint = io_arg(i + 1); i += 2; handled = 1 }
    if !handled && str_eq(a, "--port") && i + 1 < argc { opt.dashboard_port = parse_int(io_arg(i + 1), 4318); i += 2; handled = 1 }
    if !handled && !str_begins(a, "-") && str_eq(opt.root, ".") && (is_dir(a) || is_file(a)) {
      opt.root = a; i += 1; handled = 1
    }
    if !handled {
      err_line(str_cat("airbug-rush: unknown or incomplete option: ", a))
      opt.cmd = "err"
      return opt
    }
  }
  return opt
}

fn cli_main() -> int {
  mut opts = parse_cli()
  if str_eq(opts.cmd, "err") { return 2 }
  if str_eq(opts.cmd, "help") { print_help(); return 0 }

  let real_root = io_realpath(opts.root)
  mut abs_root = opts.root
  if len(real_root) > 0 { abs_root = real_root }
  mut abs_dir = abs_root
  if is_file(abs_dir) { abs_dir = path_parent(abs_dir) }

  if str_eq(opts.cmd, "init") {
    return write_starter_config(abs_dir)
  }

  mut cfg = new_ext_config()
  load_all_configs(cfg, abs_dir, opts)

  if str_eq(opts.cmd, "list") { return list_engines_cfg(cfg, abs_root) }
  if str_eq(opts.cmd, "plugins") { return list_plugins_cfg(cfg) }
  if str_eq(opts.cmd, "up") { return run_hub_up(cfg, abs_dir, opts, 0) }
  if str_eq(opts.cmd, "dashboard") { return run_hub_up(cfg, abs_dir, opts, 1) }

  if !apply_config_to_opts(opts, cfg) { return 2 }

  let run_id = str_join3(int_str(io_now_ms()), "-", int_str(io_serial()))
  mut run_dir = opts.out_dir
  if len(run_dir) == 0 {
    run_dir = path_join(abs_dir, path_join(".airbug/runs", run_id))
  }
  ensure_dir_p(run_dir)

  let is_bench = str_eq(opts.cmd, "bench")
  mut r = new_run(run_id, opts.title, abs_root)
  if is_bench { r.kind = "bench" }
  let t0 = clock_ns()
  mut exit_code = 0

  let cstate = start_test_containers(cfg, run_dir)
  let brc = run_hook_cmd(r, cfg, opts, "", run_dir, "before_run", cfg.hooks.before_run)
  if brc != 0 {
    let tid = upsert_test(r, "hook", "before_run", "hook")
    if tid >= 0 {
      r.t_status[tid] = 1
      append_output(r, tid, str_cat("before_run hook failed with exit ", int_str(brc)))
    }
    exit_code = brc
  } else {
    if len(opts.engines_csv) > 0 {
      let eb = data(opts.engines_csv)
      mut start = 0
      for i in irange(0, eb.n + 1) {
        if i == eb.n || eb.data[i] == 44 {
          if i > start {
            let eng = str_trim(io_string(eb.data, start, i - start))
            mut valid = 0
            if is_bench { valid = is_valid_bench_engine_cfg(cfg, eng) } else { valid = is_valid_engine_cfg(cfg, eng) }
            if !valid {
              err_line(str_cat("airbug-rush: unknown engine: ", eng))
              stop_test_containers(cstate, run_dir)
              return 2
            }
            mut actual = eng
            if str_eq(actual, "auto") {
              if is_bench { actual = detect_bench_engine_cfg(cfg, abs_root) } else { actual = detect_engine_cfg(cfg, abs_root) }
            }
            mut rc = 0
            if is_bench { rc = run_bench_engine(r, cfg, actual, run_dir, opts) } else { rc = run_engine(r, cfg, actual, run_dir, opts) }
            if rc != 0 { exit_code = rc }
            if opts.fail_fast && rc != 0 { break }
          }
          start = i + 1
        }
      }
    } else {
      mut valid = 0
      if is_bench { valid = is_valid_bench_engine_cfg(cfg, opts.engine) } else { valid = is_valid_engine_cfg(cfg, opts.engine) }
      if !valid {
        err_line(str_cat("airbug-rush: unknown engine: ", opts.engine))
        stop_test_containers(cstate, run_dir)
        return 2
      }
      mut actual = opts.engine
      if str_eq(actual, "auto") {
        if is_bench { actual = detect_bench_engine_cfg(cfg, abs_root) } else { actual = detect_engine_cfg(cfg, abs_root) }
      }
      if is_bench { exit_code = run_bench_engine(r, cfg, actual, run_dir, opts) } else { exit_code = run_engine(r, cfg, actual, run_dir, opts) }
    }
  }

  if r.benches.n > 0 {
    compute_bdn_ratios_and_ranks(r)
  }

  if is_bench {
    if len(opts.bench.save_baseline) > 0 {
      save_bench_baseline(r, abs_dir, opts.bench.save_baseline)
    }
    if len(opts.bench.compare_baseline) > 0 {
      let reg = compare_bench_baseline(r, abs_dir, opts.bench.compare_baseline, opts.bench.gate_pct)
      if reg < 0 { exit_code = 2 } else {
        if reg > 0 && exit_code == 0 { exit_code = 1 }
      }
    }
  }

  r.total_dur_us = int((clock_ns() - t0) / 1000)
  classify_all_cfg(r, cfg)
  recompute_totals(r)
  export_otel_artifacts(r, run_dir, opts)
  write_run_artifacts(r, run_dir, opts)
  run_custom_reporters(r, cfg, run_dir, opts)
  run_hook_cmd(r, cfg, opts, r.runners_used, run_dir, "after_run", cfg.hooks.after_run)
  stop_test_containers(cstate, run_dir)
  console_print(r, opts.quiet)

  if !opts.quiet {
    out_line(str_cat("Report: ", path_join(run_dir, "index.html")))
  }
  if exit_code == 2 { return 2 }
  if r.failed > 0 || exit_code != 0 { return 1 }
  return 0
}

cli_main()
