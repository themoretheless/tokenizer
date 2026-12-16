// OpenTelemetry (OTLP/JSON traces, metrics, logs exporter) and Rush Hub orchestrator / Dashboard launcher.

fn _otel_hex(a: int, b: int, n_chars: int) -> str {
  mut buf = bytes(n_chars + 2)
  mut x = a ^ 7239842318472391
  mut y = b ^ 3984723984723917
  for i in irange(0, n_chars) {
    let shift = (i * 4) & 60
    mut d = 0
    if i < 16 { d = (x >> shift) & 15 } else { d = (y >> shift) & 15 }
    if i == 0 && d == 0 { d = 1 }
    if d < 10 {
      byte(buf, 48 + d)
    } else {
      byte(buf, 87 + d)
    }
    x = x ^ (x << 13)
    y = y ^ (y >> 7)
  }
  return bstr(buf)
}

fn populate_auto_otel(mut r: RunData) {
  let base_ns = r.started_ms * 1000000
  mut dur_ns = r.total_dur_us * 1000
  if dur_ns < 1000 { dur_ns = 1000 }
  let ser = io_serial()
  let root_trace = _otel_hex(r.started_ms, ser * 2654435761 + r.total_dur_us, 32)
  let root_span = _otel_hex(clock_ns(), ser + 17, 16)
  mut root_st = 1
  if r.failed > 0 { root_st = 2 }
  let root_name = str_join3("airbug-rush.", r.kind, str_cat(": ", r.title))
  record_span(r, root_trace, root_span, "", root_name, base_ns, base_ns + dur_ns, root_st)

  mut cur_ns = base_ns
  for i in irange(0, r.n_tests) {
    mut td_ns = r.t_dur_us[i] * 1000
    if td_ns < 1000 { td_ns = 1000 }
    let sid = _otel_hex(cur_ns ^ (i + 1), ser + i * 31, 16)
    mut tst = 1
    if r.t_status[i] == 1 { tst = 2 }
    let sname = str_join3(get_str(r, r.t_engine[i]), "::", get_str(r, r.t_name[i]))
    record_span(r, root_trace, sid, root_span, sname, cur_ns, cur_ns + td_ns, tst)
    if r.t_status[i] == 1 {
      let msg = get_str(r, r.t_output[i])
      if len(msg) > 0 {
        record_log(r, r.started_ms, "ERROR", sname, msg)
      } else {
        record_log(r, r.started_ms, "ERROR", sname, "test failed")
      }
    }
    cur_ns += td_ns
  }

  let now_ms = io_now_ms()
  record_metric(r, "airbug.tests.total", float(r.n_tests), "1", now_ms)
  record_metric(r, "airbug.tests.passed", float(r.passed), "1", now_ms)
  record_metric(r, "airbug.tests.failed", float(r.failed), "1", now_ms)
  record_metric(r, "airbug.tests.skipped", float(r.skipped), "1", now_ms)
  record_metric(r, "airbug.tests.duration_ms", float(r.total_dur_us) / 1000.0, "ms", now_ms)

  for bi in irange(0, r.benches.n) {
    record_metric(r, "airbug.bench.median_ns", r.benches.b_med[bi], "ns", now_ms)
  }
}

fn _add_otel_resource(mut j: Bytes, svc_name: str, run_id: str) {
  add_jkey(j, "", "resource"); byte(j, 123)
  add_jkey(j, "", "attributes"); byte(j, 91)
  byte(j, 123); add_jkv_str(j, "", "key", "service.name", 1)
  add_jkey(j, " ", "value"); byte(j, 123); add_jkv_str(j, "", "stringValue", svc_name, 0); byte(j, 125); byte(j, 125)
  add(j, ", ")
  byte(j, 123); add_jkv_str(j, "", "key", "airbug.run_id", 1)
  add_jkey(j, " ", "value"); byte(j, 123); add_jkv_str(j, "", "stringValue", run_id, 0); byte(j, 125); byte(j, 125)
  byte(j, 93); byte(j, 125)
}

