// Pure Rush Testcontainers lifecycle manager ([container.<name>] in airbug.toml).

struct ContainerState {
  n: int,
  cap: int,
  runtime: str,
  pool: Bytes,
  c_id: i64_buf,
}

fn _cs_intern(mut st: ContainerState, s: str) -> int {
  let n = len(s)
  if n == 0 { return 0 }
  let off = st.pool.n
  add(st.pool, s)
  return (off << 32) + n
}

fn _cs_str(st: ContainerState, span: int) -> str {
  if span == 0 { return "" }
  let off = span >> 32
  let n = span & 4294967295
  if n <= 0 || off < 0 || off + n > st.pool.n { return "" }
  return io_string(st.pool.data, off, n)
}

fn resolve_container_runtime() -> str {
  let ov = io_env("AIRBUG_CONTAINER_RUNTIME")
  if len(ov) > 0 { return ov }
  let d = resolve_bin("docker")
  if len(d) > 0 { return d }
  let p = resolve_bin("podman")
  if len(p) > 0 { return p }
  return ""
}

fn _upper_env_name(s: str) -> str {
  let b = data(s)
  mut out = bytes(b.n + 4)
  for i in irange(0, b.n) {
    let ch = b.data[i]
    if ch >= 97 && ch <= 122 {
      byte(out, ch - 32)
    } else {
      if (ch >= 65 && ch <= 90) || (ch >= 48 && ch <= 57) {
        byte(out, ch)
      } else {
        byte(out, 95)
      }
    }
  }
  return bstr(out)
}

fn _first_trimmed_line(fb: Bytes) -> str {
  if fb.bad || fb.n <= 0 { return "" }
  mut end_i = fb.n
  for i in irange(0, fb.n) {
    if fb.data[i] == 10 || fb.data[i] == 13 {
      end_i = i
      break
    }
  }
  return str_trim(io_string(fb.data, 0, end_i))
}

fn _push_ws_args(mut argv: Bytes, s: str) {
  let b = data(s)
  mut start = -1
  for i in irange(0, b.n + 1) {
    let is_sp = (i == b.n) || (b.data[i] <= 32)
    if is_sp {
      if start >= 0 && i > start {
        argv_push(argv, io_string(b.data, start, i - start))
      }
      start = -1
    } else {
      if start < 0 { start = i }
    }
  }
}

fn _parse_last_colon_port(line: str) -> int {
  let b = data(line)
  mut col = -1
  for i in irange(0, b.n) {
    if b.data[i] == 58 { col = i }
  }
  if col >= 0 {
    return parse_int(str_trim(str_slice(line, col + 1, b.n)), 0)
  }
  return parse_int(str_trim(line), 0)
}

fn _extract_host_port_from_spec(spec: str) -> int {
  let b = data(spec)
  mut c1 = -1
  mut c2 = -1
  for i in irange(0, b.n) {
    if b.data[i] == 58 {
      if c1 < 0 { c1 = i } else { c2 = i }
    }
  }
  if c2 > c1 && c1 >= 0 {
    return parse_int(str_trim(str_slice(spec, c1 + 1, c2)), 0)
  }
  if c1 > 0 {
    return parse_int(str_trim(str_slice(spec, 0, c1)), 0)
  }
  return 0
}

fn _wait_tcp_ready(port: int, wait_ms: int) {
  if port <= 0 || wait_ms <= 0 { return 0 }
  let deadline = io_now_ms() + wait_ms
  while io_now_ms() < deadline {
    let fd = io_net_dial("127.0.0.1", port, 200)
    if fd >= 0 {
      io_close(fd)
      return 1
    }
    io_sleep(50)
  }
  return 0
}

