// Unified parsers converting @@AIRBUG, TAP, cargo/libtest, nextest, pytest, vitest/jest, go test, dotnet test into RunData.

fn parse_f64_str(s: str) -> num {
  let t = str_trim(s)
  let b = data(t)
  if b.n == 0 { return 0.0 }
  mut i = 0
  mut sign = 1.0
  if b.data[0] == 45 { sign = -1.0; i = 1 }
  mut whole = 0.0
  mut frac = 0.0
  mut div = 1.0
  mut dot = 0
  while i < b.n {
    let c = b.data[i]
    if c == 46 {
      dot = 1
    } else {
      if c >= 48 && c <= 57 {
        if !dot {
          whole = whole * 10.0 + float(c - 48)
        } else {
          frac = frac * 10.0 + float(c - 48)
          div *= 10.0
        }
      }
    }
    i += 1
  }
  return sign * (whole + frac / div)
}

fn split_pipe_field(line: str, field_idx: int) -> str {
  let b = data(line)
  mut cur = 0
  mut start = 0
  for i in irange(0, b.n + 1) {
    if i == b.n || b.data[i] == 124 {
      if cur == field_idx {
        if i <= start { return "" }
        return io_string(b.data, start, i - start)
      }
      cur += 1
      start = i + 1
    }
  }
  return ""
}

