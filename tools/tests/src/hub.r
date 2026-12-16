// 100% pure Rush Hub orchestrator, OTLP HTTP/JSON receiver, and live Web Dashboard.

struct RushHub {
  port: int,
  root: str,
  otlp_url: str,
  n_svc: int,
  s_started: i64_buf,
  s_pid: i64_buf,
  s_fd: i64_buf,
  s_state: i64_buf,      // 0=stopped, 1=running, 2=exited
  s_health: i64_buf,     // 0=pending, 1=healthy, 2=unhealthy, 3=up
  s_restarts: i64_buf,
  traces_json: Bytes,
  n_traces: int,
  metrics_json: Bytes,
  n_metrics: int,
  logs_json: Bytes,
  n_logs: int,
  last_health_ms: int,
  debug_mode: int,
  action_pid: int,
  action_fd: int,
  action_kind: str,
}

fn new_rush_hub(port: int, root: str, n_svc: int, debug_mode: int) -> RushHub {
  mut cap = n_svc
  if cap < 8 { cap = 8 }
  let url = str_join3("http://127.0.0.1:", int_str(port), "")
  return RushHub {
    port: port,
    root: root,
    otlp_url: url,
    n_svc: n_svc,
    s_started: i64_buf(cap),
    s_pid: i64_buf(cap),
    s_fd: i64_buf(cap),
    s_state: i64_buf(cap),
    s_health: i64_buf(cap),
    s_restarts: i64_buf(cap),
    traces_json: bytes(16384),
    n_traces: 0,
    metrics_json: bytes(16384),
    n_metrics: 0,
    logs_json: bytes(16384),
    n_logs: 0,
    last_health_ms: 0,
    debug_mode: debug_mode,
    action_pid: 0,
    action_fd: -1,
    action_kind: "",
  }
}

fn _hub_append_item(mut store: Bytes, mut count: int, item: Bytes) -> int {
  if store.n > 524288 {
    store.n = 0
    count = 0
  }
  if store.n > 0 { byte(store, 44) }
  add_span(store, item.data, 0, item.n)
  return count + 1
}

fn _push_log_item(mut hub: RushHub, svc: str, sev: str, src: str, body: str) {
  mut it = bytes(256)
  byte(it, 123)
  add_jkv_str(it, "", "service", svc, 1)
  add_jkv_str(it, "", "severity", sev, 1)
  add_jkv_str(it, "", "source", src, 1)
  add_jkv_str(it, "", "body", body, 0)
  byte(it, 125)
  hub.n_logs = _hub_append_item(hub.logs_json, hub.n_logs, it)
}

fn _spawn_hub_service(mut hub: RushHub, cfg: ExtConfig, idx: int) -> int {
  if idx < 0 || idx >= cfg.services.n { return 0 }
  let name = cfg_str(cfg, cfg.services.sv_name[idx])
  let cmd = cfg_str(cfg, cfg.services.sv_cmd[idx])
  if len(cmd) == 0 { return 0 }
  let sh_bin = resolve_bin("sh")
  if len(sh_bin) == 0 { return 0 }

  mut kind = cfg_str(cfg, cfg.services.sv_kind[idx])
  if len(kind) == 0 { kind = "service" }
  mut launch_cmd = cmd
  if str_eq(kind, "desktop") && str_ends(cmd, ".app") && !str_begins(cmd, "open ") {
    launch_cmd = str_cat("open -W ", sh_quote(cmd))
  }

  let cwd_sub = cfg_str(cfg, cfg.services.sv_cwd[idx])
  let cwd = _resolve_cwd(hub.root, cwd_sub)

  mut packed = bytes(2048)
  argv_push(packed, sh_bin)
  argv_push(packed, "-c")
  argv_push(packed, str_join3("cd ", sh_quote(cwd), str_cat(" && ", launch_cmd)))

  // Environment variables after argc=3
  let path_env = io_env("PATH")
  if len(path_env) > 0 { argv_push(packed, str_cat("PATH=", path_env)) }
  let home_env = io_env("HOME")
  if len(home_env) > 0 { argv_push(packed, str_cat("HOME=", home_env)) }
  argv_push(packed, str_cat("OTEL_EXPORTER_OTLP_ENDPOINT=", hub.otlp_url))
  argv_push(packed, "OTEL_EXPORTER_OTLP_PROTOCOL=http/json")
  argv_push(packed, str_cat("OTEL_SERVICE_NAME=", name))
  argv_push(packed, str_cat("AIRBUG_RESOURCE_KIND=", kind))
  let sv_port = cfg_str(cfg, cfg.services.sv_port[idx])
  if len(sv_port) > 0 { argv_push(packed, str_cat("PORT=", sv_port)) }
  let sv_u = cfg_str(cfg, cfg.services.sv_url[idx])
  if len(sv_u) > 0 { argv_push(packed, str_cat("AIRBUG_SERVICE_URL=", sv_u)) }
  if hub.debug_mode == 1 {
    argv_push(packed, "AIRBUG_DEBUG=1")
    argv_push(packed, "DEBUG=1")
    argv_push(packed, "RUST_LOG=debug")
  }
  push_nul_env(packed, cfg.env_pairs)
  push_semi_env(packed, cfg_str(cfg, cfg.services.sv_env[idx]))

  let res = io_spawn(packed.data, packed.n, 3)
  if res < 0 {
    hub.s_state[idx] = 2
    _push_log_item(hub, name, "ERROR", "apphost", str_cat("io_spawn failed: ", int_str(res)))
    return 0
  }
  hub.s_pid[idx] = res >> 32
  hub.s_fd[idx] = res & 4294967295
  hub.s_state[idx] = 1
  if len(cfg_str(cfg, cfg.services.sv_health[idx])) > 0 {
    hub.s_health[idx] = 0
  } else {
    hub.s_health[idx] = 3
  }
  if hub.s_started[idx] == 1 {
    hub.s_restarts[idx] += 1
  }
  hub.s_started[idx] = 1
  return 1
}

fn _stop_hub_service(mut hub: RushHub, idx: int) {
  let pid = hub.s_pid[idx]
  if pid > 0 {
    io_reap(pid, 1)
    hub.s_pid[idx] = 0
  }
  if hub.s_fd[idx] >= 0 {
    io_close(hub.s_fd[idx])
    hub.s_fd[idx] = -1
  }
  hub.s_state[idx] = 0
  hub.s_health[idx] = 0
}

