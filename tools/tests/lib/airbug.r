//! Native Rush testing, mocking, property-testing, snapshot, OTEL, and micro-benchmarking library.

// Emits the @@AIRBUG protocol consumed by airbug-test and airbug-bench.

struct _AbBuf { data: u8_buf, n: int }

fn _ab_buf(cap: int) -> _AbBuf {
  mut c = cap
  if c < 64 { c = 64 }
  return _AbBuf { data: u8_buf(c), n: 0 }
}

fn _ab_grow(mut b: _AbBuf, extra: int) -> int {
  if extra <= 0 { return 1 }
  if b.n + extra <= len(b.data) { return 1 }
  mut cap = len(b.data) * 2
  if cap < b.n + extra { cap = b.n + extra }
  mut d = u8_buf(cap)
  if len(d) != cap || buf_copy(d, 0, b.data, 0, b.n) != b.n { return 0 }
  b.data = d
  return 1
}

fn _ab_byte(mut b: _AbBuf, ch: int) {
  if _ab_grow(b, 1) {
    b.data[b.n] = ch
    b.n += 1
  }
}

fn _ab_add(mut b: _AbBuf, s: str) {
  let sl = len(s)
  if sl > 0 && _ab_grow(b, sl) {
    let w = u8_write_str(b.data, b.n, s)
    b.n += w
  }
}

fn _ab_add_safe(mut b: _AbBuf, s: str) {
  let sl = len(s)
  if sl <= 0 { return 0 }
  if !_ab_grow(b, sl) { return 0 }
  let base = b.n
  let w = u8_write_str(b.data, base, s)
  for i in irange(0, w) {
    let ch = b.data[base + i]
    if ch == 124 || ch == 10 || ch == 13 {
      b.data[base + i] = 32
    }
  }
  b.n = base + w
  return w
}

fn _ab_int(mut b: _AbBuf, v: int) {
  if _ab_grow(b, 24) {
    let w = u8_write_int(b.data, b.n, v)
    b.n += w
  }
}

fn _ab_f64(mut b: _AbBuf, v: num) {
  mut x = v
  if x < 0.0 {
    _ab_byte(b, 45)
    x = -x
  }
  let whole = int(x)
  let frac = int((x - float(whole)) * 1000.0 + 0.5)
  mut w = whole
  mut f = frac
  if f >= 1000 {
    w += 1
    f -= 1000
  }
  _ab_int(b, w)
  _ab_byte(b, 46)
  _ab_byte(b, 48 + int(f / 100))
  _ab_byte(b, 48 + (int(f / 10) % 10))
  _ab_byte(b, 48 + (f % 10))
}

fn _ab_str(b: _AbBuf) -> str {
  return io_string(b.data, 0, b.n)
}

fn _ab_eq(a: str, b: str) -> int {
  if len(a) != len(b) { return 0 }
  if len(a) == 0 { return 1 }
  mut tmp = u8_buf(len(a))
  u8_write_str(tmp, 0, a)
  return u8_eq(tmp, 0, len(a), b)
}

fn _ab_has(hay: str, needle: str) -> int {
  let nl = len(needle)
  if nl == 0 { return 1 }
  let hl = len(hay)
  if hl < nl { return 0 }
  mut buf = u8_buf(hl)
  u8_write_str(buf, 0, hay)
  return u8_find(buf, 0, hl, needle) >= 0
}

fn _ab_emit(b: _AbBuf) {
  mut out = _ab_buf(b.n + 1)
  if buf_copy(out.data, 0, b.data, 0, b.n) == b.n {
    out.n = b.n
    _ab_byte(out, 10)
    mut pos = 0
    while pos < out.n {
      let wrote = io_write(1, out.data, pos, out.n - pos)
      if wrote <= 0 { break }
      pos += wrote
    }
  }
}

fn _ab_line(s: str) {
  mut b = _ab_buf(len(s) + 1)
  _ab_add(b, s)
  _ab_emit(b)
}

// =========================================================================
// Suite, TestOps Metadata, Steps, Attachments
// =========================================================================

/// # Test Suite (`AbSuite`)
///
/// Active test suite state holding pass/fail counters, filters, and TestOps metadata.
///
/// ## Fields
/// - `name: str` — suite identifier
/// - `epic: str` — TestOps epic label
/// - `feature: str` — TestOps feature label
/// - `story: str` — TestOps story label
/// - `severity: str` — default test severity (`"normal"`)
/// - `tags: str` — comma-separated tag list
/// - `passed: int` — completed passed test count
/// - `failed: int` — completed failed test count
/// - `skipped: int` — skipped test count
/// - `in_test: int` — `1` when a test case is currently active
/// - `cur_name: str` — active test name
/// - `cur_t0: int` — active test start timestamp in nanoseconds
/// - `cur_fail: int` — non-zero if active test recorded a failure
/// - `cur_fail_msg: str` — accumulated failure diagnostic message
/// - `filter: str` — active `AIRBUG_FILTER` substring filter
/// - `tag_filter: str` — active `AIRBUG_TAG` substring filter
/// - `update_snaps: int` — `1` when `AIRBUG_UPDATE_SNAPS=1`
/// - `silent: int` — `1` to suppress stdout `@@AIRBUG` events
/// - `fhandle: atomic_i64` — cross-helper atomic failure flag
struct AbSuite {
  name: str,
  epic: str,
  feature: str,
  story: str,
  severity: str,
  tags: str,
  passed: int,
  failed: int,
  skipped: int,
  in_test: int,
  cur_name: str,
  cur_t0: int,
  cur_fail: int,
  cur_fail_msg: str,
  filter: str,
  tag_filter: str,
  update_snaps: int,
  silent: int,
  fhandle: atomic_i64,
}

fn _ab_suite_init(name: str, silent: int) -> AbSuite {
  let flt = io_env("AIRBUG_FILTER")
  let tflt = io_env("AIRBUG_TAG")
  let upd = _ab_eq(io_env("AIRBUG_UPDATE_SNAPS"), "1")
  return AbSuite {
    name: name,
    epic: "",
    feature: "",
    story: "",
    severity: "normal",
    tags: "",
    passed: 0,
    failed: 0,
    skipped: 0,
    in_test: 0,
    cur_name: "",
    cur_t0: 0,
    cur_fail: 0,
    cur_fail_msg: "",
    filter: flt,
    tag_filter: tflt,
    update_snaps: upd,
    silent: silent,
    fhandle: atomic_i64(0),
  }
}

/// Creates a live test suite named `name` that emits `@@AIRBUG` events to stdout.
///
/// ## Params
/// - `name: str` — suite display name
///
/// ## Returns
/// - `AbSuite` — initialized live suite handle
pub fn ab_suite(name: str) -> AbSuite {
  return _ab_suite_init(name, 0)
}

/// Creates a silent probe suite named `name` that tracks checks without emitting stdout events.
///
/// ## Params
/// - `name: str` — suite display name
///
/// ## Returns
/// - `AbSuite` — initialized silent probe handle
pub fn ab_probe(name: str) -> AbSuite {
  return _ab_suite_init(name, 1)
}

/// Attaches Allure/TestOps hierarchy metadata to subsequent tests in `s`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `epic: str` — epic label
/// - `feature: str` — feature label
/// - `story: str` — user story label
/// - `severity: str` — severity level (`blocker`, `critical`, `normal`, `minor`, `trivial`)
pub fn ab_meta(mut s: AbSuite, epic: str, feature: str, story: str, severity: str) {
  s.epic = epic
  s.feature = feature
  s.story = story
  s.severity = severity
}

/// Appends a comma-separated `tag` filter label to subsequent tests in `s`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `tag: str` — tag string to append
pub fn ab_tag(mut s: AbSuite, tag: str) {
  if len(s.tags) == 0 {
    s.tags = tag
  } else {
    mut b = _ab_buf(len(s.tags) + len(tag) + 2)
    _ab_add(b, s.tags)
    _ab_byte(b, 44)
    _ab_add(b, tag)
    s.tags = _ab_str(b)
  }
}

fn _ab_fail(mut s: AbSuite, msg: str) {
  s.cur_fail = 1
  if len(s.cur_fail_msg) == 0 {
    s.cur_fail_msg = msg
  } else {
    mut b = _ab_buf(len(s.cur_fail_msg) + len(msg) + 4)
    _ab_add(b, s.cur_fail_msg)
    _ab_add(b, "; ")
    _ab_add(b, msg)
    s.cur_fail_msg = _ab_str(b)
  }
  if !s.silent {
    mut out = _ab_buf(128)
    _ab_add(out, "@@AIRBUG|FAIL|")
    _ab_add_safe(out, s.name)
    _ab_byte(out, 124)
    _ab_add_safe(out, s.cur_name)
    _ab_byte(out, 124)
    _ab_add_safe(out, msg)
    _ab_emit(out)
  }
}

/// Closes the active test in `s`, updates pass/fail counters, and emits `TEST_END`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
///
/// ## Returns
/// - `int` — `1` if the closed test passed (or none was open), `0` if it failed
pub fn ab_end(mut s: AbSuite) -> int {
  if !s.in_test { return 1 }
  let dur_us = int((clock_ns() - s.cur_t0) / 1000)
  mut is_fail = s.cur_fail
  if atomic_load(s.fhandle) != 0 { is_fail = 1 }
  mut status = "pass"
  if is_fail {
    s.failed += 1
    status = "fail"
  } else {
    s.passed += 1
  }
  if !s.silent {
    mut b = _ab_buf(192)
    _ab_add(b, "@@AIRBUG|TEST_END|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.cur_name)
    _ab_byte(b, 124)
    _ab_add(b, status)
    _ab_byte(b, 124)
    _ab_int(b, dur_us)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.cur_fail_msg)
    _ab_emit(b)
  }
  s.in_test = 0
  return 1 - is_fail
}