fn parse_airbug_line(mut r: RunData, line: str, engine: str) -> int {
  if !str_begins(line, "@@AIRBUG|") { return 0 }
  let kind = split_pipe_field(line, 1)
  if str_eq(kind, "TEST_START") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let idx = upsert_test(r, suite, name, engine)
    if idx >= 0 {
      let ep = split_pipe_field(line, 4)
      let ft = split_pipe_field(line, 5)
      let st = split_pipe_field(line, 6)
      let sv = split_pipe_field(line, 7)
      let tg = split_pipe_field(line, 8)
      if len(ep) > 0 { r.meta.t_epic[idx] = intern(r, ep) }
      if len(ft) > 0 { r.meta.t_feature[idx] = intern(r, ft) }
      if len(st) > 0 { r.meta.t_story[idx] = intern(r, st) }
      if len(sv) > 0 { r.meta.t_severity[idx] = intern(r, sv) }
      if len(tg) > 0 { r.meta.t_tags[idx] = intern(r, tg) }
    }
    return 1
  }
  if str_eq(kind, "STEP") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let step_name = split_pipe_field(line, 4)
    let idx = upsert_test(r, suite, name, engine)
    append_step(r, idx, step_name)
    return 1
  }
  if str_eq(kind, "ATTACH") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let key = split_pipe_field(line, 4)
    let val = split_pipe_field(line, 5)
    let idx = upsert_test(r, suite, name, engine)
    let kv = str_join3(key, "=", val)
    append_meta_line(r, r.meta.t_attach, idx, kv)
    append_output(r, idx, kv)
    return 1
  }
  if str_eq(kind, "TESTOPS") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let sub = split_pipe_field(line, 4)
    let val = split_pipe_field(line, 5)
    let idx = upsert_test(r, suite, name, engine)
    if idx >= 0 && len(val) > 0 {
      if str_eq(sub, "owner") { r.meta.t_owner[idx] = intern(r, val) } else {
        if str_eq(sub, "layer") { r.meta.t_layer[idx] = intern(r, val) } else {
          if str_eq(sub, "link") { append_meta_line(r, r.meta.t_links, idx, val) } else {
            if str_eq(sub, "param") { append_meta_line(r, r.meta.t_params, idx, val) }
          }
        }
      }
    }
    return 1
  }
  if str_eq(kind, "FAIL") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let msg = split_pipe_field(line, 4)
    let idx = upsert_test(r, suite, name, engine)
    if idx >= 0 {
      r.t_status[idx] = 1
      append_output(r, idx, msg)
    }
    return 1
  }
  if str_eq(kind, "TEST_END") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let st_s = split_pipe_field(line, 4)
    let dur = parse_int(split_pipe_field(line, 5), 0)
    let msg = split_pipe_field(line, 6)
    let idx = upsert_test(r, suite, name, engine)
    if idx >= 0 {
      r.t_dur_us[idx] = dur
      if str_eq(st_s, "pass") { r.t_status[idx] = 0 } else {
        if str_eq(st_s, "fail") { r.t_status[idx] = 1 } else { r.t_status[idx] = 2 }
      }
      if len(msg) > 0 && str_eq(get_str(r, r.t_output[idx]), "") {
        append_output(r, idx, msg)
      }
    }
    return 1
  }
  if str_eq(kind, "BENCH") {
    let suite = split_pipe_field(line, 2)
    let name = split_pipe_field(line, 3)
    let med = parse_f64_str(split_pipe_field(line, 4))
    let mn = parse_f64_str(split_pipe_field(line, 5))
    let mx = parse_f64_str(split_pipe_field(line, 6))
    let mean = parse_f64_str(split_pipe_field(line, 7))
    let sd = parse_f64_str(split_pipe_field(line, 8))
    let ops = parse_f64_str(split_pipe_field(line, 9))
    let err = parse_f64_str(split_pipe_field(line, 10))
    mut q1 = parse_f64_str(split_pipe_field(line, 11))
    mut q3 = parse_f64_str(split_pipe_field(line, 12))
    mut p95 = parse_f64_str(split_pipe_field(line, 13))
    mut p99 = parse_f64_str(split_pipe_field(line, 14))
    if len(split_pipe_field(line, 11)) == 0 { q1 = mn }
    if len(split_pipe_field(line, 12)) == 0 { q3 = mx }
    if len(split_pipe_field(line, 13)) == 0 { p95 = mx }
    if len(split_pipe_field(line, 14)) == 0 { p99 = mx }
    let is_base = parse_int(split_pipe_field(line, 15), 0)
    let smps = parse_int(split_pipe_field(line, 16), 1)
    let outs = parse_int(split_pipe_field(line, 17), 0)
    let alloc_b = parse_int(split_pipe_field(line, 18), -1)
    let params = split_pipe_field(line, 19)
    let cat = split_pipe_field(line, 20)
    record_bench(r, BenchSample {
      suite: suite, name: name, med: med, mn: mn, mx: mx, mean: mean, sd: sd, ops: ops,
      err: err, q1: q1, q3: q3, p95: p95, p99: p99, is_base: is_base, samples: smps,
      outliers: outs, alloc_b: alloc_b, params: params, cat: cat,
    })
    return 1
  }
  if str_eq(kind, "LOG") {
    let suite = split_pipe_field(line, 2)
    let test_nm = split_pipe_field(line, 3)
    let lvl = split_pipe_field(line, 4)
    let ts = parse_int(split_pipe_field(line, 5), io_now_ms())
    let msg = split_pipe_field(line, 6)
    mut src = suite
    if len(test_nm) > 0 { src = str_join3(suite, "::", test_nm) }
    record_log(r, ts, lvl, src, msg)
    return 1
  }
  if str_eq(kind, "METRIC") {
    let mname = split_pipe_field(line, 4)
    let val = parse_f64_str(split_pipe_field(line, 5))
    let unit = split_pipe_field(line, 6)
    let ts = parse_int(split_pipe_field(line, 7), io_now_ms())
    record_metric(r, mname, val, unit, ts)
    return 1
  }
  if str_eq(kind, "SPAN") {
    let tr = split_pipe_field(line, 4)
    let sp = split_pipe_field(line, 5)
    let pr = split_pipe_field(line, 6)
    let nm = split_pipe_field(line, 7)
    let t0 = parse_int(split_pipe_field(line, 8), 0)
    let t1 = parse_int(split_pipe_field(line, 9), 0)
    let st = parse_int(split_pipe_field(line, 10), 1)
    record_span(r, tr, sp, pr, nm, t0, t1, st)
    return 1
  }
  return 1
}

fn parse_tap_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  mut status = -1
  mut rest = ""
  if str_begins(t, "ok ") {
    status = 0
    rest = str_trim(str_slice(t, 3, len(t)))
  } else {
    if str_begins(t, "not ok ") {
      status = 1
      rest = str_trim(str_slice(t, 7, len(t)))
    } else {
      return 0
    }
  }
  // Strip leading test number if present
  let rb = data(rest)
  mut i = 0
  while i < rb.n && rb.data[i] >= 48 && rb.data[i] <= 57 { i += 1 }
  if i > 0 { rest = str_trim(str_slice(rest, i, len(rest))) }
  if str_begins(rest, "- ") { rest = str_trim(str_slice(rest, 2, len(rest))) }

  mut msg = ""
  let hash_pos = str_find(rest, " # ", 0)
  if hash_pos >= 0 {
    let directive = str_trim(str_slice(rest, hash_pos + 3, len(rest)))
    rest = str_trim(str_slice(rest, 0, hash_pos))
    if str_has(directive, "SKIP") || str_has(directive, "skip") || str_has(directive, "TODO") || str_has(directive, "todo") {
      if status == 0 { status = 2 }
      msg = directive
    }
  }
  if len(rest) == 0 { rest = "tap_case" }
  let idx = upsert_test(r, suite, rest, engine)
  if idx >= 0 {
    r.t_status[idx] = status
    if len(msg) > 0 { append_output(r, idx, msg) }
  }
  return idx + 1
}