fn _start_all_services(mut hub: RushHub, cfg: ExtConfig) {
  let n = cfg.services.n
  if n <= 0 { return 0 }
  mut done = i64_buf(n)
  for pass in irange(0, n) {
    for i in irange(0, n) {
      if done[i] == 0 {
        let deps = cfg_str(cfg, cfg.services.sv_depends[i])
        mut ready = 1
        if len(deps) > 0 {
          let db = data(deps)
          mut st = 0
          for k in irange(0, db.n + 1) {
            if k == db.n || db.data[k] == 44 {
              if k > st {
                let dname = str_trim(io_string(db.data, st, k - st))
                let di = find_service_cfg(cfg, dname)
                if di >= 0 && done[di] == 0 { ready = 0 }
              }
              st = k + 1
            }
          }
        }
        if ready {
          if cfg.services.sv_autostart[i] == 1 {
            _spawn_hub_service(hub, cfg, i)
          }
          done[i] = 1
        }
      }
    }
  }
  // Fallback in case of dependency cycles
  for i in irange(0, n) {
    if done[i] == 0 && cfg.services.sv_autostart[i] == 1 { _spawn_hub_service(hub, cfg, i) }
  }
  return 1
}

fn _poll_hub_services(mut hub: RushHub, cfg: ExtConfig) {
  mut rbuf = u8_buf(4096)
  let now = io_now_ms()
  let do_health = (now - hub.last_health_ms) >= 1000
  if do_health { hub.last_health_ms = now }

  for i in irange(0, hub.n_svc) {
    let fd = hub.s_fd[i]
    if hub.s_state[i] == 1 && fd >= 0 {
      let nr = io_read(fd, rbuf, 0, 4096)
      if nr > 0 {
        let name = cfg_str(cfg, cfg.services.sv_name[i])
        mut st = 0
        for k in irange(0, nr + 1) {
          if k == nr || rbuf[k] == 10 {
            if k > st {
              let ln = str_trim(io_string(rbuf, st, k - st))
              if len(ln) > 0 {
                out_line(str_join3("[", name, str_cat("] ", ln)))
                _push_log_item(hub, name, "INFO", "stdout", ln)
              }
            }
            st = k + 1
          }
        }
      }
      let pid = hub.s_pid[i]
      if pid > 0 {
        let st_rc = io_reap(pid, 0)
        if st_rc != -35 {
          hub.s_pid[i] = 0
          io_close(fd)
          hub.s_fd[i] = -1
          hub.s_state[i] = 2
          hub.s_health[i] = 2
        } else {
          if do_health {
            let hurl = cfg_str(cfg, cfg.services.sv_health[i])
            if len(hurl) > 0 {
              mut u = hurl
              if str_begins(u, "http://") { u = str_slice(u, 7, len(u)) }
              let sl = str_find(u, "/", 0)
              mut hp = u
              mut hpath = "/"
              if sl >= 0 { hp = str_slice(u, 0, sl); hpath = str_slice(u, sl, len(u)) }
              mut hhost = "127.0.0.1"
              mut hport = 80
              let cl = str_find(hp, ":", 0)
              if cl > 0 {
                hhost = str_slice(hp, 0, cl)
                if str_eq(hhost, "localhost") { hhost = "127.0.0.1" }
                hport = parse_int(str_slice(hp, cl + 1, len(hp)), 80)
              }
              let hfd = io_net_dial(hhost, hport, 200)
              if hfd >= 0 {
                mut req = bytes(128)
                add(req, "GET "); add(req, hpath); add(req, " HTTP/1.0"); _crlf(req); _crlf(req)
                io_net_write(hfd, req.data, 0, req.n, 200)
                mut hr = u8_buf(256)
                let hnr = io_net_read(hfd, hr, 0, 256, 200)
                io_close(hfd)
                if hnr > 0 {
                  let htxt = io_string(hr, 0, hnr)
                  if str_has(htxt, " 200") || str_has(htxt, " 204") {
                    hub.s_health[i] = 1
                  } else {
                    hub.s_health[i] = 2
                  }
                } else {
                  hub.s_health[i] = 2
                }
              } else {
                hub.s_health[i] = 2
              }
            }
          }
        }
      }
    }
  }

  if hub.action_pid > 0 && hub.action_fd >= 0 {
    let anr = io_read(hub.action_fd, rbuf, 0, 4096)
    if anr > 0 {
      mut st = 0
      for k in irange(0, anr + 1) {
        if k == anr || rbuf[k] == 10 {
          if k > st {
            let ln = str_trim(io_string(rbuf, st, k - st))
            if len(ln) > 0 {
              out_line(str_join3("[", hub.action_kind, str_cat("] ", ln)))
              _push_log_item(hub, "airbug-runner", "INFO", hub.action_kind, ln)
            }
          }
          st = k + 1
        }
      }
    }
    let arc = io_reap(hub.action_pid, 0)
    if arc != -35 {
      io_close(hub.action_fd)
      hub.action_pid = 0
      hub.action_fd = -1
      _push_log_item(hub, "airbug-runner", "INFO", hub.action_kind, str_cat("finished with exit code ", int_str(arc)))
    }
  }
}

fn _extract_otel_service_name(body: str) -> str {
  let snp = str_find(body, "service.name", 0)
  if snp < 0 { return "unknown" }
  let svp = _json_find_str(body, "stringValue", snp)
  if svp < 0 { return "unknown" }
  let nm = _json_read_quoted_after(body, svp + 13)
  if len(nm) == 0 { return "unknown" }
  return nm
}

fn _ingest_otlp_traces(mut hub: RushHub, body: str) -> int {
  let svc = _extract_otel_service_name(body)
  mut pos = str_find(body, "spans", 0)
  if pos < 0 { return 0 }
  mut count = 0
  let bl = len(body)
  while pos < bl {
    let tp = _json_find_str(body, "traceId", pos)
    if tp < 0 { break }
    let tr = _json_read_quoted_after(body, tp + 9)
    let sp = _json_find_str(body, "spanId", tp + 9)
    mut sid = ""
    if sp >= 0 { sid = _json_read_quoted_after(body, sp + 8) }
    let np = _json_find_str(body, "name", tp + 9)
    if np < 0 { break }
    let sname = _json_read_quoted_after(body, np + 6)
    let t0p = _json_find_str(body, "startTimeUnixNano", np + 6)
    let t1p = _json_find_str(body, "endTimeUnixNano", np + 6)
    let t0 = _json_read_num_after(body, t0p + 19)
    let t1 = _json_read_num_after(body, t1p + 17)
    mut dur_ms = (t1 - t0) / 1000000.0
    if dur_ms < 0.0 { dur_ms = 0.0 }
    mut status_s = "OK"
    let cp = _json_find_str(body, "code", t1p + 17)
    if cp >= 0 && cp < t1p + 120 {
      if int(_json_read_num_after(body, cp + 6)) == 2 { status_s = "ERROR" }
    }
    mut it = bytes(256)
    byte(it, 123)
    add_jkv_str(it, "", "service", svc, 1)
    add_jkv_str(it, "", "traceId", tr, 1)
    add_jkv_str(it, "", "spanId", sid, 1)
    add_jkv_str(it, "", "name", sname, 1)
    add_jkv_f64(it, "", "duration_ms", dur_ms, 1)
    add_jkv_str(it, "", "status", status_s, 0)
    byte(it, 125)
    hub.n_traces = _hub_append_item(hub.traces_json, hub.n_traces, it)
    count += 1
    pos = t1p + 17
  }
  return count
}

