// Attribute discovery and pure-Rush preprocessing for [test], [bench], and [group("...")] / [suite("...")].

fn resolve_airbug_lib() -> str {
  let exe_dir = path_parent(io_source())
  let c1 = path_join(path_parent(exe_dir), "lib/airbug.r")
  if is_file(c1) { return c1 }
  let c2 = "lib/airbug.r"
  if is_file(c2) { return c2 }
  let c3 = "/Users/themoretheless/Documents/Sources/tokenizer/tools/tests/lib/airbug.r"
  if is_file(c3) { return c3 }
  return ""
}

fn has_attr_tag(file_path: str, tag: str) -> int {
  let fb = read_file_bytes(file_path)
  if fb.bad || fb.n <= 0 { return 0 }
  let strict_test = str_eq(tag, "[test")
  mut start = 0
  for i in irange(0, fb.n + 1) {
    if i == fb.n || fb.data[i] == 10 {
      if i > start {
        let ln = str_trim(io_string(fb.data, start, i - start))
        if strict_test {
          if str_eq(ln, "[test]") || str_begins(ln, "[test(") { return 1 }
        } else {
          if str_begins(ln, tag) { return 1 }
        }
      }
      start = i + 1
    }
  }
  return 0
}

fn find_attr_files(dir_path: str, tag: str) -> Bytes {
  mut out = bytes(512)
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
      if is_file(full) && has_attr_tag(full, tag) {
        argv_push(out, full)
      }
    }
    i += 1
  }
  return out
}

fn _attr_base_no_ext(p: str) -> str {
  let pb = data(p)
  mut slash = -1
  for i in irange(0, pb.n) {
    if pb.data[i] == 47 { slash = i }
  }
  mut name = str_slice(p, slash + 1, pb.n)
  if str_ends(name, ".r") { name = str_slice(name, 0, len(name) - 2) }
  if len(name) == 0 { return "suite" }
  return name
}

struct AttrItems {
  n: int,
  cap: int,
  pool: Bytes,
  a_kind: i64_buf,     // 0=test, 1=bench
  a_name: i64_buf,
  a_group: i64_buf,
  a_tag: i64_buf,
  a_takes_s: i64_buf,
  a_skip: i64_buf,
  a_base: i64_buf,
  a_iters: i64_buf,
  a_alloc: i64_buf,
  a_params: i64_buf,
  a_display: i64_buf,
  a_case_args: i64_buf,
  a_repeat: i64_buf,
  a_timeout: i64_buf,
  a_warmup: i64_buf,
  a_platform: i64_buf,
  a_testops: i64_buf,
}

struct AttrTestOps {
  owner: str,
  layer: str,
  severity: str,
  epic: str,
  feature: str,
  story: str,
  issue: str,
  tms: str,
}

fn _empty_testops() -> AttrTestOps {
  return AttrTestOps {
    owner: "", layer: "", severity: "", epic: "", feature: "", story: "", issue: "", tms: "",
  }
}

fn _pack_testops(t: AttrTestOps) -> str {
  if len(t.owner) == 0 && len(t.layer) == 0 && len(t.severity) == 0 && len(t.epic) == 0 && len(t.feature) == 0 && len(t.story) == 0 && len(t.issue) == 0 && len(t.tms) == 0 {
    return ""
  }
  mut b = bytes(128)
  add(b, t.owner); byte(b, 124)
  add(b, t.layer); byte(b, 124)
  add(b, t.severity); byte(b, 124)
  add(b, t.epic); byte(b, 124)
  add(b, t.feature); byte(b, 124)
  add(b, t.story); byte(b, 124)
  add(b, t.issue); byte(b, 124)
  add(b, t.tms)
  return bstr(b)
}

fn detect_host_platform() -> str {
  let ov = io_env("AIRBUG_PLATFORM")
  if len(ov) > 0 { return ov }
  if is_file("/System/Library/CoreServices/SystemVersion.plist") { return "macos" }
  if is_dir("/proc") { return "linux" }
  return "unknown"
}

fn _norm_platform_tok(raw: str) -> str {
  let s = str_unquote(str_trim(raw))
  if str_eq(s, "darwin") { return "macos" }
  return s
}

