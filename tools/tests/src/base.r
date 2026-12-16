// Core byte buffers, string ops, escaping, filesystem helpers, PATH resolution, and process runner.

struct Bytes { data: u8_buf, n: int, bad: int }

fn bytes(n: int) -> Bytes {
  mut cap = n
  if cap < 64 { cap = 64 }
  mut b = u8_buf(cap)
  let bad = len(b) != cap
  return Bytes { data: b, n: 0, bad: bad }
}

fn reserve(mut b: Bytes, extra: int) -> int {
  if b.bad || extra < 0 || b.n > 67108864 - extra { b.bad = 1; return 0 }
  if b.n + extra <= len(b.data) { return 1 }
  mut size = len(b.data) * 2
  if size < 64 { size = 64 }
  if size < b.n + extra { size = b.n + extra }
  if size > 67108864 { size = 67108864 }
  mut d = u8_buf(size)
  if len(d) != size || buf_copy(d, 0, b.data, 0, b.n) != b.n { b.bad = 1; return 0 }
  b.data = d
  return 1
}

fn byte(mut b: Bytes, ch: int) -> int {
  if reserve(b, 1) {
    b.data[b.n] = ch
    b.n += 1
  }
  return b.n
}

fn add(mut b: Bytes, s: str) -> int {
  let sl = len(s)
  if sl > 0 && reserve(b, sl) {
    if u8_write_str(b.data, b.n, s) != sl { b.bad = 1 }
    b.n += sl
  }
  return b.n
}

fn add_int(mut b: Bytes, v: int) {
  if reserve(b, 24) {
    let w = u8_write_int(b.data, b.n, v)
    b.n += w
  }
}

fn add_f64_3(mut b: Bytes, v: num) {
  mut x = v
  if x < 0.0 { byte(b, 45); x = -x }
  let whole = int(x)
  let frac = int((x - float(whole)) * 1000.0 + 0.5)
  mut w = whole
  mut f = frac
  if f >= 1000 { w += 1; f -= 1000 }
  add_int(b, w)
  byte(b, 46)
  byte(b, 48 + int(f / 100))
  byte(b, 48 + (int(f / 10) % 10))
  byte(b, 48 + (f % 10))
}

fn add_span(mut b: Bytes, src: u8_buf, off: int, n: int) {
  if n > 0 && reserve(b, n) {
    buf_copy(b.data, b.n, src, off, n)
    b.n += n
  }
}

fn data(s: str) -> Bytes {
  mut b = bytes(len(s))
  add(b, s)
  return b
}

fn bstr(b: Bytes) -> str {
  if b.bad || b.n <= 0 { return "" }
  return io_string(b.data, 0, b.n)
}

fn int_str(v: int) -> str {
  mut b = u8_buf(24)
  let n = u8_write_int(b, 0, v)
  return io_string(b, 0, n)
}

fn str_eq(a: str, b: str) -> int {
  if len(a) != len(b) { return 0 }
  if len(a) == 0 { return 1 }
  let x = data(a)
  return !x.bad && u8_eq(x.data, 0, x.n, b)
}

fn str_begins(s: str, prefix: str) -> int {
  if len(s) < len(prefix) { return 0 }
  if len(prefix) == 0 { return 1 }
  let b = data(s)
  return u8_eq(b.data, 0, len(prefix), prefix)
}

fn str_ends(s: str, suffix: str) -> int {
  if len(s) < len(suffix) { return 0 }
  if len(suffix) == 0 { return 1 }
  let b = data(s)
  return u8_eq(b.data, b.n - len(suffix), len(suffix), suffix)
}

fn str_find(hay: str, needle: str, start: int) -> int {
  let hl = len(hay)
  let nl = len(needle)
  if nl == 0 { return start }
  if start < 0 || start + nl > hl { return -1 }
  let b = data(hay)
  return u8_find(b.data, start, hl, needle)
}

fn str_has(hay: str, needle: str) -> int {
  return str_find(hay, needle, 0) >= 0
}

fn str_slice(s: str, start: int, end: int) -> str {
  let n = len(s)
  mut a = start
  mut z = end
  if a < 0 { a = 0 }
  if z > n { z = n }
  if z <= a { return "" }
  let b = data(s)
  return io_string(b.data, a, z - a)
}