fn _ingest_otlp_metrics(mut hub: RushHub, body: str) -> int {
  let svc = _extract_otel_service_name(body)
  mut pos = str_find(body, "metrics", 0)
  if pos < 0 { return 0 }
  mut count = 0
  let bl = len(body)
  while pos < bl {
    let np = _json_find_str(body, "name", pos)
    if np < 0 { break }
    let mname = _json_read_quoted_after(body, np + 6)
    let up = _json_find_str(body, "unit", np + 6)
    mut unit = ""
    if up >= 0 && up < np + 120 { unit = _json_read_quoted_after(body, up + 6) }
    mut vp = _json_find_str(body, "asDouble", np + 6)
    mut skip = 10
    if vp < 0 { vp = _json_find_str(body, "asInt", np + 6); skip = 7 }
    if vp < 0 { break }
    let val = _json_read_num_after(body, vp + skip)

    mut it = bytes(256)
    byte(it, 123)
    add_jkv_str(it, "", "service", svc, 1)
    add_jkv_str(it, "", "name", mname, 1)
    add_jkv_str(it, "", "unit", unit, 1)
    add_jkv_f64(it, "", "value", val, 0)
    byte(it, 125)
    hub.n_metrics = _hub_append_item(hub.metrics_json, hub.n_metrics, it)
    count += 1
    pos = vp + skip
  }
  return count
}

fn _ingest_otlp_logs(mut hub: RushHub, body: str) -> int {
  let svc = _extract_otel_service_name(body)
  mut pos = str_find(body, "logRecords", 0)
  if pos < 0 { return 0 }
  mut count = 0
  let bl = len(body)
  while pos < bl {
    let svp = _json_find_str(body, "severityText", pos)
    if svp < 0 { break }
    let sev = _json_read_quoted_after(body, svp + 14)
    let bp = _json_find_str(body, "body", svp + 14)
    if bp < 0 { break }
    let bvalp = _json_find_str(body, "stringValue", bp + 6)
    if bvalp < 0 { break }
    let msg = _json_read_quoted_after(body, bvalp + 13)
    mut src = svc
    let srcp = _json_find_str(body, "stringValue", bvalp + 13)
    if srcp >= 0 && srcp < bvalp + 200 {
      let s_try = _json_read_quoted_after(body, srcp + 13)
      if len(s_try) > 0 { src = s_try }
    }
    _push_log_item(hub, svc, sev, src, msg)
    count += 1
    pos = bvalp + 13
  }
  return count
}

fn _hist_str(src: str, key: str, pos: int) -> str {
  let p = _json_find_str(src, key, pos)
  if p < 0 { return "" }
  return _json_read_quoted_after(src, p + len(key) + 2)
}

fn _hist_num(src: str, key: str, pos: int) -> num {
  let p = _json_find_str(src, key, pos)
  if p < 0 { return 0.0 }
  return _json_read_num_after(src, p + len(key) + 2)
}

fn _hist_int(src: str, key: str, pos: int) -> int {
  let p = _json_find_str(src, key, pos)
  if p < 0 { return 0 }
  let col = str_find(src, ":", p + len(key) + 2)
  if col < 0 { return 0 }
  let sb = data(src)
  mut i = col + 1
  while i < sb.n && sb.data[i] <= 32 { i += 1 }
  let st = i
  if i < sb.n && sb.data[i] == 45 { i += 1 }
  while i < sb.n && sb.data[i] >= 48 && sb.data[i] <= 57 { i += 1 }
  if i <= st { return 0 }
  return parse_int(str_slice(src, st, i), 0)
}

fn _slice_json_array_after(src: str, key: str) -> str {
  let kp = _json_find_str(src, key, 0)
  if kp < 0 { return "[]" }
  let sb = data(src)
  mut i = kp + len(key) + 2
  while i < sb.n && sb.data[i] != 91 { i += 1 }
  if i >= sb.n { return "[]" }
  let st = i
  mut depth = 0
  mut in_str = 0
  mut esc = 0
  while i < sb.n {
    let ch = sb.data[i]
    if esc {
      esc = 0
    } else {
      if in_str {
        if ch == 92 { esc = 1 } else {
          if ch == 34 { in_str = 0 }
        }
      } else {
        if ch == 34 { in_str = 1 } else {
          if ch == 91 { depth += 1 } else {
            if ch == 93 {
              depth -= 1
              if depth == 0 { return str_slice(src, st, i + 1) }
            }
          }
        }
      }
    }
    i += 1
  }
  return "[]"
}