fn _platform_matches(spec: str, current: str) -> int {
  if len(spec) == 0 || str_eq(spec, "all") || str_eq(current, "all") { return 1 }
  let cur = _norm_platform_tok(current)
  let sb = data(spec)
  mut st = 0
  for i in irange(0, sb.n + 1) {
    if i == sb.n || sb.data[i] == 44 {
      if i > st {
        let tok = _norm_platform_tok(str_slice(spec, st, i))
        if str_eq(tok, "all") || str_eq(tok, cur) { return 1 }
      }
      st = i + 1
    }
  }
  return 0
}

fn _attr_intern(mut st: AttrItems, s: str) -> int {
  let n = len(s)
  if n == 0 { return 0 }
  let off = st.pool.n
  add(st.pool, s)
  return (off << 32) + n
}

fn _attr_str(st: AttrItems, span: int) -> str {
  if span == 0 { return "" }
  let off = span >> 32
  let n = span & 4294967295
  if n <= 0 || off < 0 || off + n > st.pool.n { return "" }
  return io_string(st.pool.data, off, n)
}

fn _emit_quoted(mut b: Bytes, s: str) {
  byte(b, 34)
  add(b, str_replace_all(s, _dq_str(), "'"))
  byte(b, 34)
}

struct PendingAttr {
  active: int,
  kind: int,
  skip: int,
  base: int,
  iters: int,
  alloc_b: int,
  params: str,
  group: str,
  tag: str,
  platform: str,
  repeat: int,
  timeout_ms: int,
  warmup: int,
  tops: AttrTestOps,
}

fn _parse_opt_tok(mut p: PendingAttr, raw: str) {
  let tok = str_trim(raw)
  if len(tok) == 0 { return 0 }
  let eq = str_find(tok, "=", 0)
  if eq < 0 {
    let k = str_unquote(tok)
    if str_eq(k, "skip") { p.skip = 1 }
    if str_eq(k, "baseline") { p.base = 1 }
    return 1
  }
  let k = str_trim(str_slice(tok, 0, eq))
  let v = str_unquote(str_trim(str_slice(tok, eq + 1, len(tok))))
  if str_eq(k, "iters") { p.iters = parse_int(v, p.iters) }
  if str_eq(k, "alloc") { p.alloc_b = parse_int(v, p.alloc_b) }
  if str_eq(k, "repeat") { p.repeat = parse_int(v, p.repeat) }
  if str_eq(k, "timeout") { p.timeout_ms = parse_int(v, p.timeout_ms) }
  if str_eq(k, "warmup") { p.warmup = parse_int(v, p.warmup) }
  if str_eq(k, "params") { p.params = v }
  if str_eq(k, "group") || str_eq(k, "suite") { p.group = v }
  if str_eq(k, "tag") { p.tag = v }
  if str_eq(k, "platform") || str_eq(k, "os") { p.platform = v }
  if str_eq(k, "skip") { p.skip = parse_bool(v, p.skip) }
  if str_eq(k, "baseline") { p.base = parse_bool(v, p.base) }
  if str_eq(k, "owner") { p.tops.owner = v }
  if str_eq(k, "layer") { p.tops.layer = v }
  if str_eq(k, "severity") { p.tops.severity = v }
  if str_eq(k, "epic") { p.tops.epic = v }
  if str_eq(k, "feature") { p.tops.feature = v }
  if str_eq(k, "story") { p.tops.story = v }
  if str_eq(k, "issue") { p.tops.issue = v }
  if str_eq(k, "tms") { p.tops.tms = v }
  return 1
}

fn _parse_attr_opts(mut p: PendingAttr, inside: str) {
  let ib = data(inside)
  mut in_dq = 0
  mut in_sq = 0
  mut st = 0
  for i in irange(0, ib.n + 1) {
    mut at_end = 0
    if i == ib.n {
      at_end = 1
    } else {
      let c = ib.data[i]
      if c == 34 && !in_sq { in_dq = !in_dq }
      if c == 39 && !in_dq { in_sq = !in_sq }
      if c == 44 && !in_dq && !in_sq { at_end = 1 }
    }
    if at_end {
      if i > st { _parse_opt_tok(p, str_slice(inside, st, i)) }
      st = i + 1
    }
  }
}