fn parse_cargo_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  if !str_begins(t, "test ") { return 0 }
  let pos = str_find(t, " ... ", 5)
  if pos < 0 { return 0 }
  let name = str_trim(str_slice(t, 5, pos))
  let tail = str_trim(str_slice(t, pos + 5, len(t)))
  mut st = -1
  if str_begins(tail, "ok") { st = 0 } else {
    if str_begins(tail, "FAILED") { st = 1 } else {
      if str_begins(tail, "ignored") { st = 2 }
    }
  }
  if st < 0 { return 0 }
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 { r.t_status[idx] = st }
  return 1
}

fn parse_nextest_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  mut st = -1
  if str_begins(t, "PASS ") { st = 0 } else {
    if str_begins(t, "FAIL ") { st = 1 } else {
      if str_begins(t, "SKIP ") { st = 2 }
    }
  }
  if st < 0 { return 0 }
  let lb = str_find(t, "[", 0)
  let rb = str_find(t, "]", 0)
  if lb < 0 || rb <= lb { return 0 }
  let dur_s = str_slice(t, lb + 1, rb)
  let name = str_trim(str_slice(t, rb + 1, len(t)))
  if len(name) == 0 { return 0 }
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 {
    r.t_status[idx] = st
    r.t_dur_us[idx] = parse_dur_us(dur_s)
  }
  return 1
}

fn parse_pytest_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  let sep = str_find(t, "::", 0)
  if sep < 0 { return 0 }
  mut st = -1
  mut end_pos = -1
  let p_pass = str_find(t, " PASSED", sep)
  let p_fail = str_find(t, " FAILED", sep)
  let p_skip = str_find(t, " SKIPPED", sep)
  if p_pass >= 0 { st = 0; end_pos = p_pass } else {
    if p_fail >= 0 { st = 1; end_pos = p_fail } else {
      if p_skip >= 0 { st = 2; end_pos = p_skip }
    }
  }
  if st < 0 { return 0 }
  let name = str_trim(str_slice(t, 0, end_pos))
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 { r.t_status[idx] = st }
  return 1
}

fn parse_go_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  mut st = -1
  mut off = 0
  if str_begins(t, "--- PASS: ") { st = 0; off = 10 } else {
    if str_begins(t, "--- FAIL: ") { st = 1; off = 10 } else {
      if str_begins(t, "--- SKIP: ") { st = 2; off = 10 }
    }
  }
  if st < 0 { return 0 }
  let rest = str_trim(str_slice(t, off, len(t)))
  let lp = str_find(rest, " (", 0)
  mut name = rest
  mut dur = 0
  if lp >= 0 {
    name = str_trim(str_slice(rest, 0, lp))
    let rp = str_find(rest, ")", lp)
    if rp > lp { dur = parse_dur_us(str_slice(rest, lp + 2, rp)) }
  }
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 {
    r.t_status[idx] = st
    r.t_dur_us[idx] = dur
  }
  return 1
}

fn parse_dotnet_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  mut st = -1
  mut off = 0
  if str_begins(t, "Passed ") { st = 0; off = 7 } else {
    if str_begins(t, "Failed ") { st = 1; off = 7 } else {
      if str_begins(t, "Skipped ") { st = 2; off = 8 }
    }
  }
  if st < 0 { return 0 }
  let rest = str_trim(str_slice(t, off, len(t)))
  let lb = str_find(rest, " [", 0)
  mut name = rest
  mut dur = 0
  if lb >= 0 {
    name = str_trim(str_slice(rest, 0, lb))
    let rb = str_find(rest, "]", lb)
    if rb > lb { dur = parse_dur_us(str_slice(rest, lb + 2, rb)) }
  }
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 {
    r.t_status[idx] = st
    r.t_dur_us[idx] = dur
  }
  return 1
}