fn _build_runs_history_json(root_dir: str, only_benches: int) -> Bytes {
  mut out = bytes(4096)
  byte(out, 91)
  let runs_dir = path_join(root_dir, ".airbug/runs")
  if !is_dir(runs_dir) {
    byte(out, 93)
    return out
  }

  mut dbuf = u8_buf(16384)
  let dsz = io_listdir(runs_dir, dbuf)
  mut names_pool = bytes(4096)
  mut n_offs = i64_buf(512)
  mut n_lens = i64_buf(512)
  mut started_arr = i64_buf(512)
  mut cnt = 0

  mut di = 0
  while di < dsz && cnt < 512 {
    di += 1
    let st = di
    while di < dsz && dbuf[di] != 0 { di += 1 }
    let fname = io_string(dbuf, st, di - st)
    di += 1
    if !str_eq(fname, ".") && !str_eq(fname, "..") {
      let rdir = path_join(runs_dir, fname)
      let man_p = path_join(rdir, "manifest.json")
      let rep_p = path_join(rdir, "report.json")
      if is_file(rep_p) {
        let mfb = read_file_bytes(man_p)
        mut ms = ""
        if !mfb.bad { ms = bstr(mfb) }
        mut kind = _hist_str(ms, "kind", 0)
        if len(kind) == 0 { kind = "test" }
        let want = (only_benches == 1 && str_eq(kind, "bench")) || (only_benches == 0 && !str_eq(kind, "bench"))
        if want {
          mut sm = _hist_int(ms, "started_at_ms", 0)
          if sm == 0 { sm = parse_int(fname, cnt) }
          n_offs[cnt] = names_pool.n
          n_lens[cnt] = len(fname)
          add(names_pool, fname)
          started_arr[cnt] = sm
          cnt += 1
        }
      }
    }
  }

  // Sort newest-first by started_at_ms
  for a in irange(0, cnt) {
    for b in irange(a + 1, cnt) {
      if started_arr[b] > started_arr[a] {
        let ts = started_arr[a]; started_arr[a] = started_arr[b]; started_arr[b] = ts
        let to = n_offs[a]; n_offs[a] = n_offs[b]; n_offs[b] = to
        let tl = n_lens[a]; n_lens[a] = n_lens[b]; n_lens[b] = tl
      }
    }
  }

  mut emitted = 0
  mut limit = cnt
  if limit > 50 { limit = 50 }
  for idx in irange(0, limit) {
    let fname = io_string(names_pool.data, n_offs[idx], n_lens[idx])
    let rdir = path_join(runs_dir, fname)
    let mfb = read_file_bytes(path_join(rdir, "manifest.json"))
    let rfb = read_file_bytes(path_join(rdir, "report.json"))
    if !rfb.bad {
      mut ms = ""
      if !mfb.bad { ms = bstr(mfb) }
      let rs = bstr(rfb)
      mut run_id = _hist_str(ms, "run_id", 0)
      if len(run_id) == 0 { run_id = _hist_str(rs, "run_id", 0) }
      if len(run_id) == 0 { run_id = fname }
      mut title = _hist_str(ms, "title", 0)
      if len(title) == 0 { title = "airbug-rush" }
      mut eng = _hist_str(ms, "runner", 0)
      if len(eng) == 0 { eng = _hist_str(rs, "engines", 0) }
      let started_ms = started_arr[idx]
      let dur_s = _hist_num(rs, "duration_s", 0)

      if emitted > 0 { byte(out, 44) }
      byte(out, 123)
      add_jkv_str(out, "", "run_id", run_id, 1)
      add_jkv_str(out, "", "title", title, 1)
      add_jkv_str(out, "", "engines", eng, 1)
      add_jkv_int(out, "", "started_ms", started_ms, 1)
      add_jkv_f64(out, "", "duration_s", dur_s, 1)
      if only_benches == 1 {
        let barr = _slice_json_array_after(rs, "benchmarks")
        add_jkey(out, "", "benchmarks")
        add(out, barr)
      } else {
        mut tp = _json_find_str(rs, "totals", 0)
        if tp < 0 { tp = 0 }
        add_jkv_int(out, "", "total", _hist_int(rs, "total", tp), 1)
        add_jkv_int(out, "", "passed", _hist_int(rs, "passed", tp), 1)
        add_jkv_int(out, "", "failed", _hist_int(rs, "failed", tp), 1)
        add_jkv_int(out, "", "ignored", _hist_int(rs, "ignored", tp), 1)
        add_jkv_int(out, "", "flaky", _hist_int(rs, "flaky", tp), 0)
      }
      byte(out, 125)
      emitted += 1
    }
  }
  byte(out, 93)
  return out
}

fn _start_hub_action(mut hub: RushHub, subcmd: str) -> int {
  if hub.action_pid > 0 { return 0 }
  mut exe = io_source()
  if len(exe) == 0 { exe = resolve_bin("tests") }
  if len(exe) == 0 { return -1 }

  mut packed = bytes(1024)
  argv_push(packed, exe)
  argv_push(packed, subcmd)
  argv_push(packed, "--root")
  argv_push(packed, hub.root)
  argv_push(packed, "--otlp-endpoint")
  argv_push(packed, hub.otlp_url)

  let path_env = io_env("PATH")
  if len(path_env) > 0 { argv_push(packed, str_cat("PATH=", path_env)) }
  let home_env = io_env("HOME")
  if len(home_env) > 0 { argv_push(packed, str_cat("HOME=", home_env)) }

  let res = io_spawn(packed.data, packed.n, 6)
  if res < 0 { return -1 }
  hub.action_pid = res >> 32
  hub.action_fd = res & 4294967295
  hub.action_kind = subcmd
  _push_log_item(hub, "airbug-runner", "INFO", subcmd, str_cat("started ", subcmd))
  return 1
}

fn _read_run_report_json(root_dir: str, req_id: str) -> Bytes {
  mut res = bytes(0)
  if len(req_id) == 0 || str_has(req_id, "..") || str_has(req_id, "/") {
    return res
  }
  let runs_dir = path_join(root_dir, ".airbug/runs")
  mut target_id = req_id
  if str_eq(req_id, "latest") {
    if !is_dir(runs_dir) { return res }
    mut dbuf = u8_buf(16384)
    let dsz = io_listdir(runs_dir, dbuf)
    mut best_test_ms = -1
    mut best_test_id = ""
    mut best_any_ms = -1
    mut best_any_id = ""
    mut di = 0
    while di < dsz {
      di += 1
      let st = di
      while di < dsz && dbuf[di] != 0 { di += 1 }
      let fname = io_string(dbuf, st, di - st)
      di += 1
      if !str_eq(fname, ".") && !str_eq(fname, "..") {
        let rdir = path_join(runs_dir, fname)
        if is_file(path_join(rdir, "report.json")) {
          let mfb = read_file_bytes(path_join(rdir, "manifest.json"))
          mut ms = ""
          if !mfb.bad { ms = bstr(mfb) }
          mut kind = _hist_str(ms, "kind", 0)
          if len(kind) == 0 { kind = "test" }
          mut sm = _hist_int(ms, "started_at_ms", 0)
          if sm == 0 { sm = parse_int(fname, di) }
          if sm > best_any_ms {
            best_any_ms = sm
            best_any_id = fname
          }
          if !str_eq(kind, "bench") && sm > best_test_ms {
            best_test_ms = sm
            best_test_id = fname
          }
        }
      }
    }
    if len(best_test_id) > 0 {
      target_id = best_test_id
    } else {
      target_id = best_any_id
    }
  }
  if len(target_id) > 0 {
    let rp = path_join(path_join(runs_dir, target_id), "report.json")
    let fb = read_file_bytes(rp)
    if !fb.bad && fb.n > 0 {
      add_span(res, fb.data, 0, fb.n)
    }
  }
  return res
}