fn _detect_attr_kind(ln: str) -> int {
  if !str_ends(ln, "]") { return -1 }
  if str_begins(ln, "[test") { return 0 }
  if str_begins(ln, "[bench") { return 1 }
  if str_begins(ln, "[before_all") || str_begins(ln, "[setup_all") || str_begins(ln, "[global_setup") { return 2 }
  if str_begins(ln, "[after_all") || str_begins(ln, "[teardown_all") || str_begins(ln, "[global_cleanup") { return 3 }
  if str_begins(ln, "[before_each") || str_begins(ln, "[setup]") || str_begins(ln, "[setup(") || str_begins(ln, "[iteration_setup") { return 4 }
  if str_begins(ln, "[after_each") || str_begins(ln, "[teardown") || str_begins(ln, "[iteration_cleanup") { return 5 }
  return -1
}

fn _has_group_hooks(items: AttrItems, grp: str, kind: int) -> int {
  for j in irange(0, items.n) {
    if items.a_kind[j] == kind && str_eq(_attr_str(items, items.a_group[j]), grp) {
      return 1
    }
  }
  return 0
}

fn _emit_group_hooks(mut out: Bytes, items: AttrItems, grp: str, kind: int, indent: str) {
  for j in irange(0, items.n) {
    if items.a_kind[j] == kind && str_eq(_attr_str(items, items.a_group[j]), grp) {
      let fnm = _attr_str(items, items.a_name[j])
      add(out, indent); add(out, fnm); add(out, "()"); add_nl(out)
    }
  }
}

fn _has_runnable_in_group(items: AttrItems, grp: str, kind: int, target_platform: str) -> int {
  for j in irange(0, items.n) {
    if items.a_kind[j] == kind && str_eq(_attr_str(items, items.a_group[j]), grp) {
      if items.a_skip[j] == 0 && _platform_matches(_attr_str(items, items.a_platform[j]), target_platform) {
        return 1
      }
    }
  }
  return 0
}

fn _emit_testops_calls(mut out: Bytes, sv: str, tops: str, before_start: int) {
  if len(tops) == 0 { return 0 }
  if before_start {
    let sev0 = split_pipe_field(tops, 2)
    let ep = split_pipe_field(tops, 3)
    let ft = split_pipe_field(tops, 4)
    let st = split_pipe_field(tops, 5)
    if len(ep) > 0 || len(ft) > 0 || len(st) > 0 || len(sev0) > 0 {
      mut sev = sev0
      if len(sev) == 0 { sev = "normal" }
      add(out, "  ab_meta("); add(out, sv); add(out, ", "); _emit_quoted(out, ep)
      add(out, ", "); _emit_quoted(out, ft); add(out, ", "); _emit_quoted(out, st)
      add(out, ", "); _emit_quoted(out, sev); add(out, ")"); add_nl(out)
    }
    return 1
  }
  let ow = split_pipe_field(tops, 0)
  let ly = split_pipe_field(tops, 1)
  let iss = split_pipe_field(tops, 6)
  let tms = split_pipe_field(tops, 7)
  if len(ow) > 0 { add(out, "    ab_owner("); add(out, sv); add(out, ", "); _emit_quoted(out, ow); add(out, ")"); add_nl(out) }
  if len(ly) > 0 { add(out, "    ab_layer("); add(out, sv); add(out, ", "); _emit_quoted(out, ly); add(out, ")"); add_nl(out) }
  if len(iss) > 0 { add(out, "    ab_issue("); add(out, sv); add(out, ", "); _emit_quoted(out, iss); add(out, ")"); add_nl(out) }
  if len(tms) > 0 { add(out, "    ab_tms("); add(out, sv); add(out, ", "); _emit_quoted(out, tms); add(out, ")"); add_nl(out) }
  return 1
}