fn parse_vitest_line(mut r: RunData, suite: str, line: str, engine: str) -> int {
  let t = str_trim(line)
  let tb = data(t)
  mut st = -1
  mut rest = ""
  if str_begins(t, "PASS ") {
    st = 0
    rest = str_slice(t, 5, len(t))
  } else {
    if str_begins(t, "FAIL ") {
      st = 1
      rest = str_slice(t, 5, len(t))
    } else {
      if tb.n >= 4 && tb.data[0] == 226 && tb.data[1] == 156 && (tb.data[2] == 147 || tb.data[2] == 148) && tb.data[3] == 32 {
        st = 0
        rest = str_slice(t, 4, len(t))
      } else {
        if tb.n >= 4 && tb.data[0] == 226 && tb.data[1] == 156 && tb.data[2] == 149 && tb.data[3] == 32 {
          st = 1
          rest = str_slice(t, 4, len(t))
        } else {
          if tb.n >= 3 && tb.data[0] == 195 && tb.data[1] == 151 && tb.data[2] == 32 {
            st = 1
            rest = str_slice(t, 3, len(t))
          }
        }
      }
    }
  }
  if st < 0 { return 0 }
  let name = str_trim(rest)
  if len(name) == 0 { return 0 }
  let idx = upsert_test(r, suite, name, engine)
  if idx >= 0 { r.t_status[idx] = st }
  return 1
}

struct ParseCtx {
  engine: str,
  parser: str,
  suite: str,
  work_dir: str,
  exit_code: int,
  wall_us: int,
}

fn _dq_str() -> str {
  mut b = u8_buf(1)
  b[0] = 34
  return io_string(b, 0, 1)
}

fn xml_unescape(s: str) -> str {
  if !str_has(s, "&") { return s }
  mut t = str_replace_all(s, "&quot;", _dq_str())
  t = str_replace_all(t, "&apos;", "'")
  t = str_replace_all(t, "&lt;", "<")
  t = str_replace_all(t, "&gt;", ">")
  t = str_replace_all(t, "&amp;", "&")
  return t
}

fn xml_attr(tag: str, attr: str) -> str {
  let needle = str_cat(attr, "=")
  let tb = data(tag)
  mut search_from = 0
  while search_from < tb.n {
    let p = str_find(tag, needle, search_from)
    if p < 0 { return "" }
    if p == 0 || tb.data[p - 1] <= 32 {
      mut val_start = p + len(needle)
      while val_start < tb.n && tb.data[val_start] <= 32 { val_start += 1 }
      if val_start < tb.n && (tb.data[val_start] == 34 || tb.data[val_start] == 39) {
        let q = tb.data[val_start]
        let v_begin = val_start + 1
        mut v_end = v_begin
        while v_end < tb.n && tb.data[v_end] != q { v_end += 1 }
        return xml_unescape(str_slice(tag, v_begin, v_end))
      }
    }
    search_from = p + 1
  }
  return ""
}

fn _xml_tag_msg(body: str, tag_prefix: str, end_tag: str) -> str {
  let p = str_find(body, tag_prefix, 0)
  if p < 0 { return "" }
  let gt = str_find(body, ">", p)
  if gt < 0 { return "" }
  let open_tag = str_slice(body, p, gt + 1)
  let msg = xml_attr(open_tag, "message")
  mut inner = ""
  if str_find(open_tag, "/>", 0) < 0 {
    let cl = str_find(body, end_tag, gt + 1)
    if cl > gt + 1 {
      inner = str_trim(xml_unescape(str_slice(body, gt + 1, cl)))
    }
  }
  if len(msg) > 0 && len(inner) > 0 && !str_eq(msg, inner) {
    return str_join3(msg, ": ", inner)
  }
  if len(msg) > 0 { return msg }
  return inner
}