fn _build_hub_html() -> Bytes {
  mut h = bytes(12288)
  add(h, "<!doctype html><html><head><meta charset='utf-8'><title>Rush Hub</title>")
  add(h, "<style>body{margin:0;font:14px/1.5 -apple-system,sans-serif;background:#0b1120;color:#e2e8f0;padding:20px}")
  add(h, "h1{margin:0 0 12px;font-size:20px;display:flex;align-items:center;gap:8px;flex-wrap:wrap}")
  add(h, ".badge{font-size:12px;background:#1e3a8a;color:#93c5fd;padding:2px 10px;border-radius:999px}")
  add(h, ".badge.dbg{background:#78350f;color:#fde68a}.bar{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:14px}")
  add(h, ".tabs{display:flex;gap:8px;flex-wrap:wrap}.tab{background:#1e293b;color:#cbd5e1;border:1px solid #334155;padding:7px 14px;border-radius:8px;cursor:pointer}")
  add(h, ".tab.active{background:#2563eb;color:#fff;border-color:#3b82f6}")
  add(h, "table{width:100%;border-collapse:collapse;background:#111827;margin-bottom:14px}th,td{padding:8px 12px;border-bottom:1px solid #1f2937;text-align:left;font-size:13px}")
  add(h, "th{background:#1e293b;color:#94a3b8}.ok{color:#86efac;font-weight:600}.err{color:#fca5a5;font-weight:600}.wrn{color:#fde68a;font-weight:600}")
  add(h, "a{color:#60a5fa;text-decoration:none}a:hover{text-decoration:underline}")
  add(h, "button.act{background:#334155;color:#fff;border:0;border-radius:6px;padding:5px 11px;cursor:pointer;margin-right:4px}")
  add(h, "button.runbtn{background:#0f766e;color:#fff;border:0;border-radius:6px;padding:6px 12px;cursor:pointer;margin-left:6px}")
  add(h, ".cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(120px,1fr));gap:10px;margin:10px 0}")
  add(h, ".card{background:#111827;padding:12px;border-radius:8px;border:1px solid #1f2937}.num{font-size:22px;font-weight:700}")
  add(h, ".pbar{display:flex;height:9px;border-radius:999px;overflow:hidden;background:#1e293b;margin-bottom:14px}")
  add(h, ".panel{background:#111827;border:1px solid #1f2937;border-radius:8px;padding:14px;margin-bottom:14px}")
  add(h, ".panel h2{margin:0 0 10px;font-size:15px;color:#cbd5e1}.grid2{display:grid;grid-template-columns:2fr 1fr;gap:12px}")
  add(h, ".g-row{display:grid;grid-template-columns:210px 1fr 80px;gap:8px;align-items:center;margin:4px 0;font-size:12px}")
  add(h, ".g-lbl{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}.g-track{position:relative;height:13px;background:#0f172a;border-radius:4px;overflow:hidden}")
  add(h, ".g-bar{position:absolute;top:2px;height:9px;border-radius:3px}.g-ms{text-align:right;color:#94a3b8}")
  add(h, ".prob-item{border-bottom:1px solid #1f2937;padding:8px 0}.prob-err{background:#0f172a;padding:6px;border-radius:5px;margin:4px 0 0;font-size:12px;color:#fca5a5;overflow:auto}</style></head><body>")
  add(h, "<h1>Rush Hub (Pure Rush) <span class='badge' id='stats'>loading...</span><span class='badge dbg' id='mode'></span></h1>")
  add(h, "<div class='bar'><div class='tabs'>")
  add(h, "<button class='tab active' onclick='showTab(0)'>Resources</button>")
  add(h, "<button class='tab' onclick='showTab(1)'>Traces</button>")
  add(h, "<button class='tab' onclick='showTab(2)'>Logs</button>")
  add(h, "<button class='tab' onclick='showTab(3)'>Metrics</button>")
  add(h, "<button class='tab' onclick='showTab(4)'>Test History</button>")
  add(h, "<button class='tab' onclick='showTab(5)'>Bench History</button>")
  add(h, "<button class='tab' onclick='showTab(6)'>Test Manager</button>")
  add(h, "</div><div><button class='runbtn' onclick='runAct(this)' data-op='run-tests'>Run Tests</button><button class='runbtn' onclick='runAct(this)' data-op='run-benches'>Run Benches</button></div></div>")
  add(h, "<div id='view'></div><script>var tab=0;var mgrRunId='latest';")
  add(h, "function showTab(t){tab=t;var bs=document.querySelectorAll('.tab');bs.forEach(function(b,i){b.className=i===t?'tab active':'tab';});refresh();}")
  add(h, "function openMgr(rid){mgrRunId=rid||'latest';showTab(6);}")
  add(h, "function actBtn(b){fetch('/api/resources/'+encodeURIComponent(b.dataset.n)+'/'+b.dataset.op,{method:'POST'}).then(refresh);}")
  add(h, "function runAct(b){fetch('/api/actions/'+b.dataset.op,{method:'POST'}).then(refresh);}")
  add(h, "function fmtUrl(u){if(!u)return '-';if(u.indexOf('http')===0)return '<a href='+u+' target=_blank>'+u+'</a>';return u;}")
  add(h, "function renderMgr(rep){if(!rep||!rep.totals){return '<div class=panel>No test run recorded yet.</div>';}")
  add(h, "var tot=rep.totals;var ts=rep.tests||[];var okc=tot.passed+tot.flaky;var pr=tot.total?Math.round(okc*100/tot.total):0;")
  add(h, "var o='<div class=cards><div class=card><div>Total</div><div class=num>'+tot.total+'</div></div>';")
  add(h, "o+='<div class=card><div>Passed</div><div class=num style=color:#86efac>'+tot.passed+'</div></div>';")
  add(h, "o+='<div class=card><div>Failed</div><div class=num style=color:#fca5a5>'+tot.failed+'</div></div>';")
  add(h, "o+='<div class=card><div>Flaky</div><div class=num style=color:#67e8f9>'+tot.flaky+'</div></div>';")
  add(h, "o+='<div class=card><div>Skipped</div><div class=num style=color:#fde68a>'+tot.ignored+'</div></div>';")
  add(h, "o+='<div class=card><div>Pass Rate</div><div class=num style=color:#93c5fd>'+pr+'%</div></div>';")
  add(h, "o+='<div class=card><div>Duration</div><div class=num style=font-size:18px>'+(rep.duration_s*1000).toFixed(2)+' ms</div></div></div>';")
  add(h, "var tt=Math.max(1,tot.total);o+='<div class=pbar><div style=background:#22c55e;width:'+(tot.passed*100/tt)+'%></div><div style=background:#06b6d4;width:'+(tot.flaky*100/tt)+'%></div><div style=background:#ef4444;width:'+(tot.failed*100/tt)+'%></div><div style=background:#f59e0b;width:'+(tot.ignored*100/tt)+'%></div></div>';")
  add(h, "var maxU=Math.max(1,Math.round((rep.duration_s||0)*1000000));ts.forEach(function(t){var eu=(t.start_us||0)+(t.duration_us||Math.round((t.duration_s||0)*1000000));if(eu>maxU)maxU=eu;});")
  add(h, "o+='<div class=panel><h2>Gantt Timeline (Run '+rep.run_id+')</h2>';")
  add(h, "ts.slice(0,200).forEach(function(t){var su=t.start_us||0;var du=t.duration_us||Math.round((t.duration_s||0)*1000000);var lp=Math.min(99,su*100/maxU);var wp=Math.min(100-lp,Math.max(1,du*100/maxU));")
  add(h, "var isFl=(t.flaky&&t.flaky.length);var col=t.status==='failed'?'#ef4444':(isFl?'#06b6d4':(t.status==='ignored'?'#f59e0b':'#22c55e'));")
  add(h, "o+='<div class=g-row><div class=g-lbl>'+t.name+'</div><div class=g-track><div class=g-bar style=left:'+lp.toFixed(2)+'%;width:'+wp.toFixed(2)+'%;background:'+col+'></div></div><div class=g-ms>'+(du/1000).toFixed(2)+' ms</div></div>';});")
  add(h, "o+='</div>';var probs=ts.filter(function(t){return t.status==='failed'||(t.flaky&&t.flaky.length);});")
  add(h, "o+='<div class=grid2><div class=panel><h2>Problems ('+probs.length+')</h2>';if(!probs.length){o+='<div class=ok>No problems detected.</div>';}")
  add(h, "probs.forEach(function(p){var df=p.defect?(' <code>'+p.defect.category+'/'+p.defect.rule+'</code>'):'';o+='<div class=prob-item><b>'+p.name+'</b>'+df+(p.output?'<pre class=prob-err>'+p.output+'</pre>':'')+'</div>';});")
  add(h, "o+='</div><div class=panel><h2>Slowest Tests</h2>';ts.slice().sort(function(a,b){return (b.duration_s||0)-(a.duration_s||0);}).slice(0,5).forEach(function(s){o+='<div class=prob-item>'+s.name+' <b>'+((s.duration_s||0)*1000).toFixed(2)+' ms</b></div>';});")
  add(h, "o+='</div></div><table><tr><th>Status</th><th>Test</th><th>Suite</th><th>Duration ms</th></tr>';")
  add(h, "ts.forEach(function(t){var cl=t.status==='failed'?'err':(t.status==='ignored'?'wrn':'ok');o+='<tr><td class='+cl+'>'+t.status+'</td><td><b>'+t.name+'</b></td><td>'+t.suite+'</td><td>'+((t.duration_s||0)*1000).toFixed(2)+'</td></tr>';});")
  add(h, "return o+'</table>';}")
  add(h, "async function refresh(){const [hl,r,tr,lg,mt,th,bh]=await Promise.all([fetch('/api/health').then(x=>x.json()),fetch('/api/resources').then(x=>x.json()),fetch('/api/traces').then(x=>x.json()),fetch('/api/logs').then(x=>x.json()),fetch('/api/metrics').then(x=>x.json()),fetch('/api/history/tests').then(x=>x.json()),fetch('/api/history/benches').then(x=>x.json())]);")
  add(h, "document.getElementById('stats').textContent='Services: '+r.length+' | Spans: '+tr.length+' | Logs: '+lg.length+' | Metrics: '+mt.length+' | Runs: '+th.length+'/'+bh.length;")
  add(h, "document.getElementById('mode').textContent=hl.debug?'DEBUG':'NORMAL';if(tab===6){var rr=await fetch('/api/runs/'+encodeURIComponent(mgrRunId));var rep=rr.ok?await rr.json():null;document.getElementById('view').innerHTML=renderMgr(rep);return;}var h='<table>';")
  add(h, "if(tab===0){h+='<tr><th>Name</th><th>Kind</th><th>State</th><th>Health</th><th>PID</th><th>Address</th><th>Restarts</th><th>Actions</th></tr>';r.forEach(function(s){h+='<tr><td><b>'+s.name+'</b></td><td>'+s.kind+'</td><td class='+(s.state==='Running'?'ok':'err')+'>'+s.state+'</td><td>'+s.health+'</td><td>'+(s.pid||'-')+'</td><td>'+fmtUrl(s.url)+'</td><td>'+s.restarts+'</td><td><button class=act data-op=start data-n='+s.name+' onclick=actBtn(this)>Start</button><button class=act data-op=restart data-n='+s.name+' onclick=actBtn(this)>Restart</button><button class=act data-op=stop data-n='+s.name+' onclick=actBtn(this)>Stop</button></td></tr>';});}")
  add(h, "else if(tab===1){h+='<tr><th>Service</th><th>Span</th><th>Duration ms</th><th>Status</th><th>Trace ID</th></tr>';tr.slice(-100).reverse().forEach(function(t){h+='<tr><td>'+t.service+'</td><td>'+t.name+'</td><td>'+t.duration_ms+'</td><td class='+(t.status==='OK'?'ok':'err')+'>'+t.status+'</td><td><code>'+t.traceId+'</code></td></tr>';});}")
  add(h, "else if(tab===2){h+='<tr><th>Service</th><th>Level</th><th>Source</th><th>Message</th></tr>';lg.slice(-120).reverse().forEach(function(l){h+='<tr><td>'+l.service+'</td><td class='+(l.severity==='ERROR'?'err':'ok')+'>'+l.severity+'</td><td>'+l.source+'</td><td>'+l.body+'</td></tr>';});}")
  add(h, "else if(tab===3){h+='<tr><th>Service</th><th>Metric</th><th>Value</th><th>Unit</th></tr>';mt.slice(-100).reverse().forEach(function(m){h+='<tr><td>'+m.service+'</td><td><b>'+m.name+'</b></td><td>'+m.value+'</td><td>'+(m.unit||'-')+'</td></tr>';});}")
  add(h, "else if(tab===4){h+='<tr><th>Run ID</th><th>Title</th><th>Engines</th><th>Passed</th><th>Failed</th><th>Ignored</th><th>Flaky</th><th>Duration s</th></tr>';th.forEach(function(x){h+='<tr><td><a href=# onclick=openMgr(this.dataset.r);return false data-r='+x.run_id+'><code>'+x.run_id+'</code></a></td><td>'+x.title+'</td><td>'+x.engines+'</td><td class=ok>'+x.passed+'</td><td class='+(x.failed>0?'err':'ok')+'>'+x.failed+'</td><td>'+x.ignored+'</td><td>'+x.flaky+'</td><td>'+x.duration_s+'</td></tr>';});}")
  add(h, "else{h+='<tr><th>Run ID</th><th>Engines</th><th>Suite</th><th>Benchmark</th><th>Median ns</th><th>Min ns</th><th>Max ns</th><th>Ops/s</th></tr>';bh.forEach(function(x){(x.benchmarks||[]).forEach(function(b){h+='<tr><td><code>'+x.run_id+'</code></td><td>'+x.engines+'</td><td>'+b.suite+'</td><td><b>'+b.name+'</b></td><td>'+b.median_ns+'</td><td>'+b.min_ns+'</td><td>'+b.max_ns+'</td><td>'+b.ops_per_sec+'</td></tr>';});});}")
  add(h, "document.getElementById('view').innerHTML=h+'</table>';}refresh();setInterval(refresh,1500);</script></body></html>")
  add_nl(h)
  return h
}