fn build_otlp_traces_json(r: RunData) -> Bytes {
  mut j = bytes(8192)
  byte(j, 123); add_nl(j)
  add_jkey(j, "  ", "resourceSpans"); byte(j, 91); add_nl(j)
  add(j, "    {")
  _add_otel_resource(j, r.title, r.run_id); byte(j, 44); add_nl(j)
  add_jkey(j, "      ", "scopeSpans"); byte(j, 91); byte(j, 123); add_nl(j)
  add_jkey(j, "        ", "scope"); byte(j, 123); add_jkv_str(j, "", "name", "airbug-rush", 0); byte(j, 125); byte(j, 44); add_nl(j)
  add_jkey(j, "        ", "spans"); byte(j, 91); add_nl(j)
  for i in irange(0, r.otel.n_spans) {
    if i > 0 { byte(j, 44); add_nl(j) }
    add(j, "          {")
    add_jkv_str(j, "", "traceId", get_str(r, r.otel.s_trace[i]), 1)
    add_jkv_str(j, " ", "spanId", get_str(r, r.otel.s_span[i]), 1)
    let pr = get_str(r, r.otel.s_parent[i])
    if len(pr) > 0 { add_jkv_str(j, " ", "parentSpanId", pr, 1) }
    add_jkv_str(j, " ", "name", get_str(r, r.otel.s_name[i]), 1)
    add_jkv_int(j, " ", "kind", 1, 1)
    add_jkv_str(j, " ", "startTimeUnixNano", int_str(r.otel.s_t0[i]), 1)
    add_jkv_str(j, " ", "endTimeUnixNano", int_str(r.otel.s_t1[i]), 1)
    add_jkey(j, " ", "status"); byte(j, 123); add_jkv_int(j, "", "code", r.otel.s_status[i], 0); byte(j, 125)
    byte(j, 125)
  }
  add_nl(j); add(j, "        ]"); add_nl(j)
  add(j, "      }]"); add_nl(j)
  add(j, "    }"); add_nl(j)
  add(j, "  ]"); add_nl(j); byte(j, 125); add_nl(j)
  return j
}

fn build_otlp_metrics_json(r: RunData) -> Bytes {
  mut j = bytes(8192)
  byte(j, 123); add_nl(j)
  add_jkey(j, "  ", "resourceMetrics"); byte(j, 91); add_nl(j)
  add(j, "    {")
  _add_otel_resource(j, r.title, r.run_id); byte(j, 44); add_nl(j)
  add_jkey(j, "      ", "scopeMetrics"); byte(j, 91); byte(j, 123); add_nl(j)
  add_jkey(j, "        ", "scope"); byte(j, 123); add_jkv_str(j, "", "name", "airbug-rush", 0); byte(j, 125); byte(j, 44); add_nl(j)
  add_jkey(j, "        ", "metrics"); byte(j, 91); add_nl(j)
  for i in irange(0, r.otel.n_metrics) {
    if i > 0 { byte(j, 44); add_nl(j) }
    add(j, "          {")
    add_jkv_str(j, "", "name", get_str(r, r.otel.m_name[i]), 1)
    add_jkv_str(j, " ", "unit", get_str(r, r.otel.m_unit[i]), 1)
    add_jkey(j, " ", "gauge"); byte(j, 123); add_jkey(j, "", "dataPoints"); byte(j, 91); byte(j, 123)
    add_jkv_str(j, "", "timeUnixNano", int_str(r.otel.m_ts[i] * 1000000), 1)
    add_jkv_f64(j, " ", "asDouble", r.otel.m_val[i], 0)
    byte(j, 125); byte(j, 93); byte(j, 125)
    byte(j, 125)
  }
  add_nl(j); add(j, "        ]"); add_nl(j)
  add(j, "      }]"); add_nl(j)
  add(j, "    }"); add_nl(j)
  add(j, "  ]"); add_nl(j); byte(j, 125); add_nl(j)
  return j
}