/// Starts a named test case in `s` (closing any prior open test).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — test case name
///
/// ## Returns
/// - `int` — `1` if test should execute, `0` if excluded by `AIRBUG_FILTER` / `AIRBUG_TAG`
pub fn ab_test(mut s: AbSuite, name: str) -> int {
  if s.in_test { ab_end(s) }
  if len(s.filter) > 0 && !_ab_has(name, s.filter) {
    return 0
  }
  if len(s.tag_filter) > 0 && !_ab_has(s.tags, s.tag_filter) {
    return 0
  }
  s.in_test = 1
  s.cur_name = name
  s.cur_fail = 0
  atomic_store(s.fhandle, 0)
  s.cur_fail_msg = ""
  s.cur_t0 = clock_ns()
  if !s.silent {
    mut b = _ab_buf(192)
    _ab_add(b, "@@AIRBUG|TEST_START|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_add_safe(b, name)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.epic)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.feature)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.story)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.severity)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.tags)
    _ab_emit(b)
  }
  return 1
}

/// Records a skipped test case with `reason` (respecting active name/tag filters).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — skipped test name
/// - `reason: str` — skip explanation
pub fn ab_skip(mut s: AbSuite, name: str, reason: str) {
  if s.in_test { ab_end(s) }
  if len(s.filter) > 0 && !_ab_has(name, s.filter) { return 0 }
  if len(s.tag_filter) > 0 && !_ab_has(s.tags, s.tag_filter) { return 0 }
  s.skipped += 1
  if !s.silent {
    mut b = _ab_buf(128)
    _ab_add(b, "@@AIRBUG|TEST_END|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_add_safe(b, name)
    _ab_add(b, "|skip|0|")
    _ab_add_safe(b, reason)
    _ab_emit(b)
  }
  return 1
}

/// Records a named execution step within the active test for TestOps/Allure reports.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — step title
pub fn ab_step(mut s: AbSuite, name: str) {
  if !s.in_test { return 0 }
  if !s.silent {
    mut b = _ab_buf(128)
    _ab_add(b, "@@AIRBUG|STEP|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.cur_name)
    _ab_byte(b, 124)
    _ab_add_safe(b, name)
    _ab_emit(b)
  }
  return 1
}

/// Attaches key/value text evidence or file path to the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `key: str` — attachment label
/// - `val: str` — attachment payload or path
///
/// ## Returns
/// - `int` — `1` if recorded, `0` if no test is open
pub fn ab_attach(mut s: AbSuite, key: str, val: str) -> int {
  if !s.in_test { return 0 }
  if !s.silent {
    mut b = _ab_buf(128)
    _ab_add(b, "@@AIRBUG|ATTACH|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_add_safe(b, s.cur_name)
    _ab_byte(b, 124)
    _ab_add_safe(b, key)
    _ab_byte(b, 124)
    _ab_add_safe(b, val)
    _ab_emit(b)
  }
  return 1
}

fn _ab_emit_testops(s: AbSuite, sub: str, val: str) -> int {
  if s.silent || len(s.cur_name) == 0 || len(val) == 0 { return 0 }
  mut b = _ab_buf(128)
  _ab_add(b, "@@AIRBUG|TESTOPS|")
  _ab_add_safe(b, s.name)
  _ab_byte(b, 124)
  _ab_add_safe(b, s.cur_name)
  _ab_byte(b, 124)
  _ab_add_safe(b, sub)
  _ab_byte(b, 124)
  _ab_add_safe(b, val)
  _ab_emit(b)
  return 1
}

/// Annotates the active test with TestOps `owner`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `owner: str` — owner handle or team name
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_owner(mut s: AbSuite, owner: str) -> int {
  return _ab_emit_testops(s, "owner", owner)
}

/// Annotates the active test with testing `layer` (e.g. `unit`, `api`, `e2e`).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `layer: str` — layer identifier
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_layer(mut s: AbSuite, layer: str) -> int {
  return _ab_emit_testops(s, "layer", layer)
}

/// Attaches an external TestOps link (`kind:target`) to the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `kind: str` — link category (e.g. `"issue"`, `"tms"`)
/// - `target: str` — external identifier or URL
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_link(mut s: AbSuite, kind: str, target: str) -> int {
  if len(kind) == 0 || len(target) == 0 { return 0 }
  mut b = _ab_buf(len(kind) + len(target) + 2)
  _ab_add(b, kind)
  _ab_byte(b, 58)
  _ab_add(b, target)
  return _ab_emit_testops(s, "link", _ab_str(b))
}

/// Attaches a bug/issue tracker ID to the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `id: str` — issue identifier
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_issue(mut s: AbSuite, id: str) -> int {
  return ab_link(s, "issue", id)
}

/// Attaches a test management system (TMS) case ID to the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `id: str` — TMS test case ID
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_tms(mut s: AbSuite, id: str) -> int {
  return ab_link(s, "tms", id)
}

/// Records a TestOps parameter `key=val` on the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `key: str` — parameter name
/// - `val: str` — parameter value
///
/// ## Returns
/// - `int` — `1` if emitted, `0` otherwise
pub fn ab_param(mut s: AbSuite, key: str, val: str) -> int {
  if len(key) == 0 { return 0 }
  mut b = _ab_buf(len(key) + len(val) + 2)
  _ab_add(b, key)
  _ab_byte(b, 61)
  _ab_add(b, val)
  return _ab_emit_testops(s, "param", _ab_str(b))
}

/// Finalizes suite `s`, closes any active test, and emits `SUITE_END` totals.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
///
/// ## Returns
/// - `int` — exit status (`1` if any test failed, `0` if all passed)
pub fn ab_finish(mut s: AbSuite) -> int {
  if s.in_test { ab_end(s) }
  if !s.silent {
    mut b = _ab_buf(128)
    _ab_add(b, "@@AIRBUG|SUITE_END|")
    _ab_add_safe(b, s.name)
    _ab_byte(b, 124)
    _ab_int(b, s.passed)
    _ab_byte(b, 124)
    _ab_int(b, s.failed)
    _ab_byte(b, 124)
    _ab_int(b, s.skipped)
    _ab_emit(b)
  }
  if s.failed > 0 { return 1 }
  return 0
}

// =========================================================================
// Rich Assertions & Soft CheckReport
// =========================================================================

/// Asserts `cond != 0` and records a failure labeled `label` otherwise.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `cond: int` — boolean condition (`!= 0` passes)
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_ok(mut s: AbSuite, label: str, cond: int) -> int {
  if cond { return 1 }
  mut b = _ab_buf(64)
  _ab_add(b, label)
  _ab_add(b, ": expected true")
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts `got == want` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `got: int` — observed integer value
/// - `want: int` — expected integer value
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_eq(mut s: AbSuite, label: str, got: int, want: int) -> int {
  if got == want { return 1 }
  mut b = _ab_buf(96)
  _ab_add(b, label)
  _ab_add(b, ": got ")
  _ab_int(b, got)
  _ab_add(b, ", want ")
  _ab_int(b, want)
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts `got != bad` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `got: int` — observed integer value
/// - `bad: int` — disallowed integer value
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_ne(mut s: AbSuite, label: str, got: int, bad: int) -> int {
  if got != bad { return 1 }
  mut b = _ab_buf(96)
  _ab_add(b, label)
  _ab_add(b, ": unexpected ")
  _ab_int(b, got)
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts `a < b` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `a: int` — left operand
/// - `b: int` — right operand
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_lt(mut s: AbSuite, label: str, a: int, b: int) -> int {
  if a < b { return 1 }
  mut msg = _ab_buf(96)
  _ab_add(msg, label)
  _ab_add(msg, ": expected ")
  _ab_int(msg, a)
  _ab_add(msg, " < ")
  _ab_int(msg, b)
  _ab_fail(s, _ab_str(msg))
  return 0
}

/// Asserts `a <= b` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `a: int` — left operand
/// - `b: int` — right operand
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_le(mut s: AbSuite, label: str, a: int, b: int) -> int {
  if a <= b { return 1 }
  mut msg = _ab_buf(96)
  _ab_add(msg, label)
  _ab_add(msg, ": expected ")
  _ab_int(msg, a)
  _ab_add(msg, " <= ")
  _ab_int(msg, b)
  _ab_fail(s, _ab_str(msg))
  return 0
}

/// Asserts `a > b` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `a: int` — left operand
/// - `b: int` — right operand
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_gt(mut s: AbSuite, label: str, a: int, b: int) -> int {
  if a > b { return 1 }
  mut msg = _ab_buf(96)
  _ab_add(msg, label)
  _ab_add(msg, ": expected ")
  _ab_int(msg, a)
  _ab_add(msg, " > ")
  _ab_int(msg, b)
  _ab_fail(s, _ab_str(msg))
  return 0
}

/// Asserts `a >= b` for integers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `a: int` — left operand
/// - `b: int` — right operand
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_ge(mut s: AbSuite, label: str, a: int, b: int) -> int {
  if a >= b { return 1 }
  mut msg = _ab_buf(96)
  _ab_add(msg, label)
  _ab_add(msg, ": expected ")
  _ab_int(msg, a)
  _ab_add(msg, " >= ")
  _ab_int(msg, b)
  _ab_fail(s, _ab_str(msg))
  return 0
}

/// Asserts `|got - want| <= abs_tol + rel_tol * max(|got|, |want|)`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `got: num` — observed floating-point value
/// - `want: num` — expected floating-point value
/// - `rel_tol: num` — relative tolerance multiplier
/// - `abs_tol: num` — absolute tolerance floor
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_approx(mut s: AbSuite, label: str, got: num, want: num, rel_tol: num, abs_tol: num) -> int {
  mut diff = got - want
  if diff < 0.0 { diff = -diff }
  mut scale = got
  if scale < 0.0 { scale = -scale }
  mut w_abs = want
  if w_abs < 0.0 { w_abs = -w_abs }
  if w_abs > scale { scale = w_abs }
  let lim = abs_tol + rel_tol * scale
  if diff <= lim { return 1 }
  mut b = _ab_buf(128)
  _ab_add(b, label)
  _ab_add(b, ": got ")
  _ab_f64(b, got)
  _ab_add(b, ", want ")
  _ab_f64(b, want)
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts exact content equality of `got` and `want` strings.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `got: str` — observed string
/// - `want: str` — expected string
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_str_eq(mut s: AbSuite, label: str, got: str, want: str) -> int {
  if _ab_eq(got, want) { return 1 }
  mut b = _ab_buf(128)
  _ab_add(b, label)
  _ab_add(b, ": got '")
  _ab_add(b, got)
  _ab_add(b, "', want '")
  _ab_add(b, want)
  _ab_byte(b, 39)
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts that `hay` contains substring `needle`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `hay: str` — outer string to search
/// - `needle: str` — required substring
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_str_has(mut s: AbSuite, label: str, hay: str, needle: str) -> int {
  if _ab_has(hay, needle) { return 1 }
  mut b = _ab_buf(128)
  _ab_add(b, label)
  _ab_add(b, ": missing '")
  _ab_add(b, needle)
  _ab_byte(b, 39)
  _ab_fail(s, _ab_str(b))
  return 0
}

/// Asserts equal lengths and element-wise equality of two `i64_buf` buffers.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `got: i64_buf` — observed integer buffer
/// - `want: i64_buf` — expected integer buffer
///
/// ## Returns
/// - `int` — `1` on pass, `0` on failure
pub fn ab_buf_eq(mut s: AbSuite, label: str, got: i64_buf, want: i64_buf) -> int {
  let n = len(got)
  if n != len(want) {
    mut b = _ab_buf(96)
    _ab_add(b, label)
    _ab_add(b, ": len ")
    _ab_int(b, n)
    _ab_add(b, " != ")
    _ab_int(b, len(want))
    _ab_fail(s, _ab_str(b))
    return 0
  }
  for i in irange(0, n) {
    if got[i] != want[i] {
      mut b = _ab_buf(96)
      _ab_add(b, label)
      _ab_add(b, ": idx ")
      _ab_int(b, i)
      _ab_add(b, " got ")
      _ab_int(b, got[i])
      _ab_add(b, " != ")
      _ab_int(b, want[i])
      _ab_fail(s, _ab_str(b))
      return 0
    }
  }
  return 1
}

/// Asserts that `buf` is sorted in non-decreasing order.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `buf: i64_buf` — buffer to check
///
/// ## Returns
/// - `int` — `1` if sorted, `0` on failure
pub fn ab_sorted(mut s: AbSuite, label: str, buf: i64_buf) -> int {
  let n = len(buf)
  for i in irange(1, n) {
    if buf[i - 1] > buf[i] {
      mut b = _ab_buf(96)
      _ab_add(b, label)
      _ab_add(b, ": unsorted at ")
      _ab_int(b, i)
      _ab_fail(s, _ab_str(b))
      return 0
    }
  }
  return 1
}

/// Asserts that all elements in `buf` are pairwise distinct.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `buf: i64_buf` — buffer to check
///
/// ## Returns
/// - `int` — `1` if all elements are unique, `0` on failure
pub fn ab_unique(mut s: AbSuite, label: str, buf: i64_buf) -> int {
  let n = len(buf)
  for i in irange(0, n) {
    for j in irange(i + 1, n) {
      if buf[i] == buf[j] {
        mut b = _ab_buf(96)
        _ab_add(b, label)
        _ab_add(b, ": duplicate ")
        _ab_int(b, buf[i])
        _ab_fail(s, _ab_str(b))
        return 0
      }
    }
  }
  return 1
}

/// Asserts multiset inclusion (`sub` is a sub-multiset of `sup`).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — assertion label
/// - `sub: i64_buf` — candidate sub-multiset
/// - `sup: i64_buf` — superset multiset
///
/// ## Returns
/// - `int` — `1` if every element of `sub` matches a distinct element of `sup`, `0` on failure
pub fn ab_subset(mut s: AbSuite, label: str, sub: i64_buf, sup: i64_buf) -> int {
  let ns = len(sub)
  let np = len(sup)
  mut used = i64_buf(np)
  for i in irange(0, ns) {
    let target = sub[i]
    mut found = 0
    for j in irange(0, np) {
      if !used[j] && sup[j] == target {
        used[j] = 1
        found = 1
        break
      }
    }
    if !found {
      mut b = _ab_buf(96)
      _ab_add(b, label)
      _ab_add(b, ": missing element ")
      _ab_int(b, target)
      _ab_fail(s, _ab_str(b))
      return 0
    }
  }
  return 1
}

/// # Soft Check Report (`AbCheck`)
///
/// Soft-assertion accumulator that collects multiple check failures before reporting.
///
/// ## Fields
/// - `passed: int` — number of passed soft assertions
/// - `failed: int` — number of failed soft assertions
/// - `msgs: str` — semicolon-separated failure messages
struct AbCheck {
  passed: int,
  failed: int,
  msgs: str,
}

/// Creates an empty `AbCheck` soft-assertion accumulator.
///
/// ## Returns
/// - `AbCheck` — initialized empty report
pub fn ab_check_new() -> AbCheck {
  return AbCheck { passed: 0, failed: 0, msgs: "" }
}

fn _ab_check_add(mut c: AbCheck, msg: str) {
  c.failed += 1
  if len(c.msgs) == 0 {
    c.msgs = msg
  } else {
    mut b = _ab_buf(len(c.msgs) + len(msg) + 4)
    _ab_add(b, c.msgs)
    _ab_add(b, "; ")
    _ab_add(b, msg)
    c.msgs = _ab_str(b)
  }
}

/// Records a soft boolean check (`cond != 0`) into report `c`.
///
/// ## Params
/// - `c: AbCheck` — mutable check accumulator
/// - `label: str` — check label
/// - `cond: int` — condition (`!= 0` passes)
pub fn ab_check_ok(mut c: AbCheck, label: str, cond: int) {
  if cond {
    c.passed += 1
  } else {
    mut b = _ab_buf(64)
    _ab_add(b, label)
    _ab_add(b, "=false")
    _ab_check_add(c, _ab_str(b))
  }
}

/// Records a soft integer equality check (`got == want`) into report `c`.
///
/// ## Params
/// - `c: AbCheck` — mutable check accumulator
/// - `label: str` — check label
/// - `got: int` — observed integer value
/// - `want: int` — expected integer value
pub fn ab_check_eq(mut c: AbCheck, label: str, got: int, want: int) {
  if got == want {
    c.passed += 1
  } else {
    mut b = _ab_buf(96)
    _ab_add(b, label)
    _ab_add(b, ": got ")
    _ab_int(b, got)
    _ab_add(b, " want ")
    _ab_int(b, want)
    _ab_check_add(c, _ab_str(b))
  }
}

/// Records a soft floating-point tolerance check (`|got - want| <= tol`) into report `c`.
///
/// ## Params
/// - `c: AbCheck` — mutable check accumulator
/// - `label: str` — check label
/// - `got: num` — observed float value
/// - `want: num` — expected float value
/// - `tol: num` — absolute difference tolerance
pub fn ab_check_approx(mut c: AbCheck, label: str, got: num, want: num, tol: num) {
  mut d = got - want
  if d < 0.0 { d = -d }
  if d <= tol {
    c.passed += 1
  } else {
    mut b = _ab_buf(96)
    _ab_add(b, label)
    _ab_add(b, ": diff>")
    _ab_f64(b, tol)
    _ab_check_add(c, _ab_str(b))
  }
}

/// Fails the active test in `s` with a combined message if report `c` recorded any failures.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `c: AbCheck` — completed soft-assertion report
///
/// ## Returns
/// - `int` — `1` if `c.failed == 0`, `0` otherwise
pub fn ab_check_assert(mut s: AbSuite, c: AbCheck) -> int {
  if c.failed == 0 { return 1 }
  mut b = _ab_buf(len(c.msgs) + 48)
  _ab_add(b, "CheckReport(")
  _ab_int(b, c.failed)
  _ab_add(b, " failed): ")
  _ab_add(b, c.msgs)
  _ab_fail(s, _ab_str(b))
  return 0
}

// =========================================================================
// Parameterized Case & Matrix Naming
// =========================================================================

/// Formats a parameterized test case name (`base[idx]` or `base[idx:label]`).
///
/// ## Params
/// - `base: str` — base test name
/// - `idx: int` — case index
/// - `label: str` — optional case label (empty omits `:label`)
///
/// ## Returns
/// - `str` — formatted test case identifier
pub fn ab_case_name(base: str, idx: int, label: str) -> str {
  mut b = _ab_buf(len(base) + len(label) + 16)
  _ab_add(b, base)
  _ab_byte(b, 91)
  _ab_int(b, idx)
  if len(label) > 0 {
    _ab_byte(b, 58)
    _ab_add(b, label)
  }
  _ab_byte(b, 93)
  return _ab_str(b)
}

/// Formats a 2D matrix test case name (`base[r,c]`).
///
/// ## Params
/// - `base: str` — base test name
/// - `r: str` — row dimension label
/// - `c: str` — column dimension label
///
/// ## Returns
/// - `str` — formatted matrix test case identifier
pub fn ab_matrix_name(base: str, r: str, c: str) -> str {
  mut b = _ab_buf(len(base) + len(r) + len(c) + 8)
  _ab_add(b, base)
  _ab_byte(b, 91)
  _ab_add(b, r)
  _ab_byte(b, 44)
  _ab_add(b, c)
  _ab_byte(b, 93)
  return _ab_str(b)
}

// =========================================================================
// Seeded Fixtures, Boundaries, and Property-Based Shrinking
// =========================================================================

/// # Seeded RNG (`AbRng`)
///
/// Deterministic seeded pseudo-random generator with save/restore state for reproducible tests.
///
/// ## Fields
/// - `seed: int` — initial seed recorded for reproduction diagnostics
/// - `state: int` — internal LCG/hash state
/// - `saved: int` — checkpoint saved by `ab_rng_save`
struct AbRng {
  seed: int,
  state: int,
  saved: int,
}

/// Initializes a deterministic `AbRng` from `seed` (uses a non-zero default if `seed == 0`).
///
/// ## Params
/// - `seed: int` — seed value (`0` selects default non-zero seed)
///
/// ## Returns
/// - `AbRng` — seeded generator instance
pub fn ab_rng(seed: int) -> AbRng {
  mut st = seed
  if st == 0 { st = 1442695040888963407 }
  return AbRng { seed: seed, state: st, saved: st }
}

/// Generates the next pseudo-random 64-bit integer from `r`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
///
/// ## Returns
/// - `int` — hashed 64-bit pseudo-random value
pub fn ab_rng_u64(mut r: AbRng) -> int {
  r.state = r.state * 6364136223846793005 + 1442695040888963407
  return hash_i64(r.state)
}

/// Generates a random integer in inclusive range `[lo, hi]`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
/// - `lo: int` — inclusive lower bound
/// - `hi: int` — inclusive upper bound
///
/// ## Returns
/// - `int` — uniform sample in `[lo, hi]` (or `lo` if `hi <= lo`)
pub fn ab_rng_range(mut r: AbRng, lo: int, hi: int) -> int {
  if hi <= lo { return lo }
  let span = hi - lo + 1
  mut u = ab_rng_u64(r)
  if u < 0 { u = -u }
  return lo + (u % span)
}

/// Generates a random `num` in `[0.0, 1.0]`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
///
/// ## Returns
/// - `num` — pseudo-random unit interval sample
pub fn ab_rng_f64(mut r: AbRng) -> num {
  let u = ab_rng_range(r, 0, 1000000000)
  return float(u) / 1000000000.0
}

/// Picks a random element from `buf`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
/// - `buf: i64_buf` — candidate integer choices
///
/// ## Returns
/// - `int` — randomly selected element (or `0` if `buf` is empty)
pub fn ab_rng_choice(mut r: AbRng, buf: i64_buf) -> int {
  let n = len(buf)
  if n <= 0 { return 0 }
  return buf[ab_rng_range(r, 0, n - 1)]
}

/// Saves current RNG state of `r` for later replay via `ab_rng_restore`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
pub fn ab_rng_save(mut r: AbRng) {
  r.saved = r.state
}

/// Restores `r` to the state previously captured by `ab_rng_save`.
///
/// ## Params
/// - `r: AbRng` — mutable generator state
pub fn ab_rng_restore(mut r: AbRng) {
  r.state = r.saved
}

/// Returns a 7-element `i64_buf` containing standard 32/64-bit signed integer boundary values.
///
/// ## Returns
/// - `i64_buf` — `[0, 1, -1, INT32_MAX, INT32_MIN, INT64_MAX, -INT64_MAX]`
pub fn ab_boundaries_i64() -> i64_buf {
  mut b = i64_buf(7)
  b[0] = 0
  b[1] = 1
  b[2] = -1
  b[3] = 2147483647
  b[4] = -2147483648
  b[5] = 9223372036854775807
  b[6] = -9223372036854775807
  return b
}

/// # Property Test Runner (`AbProp`)
///
/// Property-based test runner state supporting seeded trials and binary-search shrinking.
///
/// ## Fields
/// - `rng: AbRng` — seeded generator used for random trial generation
/// - `trials: int` — configured random trial limit
/// - `step: int` — current random trial index
/// - `shrinking: int` — `1` once shrinking phase is active
/// - `fail_val: int` — most recently generated candidate integer
/// - `best_fail: int` — smallest counterexample observed so far
/// - `lo: int` — lower binary-search shrink bound
/// - `hi: int` — upper binary-search shrink bound
/// - `shrink_steps: int` — shrink iteration count (max `64`)
struct AbProp {
  rng: AbRng,
  trials: int,
  step: int,
  shrinking: int,
  fail_val: int,
  best_fail: int,
  lo: int,
  hi: int,
  shrink_steps: int,
}

/// Initializes a property-based test runner with `seed` and `trials` count.
///
/// ## Params
/// - `seed: int` — RNG seed
/// - `trials: int` — maximum random trials before passing
///
/// ## Returns
/// - `AbProp` — property test runner state
pub fn ab_prop(seed: int, trials: int) -> AbProp {
  return AbProp {
    rng: ab_rng(seed),
    trials: trials,
    step: 0,
    shrinking: 0,
    fail_val: 0,
    best_fail: 0,
    lo: 0,
    hi: 0,
    shrink_steps: 0,
  }
}

/// Advances the property loop (random trials or shrinking phase).
///
/// ## Params
/// - `p: AbProp` — mutable property runner
///
/// ## Returns
/// - `int` — `1` while trials or shrinking remain, `0` when finished
pub fn ab_prop_next(mut p: AbProp) -> int {
  if !p.shrinking {
    if p.step >= p.trials { return 0 }
    p.step += 1
    return 1
  }
  if p.shrink_steps >= 64 || p.lo >= p.hi { return 0 }
  p.shrink_steps += 1
  return 1
}

/// Generates an integer in `[lo, hi]` during trials, or the midpoint candidate during shrinking.
///
/// ## Params
/// - `p: AbProp` — mutable property runner
/// - `lo: int` — inclusive lower bound
/// - `hi: int` — inclusive upper bound
///
/// ## Returns
/// - `int` — candidate integer value for the current iteration
pub fn ab_prop_i64(mut p: AbProp, lo: int, hi: int) -> int {
  if !p.shrinking {
    let v = ab_rng_range(p.rng, lo, hi)
    p.fail_val = v
    return v
  }
  let mid = p.lo + int((p.hi - p.lo) / 2)
  p.fail_val = mid
  return mid
}

/// Asserts property condition `cond`, triggering shrinking toward `0` and reporting minimal counterexample.
///
/// ## Params
/// - `p: AbProp` — mutable property runner
/// - `s: AbSuite` — mutable test suite
/// - `cond: int` — property predicate (`!= 0` holds)
/// - `label: str` — property diagnostic label
///
/// ## Returns
/// - `int` — `cond` (`1` if satisfied, `0` if falsified)
pub fn ab_prop_assert(mut p: AbProp, mut s: AbSuite, cond: int, label: str) -> int {
  if !p.shrinking {
    if cond { return 1 }
    p.shrinking = 1
    p.best_fail = p.fail_val
    if p.fail_val >= 0 {
      p.lo = 0
      p.hi = p.fail_val
    } else {
      p.lo = p.fail_val
      p.hi = 0
    }
    return 0
  }
  if !cond {
    p.best_fail = p.fail_val
    if p.fail_val >= 0 {
      p.hi = p.fail_val
    } else {
      p.lo = p.fail_val
    }
  } else {
    if p.fail_val >= 0 {
      p.lo = p.fail_val + 1
    } else {
      p.hi = p.fail_val - 1
    }
  }
  if p.shrink_steps >= 64 || p.lo >= p.hi {
    mut b = _ab_buf(128)
    _ab_add(b, label)
    _ab_add(b, ": property falsified (seed=")
    _ab_int(b, p.rng.seed)
    _ab_add(b, ", shrunk=")
    _ab_int(b, p.best_fail)
    _ab_byte(b, 41)
    _ab_fail(s, _ab_str(b))
  }
  return cond
}

// =========================================================================
// Mocks, Captures, and Cross-Method CallSequence
// =========================================================================

/// # Mock Call Sequence (`AbSeq`)
///
/// Ordered expectation sequence shared across multiple `AbMock` instances.
///
/// ## Fields
/// - `name: str` — sequence label for failure messages
/// - `steps_mock: i64_buf` — expected mock ID per step
/// - `steps_exp: i64_buf` — expected expectation index per step
/// - `len: int` — total registered steps (max `64`)
/// - `cursor: int` — index of next expected step
/// - `violated: int` — count of ordering violations
struct AbSeq {
  name: str,
  steps_mock: i64_buf,
  steps_exp: i64_buf,
  len: int,
  cursor: int,
  violated: int,
}

/// Creates a named cross-mock expectation sequence.
///
/// ## Params
/// - `name: str` — sequence display name
///
/// ## Returns
/// - `AbSeq` — initialized empty sequence tracker
pub fn ab_seq(name: str) -> AbSeq {
  return AbSeq {
    name: name,
    steps_mock: i64_buf(64),
    steps_exp: i64_buf(64),
    len: 0,
    cursor: 0,
    violated: 0,
  }
}

/// # Integer Mock (`AbMock`)
///
/// Lightweight integer mock supporting argument matchers, call counts, captures, and sequences.
///
/// ## Fields
/// - `id: int` — unique mock identifier for `AbSeq` matching
/// - `name: str` — mock name shown in verification failures
/// - `match_any: i64_buf` — per-expectation wildcard flag (`1` ignores `match_arg`)
/// - `match_arg: i64_buf` — expected integer argument per expectation
/// - `ret_val: i64_buf` — static return value per expectation
/// - `min_calls: i64_buf` — minimum allowed call count per expectation
/// - `max_calls: i64_buf` — maximum allowed call count per expectation
/// - `calls: i64_buf` — observed call count per expectation
/// - `seq_step: i64_buf` — bound `AbSeq` step index (`-1` if unsequenced)
/// - `n_exp: int` — registered expectation count (max `32`)
/// - `cap: i64_buf` — captured call arguments buffer
/// - `n_cap: int` — captured argument count (max `64`)
/// - `ret_seq: i64_buf` — sequential return queue overriding `ret_val`
/// - `ret_seq_len: int` — length of `ret_seq`
/// - `ret_seq_pos: int` — next cursor index in `ret_seq`
/// - `unexpected: int` — count of unmatched or over-limit calls
struct AbMock {
  id: int,
  name: str,
  match_any: i64_buf,
  match_arg: i64_buf,
  ret_val: i64_buf,
  min_calls: i64_buf,
  max_calls: i64_buf,
  calls: i64_buf,
  seq_step: i64_buf,
  n_exp: int,
  cap: i64_buf,
  n_cap: int,
  ret_seq: i64_buf,
  ret_seq_len: int,
  ret_seq_pos: int,
  unexpected: int,
}

/// Creates a named `AbMock` identified by `id` with capacity for up to `32` expectations and `64` captures.
///
/// ## Params
/// - `id: int` — mock identifier used in `AbSeq` ordering
/// - `name: str` — mock display name
///
/// ## Returns
/// - `AbMock` — freshly initialized mock object
pub fn ab_mock(id: int, name: str) -> AbMock {
  return AbMock {
    id: id,
    name: name,
    match_any: i64_buf(32),
    match_arg: i64_buf(32),
    ret_val: i64_buf(32),
    min_calls: i64_buf(32),
    max_calls: i64_buf(32),
    calls: i64_buf(32),
    seq_step: i64_buf(32),
    n_exp: 0,
    cap: i64_buf(64),
    n_cap: 0,
    ret_seq: i64_buf(32),
    ret_seq_len: 0,
    ret_seq_pos: 0,
    unexpected: 0,
  }
}

/// Adds an expectation matching exact `arg` between `min_c` and `max_c` times.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `arg: int` — exact argument to match
/// - `ret: int` — return value on match
/// - `min_c: int` — minimum expected call count
/// - `max_c: int` — maximum allowed call count
///
/// ## Returns
/// - `int` — expectation index in `0..31`
///
/// ## Errors
/// - `-1` — expectation table is full (`32` max)
pub fn ab_expect(mut m: AbMock, arg: int, ret: int, min_c: int, max_c: int) -> int {
  let idx = m.n_exp
  if idx >= 32 { return -1 }
  m.match_any[idx] = 0
  m.match_arg[idx] = arg
  m.ret_val[idx] = ret
  m.min_calls[idx] = min_c
  m.max_calls[idx] = max_c
  m.calls[idx] = 0
  m.seq_step[idx] = -1
  m.n_exp += 1
  return idx
}

/// Adds a wildcard expectation matching any argument between `min_c` and `max_c` times.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `ret: int` — return value on match
/// - `min_c: int` — minimum expected call count
/// - `max_c: int` — maximum allowed call count
///
/// ## Returns
/// - `int` — expectation index in `0..31`
///
/// ## Errors
/// - `-1` — expectation table is full (`32` max)
pub fn ab_expect_any(mut m: AbMock, ret: int, min_c: int, max_c: int) -> int {
  let idx = m.n_exp
  if idx >= 32 { return -1 }
  m.match_any[idx] = 1
  m.match_arg[idx] = 0
  m.ret_val[idx] = ret
  m.min_calls[idx] = min_c
  m.max_calls[idx] = max_c
  m.calls[idx] = 0
  m.seq_step[idx] = -1
  m.n_exp += 1
  return idx
}

/// Enqueues a single-use expectation on `m` tied to the next step of sequence `seq`.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `seq: AbSeq` — mutable expectation sequence
/// - `any: int` — non-zero matches any argument, `0` requires `arg`
/// - `arg: int` — expected argument when `any == 0`
/// - `ret: int` — return value on match
///
/// ## Returns
/// - `int` — expectation index in `0..31`
///
/// ## Errors
/// - `-1` — mock (`32`) or sequence (`64`) capacity reached
pub fn ab_expect_seq(mut m: AbMock, mut seq: AbSeq, any: int, arg: int, ret: int) -> int {
  let idx = m.n_exp
  if idx >= 32 || seq.len >= 64 { return -1 }
  let step_id = seq.len
  seq.steps_mock[step_id] = m.id
  seq.steps_exp[step_id] = idx
  seq.len += 1
  m.match_any[idx] = any
  m.match_arg[idx] = arg
  m.ret_val[idx] = ret
  m.min_calls[idx] = 1
  m.max_calls[idx] = 1
  m.calls[idx] = 0
  m.seq_step[idx] = step_id
  m.n_exp += 1
  return idx
}

/// Configures a sequential return list (`vals[0..count)`) consumed across matched calls on `m`.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `vals: i64_buf` — return values queue (clamped to max `32`)
/// - `count: int` — number of values to copy from `vals`
pub fn ab_returns_seq(mut m: AbMock, vals: i64_buf, count: int) {
  mut c = count
  if c > 32 { c = 32 }
  for i in irange(0, c) { m.ret_seq[i] = vals[i] }
  m.ret_seq_len = c
  m.ret_seq_pos = 0
}

/// Records a call with `arg` against `m`, captures `arg`, and returns the configured mock response.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `arg: int` — call argument
///
/// ## Returns
/// - `int` — configured `ret_seq` or `ret_val` response (`0` if call is unexpected)
pub fn ab_call(mut m: AbMock, arg: int) -> int {
  if m.n_cap < 64 {
    m.cap[m.n_cap] = arg
    m.n_cap += 1
  }
  for i in irange(0, m.n_exp) {
    let ok = m.match_any[i] || m.match_arg[i] == arg
    if ok && m.calls[i] < m.max_calls[i] {
      m.calls[i] += 1
      if m.ret_seq_pos < m.ret_seq_len {
        let rv = m.ret_seq[m.ret_seq_pos]
        m.ret_seq_pos += 1
        return rv
      }
      return m.ret_val[i]
    }
  }
  m.unexpected += 1
  return 0
}

/// Records a sequenced call with `arg` against `m` and validates ordering in `seq`.
///
/// ## Params
/// - `m: AbMock` — mutable mock object
/// - `seq: AbSeq` — mutable expectation sequence
/// - `arg: int` — call argument
///
/// ## Returns
/// - `int` — configured `ret_val` (`0` on mismatch or sequence violation)
pub fn ab_call_seq(mut m: AbMock, mut seq: AbSeq, arg: int) -> int {
  if m.n_cap < 64 {
    m.cap[m.n_cap] = arg
    m.n_cap += 1
  }
  for i in irange(0, m.n_exp) {
    let ok = m.match_any[i] || m.match_arg[i] == arg
    if ok && m.calls[i] < m.max_calls[i] {
      let st = m.seq_step[i]
      if st >= 0 {
        if seq.cursor >= seq.len || seq.steps_mock[seq.cursor] != m.id || seq.steps_exp[seq.cursor] != i {
          seq.violated += 1
          m.unexpected += 1
          return 0
        }
        seq.cursor += 1
      }
      m.calls[i] += 1
      return m.ret_val[i]
    }
  }
  m.unexpected += 1
  return 0
}

/// Returns the number of captured arguments recorded by `m`.
///
/// ## Params
/// - `m: AbMock` — mock object
///
/// ## Returns
/// - `int` — captured call count
pub fn ab_capture_count(m: AbMock) -> int { return m.n_cap }

/// Returns the captured argument at index `idx` from `m`.
///
/// ## Params
/// - `m: AbMock` — mock object
/// - `idx: int` — zero-based capture index
///
/// ## Returns
/// - `int` — captured integer argument
pub fn ab_capture_at(m: AbMock, idx: int) -> int { return m.cap[idx] }

/// Verifies no unexpected calls occurred on `m` and all minimum call counts were met.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `m: AbMock` — mock object to verify
///
/// ## Returns
/// - `int` — `1` if all expectations passed, `0` on failure
pub fn ab_verify_mock(mut s: AbSuite, m: AbMock) -> int {
  if m.unexpected > 0 {
    mut b = _ab_buf(96)
    _ab_add(b, "[mock] ")
    _ab_add(b, m.name)
    _ab_add(b, ": unexpected calls=")
    _ab_int(b, m.unexpected)
    _ab_fail(s, _ab_str(b))
    return 0
  }
  for i in irange(0, m.n_exp) {
    if m.calls[i] < m.min_calls[i] {
      mut b = _ab_buf(96)
      _ab_add(b, "[mock] ")
      _ab_add(b, m.name)
      _ab_add(b, ": exp#")
      _ab_int(b, i)
      _ab_add(b, " called ")
      _ab_int(b, m.calls[i])
      _ab_add(b, " < min ")
      _ab_int(b, m.min_calls[i])
      _ab_fail(s, _ab_str(b))
      return 0
    }
  }
  return 1
}

/// Verifies that expectation sequence `seq` completed in exact order without violations.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `seq: AbSeq` — expectation sequence to verify
///
/// ## Returns
/// - `int` — `1` if exact order matched and completed, `0` on failure
pub fn ab_verify_seq(mut s: AbSuite, seq: AbSeq) -> int {
  if seq.violated > 0 || seq.cursor != seq.len {
    mut b = _ab_buf(96)
    _ab_add(b, "[mock] sequence '")
    _ab_add(b, seq.name)
    _ab_add(b, "' mismatch: cursor=")
    _ab_int(b, seq.cursor)
    _ab_add(b, "/")
    _ab_int(b, seq.len)
    _ab_fail(s, _ab_str(b))
    return 0
  }
  return 1
}

// =========================================================================
// Virtual / Fake Clock
// =========================================================================

/// # Virtual Clock (`AbClock`)
///
/// Virtual millisecond clock for deterministic time-dependent tests.
///
/// ## Fields
/// - `now_ms: int` — current synthetic timestamp in milliseconds
struct AbClock { now_ms: int }

/// Creates a virtual clock initialized to `start_ms` milliseconds.
///
/// ## Params
/// - `start_ms: int` — initial timestamp in milliseconds
///
/// ## Returns
/// - `AbClock` — virtual clock handle
pub fn ab_clock(start_ms: int) -> AbClock { return AbClock { now_ms: start_ms } }

/// Returns the current virtual timestamp in milliseconds.
///
/// ## Params
/// - `c: AbClock` — virtual clock handle
///
/// ## Returns
/// - `int` — current timestamp in milliseconds
pub fn ab_clock_now(c: AbClock) -> int { return c.now_ms }

/// Advances virtual clock `c` by `delta_ms` milliseconds.
///
/// ## Params
/// - `c: AbClock` — mutable virtual clock
/// - `delta_ms: int` — elapsed duration in milliseconds
///
/// ## Returns
/// - `int` — updated timestamp in milliseconds
pub fn ab_clock_advance(mut c: AbClock, delta_ms: int) -> int {
  c.now_ms += delta_ms
  return c.now_ms
}

/// Sets virtual clock `c` directly to `ms` milliseconds.
///
/// ## Params
/// - `c: AbClock` — mutable virtual clock
/// - `ms: int` — new timestamp in milliseconds
pub fn ab_clock_set(mut c: AbClock, ms: int) { c.now_ms = ms }

// =========================================================================
// File Snapshots (.airbug/snapshots/<name>.snap)
// =========================================================================

fn _ab_ensure_dir(p: str) {
  if (io_stat(p, 1) & 61440) != 16384 {
    io_mkdir(p)
  }
}

/// Compares `actual` against `.airbug/snapshots/<name>.snap` (creates or updates when `AIRBUG_UPDATE_SNAPS=1`).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — snapshot file stem under `.airbug/snapshots/`
/// - `actual: str` — rendered output string to compare or record
///
/// ## Returns
/// - `int` — `1` if matched or updated, `0` on mismatch or missing baseline
pub fn ab_snap(mut s: AbSuite, name: str, actual: str) -> int {
  _ab_ensure_dir(".airbug")
  _ab_ensure_dir(".airbug/snapshots")
  mut pbuf = _ab_buf(len(name) + 32)
  _ab_add(pbuf, ".airbug/snapshots/")
  _ab_add(pbuf, name)
  _ab_add(pbuf, ".snap")
  let path = _ab_str(pbuf)

  if s.update_snaps || io_stat(path, 0) < 0 {
    if s.update_snaps {
      io_unlink(path)
      let fd = io_open(path, 5)
      if fd < 0 {
        _ab_fail(s, "[snapshot] cannot write snapshot")
        return 0
      }
      io_truncate(fd, 0)
      mut content = _ab_buf(len(actual))
      _ab_add(content, actual)
      mut pos = 0
      while pos < content.n {
        let w = io_write(fd, content.data, pos, content.n - pos)
        if w <= 0 { break }
        pos += w
      }
      io_close(fd)
      return 1
    }
    mut msg = _ab_buf(len(path) + 48)
    _ab_add(msg, "[snapshot] missing baseline: ")
    _ab_add(msg, path)
    _ab_fail(s, _ab_str(msg))
    return 0
  }

  let sz = io_stat(path, 0)
  if sz < 0 || sz > 1048576 {
    _ab_fail(s, "[snapshot] unreadable snapshot")
    return 0
  }
  let fd = io_open(path, 0)
  if fd < 0 {
    _ab_fail(s, "[snapshot] open failed")
    return 0
  }
  mut got_buf = u8_buf(sz + 1)
  mut n = 0
  while n <= sz {
    let r = io_read(fd, got_buf, n, sz + 1 - n)
    if r <= 0 { break }
    n += r
  }
  io_close(fd)
  let expected = io_string(got_buf, 0, n)
  if _ab_eq(actual, expected) { return 1 }
  mut msg = _ab_buf(128)
  _ab_add(msg, "[snapshot] mismatch for ")
  _ab_add(msg, name)
  _ab_fail(s, _ab_str(msg))
  return 0
}

// =========================================================================
// Built-in Micro-Benchmarks (airbug-bench style)
// =========================================================================

/// # Micro-Benchmark Runner (`AbBench`)
///
/// Per-benchmark timing, metadata, and IQR outlier-filtering state.
///
/// ## Fields
/// - `name: str` — benchmark identifier
/// - `iters: int` — iterations executed per sample
/// - `samples: int` — target number of timing samples (`3..100`)
/// - `idx: int` — current sample index (`-1` before first `ab_bench_next`)
/// - `t0: int` — monotonic start timestamp for active sample in nanoseconds
/// - `sample_ns: f64_buf` — per-operation durations in nanoseconds for each sample
/// - `params: str` — parameter column label (e.g. `"n=100"`)
/// - `cat: str` — logical benchmark category/group
/// - `is_base: int` — `1` if marked as baseline row for ratio columns
/// - `alloc_b: int` — bytes allocated per operation (`-1` if unset)
/// - `paused_ns: int` — paused setup time accumulated during active sample
/// - `pause_t0: int` — monotonic start timestamp of active pause (`0` if running)
/// - `outlier_mode: str` — IQR outlier policy (`"remove-upper"`, `"remove-lower"`, `"remove-all"`, etc.)
struct AbBench {
  name: str,
  iters: int,
  samples: int,
  idx: int,
  t0: int,
  sample_ns: f64_buf,
  params: str,
  cat: str,
  is_base: int,
  alloc_b: int,
  paused_ns: int,
  pause_t0: int,
  outlier_mode: str,
}

/// Optimization barrier preventing dead-code elimination of integer `x` in benchmarks.
///
/// ## Params
/// - `x: int` — value to observe as live
///
/// ## Returns
/// - `int` — unmodified `x`
pub fn ab_black_box(x: int) -> int {
  if clock_ns() < 0 { return 0 }
  return x
}

/// Optimization barrier preventing dead-code elimination of float `x` in benchmarks.
///
/// ## Params
/// - `x: num` — floating-point value to observe as live
///
/// ## Returns
/// - `num` — unmodified `x`
pub fn ab_black_box_f64(x: num) -> num {
  if clock_ns() < 0 { return 0.0 }
  return x
}

/// Creates a micro-benchmark runner for `name` with explicit `iters` per sample and `samples` (`3..100`).
///
/// ## Params
/// - `name: str` — benchmark label
/// - `iters: int` — operation iterations per sample (min `1`)
/// - `samples: int` — sample count (clamped to `3..100`)
///
/// ## Returns
/// - `AbBench` — configured benchmark runner
pub fn ab_bench_new(name: str, iters: int, samples: int) -> AbBench {
  mut it = iters
  if it < 1 { it = 1 }
  mut sm = samples
  if sm < 3 { sm = 3 }
  if sm > 100 { sm = 100 }
  mut om = io_env("AIRBUG_BENCH_OUTLIERS")
  if len(om) == 0 { om = "remove-upper" }
  return AbBench {
    name: name,
    iters: it,
    samples: sm,
    idx: -1,
    t0: 0,
    sample_ns: f64_buf(sm),
    params: "",
    cat: "",
    is_base: 0,
    alloc_b: -1,
    paused_ns: 0,
    pause_t0: 0,
    outlier_mode: om,
  }
}

/// Creates a benchmark runner targeting `target_ms` work per sample (respecting `AIRBUG_BENCH_RUNS`).
///
/// ## Params
/// - `name: str` — benchmark label
/// - `target_ms: int` — rough millisecond target per sample
/// - `samples: int` — default sample count when `AIRBUG_BENCH_RUNS` is unset
///
/// ## Returns
/// - `AbBench` — configured benchmark runner
pub fn ab_bench_auto(name: str, target_ms: int, samples: int) -> AbBench {
  mut sm = samples
  let env_runs = io_env("AIRBUG_BENCH_RUNS")
  if len(env_runs) > 0 {
    mut p = 0
    mut b = _ab_buf(len(env_runs))
    _ab_add(b, env_runs)
    for k in irange(0, b.n) {
      let c = b.data[k]
      if c >= 48 && c <= 57 { p = p * 10 + (c - 48) }
    }
    if p >= 3 { sm = p }
  }
  mut it = target_ms * 100
  if it < 1 { it = 1 }
  return ab_bench_new(name, it, sm)
}

/// Marks benchmark `b` as the baseline row for ratio comparisons.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
pub fn ab_bench_baseline(mut b: AbBench) { b.is_base = 1 }

/// Attaches parameter metadata string (e.g. `"n=100"`) to benchmark `b`.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
/// - `params: str` — formatted parameter descriptor
pub fn ab_bench_params(mut b: AbBench, params: str) { b.params = params }

/// Assigns a comparison group category name to benchmark `b`.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
/// - `cat: str` — group/category label
pub fn ab_bench_category(mut b: AbBench, cat: str) { b.cat = cat }

/// Records allocated bytes per iteration for BDN MemoryDiagnoser reporting.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
/// - `bytes_per_op: int` — measured allocation bytes per iteration
pub fn ab_bench_alloc(mut b: AbBench, bytes_per_op: int) { b.alloc_b = bytes_per_op }

/// Pauses elapsed timing for the active benchmark sample (for per-iteration setup).
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
pub fn ab_bench_pause(mut b: AbBench) {
  if b.pause_t0 == 0 { b.pause_t0 = clock_ns() }
}

/// Resumes elapsed timing after `ab_bench_pause`.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
pub fn ab_bench_resume(mut b: AbBench) {
  if b.pause_t0 > 0 {
    b.paused_ns += clock_ns() - b.pause_t0
    b.pause_t0 = 0
  }
}

/// Completes the previous sample and starts the next one.
///
/// ## Params
/// - `b: AbBench` — mutable benchmark runner
///
/// ## Returns
/// - `int` — `1` to run the next sample, `0` once all samples are collected
pub fn ab_bench_next(mut b: AbBench) -> int {
  let now = clock_ns()
  if b.idx >= 0 {
    mut elapsed = now - b.t0 - b.paused_ns
    if elapsed < 0 { elapsed = 0 }
    let dt = float(elapsed) / float(b.iters)
    b.sample_ns[b.idx] = dt
  }
  b.paused_ns = 0
  b.pause_t0 = 0
  b.idx += 1
  if b.idx >= b.samples { return 0 }
  b.t0 = clock_ns()
  return 1
}

/// Computes IQR-filtered benchmark statistics, checks regression threshold against `baseline_ns`, and emits `BENCH`.
///
/// ## Params
/// - `s: AbSuite` — mutable test/bench suite
/// - `b: AbBench` — completed benchmark runner
/// - `baseline_ns: num` — optional baseline latency in nanoseconds (`<= 0` disables gate)
/// - `threshold_pct: num` — allowed regression percentage above `baseline_ns`
///
/// ## Returns
/// - `int` — `1` if within regression gate, `0` if regression threshold exceeded
pub fn ab_bench_finish(mut s: AbSuite, mut b: AbBench, baseline_ns: num, threshold_pct: num) -> int {
  let n = b.samples
  for i in irange(0, n) {
    mut j = i
    while j > 0 && b.sample_ns[j - 1] > b.sample_ns[j] {
      let tmp = b.sample_ns[j - 1]
      b.sample_ns[j - 1] = b.sample_ns[j]
      b.sample_ns[j] = tmp
      j -= 1
    }
  }
  let raw_q1 = b.sample_ns[int(n / 4)]
  let raw_q3 = b.sample_ns[int((3 * n) / 4)]
  let iqr = raw_q3 - raw_q1
  let lo_f = raw_q1 - 1.5 * iqr
  let hi_f = raw_q3 + 1.5 * iqr
  let rm_up = _ab_eq(b.outlier_mode, "remove-upper")
  let rm_lo = _ab_eq(b.outlier_mode, "remove-lower")
  let rm_all = _ab_eq(b.outlier_mode, "remove-all")

  mut kept_buf = f64_buf(n)
  mut kept = 0
  for i in irange(0, n) {
    let v = b.sample_ns[i]
    mut drop = 0
    if rm_up && v > hi_f { drop = 1 }
    if rm_lo && v < lo_f { drop = 1 }
    if rm_all && (v < lo_f || v > hi_f) { drop = 1 }
    if !drop {
      kept_buf[kept] = v
      kept += 1
    }
  }
  mut n_out = n - kept
  if kept < 3 {
    for i in irange(0, n) { kept_buf[i] = b.sample_ns[i] }
    kept = n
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
  mut ops_s = 0.0
  if med_ns > 0.0 { ops_s = 1000000000.0 / med_ns }

  mut ok = 1
  if baseline_ns > 0.0 {
    let ratio_pct = ((med_ns - baseline_ns) / baseline_ns) * 100.0
    if ratio_pct > threshold_pct {
      ok = 0
      mut msg = _ab_buf(128)
      _ab_add(msg, "bench regression '")
      _ab_add(msg, b.name)
      _ab_add(msg, "': ")
      _ab_f64(msg, med_ns)
      _ab_add(msg, "ns > baseline ")
      _ab_f64(msg, baseline_ns)
      _ab_add(msg, "ns")
      _ab_fail(s, _ab_str(msg))
    }
  }

  mut out = _ab_buf(320)
  _ab_add(out, "@@AIRBUG|BENCH|")
  _ab_add_safe(out, s.name); _ab_byte(out, 124)
  _ab_add_safe(out, b.name); _ab_byte(out, 124)
  _ab_f64(out, med_ns); _ab_byte(out, 124)
  _ab_f64(out, min_ns); _ab_byte(out, 124)
  _ab_f64(out, max_ns); _ab_byte(out, 124)
  _ab_f64(out, mean_ns); _ab_byte(out, 124)
  _ab_f64(out, sd_ns); _ab_byte(out, 124)
  _ab_f64(out, ops_s); _ab_byte(out, 124)
  _ab_f64(out, err_ns); _ab_byte(out, 124)
  _ab_f64(out, q1_ns); _ab_byte(out, 124)
  _ab_f64(out, q3_ns); _ab_byte(out, 124)
  _ab_f64(out, p95_ns); _ab_byte(out, 124)
  _ab_f64(out, p99_ns); _ab_byte(out, 124)
  _ab_int(out, b.is_base); _ab_byte(out, 124)
  _ab_int(out, kept); _ab_byte(out, 124)
  _ab_int(out, n_out); _ab_byte(out, 124)
  _ab_int(out, b.alloc_b); _ab_byte(out, 124)
  _ab_add_safe(out, b.params); _ab_byte(out, 124)
  _ab_add_safe(out, b.cat)
  _ab_emit(out)
  return ok
}

// =========================================================================
// OpenTelemetry (Logs, Metrics, Distributed Tracing Spans)
// =========================================================================

fn _ab_hex_id(a: int, b: int, n_chars: int) -> str {
  mut buf = _ab_buf(n_chars + 2)
  mut x = a ^ 7239842318472391
  mut y = b ^ 3984723984723917
  for i in irange(0, n_chars) {
    let shift = (i * 4) & 60
    mut d = 0
    if i < 16 { d = (x >> shift) & 15 } else { d = (y >> shift) & 15 }
    if i == 0 && d == 0 { d = 1 }
    if d < 10 {
      _ab_byte(buf, 48 + d)
    } else {
      _ab_byte(buf, 87 + d)
    }
    x = x ^ (x << 13)
    y = y ^ (y >> 7)
  }
  return _ab_str(buf)
}

/// Emits a structured OpenTelemetry log record (`INFO`, `WARN`, `ERROR`, ...) for the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `level: str` — log severity string
/// - `msg: str` — log message body
pub fn ab_log(mut s: AbSuite, level: str, msg: str) {
  if s.silent { return 0 }
  mut out = _ab_buf(160)
  _ab_add(out, "@@AIRBUG|LOG|")
  _ab_add_safe(out, s.name); _ab_byte(out, 124)
  _ab_add_safe(out, s.cur_name); _ab_byte(out, 124)
  _ab_add_safe(out, level); _ab_byte(out, 124)
  _ab_int(out, io_now_ms()); _ab_byte(out, 124)
  _ab_add_safe(out, msg)
  _ab_emit(out)
  return 1
}

/// Emits an OpenTelemetry scalar metric point (`name`, `val`, `unit`) for the active test.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — metric name
/// - `val: num` — numeric gauge/measurement value
/// - `unit: str` — unit suffix (e.g. `"ms"`, `"bytes"`)
pub fn ab_metric(mut s: AbSuite, name: str, val: num, unit: str) {
  if s.silent { return 0 }
  mut out = _ab_buf(160)
  _ab_add(out, "@@AIRBUG|METRIC|")
  _ab_add_safe(out, s.name); _ab_byte(out, 124)
  _ab_add_safe(out, s.cur_name); _ab_byte(out, 124)
  _ab_add_safe(out, name); _ab_byte(out, 124)
  _ab_f64(out, val); _ab_byte(out, 124)
  _ab_add_safe(out, unit); _ab_byte(out, 124)
  _ab_int(out, io_now_ms())
  _ab_emit(out)
  return 1
}

/// # OpenTelemetry Span (`AbSpan`)
///
/// Active OpenTelemetry trace span carrying 128-bit `trace_id`, 64-bit `span_id`, and start timestamps.
///
/// ## Fields
/// - `name: str` — span operation name
/// - `trace_id: str` — 32-char hex W3C trace ID
/// - `span_id: str` — 16-char hex span ID
/// - `t0_epoch: int` — wall-clock start timestamp in nanoseconds
/// - `t0_mono: int` — monotonic start timestamp in nanoseconds
struct AbSpan {
  name: str,
  trace_id: str,
  span_id: str,
  t0_epoch: int,
  t0_mono: int,
}

/// Starts a distributed trace span `name` and captures epoch/monotonic start timestamps.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — span operation name
///
/// ## Returns
/// - `AbSpan` — newly started span handle
pub fn ab_span_start(mut s: AbSuite, name: str) -> AbSpan {
  let ms = io_now_ms()
  let mono = clock_ns()
  let ser = io_serial()
  let tr = _ab_hex_id(ms ^ mono, ser * 2654435761 + mono, 32)
  let sp = _ab_hex_id(mono ^ (ser * 11400714819323198485), ms, 16)
  return AbSpan {
    name: name,
    trace_id: tr,
    span_id: sp,
    t0_epoch: ms * 1000000,
    t0_mono: mono,
  }
}

/// Ends trace span `sp` with status `ok` (`1=OK`, `0=ERROR`) and emits an OTEL span event.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `sp: AbSpan` — active span handle
/// - `ok: int` — `1` for OK status, `0` for ERROR status
pub fn ab_span_end(mut s: AbSuite, sp: AbSpan, ok: int) {
  if s.silent { return 0 }
  mut dt = clock_ns() - sp.t0_mono
  if dt < 1 { dt = 1 }
  let t1_epoch = sp.t0_epoch + dt
  mut st = 1
  if !ok { st = 2 }
  mut out = _ab_buf(192)
  _ab_add(out, "@@AIRBUG|SPAN|")
  _ab_add_safe(out, s.name); _ab_byte(out, 124)
  _ab_add_safe(out, s.cur_name); _ab_byte(out, 124)
  _ab_add_safe(out, sp.trace_id); _ab_byte(out, 124)
  _ab_add_safe(out, sp.span_id); _ab_byte(out, 124)
  _ab_add(out, ""); _ab_byte(out, 124)
  _ab_add_safe(out, sp.name); _ab_byte(out, 124)
  _ab_int(out, sp.t0_epoch); _ab_byte(out, 124)
  _ab_int(out, t1_epoch); _ab_byte(out, 124)
  _ab_int(out, st)
  _ab_emit(out)
  return 1
}

fn _ab_upper_key(name: str) -> str {
  let n = len(name)
  if n <= 0 { return "" }
  mut src = u8_buf(n)
  u8_write_str(src, 0, name)
  mut out = _ab_buf(n + 4)
  for i in irange(0, n) {
    let ch = src[i]
    if ch >= 97 && ch <= 122 {
      _ab_byte(out, ch - 32)
    } else {
      if (ch >= 65 && ch <= 90) || (ch >= 48 && ch <= 57) {
        _ab_byte(out, ch)
      } else {
        _ab_byte(out, 95)
      }
    }
  }
  return _ab_str(out)
}

fn _ab_container_env(name: str, suffix: str) -> str {
  mut b = _ab_buf(64)
  _ab_add(b, "AIRBUG_CONTAINER_")
  _ab_add(b, _ab_upper_key(name))
  _ab_add(b, suffix)
  return io_env(_ab_str(b))
}

/// Returns host address of started testcontainer `name` (defaults to `"127.0.0.1"`).
///
/// ## Params
/// - `name: str` — container key
///
/// ## Returns
/// - `str` — container host address
pub fn ab_container_host(name: str) -> str {
  let v = _ab_container_env(name, "_HOST")
  if len(v) > 0 { return v }
  return "127.0.0.1"
}

/// Returns `host:port` endpoint string of started testcontainer `name`.
///
/// ## Params
/// - `name: str` — container key
///
/// ## Returns
/// - `str` — endpoint address string
pub fn ab_container_addr(name: str) -> str {
  return _ab_container_env(name, "_ADDR")
}

/// Returns container runtime ID of started testcontainer `name`.
///
/// ## Params
/// - `name: str` — container key
///
/// ## Returns
/// - `str` — container runtime identifier
pub fn ab_container_id(name: str) -> str {
  return _ab_container_env(name, "_ID")
}

/// Returns mapped host port integer of started testcontainer `name` (or `0` if unset).
///
/// ## Params
/// - `name: str` — container key
///
/// ## Returns
/// - `int` — parsed TCP/UDP host port (`0` when unset)
pub fn ab_container_port(name: str) -> int {
  let v = _ab_container_env(name, "_PORT")
  let vl = len(v)
  if vl <= 0 { return 0 }
  mut vb = u8_buf(vl)
  u8_write_str(vb, 0, v)
  mut val = 0
  for i in irange(0, vl) {
    let ch = vb[i]
    if ch >= 48 && ch <= 57 {
      val = val * 10 + (ch - 48)
    }
  }
  return val
}

// =========================================================================
// Codegen Testing Helpers (compile-check, compile-run, compile-fail, snap)
// =========================================================================

fn _ab_codegen_dir() -> str {
  let rd = io_env("AIRBUG_RUN_DIR")
  if len(rd) > 0 { return rd }
  return "/tmp"
}

fn _ab_codegen_rush_bin() -> str {
  let rb = io_env("AIRBUG_RUSH_BIN")
  if len(rb) > 0 { return rb }
  return "/Users/themoretheless/Documents/Sources/rush/build/rush"
}

fn _ab_arg(mut b: _AbBuf, s: str) {
  _ab_add(b, s)
  _ab_byte(b, 0)
}

fn _ab_read_all(path: str) -> str {
  let sz = io_stat(path, 0)
  if sz <= 0 { return "" }
  mut cap = sz
  if cap > 1048576 { cap = 1048576 }
  let fd = io_open(path, 0)
  if fd < 0 { return "" }
  mut buf = u8_buf(cap + 1)
  mut n = 0
  while n < cap {
    let r = io_read(fd, buf, n, cap - n)
    if r <= 0 { break }
    n += r
  }
  io_close(fd)
  if n <= 0 { return "" }
  return io_string(buf, 0, n)
}

fn _ab_codegen_exec(code: str, check_only: int, out_log_path: str) -> int {
  let dir = _ab_codegen_dir()
  _ab_ensure_dir(dir)
  let seq = io_serial()
  mut sp = _ab_buf(len(dir) + 32)
  _ab_add(sp, dir); _ab_add(sp, "/cg_"); _ab_int(sp, seq); _ab_add(sp, ".r")
  let src_path = _ab_str(sp)

  io_unlink(src_path)
  let sfd = io_open(src_path, 5)
  if sfd < 0 { return -2 }
  io_truncate(sfd, 0)
  mut cb = _ab_buf(len(code) + 4)
  _ab_add(cb, code)
  mut pos = 0
  while pos < cb.n {
    let w = io_write(sfd, cb.data, pos, cb.n - pos)
    if w <= 0 { break }
    pos += w
  }
  io_close(sfd)

  mut argv = _ab_buf(256)
  _ab_arg(argv, _ab_codegen_rush_bin())
  _ab_arg(argv, "--io")
  if check_only { _ab_arg(argv, "--check") }
  _ab_arg(argv, src_path)

  io_unlink(out_log_path)
  let lfd = io_open(out_log_path, 5)
  if lfd < 0 {
    io_unlink(src_path)
    return -3
  }
  io_truncate(lfd, 0)
  let rc = io_run(argv.data, argv.n, lfd, lfd)
  io_close(lfd)
  io_unlink(src_path)
  return rc
}

/// Verifies that Rush source snippet `code` compiles cleanly (`--check`).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — test assertion label
/// - `code: str` — Rush source snippet to check
///
/// ## Returns
/// - `int` — `1` if compilation succeeded, `0` on failure
pub fn ab_codegen_check(mut s: AbSuite, label: str, code: str) -> int {
  let dir = _ab_codegen_dir()
  mut lp = _ab_buf(len(dir) + 32)
  _ab_add(lp, dir); _ab_add(lp, "/cg_chk_"); _ab_int(lp, io_serial()); _ab_add(lp, ".log")
  let log_p = _ab_str(lp)
  let rc = _ab_codegen_exec(code, 1, log_p)
  let out = _ab_read_all(log_p)
  io_unlink(log_p)
  if rc == 0 { return 1 }
  mut msg = _ab_buf(len(label) + len(out) + 48)
  _ab_add(msg, label)
  _ab_add(msg, ": compile check failed (exit ")
  _ab_int(msg, rc)
  _ab_add(msg, "): ")
  _ab_add_safe(msg, out)
  _ab_fail(s, _ab_str(msg))
  return 0
}

/// Compiles and runs Rush source snippet `code`, asserting `expected_out` appears in output.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — test assertion label
/// - `code: str` — Rush source snippet to execute
/// - `expected_out: str` — substring required in stdout/stderr (empty skips match)
///
/// ## Returns
/// - `int` — `1` on clean run and output match, `0` on failure
pub fn ab_codegen_run(mut s: AbSuite, label: str, code: str, expected_out: str) -> int {
  let dir = _ab_codegen_dir()
  mut lp = _ab_buf(len(dir) + 32)
  _ab_add(lp, dir); _ab_add(lp, "/cg_run_"); _ab_int(lp, io_serial()); _ab_add(lp, ".log")
  let log_p = _ab_str(lp)
  let rc = _ab_codegen_exec(code, 0, log_p)
  let out = _ab_read_all(log_p)
  io_unlink(log_p)
  if rc != 0 {
    mut msg = _ab_buf(len(label) + len(out) + 48)
    _ab_add(msg, label)
    _ab_add(msg, ": compile/run failed (exit ")
    _ab_int(msg, rc)
    _ab_add(msg, "): ")
    _ab_add_safe(msg, out)
    _ab_fail(s, _ab_str(msg))
    return 0
  }
  if len(expected_out) > 0 && !_ab_has(out, expected_out) {
    mut msg = _ab_buf(len(label) + len(expected_out) + len(out) + 48)
    _ab_add(msg, label)
    _ab_add(msg, ": output missing ")
    _ab_add_safe(msg, expected_out)
    _ab_add(msg, ", got ")
    _ab_add_safe(msg, out)
    _ab_fail(s, _ab_str(msg))
    return 0
  }
  return 1
}

/// Compiles Rush snippet `code` and asserts compilation fails with error containing `expected_err`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `label: str` — test assertion label
/// - `code: str` — invalid Rush source snippet
/// - `expected_err: str` — substring expected in compiler diagnostics
///
/// ## Returns
/// - `int` — `1` if compilation failed as expected, `0` otherwise
pub fn ab_codegen_fail(mut s: AbSuite, label: str, code: str, expected_err: str) -> int {
  let dir = _ab_codegen_dir()
  mut lp = _ab_buf(len(dir) + 32)
  _ab_add(lp, dir); _ab_add(lp, "/cg_fail_"); _ab_int(lp, io_serial()); _ab_add(lp, ".log")
  let log_p = _ab_str(lp)
  let rc = _ab_codegen_exec(code, 1, log_p)
  let out = _ab_read_all(log_p)
  io_unlink(log_p)
  if rc == 0 {
    mut msg = _ab_buf(len(label) + 48)
    _ab_add(msg, label)
    _ab_add(msg, ": expected compile failure, but succeeded")
    _ab_fail(s, _ab_str(msg))
    return 0
  }
  if len(expected_err) > 0 && !_ab_has(out, expected_err) {
    mut msg = _ab_buf(len(label) + len(expected_err) + len(out) + 48)
    _ab_add(msg, label)
    _ab_add(msg, ": compile error missing ")
    _ab_add_safe(msg, expected_err)
    _ab_add(msg, ", got ")
    _ab_add_safe(msg, out)
    _ab_fail(s, _ab_str(msg))
    return 0
  }
  return 1
}

/// Snapshot-tests generated Rush `code` and verifies it compiles cleanly (`ab_snap` + `ab_codegen_check`).
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `name: str` — snapshot name
/// - `code: str` — generated Rush source code
///
/// ## Returns
/// - `int` — `1` iff both snapshot comparison and `--check` succeeded
pub fn ab_codegen_snap(mut s: AbSuite, name: str, code: str) -> int {
  let snap_ok = ab_snap(s, name, code)
  let chk_ok = ab_codegen_check(s, name, code)
  return snap_ok && chk_ok
}

// =========================================================================
// Fluent Assertions (ab_that, ab_that_f, ab_that_str, ab_that_bool)
// =========================================================================

fn _ab_starts(hay: str, pre: str) -> int {
  let pl = len(pre)
  if pl == 0 { return 1 }
  let hl = len(hay)
  if hl < pl { return 0 }
  mut b = u8_buf(hl)
  u8_write_str(b, 0, hay)
  return u8_eq(b, 0, pl, pre)
}

fn _ab_ends(hay: str, suf: str) -> int {
  let sl = len(suf)
  if sl == 0 { return 1 }
  let hl = len(hay)
  if hl < sl { return 0 }
  mut b = u8_buf(hl)
  u8_write_str(b, 0, hay)
  return u8_eq(b, hl - sl, sl, suf)
}

fn _ab_is_blank(s: str) -> int {
  let n = len(s)
  if n == 0 { return 1 }
  mut b = u8_buf(n)
  u8_write_str(b, 0, s)
  mut i = 0
  while i < n {
    if b[i] > 32 { return 0 }
    i += 1
  }
  return 1
}

fn _ab_eq_icase(a: str, b: str) -> int {
  let n = len(a)
  if n != len(b) { return 0 }
  if n == 0 { return 1 }
  mut ba = u8_buf(n)
  mut bb = u8_buf(n)
  u8_write_str(ba, 0, a)
  u8_write_str(bb, 0, b)
  mut i = 0
  while i < n {
    mut ca = ba[i]
    mut cb = bb[i]
    if ca >= 65 && ca <= 90 { ca += 32 }
    if cb >= 65 && cb <= 90 { cb += 32 }
    if ca != cb { return 0 }
    i += 1
  }
  return 1
}

fn _ab_is_ascii(s: str) -> int {
  let n = len(s)
  if n == 0 { return 1 }
  mut b = u8_buf(n)
  u8_write_str(b, 0, s)
  mut i = 0
  while i < n {
    if b[i] >= 128 { return 0 }
    i += 1
  }
  return 1
}

fn _ab_is_digits(s: str) -> int {
  let n = len(s)
  if n <= 0 { return 0 }
  mut b = u8_buf(n)
  u8_write_str(b, 0, s)
  mut i = 0
  while i < n {
    if b[i] < 48 || b[i] > 57 { return 0 }
    i += 1
  }
  return 1
}

/// # Fluent Assertion Builder (`AbAssert<T>`)
///
/// Chainable fluent assertion wrapper carrying test failure state and diagnostics.
///
/// ## Fields
/// - `sname: str` — owning suite name
/// - `tname: str` — active test name
/// - `silent: int` — suppresses `@@AIRBUG|FAIL` when non-zero
/// - `fhandle: atomic_i64` — atomic failure flag synced back to `AbSuite`
/// - `val: T` — subject value under assertion
/// - `label: str` — display field label
/// - `reason: str` — optional `because` diagnostic suffix
struct AbAssert<T> {
  sname: str,
  tname: str,
  silent: int,
  fhandle: atomic_i64,
  val: T,
  label: str,
  reason: str,
}

fn _ab_fluent_fail(sname: str, tname: str, silent: int, fhandle: atomic_i64, reason: str, msg: str) {
  atomic_store(fhandle, 1)
  if !silent {
    mut out = _ab_buf(160)
    _ab_add(out, "@@AIRBUG|FAIL|")
    _ab_add_safe(out, sname)
    _ab_byte(out, 124)
    _ab_add_safe(out, tname)
    _ab_byte(out, 124)
    _ab_add_safe(out, msg)
    if len(reason) > 0 {
      _ab_add(out, " because ")
      _ab_add_safe(out, reason)
    }
    _ab_emit(out)
  }
}

fn _ab_fl_next<T>(a: AbAssert<T>) -> AbAssert<T> {
  return AbAssert {
    sname: a.sname,
    tname: a.tname,
    silent: a.silent,
    fhandle: a.fhandle,
    val: a.val,
    label: a.label,
    reason: a.reason,
  }
}

fn _ab_fl_fail<T>(a: AbAssert<T>, msg: str) {
  _ab_fluent_fail(a.sname, a.tname, a.silent, a.fhandle, a.reason, msg)
}

fn _ab_fl_int_msg(label: str, op: str, got: int, want: int) -> str {
  mut b = _ab_buf(96)
  _ab_add(b, label)
  _ab_add(b, ": got ")
  _ab_int(b, got)
  _ab_add(b, ", ")
  _ab_add(b, op)
  _ab_int(b, want)
  return _ab_str(b)
}

fn _ab_fl_lbl_msg(label: str, reason: str) -> str {
  mut b = _ab_buf(96)
  _ab_add(b, label)
  _ab_add(b, ": ")
  _ab_add(b, reason)
  return _ab_str(b)
}

/// Starts a fluent `|` assertion chain for `val` within suite `s`.
///
/// ## Params
/// - `s: AbSuite` — mutable test suite
/// - `val: T` — value under test
///
/// ## Returns
/// - `AbAssert<T>` — fluent assertion chain handle
///
/// ## Example
/// ```rush
/// assert(s, 42) | named("answer") | because("expected count") | positive | equal(42)
/// ```
pub fn assert<T>(mut s: AbSuite, val: T) -> AbAssert<T> {
  return AbAssert { sname: s.name, tname: s.cur_name, silent: s.silent, fhandle: s.fhandle, val: val, label: "value", reason: "" }
}

/// Sets a human-readable field label shown in assertion failure output.
///
/// ## Params
/// - `a: AbAssert<T>` — fluent assertion handle
/// - `lbl: str` — field label string
///
/// ## Returns
/// - `AbAssert<T>` — updated assertion handle
pub fn named<T>(a: AbAssert<T>, lbl: str) -> AbAssert<T> {
  return AbAssert { sname: a.sname, tname: a.tname, silent: a.silent, fhandle: a.fhandle, val: a.val, label: lbl, reason: a.reason }
}

/// Attaches a `because <reason>` explanation appended when any subsequent check fails.
///
/// ## Params
/// - `a: AbAssert<T>` — fluent assertion handle
/// - `r: str` — human-readable failure rationale
///
/// ## Returns
/// - `AbAssert<T>` — updated assertion handle
pub fn because<T>(a: AbAssert<T>, r: str) -> AbAssert<T> {
  return AbAssert { sname: a.sname, tname: a.tname, silent: a.silent, fhandle: a.fhandle, val: a.val, label: a.label, reason: r }
}

/// Asserts that `val == want`. For `str` content comparison, use `equal_string`.
///
/// ## Params
/// - `a: AbAssert<T>` — fluent assertion handle
/// - `want: T` — expected value
///
/// ## Returns
/// - `AbAssert<T>` — chained assertion handle
pub fn equal<T>(a: AbAssert<T>, want: T) -> AbAssert<T> {
  if !(a.val == want) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "equality mismatch")) }
  return _ab_fl_next(a)
}

/// Asserts that `val != bad`. For `str` content comparison, use `not_equal_string`.
///
/// ## Params
/// - `a: AbAssert<T>` — fluent assertion handle
/// - `bad: T` — disallowed value
///
/// ## Returns
/// - `AbAssert<T>` — chained assertion handle
pub fn not_equal<T>(a: AbAssert<T>, bad: T) -> AbAssert<T> {
  if a.val == bad { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "forbidden value")) }
  return _ab_fl_next(a)
}

/// Asserts that `val > lo`.
pub fn greater_than<T>(a: AbAssert<T>, lo: T) -> AbAssert<T> {
  if !(a.val > lo) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected >")) }
  return _ab_fl_next(a)
}

/// Asserts that `val >= lo`.
pub fn greater_or_equal<T>(a: AbAssert<T>, lo: T) -> AbAssert<T> {
  if !(a.val >= lo) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected >=")) }
  return _ab_fl_next(a)
}

/// Asserts that `val < hi`.
pub fn less_than<T>(a: AbAssert<T>, hi: T) -> AbAssert<T> {
  if !(a.val < hi) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected <")) }
  return _ab_fl_next(a)
}

/// Asserts that `val <= hi`.
pub fn less_or_equal<T>(a: AbAssert<T>, hi: T) -> AbAssert<T> {
  if !(a.val <= hi) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected <=")) }
  return _ab_fl_next(a)
}

/// Asserts that `lo <= val && val <= hi` (inclusive range).
pub fn between<T>(a: AbAssert<T>, lo: T, hi: T) -> AbAssert<T> {
  if !(a.val >= lo && a.val <= hi) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "out of range")) }
  return _ab_fl_next(a)
}

/// Asserts that `val` is outside the inclusive range `[lo, hi]`.
pub fn not_between<T>(a: AbAssert<T>, lo: T, hi: T) -> AbAssert<T> {
  if a.val >= lo && a.val <= hi { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected outside range")) }
  return _ab_fl_next(a)
}

/// Asserts that `lo < val && val < hi` (strictly inside exclusive range).
pub fn between_exclusive<T>(a: AbAssert<T>, lo: T, hi: T) -> AbAssert<T> {
  if !(a.val > lo && a.val < hi) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected strictly inside range")) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is strictly positive (`> 0`).
pub fn positive(a: AbAssert<int>) -> AbAssert<int> {
  if a.val <= 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want > ", a.val, 0)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is strictly negative (`< 0`).
pub fn negative(a: AbAssert<int>) -> AbAssert<int> {
  if a.val >= 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want < ", a.val, 0)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is `>= 0`.
pub fn non_negative(a: AbAssert<int>) -> AbAssert<int> {
  if a.val < 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want >= ", a.val, 0)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is `<= 0`.
pub fn non_positive(a: AbAssert<int>) -> AbAssert<int> {
  if a.val > 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want <= ", a.val, 0)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer equals `0`.
pub fn zero(a: AbAssert<int>) -> AbAssert<int> {
  if a.val != 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want ", a.val, 0)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is not `0`.
pub fn non_zero(a: AbAssert<int>) -> AbAssert<int> {
  if a.val == 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected non-zero")) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is even (`val % 2 == 0`).
pub fn even(a: AbAssert<int>) -> AbAssert<int> {
  if a.val % 2 != 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected even")) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is odd (`val % 2 != 0`).
pub fn odd(a: AbAssert<int>) -> AbAssert<int> {
  if a.val % 2 == 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected odd")) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is divisible by non-zero divisor `d`.
pub fn divisible_by(a: AbAssert<int>, d: int) -> AbAssert<int> {
  if d == 0 || a.val % d != 0 { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "not divisible by ", a.val, d)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer is within `tol` of `want` (`|val - want| <= tol`).
pub fn close_to(a: AbAssert<int>, want: int, tol: int) -> AbAssert<int> {
  mut d = a.val - want
  if d < 0 { d = -d }
  if d > tol { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "not close to ", a.val, want)) }
  return _ab_fl_next(a)
}

/// Asserts that an integer matches either `x1` or `x2`.
pub fn one_of(a: AbAssert<int>, x1: int, x2: int) -> AbAssert<int> {
  if a.val != x1 && a.val != x2 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "not in allowed set")) }
  return _ab_fl_next(a)
}

/// Asserts that an integer matches one of `x1`, `x2`, or `x3`.
pub fn one_of_three(a: AbAssert<int>, x1: int, x2: int, x3: int) -> AbAssert<int> {
  if a.val != x1 && a.val != x2 && a.val != x3 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "not in allowed set")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is within `tol` of `want`.
pub fn approximately(a: AbAssert<num>, want: num, tol: num) -> AbAssert<num> {
  mut d = a.val - want
  if d < 0.0 { d = -d }
  if d > tol { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "approx mismatch")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number differs from `want` by more than `tol`.
pub fn not_approximately(a: AbAssert<num>, want: num, tol: num) -> AbAssert<num> {
  mut d = a.val - want
  if d < 0.0 { d = -d }
  if d <= tol { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "unexpectedly close")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is finite (neither NaN nor +/-Inf).
pub fn finite(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val - a.val == 0.0) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected finite")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is IEEE NaN.
pub fn is_nan(a: AbAssert<num>) -> AbAssert<num> {
  if a.val == a.val { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected NaN")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is not NaN.
pub fn not_nan(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val == a.val) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "unexpected NaN")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is +/-infinity.
pub fn is_infinite(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val == a.val) || (a.val - a.val == 0.0) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected infinite")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is strictly positive (`> 0.0`).
pub fn positive_number(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val > 0.0) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected positive")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number is strictly negative (`< 0.0`).
pub fn negative_number(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val < 0.0) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected negative")) }
  return _ab_fl_next(a)
}

/// Asserts that a floating-point number equals `0.0`.
pub fn zero_number(a: AbAssert<num>) -> AbAssert<num> {
  if !(a.val == 0.0) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected 0.0")) }
  return _ab_fl_next(a)
}

/// Asserts byte-for-byte equality with `want`.
pub fn equal_string(a: AbAssert<str>, want: str) -> AbAssert<str> {
  if !_ab_eq(a.val, want) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "string mismatch")) }
  return _ab_fl_next(a)
}

/// Asserts byte-for-byte inequality with `bad`.
pub fn not_equal_string(a: AbAssert<str>, bad: str) -> AbAssert<str> {
  if _ab_eq(a.val, bad) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "forbidden string")) }
  return _ab_fl_next(a)
}

/// Asserts ASCII case-insensitive string equality with `want`.
pub fn equal_ignore_case(a: AbAssert<str>, want: str) -> AbAssert<str> {
  if !_ab_eq_icase(a.val, want) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "case-insensitive mismatch")) }
  return _ab_fl_next(a)
}

/// Asserts that the string contains `needle`.
pub fn contain(a: AbAssert<str>, needle: str) -> AbAssert<str> {
  if !_ab_has(a.val, needle) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "missing substring")) }
  return _ab_fl_next(a)
}