fn str_trim(s: str) -> str {
  let b = data(s)
  mut a = 0
  mut z = b.n
  while a < z && (b.data[a] == 32 || b.data[a] == 9 || b.data[a] == 13 || b.data[a] == 10) {
    a += 1
  }
  while z > a && (b.data[z - 1] == 32 || b.data[z - 1] == 9 || b.data[z - 1] == 13 || b.data[z - 1] == 10) {
    z -= 1
  }
  if z <= a { return "" }
  return io_string(b.data, a, z - a)
}

fn str_replace_all(s: str, from: str, to: str) -> str {
  let fl = len(from)
  if fl == 0 { return s }
  let sl = len(s)
  mut out = bytes(sl + 16)
  mut pos = 0
  while pos < sl {
    let found = str_find(s, from, pos)
    if found < 0 {
      add(out, str_slice(s, pos, sl))
      break
    }
    if found > pos {
      add(out, str_slice(s, pos, found))
    }
    add(out, to)
    pos = found + fl
  }
  return bstr(out)
}

fn str_unquote(s: str) -> str {
  let t = str_trim(s)
  let n = len(t)
  if n >= 2 {
    let b = data(t)
    let first = b.data[0]
    let last = b.data[n - 1]
    if (first == 34 && last == 34) || (first == 39 && last == 39) {
      return str_slice(t, 1, n - 1)
    }
  }
  return t
}

fn parse_bool(s: str, def: int) -> int {
  let t = str_unquote(s)
  if str_eq(t, "true") || str_eq(t, "1") || str_eq(t, "yes") { return 1 }
  if str_eq(t, "false") || str_eq(t, "0") || str_eq(t, "no") { return 0 }
  return def
}

fn csv_has(csv: str, item: str) -> int {
  if len(csv) == 0 || len(item) == 0 { return 0 }
  let b = data(csv)
  mut start = 0
  for i in irange(0, b.n + 1) {
    if i == b.n || b.data[i] == 44 {
      if i > start {
        let tok = str_trim(io_string(b.data, start, i - start))
        if str_eq(tok, item) { return 1 }
      }
      start = i + 1
    }
  }
  return 0
}

fn csv_append(csv: str, item: str) -> str {
  if len(item) == 0 { return csv }
  if len(csv) == 0 { return item }
  return str_join3(csv, ",", item)
}

fn sh_quote(s: str) -> str {
  let b = data(s)
  mut out = bytes(b.n + 8)
  byte(out, 39)
  for i in irange(0, b.n) {
    let c = b.data[i]
    if c == 39 {
      byte(out, 39); byte(out, 92); byte(out, 39); byte(out, 39)
    } else {
      byte(out, c)
    }
  }
  byte(out, 39)
  return bstr(out)
}

fn parse_int(s: str, fallback: int) -> int {
  let b = data(str_trim(s))
  if b.n == 0 { return fallback }
  mut i = 0
  mut sign = 1
  if b.data[0] == 45 { sign = -1; i = 1 }
  if i >= b.n { return fallback }
  mut acc = 0
  mut any = 0
  while i < b.n {
    let c = b.data[i]
    if c < 48 || c > 57 { break }
    acc = acc * 10 + (c - 48)
    any = 1
    i += 1
  }
  if !any { return fallback }
  return acc * sign
}

fn parse_dur_us(s: str) -> int {
  // Parses "1.234s", "12.5ms", "450us", or "123" (ms/s heuristic)
  let t = str_trim(s)
  let b = data(t)
  if b.n == 0 { return 0 }
  mut mult = 1000000
  if str_ends(t, "ms") { mult = 1000 } else {
    if str_ends(t, "us") { mult = 1 } else {
      if str_ends(t, "ns") { mult = 0 }
    }
  }
  mut whole = 0
  mut frac = 0
  mut frac_div = 1
  mut seen_dot = 0
  for i in irange(0, b.n) {
    let c = b.data[i]
    if c == 46 {
      seen_dot = 1
    } else {
      if c >= 48 && c <= 57 {
        if !seen_dot {
          whole = whole * 10 + (c - 48)
        } else {
          if frac_div < 1000000 {
            frac = frac * 10 + (c - 48)
            frac_div *= 10
          }
        }
      }
    }
  }
  if mult == 0 { return int(whole / 1000) }
  return whole * mult + int((frac * mult) / frac_div)
}