fn build_otlp_logs_json(r: RunData) -> Bytes {
  mut j = bytes(8192)
  byte(j, 123); add_nl(j)
  add_jkey(j, "  ", "resourceLogs"); byte(j, 91); add_nl(j)
  add(j, "    {")
  _add_otel_resource(j, r.title, r.run_id); byte(j, 44); add_nl(j)
  add_jkey(j, "      ", "scopeLogs"); byte(j, 91); byte(j, 123); add_nl(j)
  add_jkey(j, "        ", "scope"); byte(j, 123); add_jkv_str(j, "", "name", "airbug-rush", 0); byte(j, 125); byte(j, 44); add_nl(j)
  add_jkey(j, "        ", "logRecords"); byte(j, 91); add_nl(j)
  for i in irange(0, r.otel.n_logs) {
    if i > 0 { byte(j, 44); add_nl(j) }
    add(j, "          {")
    add_jkv_str(j, "", "timeUnixNano", int_str(r.otel.l_ts[i] * 1000000), 1)
    add_jkv_str(j, " ", "severityText", get_str(r, r.otel.l_lvl[i]), 1)
    add_jkey(j, " ", "body"); byte(j, 123); add_jkv_str(j, "", "stringValue", get_str(r, r.otel.l_msg[i]), 0); byte(j, 125); byte(j, 44)
    add_jkey(j, " ", "attributes"); byte(j, 91); byte(j, 123)
    add_jkv_str(j, "", "key", "source", 1)
    add_jkey(j, " ", "value"); byte(j, 123); add_jkv_str(j, "", "stringValue", get_str(r, r.otel.l_src[i]), 0); byte(j, 125)
    byte(j, 125); byte(j, 93)
    byte(j, 125)
  }
  add_nl(j); add(j, "        ]"); add_nl(j)
  add(j, "      }]"); add_nl(j)
  add(j, "    }"); add_nl(j)
  add(j, "  ]"); add_nl(j); byte(j, 125); add_nl(j)
  return j
}

fn _crlf(mut b: Bytes) {
  byte(b, 13); byte(b, 10)
}

fn _http_post_json(url: str, body: Bytes) -> int {
  mut u = str_trim(url)
  if str_begins(u, "http://") { u = str_slice(u, 7, len(u)) }
  let slash = str_find(u, "/", 0)
  mut hostport = u
  mut path = "/"
  if slash >= 0 {
    hostport = str_slice(u, 0, slash)
    path = str_slice(u, slash, len(u))
  }
  mut host = hostport
  mut port = 80
  let col = str_find(hostport, ":", 0)
  if col > 0 {
    host = str_slice(hostport, 0, col)
    port = parse_int(str_slice(hostport, col + 1, len(hostport)), 80)
  }
  if str_eq(host, "localhost") { host = "127.0.0.1" }

  let fd = io_net_dial(host, port, 3000)
  if fd < 0 {
    err_line(str_join3("airbug-rush: OTLP dial failed for ", url, str_cat(" (err ", str_cat(int_str(fd), ")"))))
    return 0
  }

  mut req = bytes(256 + body.n)
  add(req, "POST "); add(req, path); add(req, " HTTP/1.1"); _crlf(req)
  add(req, "Host: "); add(req, hostport); _crlf(req)
  add(req, "Content-Type: application/json"); _crlf(req)
  add(req, "Content-Length: "); add_int(req, body.n); _crlf(req)
  add(req, "Connection: close"); _crlf(req)
  _crlf(req)
  add_span(req, body.data, 0, body.n)

  mut pos = 0
  mut ok = 1
  while pos < req.n {
    let w = io_net_write(fd, req.data, pos, req.n - pos, 3000)
    if w <= 0 { ok = 0; break }
    pos += w
  }
  if ok {
    mut rbuf = u8_buf(512)
    io_net_read(fd, rbuf, 0, 512, 2000)
  }
  io_close(fd)
  return ok
}

fn export_otel_artifacts(mut r: RunData, run_dir: str, opts: CliOpts) {
  populate_auto_otel(r)
  ensure_dir_p(run_dir)
  let tr_b = build_otlp_traces_json(r)
  let mt_b = build_otlp_metrics_json(r)
  let lg_b = build_otlp_logs_json(r)
  write_file_bytes(path_join(run_dir, "otel-traces.json"), tr_b)
  write_file_bytes(path_join(run_dir, "otel-metrics.json"), mt_b)
  write_file_bytes(path_join(run_dir, "otel-logs.json"), lg_b)

  mut ep = opts.otlp_endpoint
  if len(ep) == 0 { ep = io_env("OTEL_EXPORTER_OTLP_ENDPOINT") }
  if len(ep) == 0 { return 0 }
  if str_ends(ep, "/") { ep = str_slice(ep, 0, len(ep) - 1) }

  _http_post_json(str_cat(ep, "/v1/traces"), tr_b)
  _http_post_json(str_cat(ep, "/v1/metrics"), mt_b)
  _http_post_json(str_cat(ep, "/v1/logs"), lg_b)
  return 1
}