/// Asserts that the string does not contain `needle`.
pub fn not_contain(a: AbAssert<str>, needle: str) -> AbAssert<str> {
  if _ab_has(a.val, needle) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "unexpected substring")) }
  return _ab_fl_next(a)
}

/// Asserts that the string starts with prefix `pre`.
pub fn start_with(a: AbAssert<str>, pre: str) -> AbAssert<str> {
  if !_ab_starts(a.val, pre) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "missing prefix")) }
  return _ab_fl_next(a)
}

/// Asserts that the string does not start with prefix `pre`.
pub fn not_start_with(a: AbAssert<str>, pre: str) -> AbAssert<str> {
  if _ab_starts(a.val, pre) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "unexpected prefix")) }
  return _ab_fl_next(a)
}

/// Asserts that the string ends with suffix `suf`.
pub fn end_with(a: AbAssert<str>, suf: str) -> AbAssert<str> {
  if !_ab_ends(a.val, suf) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "missing suffix")) }
  return _ab_fl_next(a)
}

/// Asserts that the string does not end with suffix `suf`.
pub fn not_end_with(a: AbAssert<str>, suf: str) -> AbAssert<str> {
  if _ab_ends(a.val, suf) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "unexpected suffix")) }
  return _ab_fl_next(a)
}

/// Asserts that string length is zero.
pub fn empty(a: AbAssert<str>) -> AbAssert<str> {
  if len(a.val) != 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected empty")) }
  return _ab_fl_next(a)
}