fn str_cat(a: str, b: str) -> str {
  mut out = bytes(len(a) + len(b))
  add(out, a); add(out, b)
  return bstr(out)
}

fn str_join3(a: str, b: str, c: str) -> str {
  mut out = bytes(len(a) + len(b) + len(c))
  add(out, a); add(out, b); add(out, c)
  return bstr(out)
}

fn path_join(a: str, b: str) -> str {
  if len(a) == 0 || str_eq(a, ".") { return b }
  if str_eq(a, "/") { return str_cat("/", b) }
  if str_ends(a, "/") { return str_cat(a, b) }
  return str_join3(a, "/", b)
}

fn path_parent(p: str) -> str {
  let b = data(p)
  mut i = b.n - 1
  while i >= 0 {
    if b.data[i] == 47 { break }
    i -= 1
  }
  if i < 0 { return "." }
  if i == 0 { return "/" }
  return io_string(b.data, 0, i)
}

fn nl_str() -> str {
  mut b = u8_buf(1)
  b[0] = 10
  return io_string(b, 0, 1)
}

fn add_nl(mut out: Bytes) {
  byte(out, 10)
}

fn add_json_str(mut out: Bytes, s: str) {
  byte(out, 34)
  let b = data(s)
  for i in irange(0, b.n) {
    let c = b.data[i]
    if c == 34 { byte(out, 92); byte(out, 34) } else {
      if c == 92 { byte(out, 92); byte(out, 92) } else {
        if c == 10 { byte(out, 92); byte(out, 110) } else {
          if c == 13 { byte(out, 92); byte(out, 114) } else {
            if c == 9 { byte(out, 92); byte(out, 116) } else {
              if c < 32 { byte(out, 32) } else { byte(out, c) }
            }
          }
        }
      }
    }
  }
  byte(out, 34)
}

fn add_jkey(mut out: Bytes, prefix: str, key: str) {
  add(out, prefix)
  byte(out, 34); add(out, key); byte(out, 34); add(out, ": ")
}

fn add_jkv_str(mut out: Bytes, prefix: str, key: str, val: str, comma: int) {
  add_jkey(out, prefix, key)
  add_json_str(out, val)
  if comma { byte(out, 44) }
}

fn add_jkv_int(mut out: Bytes, prefix: str, key: str, val: int, comma: int) {
  add_jkey(out, prefix, key)
  add_int(out, val)
  if comma { byte(out, 44) }
}

fn add_jkv_f64(mut out: Bytes, prefix: str, key: str, val: num, comma: int) {
  add_jkey(out, prefix, key)
  add_f64_3(out, val)
  if comma { byte(out, 44) }
}

fn add_xattr(mut out: Bytes, key: str, val: str) {
  byte(out, 32); add(out, key); byte(out, 61); byte(out, 34)
  add_xml_esc(out, val)
  byte(out, 34)
}

fn add_xml_esc(mut out: Bytes, s: str) {
  let b = data(s)
  for i in irange(0, b.n) {
    let c = b.data[i]
    if c == 38 { add(out, "&amp;") } else {
      if c == 60 { add(out, "&lt;") } else {
        if c == 62 { add(out, "&gt;") } else {
          if c == 34 { add(out, "&quot;") } else {
            if c == 39 { add(out, "&apos;") } else {
              if c < 32 && c != 10 && c != 9 { byte(out, 32) } else { byte(out, c) }
            }
          }
        }
      }
    }
  }
}

fn add_html_esc(mut out: Bytes, s: str) {
  add_xml_esc(out, s)
}

fn write_fd(fd: int, b: Bytes) -> int {
  if b.bad { return 0 }
  mut pos = 0
  while pos < b.n {
    let w = io_write(fd, b.data, pos, b.n - pos)
    if w <= 0 { return 0 }
    pos += w
  }
  return 1
}

fn out_line(s: str) {
  mut b = bytes(len(s) + 1)
  add(b, s); byte(b, 10)
  write_fd(1, b)
}

fn err_line(s: str) {
  mut b = bytes(len(s) + 1)
  add(b, s); byte(b, 10)
  write_fd(2, b)
}