fn _emit_attr_tests(mut out: Bytes, items: AttrItems, mut g_done: i64_buf, target_platform: str, group_filter: str) {
  add(out, "  mut _ab_fail_rc = 0"); add_nl(out)
  for g in irange(0, items.n) {
    if g_done[g] == 0 && items.a_kind[g] == 0 {
      let grp = _attr_str(items, items.a_group[g])
      if len(group_filter) > 0 && !str_eq(grp, group_filter) {
        for si in irange(g, items.n) {
          if items.a_kind[si] == 0 && str_eq(_attr_str(items, items.a_group[si]), grp) { g_done[si] = 1 }
        }
      } else {
        let grp_run = _has_runnable_in_group(items, grp, 0, target_platform)
        if grp_run { _emit_group_hooks(out, items, grp, 2, "  ") }
        for i in irange(g, items.n) {
          if items.a_kind[i] == 0 && str_eq(_attr_str(items, items.a_group[i]), grp) {
            g_done[i] = 1
            let nm = _attr_str(items, items.a_name[i])
            let disp = _attr_str(items, items.a_display[i])
            let cargs = _attr_str(items, items.a_case_args[i])
            let tg = _attr_str(items, items.a_tag[i])
            let plat = _attr_str(items, items.a_platform[i])
            let plat_ok = _platform_matches(plat, target_platform)
            let sv = str_cat("_s_", int_str(i))
            let tops = _attr_str(items, items.a_testops[i])
            let rep = items.a_repeat[i]
            let tmo = items.a_timeout[i]
            add(out, "  mut "); add(out, sv); add(out, " = ab_suite("); _emit_quoted(out, grp); add(out, ")"); add_nl(out)
            if len(tg) > 0 {
              add(out, "  ab_tag("); add(out, sv); add(out, ", "); _emit_quoted(out, tg); add(out, ")"); add_nl(out)
            }
            _emit_testops_calls(out, sv, tops, 1)
            if !plat_ok {
              let skip_msg = str_join3("platform=", plat, str_join3(" (current=", target_platform, ")"))
              add(out, "  ab_skip("); add(out, sv); add(out, ", "); _emit_quoted(out, disp); add(out, ", "); _emit_quoted(out, skip_msg); add(out, ")"); add_nl(out)
            } else {
              if items.a_skip[i] == 1 {
                add(out, "  ab_skip("); add(out, sv); add(out, ", "); _emit_quoted(out, disp); add(out, ", "); _emit_quoted(out, "skipped"); add(out, ")"); add_nl(out)
              } else {
                add(out, "  if ab_test("); add(out, sv); add(out, ", "); _emit_quoted(out, disp); add(out, ") {"); add_nl(out)
                _emit_testops_calls(out, sv, tops, 0)
                if tmo > 0 {
                  add(out, "    let _t0_"); add_int(out, i); add(out, " = clock_ns()"); add_nl(out)
                }
                if rep > 1 {
                  add(out, "    for _rep in irange(0, "); add_int(out, rep); add(out, ") {"); add_nl(out)
                }
                _emit_group_hooks(out, items, grp, 4, "    ")
                add(out, "    "); add(out, nm); add(out, "(")
                if items.a_takes_s[i] == 1 {
                  add(out, sv)
                  if len(cargs) > 0 { add(out, ", "); add(out, cargs) }
                } else {
                  if len(cargs) > 0 { add(out, cargs) }
                }
                add(out, ")"); add_nl(out)
                _emit_group_hooks(out, items, grp, 5, "    ")
                if rep > 1 { add(out, "    }"); add_nl(out) }
                if tmo > 0 {
                  add(out, "    let _dt_"); add_int(out, i); add(out, " = int((clock_ns() - _t0_"); add_int(out, i); add(out, ") / 1000000)"); add_nl(out)
                  add(out, "    if _dt_"); add_int(out, i); add(out, " > "); add_int(out, tmo); add(out, " { ab_ok("); add(out, sv); add(out, ", "); _emit_quoted(out, "timeout exceeded"); add(out, ", 0) }"); add_nl(out)
                }
                add(out, "    ab_end("); add(out, sv); add(out, ")"); add_nl(out)
                add(out, "  }"); add_nl(out)
              }
            }
            add(out, "  if ab_finish("); add(out, sv); add(out, ") != 0 { _ab_fail_rc = 1 }"); add_nl(out)
          }
        }
        if grp_run { _emit_group_hooks(out, items, grp, 3, "  ") }
      }
    }
  }
  add(out, "  return _ab_fail_rc"); add_nl(out)
}