/// Asserts that string length is greater than zero.
pub fn not_empty(a: AbAssert<str>) -> AbAssert<str> {
  if len(a.val) <= 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected non-empty")) }
  return _ab_fl_next(a)
}

/// Asserts that string is empty or contains only whitespace bytes (`<= 32`).
pub fn blank(a: AbAssert<str>) -> AbAssert<str> {
  if !_ab_is_blank(a.val) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected blank")) }
  return _ab_fl_next(a)
}

/// Asserts that string contains at least one non-whitespace byte (`> 32`).
pub fn not_blank(a: AbAssert<str>) -> AbAssert<str> {
  if _ab_is_blank(a.val) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected non-blank")) }
  return _ab_fl_next(a)
}

/// Asserts that all bytes in the string are 7-bit ASCII (`< 128`).
pub fn ascii_only(a: AbAssert<str>) -> AbAssert<str> {
  if !_ab_is_ascii(a.val) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected ASCII")) }
  return _ab_fl_next(a)
}

/// Asserts that the string is non-empty and contains only ASCII digits `'0'..'9'`.
pub fn digits_only(a: AbAssert<str>) -> AbAssert<str> {
  if !_ab_is_digits(a.val) { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected digits only")) }
  return _ab_fl_next(a)
}

/// Asserts that `len(val) == want_len`.
pub fn length_equal(a: AbAssert<str>, want_len: int) -> AbAssert<str> {
  if len(a.val) != want_len { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want len ", len(a.val), want_len)) }
  return _ab_fl_next(a)
}

/// Asserts that `len(val) > n`.
pub fn length_greater_than(a: AbAssert<str>, n: int) -> AbAssert<str> {
  if len(a.val) <= n { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want len > ", len(a.val), n)) }
  return _ab_fl_next(a)
}

/// Asserts that `len(val) < n`.
pub fn length_less_than(a: AbAssert<str>, n: int) -> AbAssert<str> {
  if len(a.val) >= n { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "want len < ", len(a.val), n)) }
  return _ab_fl_next(a)
}

/// Asserts that `lo <= len(val) && len(val) <= hi`.
pub fn length_between(a: AbAssert<str>, lo: int, hi: int) -> AbAssert<str> {
  let n = len(a.val)
  if n < lo || n > hi { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "length out of range")) }
  return _ab_fl_next(a)
}