fn is_dir(p: str) -> int { return (io_stat(p, 1) & 61440) == 16384 }
fn is_file(p: str) -> int { return (io_stat(p, 1) & 61440) == 32768 }
fn is_bin(p: str) -> int {
  let m = io_stat(p, 1) & 61440
  return m == 32768 || m == 40960
}

fn is_file_or_link(p: str) -> int {
  let m = io_stat(p, 1) & 61440
  return m == 32768 || m == 40960
}

fn ensure_dir_p(p: str) -> int {
  if len(p) == 0 || str_eq(p, ".") || str_eq(p, "/") { return 1 }
  if is_dir(p) { return 1 }
  let par = path_parent(p)
  if !str_eq(par, p) && !str_eq(par, ".") && !str_eq(par, "/") {
    ensure_dir_p(par)
  }
  return is_dir(p) || io_mkdir(p) == 0 || is_dir(p)
}

fn write_file_bytes(p: str, b: Bytes) -> int {
  if b.bad { return 0 }
  ensure_dir_p(path_parent(p))
  io_unlink(p)
  let fd = io_open(p, 5)
  if fd < 0 { return 0 }
  io_truncate(fd, 0)
  let ok = write_fd(fd, b)
  let cl = io_close(fd)
  return ok && cl == 0
}

fn read_file_bytes(p: str) -> Bytes {
  let sz = io_stat(p, 0)
  if sz < 0 || sz > 33554432 || !is_file(p) {
    mut err = bytes(64)
    err.bad = 1
    return err
  }
  mut b = bytes(sz + 1)
  if b.bad { return b }
  let fd = io_open(p, 0)
  if fd < 0 { b.bad = 1; return b }
  while b.n <= sz {
    let r = io_read(fd, b.data, b.n, sz + 1 - b.n)
    if r <= 0 { break }
    b.n += r
  }
  io_close(fd)
  return b
}

fn argv_push(mut argv: Bytes, s: str) {
  add(argv, s)
  byte(argv, 0)
}

fn resolve_bin(name: str) -> str {
  if len(name) == 0 { return "" }
  if str_has(name, "/") {
    if is_bin(name) { return name }
    return ""
  }
  let path_env = io_env("PATH")
  let pb = data(path_env)
  mut start = 0
  for i in irange(0, pb.n + 1) {
    if i == pb.n || pb.data[i] == 58 {
      if i > start {
        let dir = io_string(pb.data, start, i - start)
        let cand = path_join(dir, name)
        if is_bin(cand) { return cand }
      }
      start = i + 1
    }
  }
  let home = io_env("HOME")
  if len(home) > 0 {
    let c1 = path_join(home, path_join(".cargo/bin", name))
    if is_bin(c1) { return c1 }
  }
  if is_bin(path_join("/opt/homebrew/bin", name)) { return path_join("/opt/homebrew/bin", name) }
  if is_bin(path_join("/usr/local/bin", name)) { return path_join("/usr/local/bin", name) }
  if is_bin(path_join("/usr/bin", name)) { return path_join("/usr/bin", name) }
  if is_bin(path_join("/bin", name)) { return path_join("/bin", name) }
  if str_eq(name, "dotnet") && is_bin("/usr/local/share/dotnet/dotnet") {
    return "/usr/local/share/dotnet/dotnet"
  }
  if str_eq(name, "rush-asm") || str_eq(name, "rush") {
    let self_r = path_join(path_parent(io_source()), "rush")
    if is_bin(self_r) { return self_r }
    if is_bin("/Users/themoretheless/Documents/Sources/rush/build/rush") {
      return "/Users/themoretheless/Documents/Sources/rush/build/rush"
    }
    let self_ra = path_join(path_parent(io_source()), "rush-asm")
    if is_bin(self_ra) { return self_ra }
    if is_bin("/Users/themoretheless/Documents/Sources/rush/build/rush-asm") {
      return "/Users/themoretheless/Documents/Sources/rush/build/rush-asm"
    }
  }
  return ""
}

fn run_capture(argv: Bytes, log_path: str) -> int {
  if argv.bad || argv.n <= 0 { return -22 }
  ensure_dir_p(path_parent(log_path))
  io_unlink(log_path)
  let fd = io_open(log_path, 5)
  if fd < 0 { return -2 }
  io_truncate(fd, 0)
  let code = io_run(argv.data, argv.n, fd, fd)
  io_close(fd)
  return code
}