fn start_test_containers(mut cfg: ExtConfig, work_dir: str) -> ContainerState {
  mut cap = cfg.containers.n
  if cap < 4 { cap = 4 }
  mut st = ContainerState {
    n: 0,
    cap: cap,
    runtime: "",
    pool: bytes(1024),
    c_id: i64_buf(cap),
  }
  if cfg.containers.n <= 0 { return st }

  let rt = resolve_container_runtime()
  if len(rt) == 0 {
    err_line("airbug-rush: container runtime not found (docker/podman)")
    return st
  }
  st.runtime = rt

  for i in irange(0, cfg.containers.n) {
    let cname = cfg_str(cfg, cfg.containers.c_name[i])
    let img = cfg_str(cfg, cfg.containers.c_image[i])
    let port_spec = cfg_str(cfg, cfg.containers.c_port[i])
    let env_spec = cfg_str(cfg, cfg.containers.c_env[i])
    let cmd_spec = cfg_str(cfg, cfg.containers.c_cmd[i])
    let wait_ms = cfg.containers.c_wait_ms[i]

    if len(img) > 0 {
      mut argv = bytes(512)
      argv_push(argv, rt)
      argv_push(argv, "run")
      argv_push(argv, "-d")
      argv_push(argv, "--rm")
      if len(port_spec) > 0 {
        argv_push(argv, "-p")
        if str_has(port_spec, ":") {
          argv_push(argv, port_spec)
        } else {
          argv_push(argv, str_cat("127.0.0.1::", port_spec))
        }
      }
      if len(env_spec) > 0 {
        let eb = data(env_spec)
        mut est = 0
        for ei in irange(0, eb.n + 1) {
          if ei == eb.n || eb.data[ei] == 59 {
            if ei > est {
              let pair = str_trim(io_string(eb.data, est, ei - est))
              if len(pair) > 0 {
                argv_push(argv, "-e")
                argv_push(argv, pair)
              }
            }
            est = ei + 1
          }
        }
      }
      argv_push(argv, img)
      if len(cmd_spec) > 0 {
        _push_ws_args(argv, cmd_spec)
      }

      let start_log = path_join(work_dir, str_join3("container_", cname, "_start.log"))
      let rc = run_capture(argv, start_log)
      if rc != 0 {
        err_line(str_join3("airbug-rush: failed to start container ", cname, str_cat(" (exit ", str_cat(int_str(rc), ")"))))
      } else {
        let cid = _first_trimmed_line(read_file_bytes(start_log))
        if len(cid) > 0 && st.n < st.cap {
          st.c_id[st.n] = _cs_intern(st, cid)
          st.n += 1

          mut mapped_port = 0
          if len(port_spec) > 0 {
            if str_has(port_spec, ":") {
              mapped_port = _extract_host_port_from_spec(port_spec)
            } else {
              mut pargv = bytes(256)
              argv_push(pargv, rt)
              argv_push(pargv, "port")
              argv_push(pargv, cid)
              argv_push(pargv, port_spec)
              let port_log = path_join(work_dir, str_join3("container_", cname, "_port.log"))
              if run_capture(pargv, port_log) == 0 {
                let pline = _first_trimmed_line(read_file_bytes(port_log))
                mapped_port = _parse_last_colon_port(pline)
              }
            }
          }

          if mapped_port > 0 {
            _wait_tcp_ready(mapped_port, wait_ms)
          }

          let uk = _upper_env_name(cname)
          let pfx = str_cat("AIRBUG_CONTAINER_", uk)
          argv_push(cfg.env_pairs, str_join3(pfx, "_ID=", cid))
          argv_push(cfg.env_pairs, str_cat(pfx, "_HOST=127.0.0.1"))
          if mapped_port > 0 {
            let ps = int_str(mapped_port)
            argv_push(cfg.env_pairs, str_join3(pfx, "_PORT=", ps))
            argv_push(cfg.env_pairs, str_join3(pfx, "_ADDR=127.0.0.1:", ps))
          }
        }
      }
    }
  }
  return st
}

fn stop_test_containers(st: ContainerState, work_dir: str) {
  if st.n <= 0 || len(st.runtime) == 0 { return 0 }
  for i in irange(0, st.n) {
    let cid = _cs_str(st, st.c_id[i])
    if len(cid) > 0 {
      mut argv = bytes(256)
      argv_push(argv, st.runtime)
      argv_push(argv, "rm")
      argv_push(argv, "-f")
      argv_push(argv, cid)
      run_capture(argv, path_join(work_dir, str_join3("container_", int_str(i), "_stop.log")))
    }
  }
  return 1
}