/// Asserts that boolean `int` flag is truthy (`!= 0`).
pub fn be_true(a: AbAssert<int>) -> AbAssert<int> {
  if a.val == 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected true")) }
  return _ab_fl_next(a)
}

/// Asserts that boolean `int` flag is falsy (`== 0`).
pub fn be_false(a: AbAssert<int>) -> AbAssert<int> {
  if a.val != 0 { _ab_fl_fail(a, _ab_fl_lbl_msg(a.label, "expected false")) }
  return _ab_fl_next(a)
}

/// Starts a fluent assertion chain on elapsed microseconds since `t0_ns` (`clock_ns()`).
pub fn assert_elapsed(mut s: AbSuite, t0_ns: int) -> AbAssert<int> {
  let us = int((clock_ns() - t0_ns) / 1000)
  return AbAssert { sname: s.name, tname: s.cur_name, silent: s.silent, fhandle: s.fhandle, val: us, label: "elapsed_us", reason: "" }
}

/// Asserts that elapsed microseconds in `assert_elapsed` are `<= limit_us`.
pub fn faster_than_us(a: AbAssert<int>, limit_us: int) -> AbAssert<int> {
  if a.val > limit_us { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "exceeded us limit ", a.val, limit_us)) }
  return _ab_fl_next(a)
}