fn parse_junit_xml_into_run(mut r: RunData, engine: str, suite_label: str, xml: Bytes) -> int {
  let s = bstr(xml)
  if len(s) == 0 { return 0 }
  mut parsed = 0
  mut pos = 0
  while pos < len(s) {
    let tc = str_find(s, "<testcase", pos)
    if tc < 0 { break }
    let gt = str_find(s, ">", tc)
    if gt < 0 { break }
    let open_tag = str_slice(s, tc, gt + 1)
    mut name = xml_attr(open_tag, "name")
    if len(name) == 0 { name = "testcase" }
    mut cls = xml_attr(open_tag, "classname")
    if len(cls) == 0 { cls = suite_label }
    let tm = xml_attr(open_tag, "time")
    let dur_us = int(parse_f64_str(tm) * 1000000.0)

    mut body = ""
    let sb = data(open_tag)
    let self_close = sb.n >= 2 && sb.data[sb.n - 2] == 47
    if self_close {
      pos = gt + 1
    } else {
      let end_tc = str_find(s, "</testcase>", gt + 1)
      if end_tc > gt {
        body = str_slice(s, gt + 1, end_tc)
        pos = end_tc + 11
      } else {
        pos = gt + 1
      }
    }

    mut st = 0
    mut msg = ""
    if str_has(body, "<failure") {
      st = 1
      msg = _xml_tag_msg(body, "<failure", "</failure>")
    } else {
      if str_has(body, "<error") {
        st = 1
        msg = _xml_tag_msg(body, "<error", "</error>")
      } else {
        if str_has(body, "<skipped") {
          st = 2
          msg = _xml_tag_msg(body, "<skipped", "</skipped>")
        }
      }
    }

    let idx = upsert_test(r, cls, name, engine)
    if idx >= 0 {
      r.t_status[idx] = st
      if dur_us > 0 { r.t_dur_us[idx] = dur_us }
      if len(msg) > 0 { append_output(r, idx, msg) }
      parsed += 1
    }
  }
  return parsed
}

fn parse_time_ns(val_s: str, unit_s: str) -> num {
  let v = parse_f64_str(str_replace_all(val_s, ",", ""))
  let u = str_trim(unit_s)
  if str_eq(u, "ps") { return v * 0.001 }
  if str_eq(u, "ns") { return v }
  if str_eq(u, "us") { return v * 1000.0 }
  let ub = data(u)
  if ub.n == 3 && ub.data[0] == 194 && ub.data[1] == 181 && ub.data[2] == 115 { return v * 1000.0 }
  if str_eq(u, "ms") { return v * 1000000.0 }
  if str_eq(u, "s") { return v * 1000000000.0 }
  return v
}

fn parse_cargo_bench_line(mut r: RunData, suite: str, line: str) -> int {
  let t = str_trim(line)
  if !str_begins(t, "test ") { return 0 }
  let pos = str_find(t, " ... bench:", 5)
  if pos < 0 { return 0 }
  let ns_pos = str_find(t, " ns/iter", pos + 11)
  if ns_pos < 0 { return 0 }
  let name = str_trim(str_slice(t, 5, pos))
  let val_raw = str_trim(str_slice(t, pos + 11, ns_pos))
  let ns = parse_f64_str(str_replace_all(val_raw, ",", ""))
  mut ops = 0.0
  if ns > 0.0 { ops = 1000000000.0 / ns }
  record_bench(r, BenchSample {
    suite: suite, name: name, med: ns, mn: ns, mx: ns, mean: ns, sd: 0.0, ops: ops,
    err: 0.0, q1: ns, q3: ns, p95: ns, p99: ns, is_base: 0, samples: 1, outliers: 0,
    alloc_b: -1, params: "", cat: "",
  })
  return 1
}

fn parse_go_bench_line(mut r: RunData, suite: str, line: str) -> int {
  let t = str_trim(line)
  if !str_begins(t, "Benchmark") { return 0 }
  let tb = data(t)
  mut i = 0
  mut name = ""
  mut prev_tok = ""
  mut ns = -1.0
  mut alloc_b = -1
  while i < tb.n {
    while i < tb.n && tb.data[i] <= 32 { i += 1 }
    let st = i
    while i < tb.n && tb.data[i] > 32 { i += 1 }
    if i > st {
      let tok = io_string(tb.data, st, i - st)
      if len(name) == 0 {
        name = tok
      } else {
        if str_eq(tok, "ns/op") {
          ns = parse_f64_str(prev_tok)
        } else {
          if str_eq(tok, "B/op") {
            alloc_b = parse_int(prev_tok, -1)
          }
        }
      }
      prev_tok = tok
    }
  }
  if len(name) == 0 || ns < 0.0 { return 0 }
  mut ops = 0.0
  if ns > 0.0 { ops = 1000000000.0 / ns }
  record_bench(r, BenchSample {
    suite: suite, name: name, med: ns, mn: ns, mx: ns, mean: ns, sd: 0.0, ops: ops,
    err: 0.0, q1: ns, q3: ns, p95: ns, p99: ns, is_base: 0, samples: 1, outliers: 0,
    alloc_b: alloc_b, params: "", cat: "",
  })
  return 1
}