fn _emit_attr_benches(mut out: Bytes, items: AttrItems, mut g_done: i64_buf, target_platform: str, group_filter: str) {
  add(out, "  mut _ab_runs = 7"); add_nl(out)
  add(out, "  let _ab_re = io_env("); _emit_quoted(out, "AIRBUG_BENCH_RUNS"); add(out, ")"); add_nl(out)
  add(out, "  if len(_ab_re) > 0 {"); add_nl(out)
  add(out, "    mut _p = 0; mut _rb = u8_buf(len(_ab_re)); u8_write_str(_rb, 0, _ab_re)"); add_nl(out)
  add(out, "    for _k in irange(0, len(_ab_re)) { if _rb[_k] >= 48 && _rb[_k] <= 57 { _p = _p * 10 + (_rb[_k] - 48) } }"); add_nl(out)
  add(out, "    if _p >= 3 { _ab_runs = _p }"); add_nl(out)
  add(out, "  }"); add_nl(out)
  for g in irange(0, items.n) {
    if g_done[g] == 0 && items.a_kind[g] == 1 {
      let grp = _attr_str(items, items.a_group[g])
      if len(group_filter) > 0 && !str_eq(grp, group_filter) {
        for si in irange(g, items.n) {
          if items.a_kind[si] == 1 && str_eq(_attr_str(items, items.a_group[si]), grp) { g_done[si] = 1 }
        }
      } else {
        let grp_run = _has_runnable_in_group(items, grp, 1, target_platform)
        if grp_run { _emit_group_hooks(out, items, grp, 2, "  ") }
        let has_pre = _has_group_hooks(items, grp, 4)
        let has_post = _has_group_hooks(items, grp, 5)
        for i in irange(g, items.n) {
          if items.a_kind[i] == 1 && str_eq(_attr_str(items, items.a_group[i]), grp) {
            g_done[i] = 1
            if _platform_matches(_attr_str(items, items.a_platform[i]), target_platform) {
              let nm = _attr_str(items, items.a_name[i])
              let cargs = _attr_str(items, items.a_case_args[i])
              let prm = _attr_str(items, items.a_params[i])
              let sv = str_cat("_s_", int_str(i))
              let bv = str_cat("_b_", int_str(i))
              let iters = items.a_iters[i]
              let wrm = items.a_warmup[i]
              add(out, "  mut "); add(out, sv); add(out, " = ab_suite("); _emit_quoted(out, grp); add(out, ")"); add_nl(out)
              add(out, "  mut "); add(out, bv); add(out, " = ab_bench_new("); _emit_quoted(out, nm); add(out, ", "); add_int(out, iters); add(out, ", _ab_runs)"); add_nl(out)
              if items.a_base[i] == 1 {
                add(out, "  ab_bench_baseline("); add(out, bv); add(out, ")"); add_nl(out)
              }
              if items.a_alloc[i] >= 0 {
                add(out, "  ab_bench_alloc("); add(out, bv); add(out, ", "); add_int(out, items.a_alloc[i]); add(out, ")"); add_nl(out)
              }
              if len(prm) > 0 {
                add(out, "  ab_bench_params("); add(out, bv); add(out, ", "); _emit_quoted(out, prm); add(out, ")"); add_nl(out)
              }
              if wrm > 0 {
                add(out, "  for _w in irange(0, "); add_int(out, wrm); add(out, ") { "); add(out, nm); add(out, "("); add(out, cargs); add(out, ") }"); add_nl(out)
              }
              add(out, "  while ab_bench_next("); add(out, bv); add(out, ") {"); add_nl(out)
              if has_pre {
                add(out, "    ab_bench_pause("); add(out, bv); add(out, ")"); add_nl(out)
                _emit_group_hooks(out, items, grp, 4, "    ")
                add(out, "    ab_bench_resume("); add(out, bv); add(out, ")"); add_nl(out)
              }
              add(out, "    for _it in irange(0, "); add_int(out, iters); add(out, ") { "); add(out, nm); add(out, "("); add(out, cargs); add(out, ") }"); add_nl(out)
              if has_post {
                add(out, "    ab_bench_pause("); add(out, bv); add(out, ")"); add_nl(out)
                _emit_group_hooks(out, items, grp, 5, "    ")
                add(out, "    ab_bench_resume("); add(out, bv); add(out, ")"); add_nl(out)
              }
              add(out, "  }"); add_nl(out)
              add(out, "  ab_bench_finish("); add(out, sv); add(out, ", "); add(out, bv); add(out, ", 0.0, 25.0)"); add_nl(out)
            }
          }
        }
        if grp_run { _emit_group_hooks(out, items, grp, 3, "  ") }
      }
    }
  }
  add(out, "  return 0"); add_nl(out)
}