/// Asserts that elapsed time in `assert_elapsed` is `<= limit_ms` milliseconds.
pub fn faster_than_ms(a: AbAssert<int>, limit_ms: int) -> AbAssert<int> {
  let limit_us = limit_ms * 1000
  if a.val > limit_us { _ab_fl_fail(a, _ab_fl_int_msg(a.label, "exceeded ms limit us ", a.val, limit_us)) }
  return _ab_fl_next(a)
}

/// Asserts element-wise equality of two `i64_buf` slices of length `n`.
pub fn assert_i64_sequence_equal(mut s: AbSuite, a: i64_buf, b: i64_buf, n: int, label: str) {
  mut i = 0
  while i < n {
    if a[i] != b[i] {
      _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_int_msg(label, "mismatch vs ", a[i], b[i]))
      return
    }
    i += 1
  }
}

/// Asserts that `buf[0..n)` contains at least one element equal to `target`.
pub fn assert_i64_contain(mut s: AbSuite, buf: i64_buf, n: int, target: int, label: str) {
  mut i = 0
  while i < n {
    if buf[i] == target { return }
    i += 1
  }
  _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_lbl_msg(label, "missing element"))
}

/// Asserts that `buf[0..n)` does not contain `forbidden`.
pub fn assert_i64_not_contain(mut s: AbSuite, buf: i64_buf, n: int, forbidden: int, label: str) {
  mut i = 0
  while i < n {
    if buf[i] == forbidden {
      _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_int_msg(label, "forbidden element ", buf[i], forbidden))
      return
    }
    i += 1
  }
}