fn _json_kv_s(k: str, v: str) -> Bytes {
  mut b = bytes(64)
  byte(b, 123); add_jkv_str(b, "", k, v, 0); byte(b, 125)
  return b
}

fn _json_kv_i(k: str, v: int) -> Bytes {
  mut b = bytes(64)
  byte(b, 123); add_jkv_int(b, "", k, v, 0); byte(b, 125)
  return b
}

fn _send_http_resp(fd: int, status_line: str, ctype: str, body: Bytes) {
  mut h = bytes(256 + body.n)
  add(h, "HTTP/1.1 "); add(h, status_line); _crlf(h)
  add(h, "Content-Type: "); add(h, ctype); _crlf(h)
  add(h, "Content-Length: "); add_int(h, body.n); _crlf(h)
  add(h, "Connection: close"); _crlf(h)
  _crlf(h)
  add_span(h, body.data, 0, body.n)
  mut pos = 0
  while pos < h.n {
    let w = io_net_write(fd, h.data, pos, h.n - pos, 2000)
    if w <= 0 { break }
    pos += w
  }
}

fn _handle_http_client(mut hub: RushHub, cfg: ExtConfig, cfd: int, html_ui: Bytes) {
  mut raw = bytes(8192)
  mut tmp = u8_buf(4096)
  mut hdr_end = -1
  mut content_len = 0

  while raw.n < 4194304 {
    let nr = io_net_read(cfd, tmp, 0, 4096, 1500)
    if nr <= 0 { break }
    add_span(raw, tmp, 0, nr)
    let txt = bstr(raw)
    if hdr_end < 0 {
      // Find \r\n\r\n (bytes 13, 10, 13, 10)
      for k in irange(0, raw.n - 3) {
        if raw.data[k] == 13 && raw.data[k + 1] == 10 && raw.data[k + 2] == 13 && raw.data[k + 3] == 10 {
          hdr_end = k + 4
          let hdr_str = io_string(raw.data, 0, k)
          mut clp = str_find(hdr_str, "Content-Length:", 0)
          if clp < 0 { clp = str_find(hdr_str, "content-length:", 0) }
          if clp >= 0 {
            let eol = str_find(hdr_str, nl_str(), clp)
            mut cls = ""
            if eol > clp { cls = str_slice(hdr_str, clp + 15, eol) } else { cls = str_slice(hdr_str, clp + 15, len(hdr_str)) }
            content_len = parse_int(str_trim(cls), 0)
          }
          break
        }
      }
    }
    if hdr_end >= 0 && raw.n >= hdr_end + content_len { break }
  }

  if hdr_end < 0 {
    io_close(cfd)
    return 0
  }

  let first_line_end = str_find(io_string(raw.data, 0, hdr_end), nl_str(), 0)
  mut req_line = ""
  if first_line_end > 0 { req_line = str_trim(io_string(raw.data, 0, first_line_end)) }
  let method = _ws_tok(req_line, 0)
  let path = _ws_tok(req_line, 1)
  mut body = ""
  if content_len > 0 && hdr_end + content_len <= raw.n {
    body = io_string(raw.data, hdr_end, content_len)
  }

  if str_eq(method, "GET") {
    if str_eq(path, "/") || str_eq(path, "/index.html") {
      _send_http_resp(cfd, "200 OK", "text/html; charset=utf-8", html_ui)
    } else {
      if str_eq(path, "/api/health") {
        mut hb = bytes(64)
        byte(hb, 123); add_jkv_str(hb, "", "status", "ok", 1); add_jkv_int(hb, "", "debug", hub.debug_mode, 0); byte(hb, 125)
        _send_http_resp(cfd, "200 OK", "application/json", hb)
      } else {
        if str_eq(path, "/api/history/tests") {
          _send_http_resp(cfd, "200 OK", "application/json", _build_runs_history_json(hub.root, 0))
        } else {
          if str_eq(path, "/api/history/benches") {
            _send_http_resp(cfd, "200 OK", "application/json", _build_runs_history_json(hub.root, 1))
          } else {
            if str_eq(path, "/api/traces") {
              mut j = bytes(hub.traces_json.n + 4)
              byte(j, 91); add_span(j, hub.traces_json.data, 0, hub.traces_json.n); byte(j, 93)
              _send_http_resp(cfd, "200 OK", "application/json", j)
            } else {
              if str_eq(path, "/api/metrics") {
                mut j = bytes(hub.metrics_json.n + 4)
                byte(j, 91); add_span(j, hub.metrics_json.data, 0, hub.metrics_json.n); byte(j, 93)
                _send_http_resp(cfd, "200 OK", "application/json", j)
              } else {
                if str_eq(path, "/api/logs") {
                  mut j = bytes(hub.logs_json.n + 4)
                  byte(j, 91); add_span(j, hub.logs_json.data, 0, hub.logs_json.n); byte(j, 93)
                  _send_http_resp(cfd, "200 OK", "application/json", j)
                } else {
                  if str_eq(path, "/api/resources") {
                    mut j = bytes(1024)
                    byte(j, 91)
                    for i in irange(0, hub.n_svc) {
                      if i > 0 { byte(j, 44) }
                      mut st_s = "Stopped"
                      if hub.s_state[i] == 1 { st_s = "Running" } else {
                        if hub.s_state[i] == 2 { st_s = "Exited" }
                      }
                      mut hl_s = "pending"
                      if hub.s_health[i] == 1 { hl_s = "healthy" } else {
                        if hub.s_health[i] == 2 { hl_s = "unhealthy" } else {
                          if hub.s_health[i] == 3 { hl_s = "up" }
                        }
                      }
                      let sv_p = cfg_str(cfg, cfg.services.sv_port[i])
                      mut sv_u = cfg_str(cfg, cfg.services.sv_url[i])
                      if len(sv_u) == 0 && len(sv_p) > 0 {
                        sv_u = str_cat("http://127.0.0.1:", sv_p)
                      }
                      mut r_kind = cfg_str(cfg, cfg.services.sv_kind[i])
                      if len(r_kind) == 0 { r_kind = "service" }
                      byte(j, 123)
                      add_jkv_str(j, "", "name", cfg_str(cfg, cfg.services.sv_name[i]), 1)
                      add_jkv_str(j, "", "kind", r_kind, 1)
                      add_jkv_str(j, "", "state", st_s, 1)
                      add_jkv_str(j, "", "health", hl_s, 1)
                      add_jkv_int(j, "", "pid", hub.s_pid[i], 1)
                      add_jkv_str(j, "", "port", sv_p, 1)
                      add_jkv_str(j, "", "url", sv_u, 1)
                      add_jkv_int(j, "", "restarts", hub.s_restarts[i], 0)
                      byte(j, 125)
                    }
                    byte(j, 93)
                    _send_http_resp(cfd, "200 OK", "application/json", j)
                  } else {
                    if str_begins(path, "/api/runs/") {
                      let rid = str_slice(path, 10, len(path))
                      let rep_b = _read_run_report_json(hub.root, rid)
                      if rep_b.n > 0 {
                        _send_http_resp(cfd, "200 OK", "application/json", rep_b)
                      } else {
                        _send_http_resp(cfd, "404 Not Found", "application/json", _json_kv_s("error", "run not found"))
                      }
                    } else {
                      _send_http_resp(cfd, "404 Not Found", "application/json", _json_kv_s("error", "not found"))
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
  } else {
    if str_eq(method, "POST") {
      if str_eq(path, "/v1/traces") {
        let acc = _ingest_otlp_traces(hub, body)
        _send_http_resp(cfd, "200 OK", "application/json", _json_kv_i("accepted", acc))
      } else {
        if str_eq(path, "/v1/metrics") {
          let acc = _ingest_otlp_metrics(hub, body)
          _send_http_resp(cfd, "200 OK", "application/json", _json_kv_i("accepted", acc))
        } else {
          if str_eq(path, "/v1/logs") {
            let acc = _ingest_otlp_logs(hub, body)
            _send_http_resp(cfd, "200 OK", "application/json", _json_kv_i("accepted", acc))
          } else {
            if str_eq(path, "/api/actions/run-tests") {
              let ar = _start_hub_action(hub, "run")
              if ar == 1 {
                _send_http_resp(cfd, "200 OK", "application/json", _json_kv_s("status", "started"))
              } else {
                if ar == 0 {
                  _send_http_resp(cfd, "200 OK", "application/json", _json_kv_s("status", "busy"))
                } else {
                  _send_http_resp(cfd, "500 Internal Server Error", "application/json", _json_kv_s("error", "spawn failed"))
                }
              }
            } else {
              if str_eq(path, "/api/actions/run-benches") {
                let ar = _start_hub_action(hub, "bench")
                if ar == 1 {
                  _send_http_resp(cfd, "200 OK", "application/json", _json_kv_s("status", "started"))
                } else {
                  if ar == 0 {
                    _send_http_resp(cfd, "200 OK", "application/json", _json_kv_s("status", "busy"))
                  } else {
                    _send_http_resp(cfd, "500 Internal Server Error", "application/json", _json_kv_s("error", "spawn failed"))
                  }
                }
              } else {
                if str_begins(path, "/api/resources/") {
              mut handled_op = 0
              if str_ends(path, "/start") {
                let rname = str_slice(path, 15, len(path) - 6)
                let si = find_service_cfg(cfg, rname)
                if si >= 0 {
                  if hub.s_state[si] != 1 { _spawn_hub_service(hub, cfg, si) }
                  handled_op = 1
                }
              } else {
                if str_ends(path, "/stop") {
                  let rname = str_slice(path, 15, len(path) - 5)
                  let si = find_service_cfg(cfg, rname)
                  if si >= 0 { _stop_hub_service(hub, si); handled_op = 1 }
                } else {
                  if str_ends(path, "/restart") {
                    let rname = str_slice(path, 15, len(path) - 8)
                    let si = find_service_cfg(cfg, rname)
                    if si >= 0 { _stop_hub_service(hub, si); _spawn_hub_service(hub, cfg, si); handled_op = 1 }
                  }
                }
              }
              if handled_op {
                _send_http_resp(cfd, "200 OK", "application/json", _json_kv_s("status", "ok"))
              } else {
                _send_http_resp(cfd, "404 Not Found", "application/json", _json_kv_s("error", "unknown resource"))
              }
            } else {
              _send_http_resp(cfd, "404 Not Found", "application/json", _json_kv_s("error", "not found"))
            }
            }
            }
          }
        }
      }
    } else {
      _send_http_resp(cfd, "405 Method Not Allowed", "application/json", _json_kv_s("error", "method not allowed"))
    }
  }

  io_close(cfd)
  return 1
}

fn run_hub_up(cfg: ExtConfig, abs_dir: str, opts: CliOpts, dashboard_only: int) -> int {
  mut port = opts.dashboard_port
  if port <= 0 { port = 4318 }
  let lfd = io_listen("127.0.0.1", port, 64)
  if lfd < 0 {
    err_line(str_join3("airbug-rush: cannot listen on 127.0.0.1:", int_str(port), str_cat(" (err ", str_cat(int_str(lfd), ")"))))
    return 1
  }

  mut hub = new_rush_hub(port, abs_dir, cfg.services.n, opts.debug_mode)
  let html_ui = _build_hub_html()

  if !dashboard_only {
    _start_all_services(hub, cfg)
  }

  mut mode_tag = ""
  if opts.debug_mode == 1 { mode_tag = " [debug]" }
  out_line(str_join3("Rush Hub (native Rush)", mode_tag, str_cat(" listening on ", hub.otlp_url)))
  out_line(str_cat("OTLP/JSON endpoint: ", str_cat(hub.otlp_url, "/v1/{traces,metrics,logs}")))

  while 1 {
    _poll_hub_services(hub, cfg)
    let cfd = io_net_accept(lfd, 50)
    if cfd >= 0 {
      _handle_http_client(hub, cfg, cfd, html_ui)
    }
  }
  return 0
}