fn preprocess_attr_file(file_path: str, mode: int, target_platform: str, group_filter: str) -> Bytes {
  let fb = read_file_bytes(file_path)
  if fb.bad || fb.n <= 0 { return bytes(0) }

  let cap = 128
  mut items = AttrItems {
    n: 0,
    cap: cap,
    pool: bytes(4096),
    a_kind: i64_buf(cap),
    a_name: i64_buf(cap),
    a_group: i64_buf(cap),
    a_tag: i64_buf(cap),
    a_takes_s: i64_buf(cap),
    a_skip: i64_buf(cap),
    a_base: i64_buf(cap),
    a_iters: i64_buf(cap),
    a_alloc: i64_buf(cap),
    a_params: i64_buf(cap),
    a_display: i64_buf(cap),
    a_case_args: i64_buf(cap),
    a_repeat: i64_buf(cap),
    a_timeout: i64_buf(cap),
    a_warmup: i64_buf(cap),
    a_platform: i64_buf(cap),
    a_testops: i64_buf(cap),
  }

  mut stripped = bytes(fb.n + 64)
  mut cur_group = _attr_base_no_ext(file_path)
  mut cur_group_plat = ""
  mut pending_plat = ""
  mut pending = PendingAttr {
    active: 0, kind: 0, skip: 0, base: 0, iters: 100, alloc_b: -1, params: "", group: "", tag: "", platform: "", repeat: 1, timeout_ms: 0, warmup: 0, tops: _empty_testops(),
  }
  mut pending_cases = bytes(512)
  mut n_cases = 0
  mut match_count = 0

  mut start = 0
  for i in irange(0, fb.n + 1) {
    if i == fb.n || fb.data[i] == 10 {
      let raw_ln = io_string(fb.data, start, i - start)
      let ln = str_trim(raw_ln)
      mut is_attr = 0

      if str_begins(ln, "[group(") || str_begins(ln, "[suite(") {
        let lp = str_find(ln, "(", 0)
        let rp = str_find(ln, ")", lp)
        if rp > lp {
          let inside = str_slice(ln, lp + 1, rp)
          let ib = data(inside)
          mut in_dq = 0
          mut in_sq = 0
          mut comma = -1
          for ci in irange(0, ib.n) {
            let ch = ib.data[ci]
            if ch == 34 && !in_sq { in_dq = !in_dq }
            if ch == 39 && !in_dq { in_sq = !in_sq }
            if ch == 44 && !in_dq && !in_sq && comma < 0 { comma = ci }
          }
          mut graw = inside
          cur_group_plat = ""
          if comma >= 0 {
            graw = str_slice(inside, 0, comma)
            mut gp = PendingAttr {
              active: 0, kind: 0, skip: 0, base: 0, iters: 100, alloc_b: -1, params: "", group: "", tag: "", platform: "", repeat: 1, timeout_ms: 0, warmup: 0, tops: _empty_testops(),
            }
            _parse_attr_opts(gp, str_slice(inside, comma + 1, len(inside)))
            cur_group_plat = gp.platform
          }
          let gname = str_unquote(str_trim(graw))
          if len(gname) > 0 { cur_group = gname }
          is_attr = 1
        }
      } else {
        if (str_begins(ln, "[platform(") || str_begins(ln, "[os(")) && str_ends(ln, "]") {
          let lp = str_find(ln, "(", 0)
          let rp = str_find(ln, ")", lp)
          if lp >= 0 && rp > lp {
            pending_plat = str_unquote(str_trim(str_slice(ln, lp + 1, rp)))
          }
          is_attr = 1
        } else {
        if (str_begins(ln, "[case(") || str_begins(ln, "[params(")) && str_ends(ln, "]") {
          let lp = str_find(ln, "(", 0)
          let rp = str_find(ln, ")", lp)
          if lp >= 0 && rp > lp {
            argv_push(pending_cases, str_trim(str_slice(ln, lp + 1, rp)))
            n_cases += 1
          }
          is_attr = 1
        } else {
          let ak = _detect_attr_kind(ln)
          if ak >= 0 {
            pending = PendingAttr {
              active: 1, kind: ak, skip: 0, base: 0, iters: 100, alloc_b: -1, params: "", group: "", tag: "", platform: "", repeat: 1, timeout_ms: 0, warmup: 0, tops: _empty_testops(),
            }
            let lp = str_find(ln, "(", 0)
            let rp = str_find(ln, ")", lp)
            if lp >= 0 && rp > lp { _parse_attr_opts(pending, str_slice(ln, lp + 1, rp)) }
            is_attr = 1
          }
        }
        }
      }

      if !is_attr {
        add(stripped, raw_ln); add_nl(stripped)
        if pending.active && str_begins(ln, "fn ") {
          let lp = str_find(ln, "(", 3)
          let rp = str_find(ln, ")", lp)
          if lp > 3 && rp >= lp {
            let fnm = str_trim(str_slice(ln, 3, lp))
            let sig = str_slice(ln, lp + 1, rp)
            mut grp = pending.group
            if len(grp) == 0 { grp = cur_group }
            mut eff_plat = pending.platform
            if len(eff_plat) == 0 { eff_plat = pending_plat }
            if len(eff_plat) == 0 { eff_plat = cur_group_plat }
            let takes_s = str_has(sig, "AbSuite")
            let tops_str = _pack_testops(pending.tops)
            if n_cases == 0 {
              if items.n < items.cap {
                let k = items.n
                items.a_kind[k] = pending.kind
                items.a_name[k] = _attr_intern(items, fnm)
                items.a_group[k] = _attr_intern(items, grp)
                items.a_tag[k] = _attr_intern(items, pending.tag)
                items.a_platform[k] = _attr_intern(items, eff_plat)
                items.a_testops[k] = _attr_intern(items, tops_str)
                items.a_takes_s[k] = takes_s
                items.a_skip[k] = pending.skip
                items.a_base[k] = pending.base
                items.a_iters[k] = pending.iters
                items.a_alloc[k] = pending.alloc_b
                items.a_params[k] = _attr_intern(items, pending.params)
                items.a_display[k] = _attr_intern(items, fnm)
                items.a_case_args[k] = 0
                mut rep = pending.repeat
                if rep < 1 { rep = 1 }
                items.a_repeat[k] = rep
                items.a_timeout[k] = pending.timeout_ms
                items.a_warmup[k] = pending.warmup
                items.n += 1
                if pending.kind == mode { match_count += 1 }
              }
            } else {
              mut cs_start = 0
              for ci in irange(0, pending_cases.n) {
                if pending_cases.data[ci] == 0 {
                  if ci > cs_start && items.n < items.cap {
                    let cargs = io_string(pending_cases.data, cs_start, ci - cs_start)
                    let k = items.n
                    items.a_kind[k] = pending.kind
                    items.a_name[k] = _attr_intern(items, fnm)
                    items.a_group[k] = _attr_intern(items, grp)
                    items.a_tag[k] = _attr_intern(items, pending.tag)
                    items.a_platform[k] = _attr_intern(items, eff_plat)
                    items.a_testops[k] = _attr_intern(items, tops_str)
                    items.a_takes_s[k] = takes_s
                    items.a_skip[k] = pending.skip
                    items.a_base[k] = pending.base
                    items.a_iters[k] = pending.iters
                    items.a_alloc[k] = pending.alloc_b
                    mut pr = pending.params
                    if len(pr) == 0 && pending.kind == 1 { pr = cargs }
                    items.a_params[k] = _attr_intern(items, pr)
                    mut disp = fnm
                    if pending.kind == 0 { disp = str_join3(fnm, "[", str_cat(cargs, "]")) }
                    items.a_display[k] = _attr_intern(items, disp)
                    items.a_case_args[k] = _attr_intern(items, cargs)
                    mut rep = pending.repeat
                    if rep < 1 { rep = 1 }
                    items.a_repeat[k] = rep
                    items.a_timeout[k] = pending.timeout_ms
                    items.a_warmup[k] = pending.warmup
                    items.n += 1
                    if pending.kind == mode { match_count += 1 }
                  }
                  cs_start = ci + 1
                }
              }
            }
          }
          pending.active = 0
          pending_plat = ""
          pending_cases.n = 0
          n_cases = 0
        }
      }
      start = i + 1
    }
  }

  if match_count == 0 { return bytes(0) }

  let ftxt = bstr(stripped)
  mut out = bytes(stripped.n + 4096)
  if !str_has(ftxt, "use airbug") && !str_has(ftxt, "fn ab_suite(") {
    let lib_p = resolve_airbug_lib()
    if len(lib_p) > 0 {
      let lbytes = read_file_bytes(lib_p)
      if !lbytes.bad {
        add_span(out, lbytes.data, 0, lbytes.n)
        add_nl(out)
      }
    }
  }
  add_span(out, stripped.data, 0, stripped.n)
  add_nl(out)
  add(out, "fn _ab_attr_runner() -> int {"); add_nl(out)

  mut g_done = i64_buf(items.n + 1)

  if mode == 0 {
    _emit_attr_tests(out, items, g_done, target_platform, group_filter)
  } else {
    _emit_attr_benches(out, items, g_done, target_platform, group_filter)
  }

  add(out, "}"); add_nl(out)
  add(out, "_ab_attr_runner()"); add_nl(out)
  return out
}