fn _ws_tok(s: str, target_idx: int) -> str {
  let sb = data(s)
  mut i = 0
  mut idx = 0
  while i < sb.n {
    while i < sb.n && sb.data[i] <= 32 { i += 1 }
    let st = i
    while i < sb.n && sb.data[i] > 32 { i += 1 }
    if i > st {
      if idx == target_idx { return io_string(sb.data, st, i - st) }
      idx += 1
    }
  }
  return ""
}

fn parse_criterion_bench_line(mut r: RunData, suite: str, last_name: str, line: str) -> int {
  let tp = str_find(line, "time:", 0)
  if tp < 0 { return 0 }
  let lb = str_find(line, "[", tp)
  let rb = str_find(line, "]", lb)
  if lb < 0 || rb <= lb { return 0 }
  mut name = str_trim(str_slice(line, 0, tp))
  if len(name) == 0 { name = last_name }
  if len(name) == 0 { return 0 }
  let inside = str_slice(line, lb + 1, rb)
  let mn = parse_time_ns(_ws_tok(inside, 0), _ws_tok(inside, 1))
  let med = parse_time_ns(_ws_tok(inside, 2), _ws_tok(inside, 3))
  let mx = parse_time_ns(_ws_tok(inside, 4), _ws_tok(inside, 5))
  if med <= 0.0 { return 0 }
  let ops = 1000000000.0 / med
  record_bench(r, BenchSample {
    suite: suite, name: name, med: med, mn: mn, mx: mx, mean: med, sd: 0.0, ops: ops,
    err: 0.0, q1: mn, q3: mx, p95: mx, p99: mx, is_base: 0, samples: 1, outliers: 0,
    alloc_b: -1, params: "", cat: "",
  })
  return 1
}