/// Asserts that `buf[0..n)` is sorted in non-decreasing order.
pub fn assert_i64_sorted_ascending(mut s: AbSuite, buf: i64_buf, n: int, label: str) {
  mut i = 1
  while i < n {
    if buf[i - 1] > buf[i] {
      _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_lbl_msg(label, "not sorted ascending"))
      return
    }
    i += 1
  }
}

/// Asserts that `buf[0..n)` is sorted in non-increasing order.
pub fn assert_i64_sorted_descending(mut s: AbSuite, buf: i64_buf, n: int, label: str) {
  mut i = 1
  while i < n {
    if buf[i - 1] < buf[i] {
      _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_lbl_msg(label, "not sorted descending"))
      return
    }
    i += 1
  }
}

/// Asserts that every element in `buf[0..n)` is strictly positive (`> 0`).
pub fn assert_i64_all_positive(mut s: AbSuite, buf: i64_buf, n: int, label: str) {
  mut i = 0
  while i < n {
    if buf[i] <= 0 {
      _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_int_msg(label, "non-positive element ", buf[i], 0))
      return
    }
    i += 1
  }
}

/// Asserts that the sum of `buf[0..n)` equals `want`.
pub fn assert_i64_sum_equal(mut s: AbSuite, buf: i64_buf, n: int, want: int, label: str) {
  mut acc = 0
  mut i = 0
  while i < n {
    acc += buf[i]
    i += 1
  }
  if acc != want {
    _ab_fluent_fail(s.name, s.cur_name, s.silent, s.fhandle, "", _ab_fl_int_msg(label, "want sum ", acc, want))
  }
}