fn _parse_lines_into_run(mut r: RunData, engine: str, parser: str, suite_label: str, log: Bytes) {
  mut last_tap_idx = -1
  mut active_cargo_fail = -1
  mut last_crit_name = ""
  mut start = 0
  let is_bench_mode = str_eq(parser, "cargo-bench") || str_eq(parser, "criterion") || str_eq(parser, "go-bench") || str_eq(parser, "bench")
  for i in irange(0, log.n + 1) {
    if i == log.n || log.data[i] == 10 {
      if i > start {
        let line = io_string(log.data, start, i - start)
        if str_begins(line, "@@AIRBUG|") {
          parse_airbug_line(r, line, engine)
        } else {
          if is_bench_mode {
            mut b_handled = 0
            if (str_eq(parser, "cargo-bench") || str_eq(parser, "bench")) && parse_cargo_bench_line(r, suite_label, line) {
              b_handled = 1
            }
            if !b_handled && (str_eq(parser, "go-bench") || str_eq(parser, "bench")) && parse_go_bench_line(r, suite_label, line) {
              b_handled = 1
            }
            if !b_handled && (str_eq(parser, "criterion") || str_eq(parser, "bench")) {
              if parse_criterion_bench_line(r, suite_label, last_crit_name, line) {
                last_crit_name = ""
                b_handled = 1
              } else {
                let lt = str_trim(line)
                if len(lt) > 0 && !str_has(lt, "Running ") && !str_has(lt, "change:") && !str_has(lt, "Found ") {
                  if str_begins(lt, "Benchmarking ") {
                    mut bn = str_trim(str_slice(lt, 13, len(lt)))
                    let cp = str_find(bn, ":", 0)
                    if cp > 0 { bn = str_trim(str_slice(bn, 0, cp)) }
                    last_crit_name = bn
                  } else {
                    last_crit_name = lt
                  }
                }
              }
            }
          } else {
            if str_eq(parser, "tap") {
              let tidx = parse_tap_line(r, suite_label, line, engine)
              if tidx > 0 {
                last_tap_idx = tidx - 1
              } else {
                if last_tap_idx >= 0 && (str_begins(line, "  ") || str_begins(line, "#")) {
                  append_output(r, last_tap_idx, str_trim(line))
                }
              }
            } else {
              if str_eq(parser, "cargo") {
                if str_begins(line, "---- ") && str_ends(str_trim(line), " stdout ----") {
                  let fnm = str_trim(str_slice(str_trim(line), 5, len(str_trim(line)) - 12))
                  active_cargo_fail = find_test(r, suite_label, fnm, engine)
                } else {
                  if str_eq(str_trim(line), "failures:") {
                    active_cargo_fail = -1
                  } else {
                    if active_cargo_fail >= 0 && len(str_trim(line)) > 0 {
                      append_output(r, active_cargo_fail, str_trim(line))
                    } else {
                      parse_cargo_line(r, suite_label, line, engine)
                    }
                  }
                }
              } else {
                if str_eq(parser, "nextest") { parse_nextest_line(r, suite_label, line, engine) } else {
                  if str_eq(parser, "pytest") { parse_pytest_line(r, suite_label, line, engine) } else {
                    if str_eq(parser, "go") { parse_go_line(r, suite_label, line, engine) } else {
                      if str_eq(parser, "dotnet") { parse_dotnet_line(r, suite_label, line, engine) } else {
                        if str_eq(parser, "vitest") || str_eq(parser, "jest") {
                          parse_vitest_line(r, suite_label, line, engine)
                        } else {
                          if str_begins(str_trim(line), "ok ") || str_begins(str_trim(line), "not ok ") {
                            parse_tap_line(r, suite_label, line, engine)
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
      start = i + 1
    }
  }
}

fn parse_output_ctx(mut r: RunData, ctx: ParseCtx, log: Bytes) -> int {
  add_span(r.raw_log, log.data, 0, log.n)
  let before = r.n_tests
  let b_before = r.benches.n
  mut p = ctx.parser
  if len(p) == 0 { p = ctx.engine }

  if str_begins(p, "cmd:") {
    let pcmd = str_trim(str_slice(p, 4, len(p)))
    let raw_p = path_join(ctx.work_dir, str_join3("raw_parse_", ctx.engine, ".log"))
    let out_p = path_join(ctx.work_dir, str_join3("ext_parse_", ctx.engine, ".log"))
    write_file_bytes(raw_p, log)
    let sh_bin = resolve_bin("sh")
    if len(sh_bin) > 0 && len(pcmd) > 0 {
      mut argv = bytes(256)
      argv_push(argv, sh_bin)
      argv_push(argv, "-c")
      argv_push(argv, str_join3(pcmd, " < ", sh_quote(raw_p)))
      let prc = run_capture(argv, out_p)
      if prc == 0 {
        let plog = read_file_bytes(out_p)
        if !plog.bad {
          if str_has(bstr(plog), "<testcase") {
            parse_junit_xml_into_run(r, ctx.engine, ctx.suite, plog)
          } else {
            _parse_lines_into_run(r, ctx.engine, "auto", ctx.suite, plog)
          }
        }
      }
    }
  } else {
    if str_eq(p, "junit") || ((str_eq(p, "auto") || str_eq(p, "custom")) && str_has(bstr(log), "<testcase")) {
      parse_junit_xml_into_run(r, ctx.engine, ctx.suite, log)
    } else {
      _parse_lines_into_run(r, ctx.engine, p, ctx.suite, log)
    }
  }

  let parsed = r.n_tests - before
  let b_parsed = r.benches.n - b_before
  if parsed == 0 && b_parsed == 0 {
    let idx = upsert_test(r, ctx.suite, str_cat(ctx.engine, "::run"), ctx.engine)
    if idx >= 0 {
      r.t_dur_us[idx] = ctx.wall_us
      if ctx.exit_code == 0 {
        r.t_status[idx] = 0
      } else {
        r.t_status[idx] = 1
        mut tail = ""
        if log.n > 0 {
          mut off = 0
          if log.n > 1024 { off = log.n - 1024 }
          tail = io_string(log.data, off, log.n - off)
        }
        append_output(r, idx, str_join3("exit=", int_str(ctx.exit_code), str_cat(" ", tail)))
      }
    }
  }
  return r.n_tests - before
}

fn parse_output_into_run(mut r: RunData, engine: str, suite_label: str, log: Bytes, exit_code: int, wall_us: int) -> int {
  let ctx = ParseCtx {
    engine: engine,
    parser: engine,
    suite: suite_label,
    work_dir: "/tmp",
    exit_code: exit_code,
    wall_us: wall_us,
  }
  return parse_output_ctx(r, ctx, log)
}
