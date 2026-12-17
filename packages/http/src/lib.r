use math

// http — Ultra-Fast, Zero-Allocation Pooled HTTP/HTTPS Client & Factory in Pure Rush 0.1.0
//
// Combines the strongest design patterns from C#, Go, and Rust:
//   - C# `IHttpClientFactory` + `SocketsHttpHandler`:
//       * Shared `HttpClientFactory` pool & shared `SSL_CTX` across named `HttpClient`s (no socket exhaustion)
//       * `PooledConnectionLifetime` rotation (DNS refresh behind load balancers)
//       * `PooledConnectionIdleTimeout` eviction + explicit idle reaper
//       * `MaxConnectionsPerServer` backpressure without blocking kqueue threads
//       * `Microsoft.Extensions.Resilience`-style Circuit Breaker (Closed -> Open -> Half-Open)
//         & exponential backoff retry with jitter on idempotent methods + 429/502/503/504
//   - Go `net/http.Transport` + `fasthttp`:
//       * LIFO hot-socket reuse (keeps TCP cwnd warm & avoids idle expiry)
//       * Transparent stale keep-alive retry (1 free redial if pooled socket closed mid-idle)
//       * Reusable `HttpExchange` request/response buffers + header table (zero steady-state allocs)
//   - Rust `hyper` / `httparse`:
//       * NEON SIMD `\r\n\r\n` & header-line framing, zero-copy response body & header slices
//       * In-place `Transfer-Encoding: chunked` decoder via SIMD `memmove` (`buf_copy`)
//       * Zero-copy interoperability directly into `json` / `yaml` from `ex.resp_buf`

// ---------------------------------------------------------------------------
// 1. Constants, Methods & Error Codes
// ---------------------------------------------------------------------------

pub fn http_method_get() -> int { return 1 }
pub fn http_method_post() -> int { return 2 }
pub fn http_method_put() -> int { return 3 }
pub fn http_method_delete() -> int { return 4 }
pub fn http_method_head() -> int { return 5 }
pub fn http_method_patch() -> int { return 6 }

pub fn http_ok() -> int { return 0 }
pub fn http_err_dial() -> int { return -101 }
pub fn http_err_write() -> int { return -102 }
pub fn http_err_read() -> int { return -103 }
pub fn http_err_timeout() -> int { return -104 }
pub fn http_err_proto() -> int { return -105 }
pub fn http_err_cap() -> int { return -106 }
pub fn http_err_circuit_open() -> int { return -107 }
pub fn http_err_tls() -> int { return -108 }
pub fn http_err_pool_busy() -> int { return -109 }
pub fn http_err_cancelled() -> int { return -110 }
pub fn http_err_rate_limited() -> int { return -111 }
pub fn http_err_bulkhead() -> int { return -112 }

pub fn http_cancel_none() -> int { return 0 }
pub fn http_cancel_manual() -> int { return 1 }
pub fn http_cancel_timeout() -> int { return 2 }
pub fn http_cancel_byte_budget() -> int { return 3 }
pub fn http_cancel_attempt_budget() -> int { return 4 }

pub fn http_backoff_constant() -> int { return 0 }
pub fn http_backoff_linear() -> int { return 1 }
pub fn http_backoff_exponential() -> int { return 2 }

pub fn http_jitter_none() -> int { return 0 }
pub fn http_jitter_full() -> int { return 1 }
pub fn http_jitter_equal() -> int { return 2 }
pub fn http_jitter_decorrelated() -> int { return 3 }

fn http_jitter_rand(seed: int) -> int {
    mut x = seed
    if x == 0 { x = 88172645463325252 }
    x = x ^ (x << 13)
    x = x ^ (x >> 7)
    x = x ^ (x << 17)
    if x < 0 { x = 0 - x }
    return x
}

pub fn http_compute_retry_delay_ms(
    mode: int,
    jitter: int,
    base_ms: int,
    max_ms: int,
    attempt_idx: int,
    prev_delay_ms: int,
    rand_seed: int
) -> int {
    if base_ms <= 0 { return 0 }
    mut cap = max_ms
    if cap <= 0 { cap = base_ms }

    mut raw = base_ms
    if mode == 1 {
        raw = base_ms * (attempt_idx + 1)
    } else if mode == 2 {
        mut sh = attempt_idx
        if sh > 20 { sh = 20 }
        raw = base_ms << sh
    }
    if raw > cap || raw < 0 { raw = cap }

    let r = http_jitter_rand(rand_seed + attempt_idx * 1000003)
    if jitter == 0 { return raw }
    if jitter == 1 {
        if raw <= 1 { return raw }
        return r % (raw + 1)
    }
    if jitter == 2 {
        let half = raw / 2
        let span = raw - half
        if span <= 0 { return half }
        return half + (r % (span + 1))
    }
    // Decorrelated jitter: random in [base_ms, prev * 3], clamped by max_ms
    mut p = prev_delay_ms
    if p < base_ms { p = base_ms }
    mut hi = p * 3
    if hi > cap { hi = cap }
    if hi <= base_ms { return hi }
    return base_ms + (r % (hi - base_ms + 1))
}

pub fn http_is_idempotent(method: int) -> int {
    if method == 1 || method == 3 || method == 4 || method == 5 { return 1 }
    return 0
}

// ---------------------------------------------------------------------------
// 2. Low-Level NEON / SWAR HTTP Framing & ASCII Helpers
// ---------------------------------------------------------------------------

fn http_write_crlf(mut b: u8_buf, p: int) -> int {
    b[p] = 13
    b[p + 1] = 10
    return p + 2
}

// NEON SIMD scan for "\r\n\r\n" inside buf[start..total]. Returns index of first '\r' or -1.
pub fn http_find_crlfcrlf(buf: u8_buf, start: int, total: int) -> int {
    if total - start < 4 { return -1 }
    mut p = start
    let lim = total - 3
    while p < lim {
        let hit = u8_find_byte(buf, p, lim, 13)
        if hit < 0 { return -1 }
        if u8_le(buf, hit, 4) == 168626701 {
            return hit
        }
        p = hit + 1
    }
    return -1
}

// NEON SIMD scan for "\r\n" inside buf[start..total]. Returns index of '\r' or -1.
fn http_find_crlf(buf: u8_buf, start: int, total: int) -> int {
    if total - start < 2 { return -1 }
    mut p = start
    let lim = total - 1
    while p < lim {
        let hit = u8_find_byte(buf, p, lim, 13)
        if hit < 0 { return -1 }
        if buf[hit + 1] == 10 { return hit }
        p = hit + 1
    }
    return -1
}

// Zero-alloc ASCII case-insensitive equality against lowercase target string.
fn http_ascii_eq_ci(buf: u8_buf, off: int, n: int, lower_target: str) -> int {
    let tlen = len(lower_target)
    if n != tlen { return 0 }
    if u8_eq(buf, off, n, lower_target) != 0 { return 1 }
    // Lowercase into stack-sized check using a small tmp? Wait: compare byte-by-byte without alloc!
    // Wait: we don't have str[i], so use a 64-byte stack-like scratch OR check upper/lower pairs in caller's scratch.
    return 0
}

fn http_ascii_eq_ci_buf(a: u8_buf, aoff: int, alen: int, mut scratch: u8_buf, target: str) -> int {
    let tlen = len(target)
    if alen != tlen { return 0 }
    if u8_eq(a, aoff, alen, target) != 0 { return 1 }
    if tlen > len(scratch) { return 0 }
    mut i = 0
    while i < alen {
        mut c = a[aoff + i]
        if c >= 65 && c <= 90 { c += 32 }
        scratch[i] = c
        i += 1
    }
    return u8_eq(scratch, 0, alen, target)
}

fn http_ascii_contains_ci_buf(a: u8_buf, aoff: int, alen: int, mut scratch: u8_buf, needle: str) -> int {
    let nlen = len(needle)
    if alen < nlen { return 0 }
    if alen > len(scratch) { return 0 }
    mut i = 0
    while i < alen {
        mut c = a[aoff + i]
        if c >= 65 && c <= 90 { c += 32 }
        scratch[i] = c
        i += 1
    }
    if u8_find(scratch, 0, alen, needle) >= 0 { return 1 }
    return 0
}

fn http_parse_uint(buf: u8_buf, off: int, n: int) -> int {
    if n <= 0 { return -1 }
    mut acc = 0
    mut i = 0
    while i < n {
        let d = buf[off + i] - 48
        if d < 0 || d > 9 { return -1 }
        acc = acc * 10 + d
        i += 1
    }
    return acc
}

fn http_parse_hex_line(buf: u8_buf, off: int, n: int) -> int {
    if n <= 0 { return -1 }
    mut acc = 0
    mut got = 0
    mut i = 0
    while i < n {
        let c = buf[off + i]
        if c == 59 || c == 32 || c == 9 { break } // chunk extension `;...` or OWS
        mut d = -1
        if c >= 48 && c <= 57 { d = c - 48 }
        else if c >= 65 && c <= 70 { d = c - 55 }
        else if c >= 97 && c <= 102 { d = c - 87 }
        if d < 0 { return -1 }
        acc = (acc << 4) + d
        got += 1
        i += 1
    }
    if got == 0 { return -1 }
    return acc
}

fn http_parse_status(buf: u8_buf, limit: int) -> int {
    let sp = u8_find_byte(buf, 0, limit, 32)
    if sp < 0 || sp + 4 > limit { return -1 }
    let d0 = buf[sp + 1] - 48
    let d1 = buf[sp + 2] - 48
    let d2 = buf[sp + 3] - 48
    if d0 < 0 || d0 > 9 || d1 < 0 || d1 > 9 || d2 < 0 || d2 > 9 { return -1 }
    return d0 * 100 + d1 * 10 + d2
}

pub fn http_hash_endpoint(host: str, port: int, is_tls: int) -> int {
    let hlen = len(host)
    mut kb = u8_buf(hlen + 16)
    let nw = u8_write_str(kb, 0, host)
    kb[nw] = 58
    let np = u8_write_int(kb, nw + 1, port)
    let p = nw + 1 + np
    kb[p] = 58
    kb[p + 1] = 48 + (is_tls & 1)
    let crc = u8_crc32c(kb, 0, p + 2, 0)
    return (crc << 16) + ((port & 65535))
}

// ---------------------------------------------------------------------------
// 2b. Zero-Alloc `HttpCts` & Read-Only `HttpToken` (Instant io_shutdown, link2, Budgets, TryReset)
// ---------------------------------------------------------------------------

struct HttpCts {
    active_flag: atomic_i64,    // 0 = inert no_cts fast-path, 1 = active CTS
    state: atomic_i64,          // 0=none, 1=manual, 2=timeout, 3=byte_budget, 4=attempt_budget
    deadline_ns: atomic_i64,    // 0=none, else monotonic clock_ns deadline
    byte_budget: atomic_i64,    // 0=unlimited
    used_bytes: atomic_i64,
    attempt_budget: atomic_i64, // 0=unlimited
    used_attempts: atomic_i64,
    fd_mu: Mutex<i64_buf>,      // 16-slot active socket table (-1 = empty)
    has_p1: atomic_i64,
    has_p2: atomic_i64,
    has_native: atomic_i64,
    native_ct: CancelToken,
    p1: HttpCts,
    p2: HttpCts
}

struct HttpToken {
    cts: HttpCts
}

fn http_cts_make_internal(active: int) -> HttpCts {
    mut fds = i64_buf(16)
    mut i = 0
    while i < 16 { fds[i] = -1; i += 1 }
    return HttpCts {
        active_flag: atomic_i64(active),
        state: atomic_i64(0),
        deadline_ns: atomic_i64(0),
        byte_budget: atomic_i64(0),
        used_bytes: atomic_i64(0),
        attempt_budget: atomic_i64(0),
        used_attempts: atomic_i64(0),
        fd_mu: mutex(fds),
        has_p1: atomic_i64(0),
        has_p2: atomic_i64(0),
        has_native: atomic_i64(0),
        native_ct: cancel_token(0)
    }
}

pub fn http_cts_new() -> HttpCts {
    return http_cts_make_internal(1)
}

pub fn http_cts_new_timeout(ms: int) -> HttpCts {
    mut fds = i64_buf(16)
    mut i = 0
    while i < 16 { fds[i] = -1; i += 1 }
    mut st = 0
    mut dl = 0
    if ms <= 0 {
        st = 2
    } else {
        dl = clock_ns() + ms * 1000000
    }
    return HttpCts {
        active_flag: atomic_i64(1),
        state: atomic_i64(st),
        deadline_ns: atomic_i64(dl),
        byte_budget: atomic_i64(0),
        used_bytes: atomic_i64(0),
        attempt_budget: atomic_i64(0),
        used_attempts: atomic_i64(0),
        fd_mu: mutex(fds),
        has_p1: atomic_i64(0),
        has_p2: atomic_i64(0),
        has_native: atomic_i64(0),
        native_ct: cancel_token(0)
    }
}

pub fn http_cts_cancel_after(cts: HttpCts, ms: int) -> int {
    if atomic_load(cts.active_flag) == 0 { return 0 }
    if ms <= 0 {
        http_cts_cancel_with_reason(cts, 2)
        return 1
    }
    atomic_store(cts.deadline_ns, clock_ns() + ms * 1000000)
    return 0
}

pub fn http_cts_set_byte_budget(cts: HttpCts, max_bytes: int) -> int {
    mut cap = max_bytes
    if cap < 0 { cap = 0 }
    atomic_store(cts.byte_budget, cap)
    return 0
}

pub fn http_cts_set_attempt_budget(cts: HttpCts, max_attempts: int) -> int {
    mut cap = max_attempts
    if cap < 0 { cap = 0 }
    atomic_store(cts.attempt_budget, cap)
    return 0
}

pub fn http_cts_link(mut child: HttpCts, mut p1: HttpCts) -> int {
    child.p1 = p1
    atomic_store(child.has_p1, 1)
    return 0
}

pub fn http_cts_link2(mut child: HttpCts, mut p1: HttpCts, mut p2: HttpCts) -> int {
    child.p1 = p1
    child.p2 = p2
    atomic_store(child.has_p1, 1)
    atomic_store(child.has_p2, 1)
    return 0
}

pub fn http_cts_link_native(mut cts: HttpCts, mut nct: CancelToken) -> int {
    cts.native_ct = nct
    atomic_store(cts.has_native, 1)
    return 0
}

pub fn http_cts_token(mut cts: HttpCts) -> HttpToken {
    return HttpToken { cts: cts }
}

fn http_cts_shutdown_fds(cts: HttpCts) -> int {
    if atomic_load(cts.active_flag) == 0 { return 0 }
    return cts.fd_mu.lock(fds => {
        mut i = 0
        while i < 16 {
            let fd = fds[i]
            if fd >= 0 {
                let _rc = io_shutdown(fd, 2)
                fds[i] = -1
            }
            i += 1
        }
        0
    })
}

fn http_cts_cancel_with_reason(cts: HttpCts, reason: int) -> int {
    if atomic_load(cts.active_flag) == 0 { return 0 }
    let _sw = atomic_cas(cts.state, 0, reason)
    http_cts_shutdown_fds(cts)
    return 1
}

pub fn http_cts_cancel(cts: HttpCts) -> int {
    return http_cts_cancel_with_reason(cts, 1)
}

fn http_cts_reason_depth(cts: HttpCts, depth: int) -> int {
    if depth > 8 || atomic_load(cts.active_flag) == 0 { return 0 }
    let st = atomic_load(cts.state)
    if st != 0 { return st }

    let dl = atomic_load(cts.deadline_ns)
    if dl > 0 && clock_ns() >= dl {
        http_cts_cancel_with_reason(cts, 2)
        return 2
    }

    let bb = atomic_load(cts.byte_budget)
    if bb > 0 && atomic_load(cts.used_bytes) > bb {
        http_cts_cancel_with_reason(cts, 3)
        return 3
    }

    let ab = atomic_load(cts.attempt_budget)
    if ab > 0 && atomic_load(cts.used_attempts) > ab {
        http_cts_cancel_with_reason(cts, 4)
        return 4
    }

    if atomic_load(cts.has_native) != 0 && cts.native_ct.cancel_check() {
        http_cts_cancel_with_reason(cts, 1)
        return 1
    }

    if atomic_load(cts.has_p1) != 0 {
        let r1 = http_cts_reason_depth(cts.p1, depth + 1)
        if r1 != 0 { return r1 }
    }
    if atomic_load(cts.has_p2) != 0 {
        let r2 = http_cts_reason_depth(cts.p2, depth + 1)
        if r2 != 0 { return r2 }
    }
    return 0
}

pub fn http_cts_reason(cts: HttpCts) -> int {
    return http_cts_reason_depth(cts, 0)
}

pub fn http_cts_is_cancelled(cts: HttpCts) -> int {
    if http_cts_reason_depth(cts, 0) != 0 { return 1 }
    return 0
}

fn http_cts_attach_fd_depth(cts: HttpCts, fd: int, depth: int) -> int {
    if fd < 0 || depth > 4 || atomic_load(cts.active_flag) == 0 { return 0 }
    let r = http_cts_reason_depth(cts, 0)
    if r != 0 {
        let _rc = io_shutdown(fd, 2)
        return r
    }
    cts.fd_mu.lock(fds => {
        mut i = 0
        while i < 16 {
            if fds[i] < 0 {
                fds[i] = fd
                break
            }
            i += 1
        }
        0
    })
    let r2 = http_cts_reason_depth(cts, 0)
    if r2 != 0 {
        http_cts_shutdown_fds(cts)
        return r2
    }
    if atomic_load(cts.has_p1) != 0 {
        let rc1 = http_cts_attach_fd_depth(cts.p1, fd, depth + 1)
        if rc1 != 0 { return rc1 }
    }
    if atomic_load(cts.has_p2) != 0 {
        let rc2 = http_cts_attach_fd_depth(cts.p2, fd, depth + 1)
        if rc2 != 0 { return rc2 }
    }
    return 0
}

fn http_cts_detach_fd_depth(cts: HttpCts, fd: int, depth: int) -> int {
    if fd < 0 || depth > 4 || atomic_load(cts.active_flag) == 0 { return 0 }
    cts.fd_mu.lock(fds => {
        mut i = 0
        while i < 16 {
            if fds[i] == fd { fds[i] = -1 }
            i += 1
        }
        0
    })
    if atomic_load(cts.has_p1) != 0 { http_cts_detach_fd_depth(cts.p1, fd, depth + 1) }
    if atomic_load(cts.has_p2) != 0 { http_cts_detach_fd_depth(cts.p2, fd, depth + 1) }
    return 0
}

fn http_cts_charge_bytes_depth(cts: HttpCts, n: int, depth: int) -> int {
    if n <= 0 || depth > 4 || atomic_load(cts.active_flag) == 0 { return 0 }
    let prev = atomic_add(cts.used_bytes, n)
    let bb = atomic_load(cts.byte_budget)
    if bb > 0 && prev + n > bb {
        http_cts_cancel_with_reason(cts, 3)
        return 3
    }
    if atomic_load(cts.has_p1) != 0 {
        let r1 = http_cts_charge_bytes_depth(cts.p1, n, depth + 1)
        if r1 != 0 { return r1 }
    }
    if atomic_load(cts.has_p2) != 0 {
        let r2 = http_cts_charge_bytes_depth(cts.p2, n, depth + 1)
        if r2 != 0 { return r2 }
    }
    return 0
}

fn http_cts_charge_attempt_depth(cts: HttpCts, depth: int) -> int {
    if depth > 4 || atomic_load(cts.active_flag) == 0 { return 0 }
    let prev = atomic_add(cts.used_attempts, 1)
    let ab = atomic_load(cts.attempt_budget)
    if ab > 0 && prev + 1 > ab {
        http_cts_cancel_with_reason(cts, 4)
        return 4
    }
    if atomic_load(cts.has_p1) != 0 {
        let r1 = http_cts_charge_attempt_depth(cts.p1, depth + 1)
        if r1 != 0 { return r1 }
    }
    if atomic_load(cts.has_p2) != 0 {
        let r2 = http_cts_charge_attempt_depth(cts.p2, depth + 1)
        if r2 != 0 { return r2 }
    }
    return 0
}

pub fn http_cts_try_reset(cts: HttpCts) -> int {
    if atomic_load(cts.active_flag) == 0 { return 0 }
    let busy = cts.fd_mu.lock(fds => {
        mut b = 0
        mut i = 0
        while i < 16 {
            if fds[i] >= 0 { b = 1; break }
            i += 1
        }
        b
    })
    if busy != 0 { return 0 }
    atomic_store(cts.state, 0)
    atomic_store(cts.deadline_ns, 0)
    atomic_store(cts.used_bytes, 0)
    atomic_store(cts.used_attempts, 0)
    atomic_store(cts.has_p1, 0)
    atomic_store(cts.has_p2, 0)
    atomic_store(cts.has_native, 0)
    return 1
}

pub fn http_cts_used_bytes(cts: HttpCts) -> int { return atomic_load(cts.used_bytes) }
pub fn http_cts_used_attempts(cts: HttpCts) -> int { return atomic_load(cts.used_attempts) }

pub fn http_tok_is_cancelled(tok: HttpToken) -> int { return http_cts_is_cancelled(tok.cts) }
pub fn http_tok_reason(tok: HttpToken) -> int { return http_cts_reason_depth(tok.cts, 0) }
pub fn http_tok_used_bytes(tok: HttpToken) -> int { return atomic_load(tok.cts.used_bytes) }
pub fn http_tok_used_attempts(tok: HttpToken) -> int { return atomic_load(tok.cts.used_attempts) }

// ---------------------------------------------------------------------------
// 3. Zero-Allocation Reusable `HttpExchange` (`fasthttp` + `ArrayPool` style)
// ---------------------------------------------------------------------------

struct HttpExchange {
    req_buf: u8_buf,
    resp_buf: u8_buf,
    custom_hdrs: u8_buf,
    ci_scratch: u8_buf,
    hdr_noff: i64_buf,
    hdr_nlen: i64_buf,
    hdr_voff: i64_buf,
    hdr_vlen: i64_buf,
    // meta[0]=status, meta[1]=err, meta[2]=body_off, meta[3]=body_len,
    // meta[4]=hdr_count, meta[5]=custom_hdr_len, meta[6]=was_reused,
    // meta[7]=attempts, meta[8]=latency_ns, meta[9]=server_close,
    // meta[10]=total_read, meta[11]=content_length, meta[12]=is_chunked,
    // meta[13]=retry_after_ms, meta[14]=req_body_off, meta[15]=req_body_len,
    // meta[16]=hedged_win, meta[17]=fallback_used, meta[18]=last_delay_ms,
    // meta[19]=cancel_reason, meta[20]=attempt_deadline_ns
    meta: i64_buf,
    lease_tmp: i64_buf,
    exec_tmp: i64_buf,
    rel_tmp: i64_buf,
    no_ct: CancelToken,
    no_cts: HttpCts,
    req_cap: int,
    resp_cap: int,
    custom_hdr_cap: int,
    max_hdrs: int
}

pub fn http_exchange_new(req_cap: int, resp_cap: int, max_hdrs: int) -> HttpExchange {
    return HttpExchange {
        req_buf: u8_buf(req_cap),
        resp_buf: u8_buf(resp_cap),
        custom_hdrs: u8_buf(4096),
        ci_scratch: u8_buf(256),
        hdr_noff: i64_buf(max_hdrs),
        hdr_nlen: i64_buf(max_hdrs),
        hdr_voff: i64_buf(max_hdrs),
        hdr_vlen: i64_buf(max_hdrs),
        meta: i64_buf(24),
        lease_tmp: i64_buf(8),
        exec_tmp: i64_buf(4),
        rel_tmp: i64_buf(8),
        no_ct: cancel_token(0),
        no_cts: http_cts_make_internal(0),
        req_cap: req_cap,
        resp_cap: resp_cap,
        custom_hdr_cap: 4096,
        max_hdrs: max_hdrs
    }
}

pub fn http_exchange_reset(mut ex: HttpExchange) -> int {
    ex.meta[0] = 0
    ex.meta[1] = 0
    ex.meta[2] = 0
    ex.meta[3] = 0
    ex.meta[4] = 0
    ex.meta[6] = 0
    ex.meta[7] = 0
    ex.meta[8] = 0
    ex.meta[9] = 0
    ex.meta[10] = 0
    ex.meta[11] = -1
    ex.meta[12] = 0
    ex.meta[13] = -1
    ex.meta[16] = 0
    ex.meta[17] = 0
    ex.meta[18] = 0
    ex.meta[19] = 0
    ex.meta[20] = 0
    return 0
}

pub fn http_req_clear_headers(mut ex: HttpExchange) -> int {
    ex.meta[5] = 0
    return 0
}

pub fn http_req_add_header(mut ex: HttpExchange, name: str, val: str) -> int {
    let nlen = len(name)
    let vlen = len(val)
    let p = ex.meta[5]
    if p + nlen + vlen + 4 > ex.custom_hdr_cap { return -106 }
    let w1 = u8_write_str(ex.custom_hdrs, p, name)
    ex.custom_hdrs[p + w1] = 58
    ex.custom_hdrs[p + w1 + 1] = 32
    let w2 = u8_write_str(ex.custom_hdrs, p + w1 + 2, val)
    ex.meta[5] = http_write_crlf(ex.custom_hdrs, p + w1 + 2 + w2)
    return 0
}

pub fn http_resp_status(ex: HttpExchange) -> int { return ex.meta[0] }
pub fn http_resp_err(ex: HttpExchange) -> int { return ex.meta[1] }
pub fn http_resp_body_off(ex: HttpExchange) -> int { return ex.meta[2] }
pub fn http_resp_body_len(ex: HttpExchange) -> int { return ex.meta[3] }
pub fn http_resp_header_count(ex: HttpExchange) -> int { return ex.meta[4] }
pub fn http_resp_was_reused(ex: HttpExchange) -> int { return ex.meta[6] }
pub fn http_resp_attempts(ex: HttpExchange) -> int { return ex.meta[7] }
pub fn http_resp_latency_ns(ex: HttpExchange) -> int { return ex.meta[8] }
pub fn http_resp_retry_after_ms(ex: HttpExchange) -> int { return ex.meta[13] }
pub fn http_resp_hedged_win(ex: HttpExchange) -> int { return ex.meta[16] }
pub fn http_resp_fallback_used(ex: HttpExchange) -> int { return ex.meta[17] }
pub fn http_resp_cancel_reason(ex: HttpExchange) -> int { return ex.meta[19] }

pub fn http_resp_body_eq(ex: HttpExchange, target: str) -> int {
    return u8_eq(ex.resp_buf, ex.meta[2], ex.meta[3], target)
}

pub fn http_resp_body_copy(ex: HttpExchange, mut dst: u8_buf, dst_off: int) -> int {
    let blen = ex.meta[3]
    if blen <= 0 { return 0 }
    return buf_copy(dst, dst_off, ex.resp_buf, ex.meta[2], blen)
}

pub fn http_resp_body_str(ex: HttpExchange) -> str {
    let blen = ex.meta[3]
    if blen <= 0 { return "" }
    return str_from_u8(ex.resp_buf, ex.meta[2], blen)
}

pub fn http_resp_header_find(mut ex: HttpExchange, lower_name: str) -> int {
    let cnt = ex.meta[4]
    mut i = 0
    while i < cnt {
        if http_ascii_eq_ci_buf(ex.resp_buf, ex.hdr_noff[i], ex.hdr_nlen[i], ex.ci_scratch, lower_name) != 0 {
            return i
        }
        i += 1
    }
    return -1
}

pub fn http_resp_header_val_eq(ex: HttpExchange, hdr_idx: int, val: str) -> int {
    if hdr_idx < 0 || hdr_idx >= ex.meta[4] { return 0 }
    return u8_eq(ex.resp_buf, ex.hdr_voff[hdr_idx], ex.hdr_vlen[hdr_idx], val)
}

pub fn http_resp_header_copy(ex: HttpExchange, hdr_idx: int, mut dst: u8_buf, dst_off: int) -> int {
    if hdr_idx < 0 || hdr_idx >= ex.meta[4] { return 0 }
    let n = ex.hdr_vlen[hdr_idx]
    if n <= 0 { return 0 }
    return buf_copy(dst, dst_off, ex.resp_buf, ex.hdr_voff[hdr_idx], n)
}

// ---------------------------------------------------------------------------
// 4. Pooled Connection State & HttpClientFactory (C# SocketsHttpHandler style)
// ---------------------------------------------------------------------------

struct HttpPoolState {
    slot_used: u8_buf,
    slot_ep_hash: i64_buf,
    slot_fd: i64_buf,
    slot_tls: i64_buf,
    slot_created_ns: i64_buf,
    slot_idle_ns: i64_buf,

    cli_active: i64_buf,
    cli_cb_state: i64_buf,
    cli_cb_fails: i64_buf,
    cli_cb_open_until: i64_buf,
    cli_cb_win_start_ns: i64_buf,
    cli_cb_win_total: i64_buf,
    cli_cb_win_fails: i64_buf,
    cli_cb_halfopen_inflight: i64_buf,
    cli_rl_tokens_x1000: i64_buf,
    cli_rl_last_ns: i64_buf,
    cli_bh_inflight: i64_buf,
    cli_rb_tokens_x1000: i64_buf,
    cli_rb_init: u8_buf,
    cli_aimd_limit_x100: i64_buf,
    cli_aimd_min_rtt_ns: i64_buf,
    cli_aimd_inflight: i64_buf,
    cli_aimd_samples: i64_buf,

    // [0]=total_reqs, [1]=total_dials, [2]=total_reuses,
    // [3]=evict_lifetime, [4]=evict_idle, [5]=evict_dead,
    // [6]=stale_retries, [7]=transient_retries, [8]=cb_rejects,
    // [9]=idle_count, [10]=active_count, [11]=max_conns,
    // [12]=rate_limit_rejects, [13]=bulkhead_rejects, [14]=cancellations,
    // [15]=retry_after_hits, [16]=cb_opens, [17]=hedges_launched,
    // [18]=hedges_won, [19]=fallbacks_used,
    // [20]=retry_budget_rejects, [21]=aimd_rejects
    meta: i64_buf,
    max_conns: int,
    max_clients: int
}

struct HttpRetryBudgetConfig {
    ratio_pct: int,
    min_tokens: int,
    max_tokens: int
}

struct HttpAimdConfig {
    enabled: int,
    init_limit: int,
    min_limit: int,
    max_limit: int,
    rtt_tol_pct: int,
    backoff_pct: int
}

struct HttpClientConfig {
    host: str,
    port: int,
    is_tls: int,
    max_conns_per_server: int,
    conn_lifetime_ms: int,
    conn_idle_timeout_ms: int,
    connect_timeout_ms: int,
    attempt_timeout_ms: int,
    total_timeout_ms: int,
    max_retries: int,
    retry_base_ms: int,
    retry_backoff_mode: int,
    retry_jitter_mode: int,
    retry_max_delay_ms: int,
    respect_retry_after: int,
    retry_on_500: int,
    retry_non_idempotent: int,
    cb_failure_threshold: int,
    cb_break_ms: int,
    cb_failure_ratio_pct: int,
    cb_min_throughput: int,
    cb_sampling_ms: int,
    rate_limit_rps: int,
    rate_limit_burst: int,
    rate_limit_wait_ms: int,
    bulkhead_max_concurrent: int,
    ct_poll_slice_ms: int,
    hedge_delay_ms: int,
    user_agent: str,
    retry_budget: HttpRetryBudgetConfig,
    aimd: HttpAimdConfig
}

struct HttpClientFactory {
    pool: Mutex<HttpPoolState>,
    tls_ctx: int,
    next_id: Mutex<i64_buf>,
    max_clients: int
}

struct HttpClient {
    factory: HttpClientFactory,
    client_id: int,
    ep_hash: int,
    cfg: HttpClientConfig
}

pub fn http_config_default(host: str, port: int) -> HttpClientConfig {
    return HttpClientConfig {
        host: host,
        port: port,
        is_tls: 0,
        max_conns_per_server: 64,
        conn_lifetime_ms: 120000,
        conn_idle_timeout_ms: 60000,
        connect_timeout_ms: 3000,
        attempt_timeout_ms: 5000,
        total_timeout_ms: 15000,
        max_retries: 2,
        retry_base_ms: 25,
        retry_backoff_mode: 2,
        retry_jitter_mode: 2,
        retry_max_delay_ms: 5000,
        respect_retry_after: 1,
        retry_on_500: 0,
        retry_non_idempotent: 0,
        cb_failure_threshold: 5,
        cb_break_ms: 5000,
        cb_failure_ratio_pct: 0,
        cb_min_throughput: 10,
        cb_sampling_ms: 10000,
        rate_limit_rps: 0,
        rate_limit_burst: 0,
        rate_limit_wait_ms: 0,
        bulkhead_max_concurrent: 0,
        ct_poll_slice_ms: 25,
        hedge_delay_ms: 100,
        user_agent: "http/0.1",
        retry_budget: HttpRetryBudgetConfig { ratio_pct: 0, min_tokens: 10, max_tokens: 100 },
        aimd: HttpAimdConfig { enabled: 0, init_limit: 16, min_limit: 2, max_limit: 128, rtt_tol_pct: 200, backoff_pct: 85 }
    }
}

pub fn http_config_tls(host: str, port: int) -> HttpClientConfig {
    mut cfg = http_config_default(host, port)
    cfg.is_tls = 1
    return cfg
}

pub fn http_config_standard_resilience(host: str, port: int) -> HttpClientConfig {
    mut cfg = http_config_default(host, port)
    cfg.max_retries = 3
    cfg.retry_base_ms = 50
    cfg.retry_backoff_mode = 2
    cfg.retry_jitter_mode = 2
    cfg.retry_max_delay_ms = 5000
    cfg.respect_retry_after = 1
    cfg.retry_budget = HttpRetryBudgetConfig { ratio_pct: 20, min_tokens: 10, max_tokens: 100 }
    cfg.cb_failure_ratio_pct = 50
    cfg.cb_min_throughput = 10
    cfg.cb_sampling_ms = 10000
    cfg.cb_break_ms = 5000
    cfg.attempt_timeout_ms = 5000
    cfg.total_timeout_ms = 15000
    cfg.ct_poll_slice_ms = 25
    cfg.hedge_delay_ms = 100
    return cfg
}

pub fn http_config_set_retry_budget(
    mut cfg: HttpClientConfig,
    ratio_pct: int,
    min_tokens: int,
    max_tokens: int
) -> HttpClientConfig {
    cfg.retry_budget = HttpRetryBudgetConfig { ratio_pct: ratio_pct, min_tokens: min_tokens, max_tokens: max_tokens }
    return cfg
}

pub fn http_config_set_aimd(
    mut cfg: HttpClientConfig,
    enabled: int,
    init_limit: int,
    min_limit: int,
    max_limit: int,
    rtt_tol_pct: int,
    backoff_pct: int
) -> HttpClientConfig {
    cfg.aimd = HttpAimdConfig {
        enabled: enabled,
        init_limit: init_limit,
        min_limit: min_limit,
        max_limit: max_limit,
        rtt_tol_pct: rtt_tol_pct,
        backoff_pct: backoff_pct
    }
    return cfg
}

fn http_pool_state_new(max_conns: int, max_clients: int) -> HttpPoolState {
    mut m = i64_buf(24)
    m[11] = max_conns
    return HttpPoolState {
        slot_used: u8_buf(max_conns),
        slot_ep_hash: i64_buf(max_conns),
        slot_fd: i64_buf(max_conns),
        slot_tls: i64_buf(max_conns),
        slot_created_ns: i64_buf(max_conns),
        slot_idle_ns: i64_buf(max_conns),
        cli_active: i64_buf(max_clients),
        cli_cb_state: i64_buf(max_clients),
        cli_cb_fails: i64_buf(max_clients),
        cli_cb_open_until: i64_buf(max_clients),
        cli_cb_win_start_ns: i64_buf(max_clients),
        cli_cb_win_total: i64_buf(max_clients),
        cli_cb_win_fails: i64_buf(max_clients),
        cli_cb_halfopen_inflight: i64_buf(max_clients),
        cli_rl_tokens_x1000: i64_buf(max_clients),
        cli_rl_last_ns: i64_buf(max_clients),
        cli_bh_inflight: i64_buf(max_clients),
        cli_rb_tokens_x1000: i64_buf(max_clients),
        cli_rb_init: u8_buf(max_clients),
        cli_aimd_limit_x100: i64_buf(max_clients),
        cli_aimd_min_rtt_ns: i64_buf(max_clients),
        cli_aimd_inflight: i64_buf(max_clients),
        cli_aimd_samples: i64_buf(max_clients),
        meta: m,
        max_conns: max_conns,
        max_clients: max_clients
    }
}

pub fn http_factory_new(max_pool_conns: int, max_clients: int) -> HttpClientFactory {
    mut ps = http_pool_state_new(max_pool_conns, max_clients)
    mut nid = i64_buf(2)
    return HttpClientFactory {
        pool: mutex(ps),
        tls_ctx: 0,
        next_id: mutex(nid),
        max_clients: max_clients
    }
}

pub fn http_factory_new_tls(max_pool_conns: int, max_clients: int, tls_mode: int, ca_path: str) -> HttpClientFactory {
    mut ps = http_pool_state_new(max_pool_conns, max_clients)
    mut nid = i64_buf(2)
    let ctx = io_tls_make(tls_mode, ca_path, "")
    return HttpClientFactory {
        pool: mutex(ps),
        tls_ctx: ctx,
        next_id: mutex(nid),
        max_clients: max_clients
    }
}

pub fn http_factory_create_client(mut f: HttpClientFactory, mut cfg: HttpClientConfig) -> HttpClient {
    let cid = f.next_id.lock(n => {
        let id = n[0]
        if id + 1 < f.max_clients { n[0] = id + 1 }
        id
    })
    let eh = http_hash_endpoint(cfg.host, cfg.port, cfg.is_tls)
    return HttpClient {
        factory: f,
        client_id: cid,
        ep_hash: eh,
        cfg: cfg
    }
}

pub fn http_factory_stats(f: HttpClientFactory, mut out_stats: i64_buf) -> int {
    mut n = len(out_stats)
    if n > 24 { n = 24 }
    if n <= 0 { return 0 }
    return f.pool.lock(st => buf_copy(out_stats, 0, st.meta, 0, n))
}

fn http_rb_deposit_locked(mut st: HttpPoolState, c: HttpClient) -> int {
    let rb = c.cfg.retry_budget
    if rb.ratio_pct <= 0 { return 0 }
    let cid = c.client_id
    mut max_tok = rb.max_tokens * 1000
    if max_tok <= 0 { max_tok = rb.min_tokens * 1000 }
    if st.cli_rb_init[cid] == 0 {
        st.cli_rb_init[cid] = 1
        mut init_tok = rb.min_tokens * 1000
        if init_tok > max_tok { init_tok = max_tok }
        st.cli_rb_tokens_x1000[cid] = init_tok
    }
    mut tok = st.cli_rb_tokens_x1000[cid] + rb.ratio_pct * 10
    if tok > max_tok { tok = max_tok }
    st.cli_rb_tokens_x1000[cid] = tok
    return 0
}

fn http_rb_try_consume_locked(mut st: HttpPoolState, c: HttpClient) -> int {
    let rb = c.cfg.retry_budget
    if rb.ratio_pct <= 0 { return 1 }
    let cid = c.client_id
    if st.cli_rb_tokens_x1000[cid] >= 1000 {
        st.cli_rb_tokens_x1000[cid] = st.cli_rb_tokens_x1000[cid] - 1000
        return 1
    }
    st.meta[20] = st.meta[20] + 1
    return 0
}

pub fn http_client_retry_budget(c: HttpClient) -> int {
    let cid = c.client_id
    let rb = c.cfg.retry_budget
    let def_min = rb.min_tokens
    return c.factory.pool.lock(st => {
        mut res = def_min
        if st.cli_rb_init[cid] != 0 { res = st.cli_rb_tokens_x1000[cid] / 1000 }
        res
    })
}

pub fn http_client_aimd_limit(c: HttpClient) -> int {
    let cid = c.client_id
    let ac = c.cfg.aimd
    let init_lim = ac.init_limit
    return c.factory.pool.lock(st => {
        let lx = st.cli_aimd_limit_x100[cid]
        mut res = init_lim
        if lx > 0 { res = lx / 100 }
        res
    })
}

fn http_resilience_enter_locked(mut st: HttpPoolState, c: HttpClient, now_ns: int) -> int {
    let cid = c.client_id
    let ac = c.cfg.aimd
    let rb = c.cfg.retry_budget
    if c.cfg.bulkhead_max_concurrent > 0 && st.cli_bh_inflight[cid] >= c.cfg.bulkhead_max_concurrent {
        st.meta[13] = st.meta[13] + 1
        return -112
    }
    if ac.enabled != 0 {
        if st.cli_aimd_limit_x100[cid] <= 0 {
            mut init_l = ac.init_limit
            if init_l <= 0 { init_l = 16 }
            st.cli_aimd_limit_x100[cid] = init_l * 100
        }
        let cur_lim = st.cli_aimd_limit_x100[cid] / 100
        if st.cli_aimd_inflight[cid] >= cur_lim {
            st.meta[21] = st.meta[21] + 1
            st.meta[13] = st.meta[13] + 1
            return -112
        }
    }
    if c.cfg.rate_limit_rps > 0 {
        mut burst = c.cfg.rate_limit_burst
        if burst <= 0 { burst = c.cfg.rate_limit_rps }
        let max_tok = burst * 1000
        let last = st.cli_rl_last_ns[cid]
        if last == 0 {
            st.cli_rl_last_ns[cid] = now_ns
            st.cli_rl_tokens_x1000[cid] = max_tok
        } else {
            let dt = now_ns - last
            if dt > 0 {
                let add = (dt * c.cfg.rate_limit_rps) / 1000000
                if add > 0 {
                    mut nt = st.cli_rl_tokens_x1000[cid] + add
                    if nt > max_tok { nt = max_tok }
                    st.cli_rl_tokens_x1000[cid] = nt
                    st.cli_rl_last_ns[cid] = now_ns
                }
            }
        }
        if st.cli_rl_tokens_x1000[cid] < 1000 {
            return -111
        }
        st.cli_rl_tokens_x1000[cid] = st.cli_rl_tokens_x1000[cid] - 1000
    }
    if c.cfg.bulkhead_max_concurrent > 0 {
        st.cli_bh_inflight[cid] = st.cli_bh_inflight[cid] + 1
    }
    if ac.enabled != 0 {
        st.cli_aimd_inflight[cid] = st.cli_aimd_inflight[cid] + 1
    }
    if rb.ratio_pct > 0 {
        http_rb_deposit_locked(st, c)
    }
    return 0
}

fn http_resilience_finish_locked(mut st: HttpPoolState, c: HttpClient, info: i64_buf) -> int {
    let cid = c.client_id
    let ac = c.cfg.aimd
    if c.cfg.bulkhead_max_concurrent > 0 && st.cli_bh_inflight[cid] > 0 {
        st.cli_bh_inflight[cid] = st.cli_bh_inflight[cid] - 1
    }
    if ac.enabled == 0 { return 0 }
    if st.cli_aimd_inflight[cid] > 0 {
        st.cli_aimd_inflight[cid] = st.cli_aimd_inflight[cid] - 1
    }
    let rc = info[0]
    if rc == -110 || rc == -107 { return 0 }
    let status = info[1]
    let rtt_ns = info[2]

    mut min_lim = ac.min_limit
    if min_lim <= 0 { min_lim = 1 }
    mut max_lim = ac.max_limit
    if max_lim < min_lim { max_lim = min_lim }
    let min_x100 = min_lim * 100
    let max_x100 = max_lim * 100
    mut bpct = ac.backoff_pct
    if bpct <= 0 || bpct >= 100 { bpct = 85 }

    mut lim = st.cli_aimd_limit_x100[cid]
    let congested = rc != 0 || status == 429 || status >= 500
    if congested {
        lim = (lim * bpct) / 100
        if lim < min_x100 { lim = min_x100 }
        st.cli_aimd_limit_x100[cid] = lim
        return 0
    }

    if rtt_ns > 0 {
        mut mrtt = st.cli_aimd_min_rtt_ns[cid]
        let samples = st.cli_aimd_samples[cid] + 1
        st.cli_aimd_samples[cid] = samples
        if mrtt == 0 || rtt_ns < mrtt {
            mrtt = rtt_ns
        } else if (samples & 31) == 0 {
            mrtt = (mrtt * 101) / 100
        }
        st.cli_aimd_min_rtt_ns[cid] = mrtt

        mut tol = ac.rtt_tol_pct
        if tol <= 100 { tol = 200 }
        if mrtt > 0 && rtt_ns * 100 > mrtt * tol {
            lim = (lim * bpct) / 100
            if lim < min_x100 { lim = min_x100 }
        } else {
            lim += 100
            if lim > max_x100 { lim = max_x100 }
        }
        st.cli_aimd_limit_x100[cid] = lim
    }
    return 0
}

fn http_record_metric(f: HttpClientFactory, idx: int) -> int {
    return f.pool.lock(st => { st.meta[idx] = st.meta[idx] + 1; 0 })
}

fn http_close_conn(fd: int, tls: int) -> int {
    if tls > 0 { io_tls_free(tls) }
    if fd >= 0 { io_close(fd) }
    return 0
}

fn http_pop_any_for_close_locked(mut st: HttpPoolState, mut out: i64_buf) -> int {
    mut i = 0
    while i < st.max_conns {
        if st.slot_used[i] != 0 {
            st.slot_used[i] = 0
            st.meta[9] = st.meta[9] - 1
            out[0] = st.slot_fd[i]
            out[1] = st.slot_tls[i]
            return 1
        }
        i += 1
    }
    return 0
}

pub fn http_factory_close(f: HttpClientFactory) -> int {
    mut tmp = i64_buf(4)
    while f.pool.lock(st => http_pop_any_for_close_locked(st, tmp)) != 0 {
        http_close_conn(tmp[0], tmp[1])
    }
    if f.tls_ctx > 0 {
        io_tls_free(f.tls_ctx)
    }
    return 0
}

// Reaps one expired idle connection (evicts idle sockets past max_idle_ms).
fn http_reap_one_locked(mut st: HttpPoolState, now_ns: int, max_idle_ns: int, mut out: i64_buf) -> int {
    mut i = 0
    while i < st.max_conns {
        if st.slot_used[i] != 0 && (now_ns - st.slot_idle_ns[i] >= max_idle_ns || io_socket(st.slot_fd[i], 0) != 0) {
            st.slot_used[i] = 0
            st.meta[9] = st.meta[9] - 1
            st.meta[4] = st.meta[4] + 1
            out[0] = st.slot_fd[i]
            out[1] = st.slot_tls[i]
            return 1
        }
        i += 1
    }
    return 0
}

pub fn http_factory_reap_idle(f: HttpClientFactory, max_idle_ms: int) -> int {
    let now_ns = clock_ns()
    let max_idle_ns = max_idle_ms * 1000000
    mut tmp = i64_buf(4)
    mut closed = 0
    while f.pool.lock(st => http_reap_one_locked(st, now_ns, max_idle_ns, tmp)) != 0 {
        http_close_conn(tmp[0], tmp[1])
        closed += 1
    }
    return closed
}

// Attempts a single lock-free-IO lease step inside Mutex<HttpPoolState>.
// Return codes:
//   1  : leased hot pooled conn in out[0]=fd, out[1]=tls, out[2]=created_ns
//   0  : must dial fresh conn (cli_active incremented, out[2]=now_ns)
//   2  : evicted 1 stale/expired/dead idle conn in out[0]=fd, out[1]=tls (close outside lock & retry!)
//  -1  : MaxConnectionsPerServer saturated (sleep 1ms outside lock & retry)
//  -2  : Circuit Breaker OPEN (reject immediately)
fn http_pool_lease_step_locked(
    mut st: HttpPoolState,
    c: HttpClient,
    now_ns: int,
    count_req: int,
    mut out: i64_buf
) -> int {
    let cid = c.client_id
    if count_req != 0 {
        st.meta[0] = st.meta[0] + 1
    }

    // Circuit Breaker check (do not mutate Half-Open inflight until lease actually succeeds!)
    let cbs = st.cli_cb_state[cid]
    mut cb_probe = 0
    if cbs == 1 {
        if now_ns < st.cli_cb_open_until[cid] {
            st.meta[8] = st.meta[8] + 1
            return -2
        }
        if st.cli_cb_halfopen_inflight[cid] != 0 {
            st.meta[8] = st.meta[8] + 1
            return -2
        }
        cb_probe = 1
    } else if cbs == 2 {
        if st.cli_cb_halfopen_inflight[cid] != 0 {
            st.meta[8] = st.meta[8] + 1
            return -2
        }
        cb_probe = 1
    }

    if st.cli_active[cid] >= c.cfg.max_conns_per_server {
        return -1
    }

    let life_ns = c.cfg.conn_lifetime_ms * 1000000
    let idle_ns = c.cfg.conn_idle_timeout_ms * 1000000

    // Pick MOST RECENTLY USED matching idle socket (LIFO keeps TCP cwnd hot!)
    mut best = -1
    mut best_idle = -1
    mut i = 0
    while i < st.max_conns {
        if st.slot_used[i] != 0 && st.slot_ep_hash[i] == c.ep_hash {
            if life_ns > 0 && now_ns - st.slot_created_ns[i] >= life_ns {
                st.slot_used[i] = 0
                st.meta[9] = st.meta[9] - 1
                st.meta[3] = st.meta[3] + 1
                out[0] = st.slot_fd[i]
                out[1] = st.slot_tls[i]
                return 2
            }
            if idle_ns > 0 && now_ns - st.slot_idle_ns[i] >= idle_ns {
                st.slot_used[i] = 0
                st.meta[9] = st.meta[9] - 1
                st.meta[4] = st.meta[4] + 1
                out[0] = st.slot_fd[i]
                out[1] = st.slot_tls[i]
                return 2
            }
            if io_socket(st.slot_fd[i], 0) != 0 {
                st.slot_used[i] = 0
                st.meta[9] = st.meta[9] - 1
                st.meta[5] = st.meta[5] + 1
                out[0] = st.slot_fd[i]
                out[1] = st.slot_tls[i]
                return 2
            }
            if st.slot_idle_ns[i] > best_idle {
                best_idle = st.slot_idle_ns[i]
                best = i
            }
        }
        i += 1
    }

    st.cli_active[cid] = st.cli_active[cid] + 1
    st.meta[10] = st.meta[10] + 1
    if cb_probe != 0 {
        st.cli_cb_state[cid] = 2
        st.cli_cb_halfopen_inflight[cid] = 1
    }

    if best >= 0 {
        st.slot_used[best] = 0
        st.meta[9] = st.meta[9] - 1
        st.meta[2] = st.meta[2] + 1
        out[0] = st.slot_fd[best]
        out[1] = st.slot_tls[best]
        out[2] = st.slot_created_ns[best]
        return 1
    }

    st.meta[1] = st.meta[1] + 1
    out[0] = -1
    out[1] = 0
    out[2] = now_ns
    return 0
}

// Releases checked-out connection and updates Circuit Breaker.
// Input io[0..5] = (fd, tls, created_ns, now_ns, keep_alive, cb_outcome) where cb_outcome: 0=ok, 1=failure, 2=ignore.
// Sets io[0..1] = (close_fd, close_tls) if socket shouldn't stay pooled or evicted an oldest idle slot.
fn http_pool_release_locked(
    mut st: HttpPoolState,
    c: HttpClient,
    mut io: i64_buf
) -> int {
    let fd = io[0]
    let tls = io[1]
    let created_ns = io[2]
    let now_ns = io[3]
    let keep_alive = io[4]
    let cb_outcome = io[5]
    let cid = c.client_id
    io[0] = -1
    io[1] = 0

    if st.cli_active[cid] > 0 {
        st.cli_active[cid] = st.cli_active[cid] - 1
        st.meta[10] = st.meta[10] - 1
    }

    if cb_outcome == 0 {
        if st.cli_cb_state[cid] == 2 {
            st.cli_cb_state[cid] = 0
            st.cli_cb_halfopen_inflight[cid] = 0
            st.cli_cb_fails[cid] = 0
            st.cli_cb_win_start_ns[cid] = now_ns
            st.cli_cb_win_total[cid] = 0
            st.cli_cb_win_fails[cid] = 0
        } else {
            st.cli_cb_fails[cid] = 0
            st.cli_cb_state[cid] = 0
            if c.cfg.cb_failure_ratio_pct > 0 {
                let samp_ns = c.cfg.cb_sampling_ms * 1000000
                let wstart = st.cli_cb_win_start_ns[cid]
                if wstart == 0 || (samp_ns > 0 && now_ns - wstart >= samp_ns) {
                    st.cli_cb_win_start_ns[cid] = now_ns
                    st.cli_cb_win_total[cid] = 0
                    st.cli_cb_win_fails[cid] = 0
                }
                st.cli_cb_win_total[cid] = st.cli_cb_win_total[cid] + 1
            }
        }
    } else if cb_outcome == 1 {
        if st.cli_cb_state[cid] == 2 {
            // Failed probe re-opens circuit immediately
            st.cli_cb_state[cid] = 1
            st.cli_cb_halfopen_inflight[cid] = 0
            st.cli_cb_open_until[cid] = now_ns + c.cfg.cb_break_ms * 1000000
            st.meta[16] = st.meta[16] + 1
        } else if c.cfg.cb_failure_ratio_pct > 0 {
            let samp_ns = c.cfg.cb_sampling_ms * 1000000
            let wstart = st.cli_cb_win_start_ns[cid]
            if wstart == 0 || (samp_ns > 0 && now_ns - wstart >= samp_ns) {
                st.cli_cb_win_start_ns[cid] = now_ns
                st.cli_cb_win_total[cid] = 0
                st.cli_cb_win_fails[cid] = 0
            }
            let wt = st.cli_cb_win_total[cid] + 1
            let wf = st.cli_cb_win_fails[cid] + 1
            st.cli_cb_win_total[cid] = wt
            st.cli_cb_win_fails[cid] = wf
            mut min_tp = c.cfg.cb_min_throughput
            if min_tp <= 0 { min_tp = 1 }
            if wt >= min_tp && wf * 100 >= wt * c.cfg.cb_failure_ratio_pct {
                st.cli_cb_state[cid] = 1
                st.cli_cb_open_until[cid] = now_ns + c.cfg.cb_break_ms * 1000000
                st.meta[16] = st.meta[16] + 1
                st.cli_cb_win_total[cid] = 0
                st.cli_cb_win_fails[cid] = 0
                st.cli_cb_win_start_ns[cid] = now_ns
            }
        } else {
            let thr = c.cfg.cb_failure_threshold
            if thr > 0 {
                let nf = st.cli_cb_fails[cid] + 1
                st.cli_cb_fails[cid] = nf
                if nf >= thr {
                    st.cli_cb_state[cid] = 1
                    st.cli_cb_open_until[cid] = now_ns + c.cfg.cb_break_ms * 1000000
                    st.meta[16] = st.meta[16] + 1
                }
            }
        }
    } else if st.cli_cb_state[cid] == 2 {
        // Cancelled or stale-retry Half-Open probe: clear inflight slot without tripping circuit
        st.cli_cb_halfopen_inflight[cid] = 0
    }

    let life_ns = c.cfg.conn_lifetime_ms * 1000000
    let can_pool = keep_alive != 0 && fd >= 0 && (life_ns <= 0 || now_ns - created_ns < life_ns)
    if can_pool == 0 {
        io[0] = fd
        io[1] = tls
        return 0
    }

    mut free_slot = -1
    mut oldest_slot = -1
    mut oldest_idle = now_ns + 1
    mut i = 0
    while i < st.max_conns {
        if st.slot_used[i] == 0 {
            free_slot = i
            break
        }
        if st.slot_idle_ns[i] < oldest_idle {
            oldest_idle = st.slot_idle_ns[i]
            oldest_slot = i
        }
        i += 1
    }

    if free_slot >= 0 {
        st.slot_used[free_slot] = 1
        st.slot_ep_hash[free_slot] = c.ep_hash
        st.slot_fd[free_slot] = fd
        st.slot_tls[free_slot] = tls
        st.slot_created_ns[free_slot] = created_ns
        st.slot_idle_ns[free_slot] = now_ns
        st.meta[9] = st.meta[9] + 1
        return 1
    }

    if oldest_slot >= 0 {
        io[0] = st.slot_fd[oldest_slot]
        io[1] = st.slot_tls[oldest_slot]
        st.slot_ep_hash[oldest_slot] = c.ep_hash
        st.slot_fd[oldest_slot] = fd
        st.slot_tls[oldest_slot] = tls
        st.slot_created_ns[oldest_slot] = created_ns
        st.slot_idle_ns[oldest_slot] = now_ns
        return 1
    }

    io[0] = fd
    io[1] = tls
    return 0
}

fn http_pool_seed_idle_locked(mut st: HttpPoolState, args: i64_buf) -> int {
    let ep_hash = args[0]
    let fd = args[1]
    let tls = args[2]
    let now_ns = args[3]
    mut i = 0
    while i < st.max_conns {
        if st.slot_used[i] == 0 {
            st.slot_used[i] = 1
            st.slot_ep_hash[i] = ep_hash
            st.slot_fd[i] = fd
            st.slot_tls[i] = tls
            st.slot_created_ns[i] = now_ns
            st.slot_idle_ns[i] = now_ns
            st.meta[1] = st.meta[1] + 1
            st.meta[9] = st.meta[9] + 1
            return 1
        }
        i += 1
    }
    return 0
}

fn http_pool_seed_idle(pool: Mutex<HttpPoolState>, ep_hash: int, fd: int, tls: int) -> int {
    mut args = i64_buf(4)
    args[0] = ep_hash
    args[1] = fd
    args[2] = tls
    args[3] = clock_ns()
    return pool.lock(st => http_pool_seed_idle_locked(st, args))
}

// ---------------------------------------------------------------------------
// 5. Wire I/O, Request Builder, Zero-Copy Header & Chunked Body Parser
// ---------------------------------------------------------------------------

fn http_cts_cancel_reason_with_native(cts: HttpCts, mut ct: CancelToken) -> int {
    if ct.cancel_check() { return 1 }
    return http_cts_reason_depth(cts, 0)
}

fn http_wire_write_ex_ct(
    fd: int,
    tls: int,
    mut ex: HttpExchange,
    n: int,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    let deadline_ns = ex.meta[20]
    mut sent = 0
    while sent < n {
        let cr = http_cts_cancel_reason_with_native(cts, ct)
        if cr != 0 { ex.meta[19] = cr; return -110 }
        let rem_ms = (deadline_ns - clock_ns()) / 1000000
        if rem_ms <= 0 { return -104 }
        mut sl = rem_ms
        if sl > 25 { sl = 25 }
        mut wn = 0
        if tls > 0 {
            wn = io_tls_net(tls, 2, ex.req_buf, sent, n - sent, sl)
        } else {
            wn = io_net_write(fd, ex.req_buf, sent, n - sent, sl)
        }
        if wn > 0 {
            sent += wn
        } else if wn != -60 {
            let cr2 = http_cts_cancel_reason_with_native(cts, ct)
            if cr2 != 0 { ex.meta[19] = cr2; return -110 }
            if wn == 0 { return -32 }
            return wn
        }
    }
    return sent
}

fn http_wire_read_ex_ct(
    fd: int,
    tls: int,
    mut ex: HttpExchange,
    off: int,
    cap: int,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    let deadline_ns = ex.meta[20]
    while 1 {
        let cr = http_cts_cancel_reason_with_native(cts, ct)
        if cr != 0 { ex.meta[19] = cr; return -110 }
        let rem_ms = (deadline_ns - clock_ns()) / 1000000
        if rem_ms <= 0 { return -104 }
        mut sl = rem_ms
        if atomic_load(cts.active_flag) != 0 && atomic_load(cts.has_native) == 0 && atomic_load(cts.deadline_ns) == 0 {
            if sl > 200 { sl = 200 }
        } else if sl > 25 {
            sl = 25
        }
        mut nr = 0
        if tls > 0 {
            nr = io_tls_net(tls, 1, ex.resp_buf, off, cap, sl)
        } else {
            nr = io_net_read(fd, ex.resp_buf, off, cap, sl)
        }
        if nr > 0 {
            if !ct.cancel_charge(nr) { ex.meta[19] = 3; return -110 }
            let br = http_cts_charge_bytes_depth(cts, nr, 0)
            if br != 0 { ex.meta[19] = br; return -110 }
            return nr
        }
        if nr != -60 {
            let cr2 = http_cts_cancel_reason_with_native(cts, ct)
            if cr2 != 0 { ex.meta[19] = cr2; return -110 }
            return nr
        }
    }
    return -103
}

fn http_sleep_cts(ms: int, mut ct: CancelToken, cts: HttpCts) -> int {
    if ms <= 0 {
        return http_cts_cancel_reason_with_native(cts, ct)
    }
    let end_ns = clock_ns() + ms * 1000000
    while 1 {
        let r1 = http_cts_cancel_reason_with_native(cts, ct)
        if r1 != 0 { return r1 }
        let rem = (end_ns - clock_ns()) / 1000000
        if rem <= 0 { return 0 }
        mut sl = rem
        if sl > 5 { sl = 5 }
        io_sleep(sl)
        let r2 = http_cts_cancel_reason_with_native(cts, ct)
        if r2 != 0 { return r2 }
    }
    return 0
}

fn http_method_str(method: int) -> str {
    if method == 1 { return "GET " }
    if method == 2 { return "POST " }
    if method == 3 { return "PUT " }
    if method == 4 { return "DELETE " }
    if method == 5 { return "HEAD " }
    return "PATCH "
}

fn http_build_request(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange
) -> int {
    let mstr = http_method_str(method)
    let plen = len(path)
    let hlen = len(c.cfg.host)
    let ualen = len(c.cfg.user_agent)
    let chlen = ex.meta[5]
    let ctlen = len(content_type)
    let need_cl = body_len > 0 || method == 2 || method == 3 || method == 6
    let header_est = len(mstr) + plen + hlen + ualen + chlen + ctlen + 160
    if header_est + body_len > ex.req_cap { return -106 }

    mut p = u8_write_str(ex.req_buf, 0, mstr)
    if plen == 0 {
        ex.req_buf[p] = 47; p += 1
    } else {
        p += u8_write_str(ex.req_buf, p, path)
    }
    p += u8_write_str(ex.req_buf, p, " HTTP/1.1")
    p = http_write_crlf(ex.req_buf, p)

    p += u8_write_str(ex.req_buf, p, "Host: ")
    p += u8_write_str(ex.req_buf, p, c.cfg.host)
    if (c.cfg.is_tls == 0 && c.cfg.port != 80) || (c.cfg.is_tls != 0 && c.cfg.port != 443) {
        ex.req_buf[p] = 58
        p += 1 + u8_write_int(ex.req_buf, p + 1, c.cfg.port)
    }
    p = http_write_crlf(ex.req_buf, p)

    p += u8_write_str(ex.req_buf, p, "Connection: keep-alive")
    p = http_write_crlf(ex.req_buf, p)

    if ualen > 0 {
        p += u8_write_str(ex.req_buf, p, "User-Agent: ")
        p += u8_write_str(ex.req_buf, p, c.cfg.user_agent)
        p = http_write_crlf(ex.req_buf, p)
    }

    if chlen > 0 {
        buf_copy(ex.req_buf, p, ex.custom_hdrs, 0, chlen)
        p += chlen
    }

    if need_cl {
        if ctlen > 0 {
            p += u8_write_str(ex.req_buf, p, "Content-Type: ")
            p += u8_write_str(ex.req_buf, p, content_type)
            p = http_write_crlf(ex.req_buf, p)
        }
        p += u8_write_str(ex.req_buf, p, "Content-Length: ")
        p += u8_write_int(ex.req_buf, p, body_len)
        p = http_write_crlf(ex.req_buf, p)
    }

    p = http_write_crlf(ex.req_buf, p)
    if body_len > 0 {
        buf_copy(ex.req_buf, p, body, body_off, body_len)
        p += body_len
    }
    return p
}

fn http_parse_response_headers(mut ex: HttpExchange, hdr_end: int) -> int {
    let st = http_parse_status(ex.resp_buf, hdr_end)
    if st < 0 { return -105 }
    ex.meta[0] = st
    ex.meta[11] = -1
    ex.meta[12] = 0
    ex.meta[9] = 0
    ex.meta[13] = -1

    // HTTP/1.0 defaults to Connection: close unless explicitly keep-alive
    mut is_http10 = 0
    if hdr_end >= 8 && u8_eq(ex.resp_buf, 0, 8, "HTTP/1.0") != 0 {
        is_http10 = 1
        ex.meta[9] = 1
    }

    let first_eol = http_find_crlf(ex.resp_buf, 0, hdr_end)
    if first_eol < 0 {
        ex.meta[4] = 0
        return 0
    }
    mut p = first_eol + 2
    mut cnt = 0

    while p < hdr_end {
        mut nl = http_find_crlf(ex.resp_buf, p, hdr_end)
        if nl < 0 { nl = hdr_end }
        let colon = u8_find_byte(ex.resp_buf, p, nl, 58)
        if colon > p {
            let nlen = colon - p
            mut v0 = colon + 1
            while v0 < nl && (ex.resp_buf[v0] == 32 || ex.resp_buf[v0] == 9) { v0 += 1 }
            mut v1 = nl
            while v1 > v0 && (ex.resp_buf[v1 - 1] == 32 || ex.resp_buf[v1 - 1] == 9) { v1 -= 1 }
            let vlen = v1 - v0
            if cnt < ex.max_hdrs {
                ex.hdr_noff[cnt] = p
                ex.hdr_nlen[cnt] = nlen
                ex.hdr_voff[cnt] = v0
                ex.hdr_vlen[cnt] = vlen
                cnt += 1
            }
            if http_ascii_eq_ci_buf(ex.resp_buf, p, nlen, ex.ci_scratch, "content-length") != 0 {
                let cl = http_parse_uint(ex.resp_buf, v0, vlen)
                if cl >= 0 { ex.meta[11] = cl }
            } else if http_ascii_eq_ci_buf(ex.resp_buf, p, nlen, ex.ci_scratch, "transfer-encoding") != 0 {
                if http_ascii_contains_ci_buf(ex.resp_buf, v0, vlen, ex.ci_scratch, "chunked") != 0 {
                    ex.meta[12] = 1
                }
            } else if http_ascii_eq_ci_buf(ex.resp_buf, p, nlen, ex.ci_scratch, "retry-after") != 0 {
                let ra_s = http_parse_uint(ex.resp_buf, v0, vlen)
                if ra_s >= 0 {
                    mut ra_ms = ra_s * 1000
                    if ra_ms > 600000 { ra_ms = 600000 }
                    ex.meta[13] = ra_ms
                }
            } else if http_ascii_eq_ci_buf(ex.resp_buf, p, nlen, ex.ci_scratch, "connection") != 0 {
                if http_ascii_contains_ci_buf(ex.resp_buf, v0, vlen, ex.ci_scratch, "close") != 0 {
                    ex.meta[9] = 1
                } else if is_http10 != 0 && http_ascii_contains_ci_buf(ex.resp_buf, v0, vlen, ex.ci_scratch, "keep-alive") != 0 {
                    ex.meta[9] = 0
                }
            }
        }
        p = nl + 2
    }
    ex.meta[4] = cnt
    return 0
}

fn http_rem_timeout_ms(deadline_ns: int, attempt_ms: int) -> int {
    let rem_ms = (deadline_ns - clock_ns()) / 1000000
    if rem_ms <= 0 { return 0 }
    if rem_ms < attempt_ms { return rem_ms }
    return attempt_ms
}

// In-place zero-alloc HTTP/1.1 Transfer-Encoding: chunked decoder with CancelToken + HttpCts support.
// Reads wire bytes into `ex.resp_buf`, validates each `<hex>\r\n<data>\r\n`, and compacts
// decoded bytes via overlap-safe SIMD `buf_copy` (`memmove`) starting at `body_start`.
fn http_read_chunked_inplace_ct(
    fd: int,
    tls: int,
    mut ex: HttpExchange,
    body_start: int,
    initial_total: int,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    mut avail = initial_total
    mut rp = body_start
    mut wp = body_start

    while 1 {
        let cr = http_cts_cancel_reason_with_native(cts, ct)
        if cr != 0 { ex.meta[19] = cr; return -110 }
        // Ensure we have `<hex>\r\n` size line at `rp`
        mut sz_eol = http_find_crlf(ex.resp_buf, rp, avail)
        while sz_eol < 0 {
            if avail >= ex.resp_cap {
                if wp < rp && avail > rp {
                    let tail = avail - rp
                    buf_copy(ex.resp_buf, wp, ex.resp_buf, rp, tail)
                    rp = wp
                    avail = wp + tail
                }
                if avail >= ex.resp_cap { return -106 }
            }
            let nr = http_wire_read_ex_ct(fd, tls, ex, avail, ex.resp_cap - avail, ct, cts)
            if nr == -110 || nr == -104 { return nr }
            if nr < 0 { return -103 }
            if nr == 0 { return -105 }
            avail += nr
            sz_eol = http_find_crlf(ex.resp_buf, rp, avail)
        }

        let chunk_sz = http_parse_hex_line(ex.resp_buf, rp, sz_eol - rp)
        if chunk_sz < 0 { return -105 }
        rp = sz_eol + 2

        if chunk_sz == 0 {
            while 1 {
                if avail - rp >= 2 && ex.resp_buf[rp] == 13 && ex.resp_buf[rp + 1] == 10 {
                    ex.meta[2] = body_start
                    ex.meta[3] = wp - body_start
                    return 0
                }
                let tr_end = http_find_crlfcrlf(ex.resp_buf, rp, avail)
                if tr_end >= 0 {
                    ex.meta[2] = body_start
                    ex.meta[3] = wp - body_start
                    return 0
                }
                if avail >= ex.resp_cap { return -106 }
                let nr = http_wire_read_ex_ct(fd, tls, ex, avail, ex.resp_cap - avail, ct, cts)
                if nr == -110 || nr == -104 { return nr }
                if nr <= 0 { return -105 }
                avail += nr
            }
        }

        mut remaining = chunk_sz
        while remaining > 0 {
            let have = avail - rp
            if have > 0 {
                mut take = remaining
                if have < take { take = have }
                if wp != rp { buf_copy(ex.resp_buf, wp, ex.resp_buf, rp, take) }
                wp += take
                rp += take
                remaining -= take
            }
            if remaining > 0 {
                rp = wp
                avail = wp
                let space = ex.resp_cap - avail
                if space <= 0 { return -106 }
                let nr = http_wire_read_ex_ct(fd, tls, ex, avail, space, ct, cts)
                if nr == -110 || nr == -104 { return nr }
                if nr < 0 { return -103 }
                if nr == 0 { return -105 }
                avail += nr
            }
        }

        while avail - rp < 2 {
            if avail >= ex.resp_cap { return -106 }
            let nr = http_wire_read_ex_ct(fd, tls, ex, avail, ex.resp_cap - avail, ct, cts)
            if nr == -110 || nr == -104 { return nr }
            if nr <= 0 { return -105 }
            avail += nr
        }
        if ex.resp_buf[rp] != 13 || ex.resp_buf[rp + 1] != 10 { return -105 }
        rp += 2
    }
    return 0
}

// Single wire round-trip on an already-leased (or freshly-dialed) connection.
// Expects ex.meta[20] = total_deadline on entry; updates ex.meta[20] = attempt_deadline.
// Sets ex.exec_tmp[0] = keep_alive_ok (1/0), ex.exec_tmp[1] = pre_response_fail (1/0)
fn http_execute_attempt_ct(
    c: HttpClient,
    fd: int,
    tls: int,
    method: int,
    req_len: int,
    mut ex: HttpExchange,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    ex.exec_tmp[0] = 0
    ex.exec_tmp[1] = 0
    let total_deadline = ex.meta[20]
    mut attempt_deadline = clock_ns() + c.cfg.attempt_timeout_ms * 1000000
    if total_deadline < attempt_deadline { attempt_deadline = total_deadline }
    ex.meta[20] = attempt_deadline

    let wn = http_wire_write_ex_ct(fd, tls, ex, req_len, ct, cts)
    if wn < 0 {
        if wn == -110 { return -110 }
        ex.exec_tmp[1] = 1
        if wn == -104 { return -104 }
        return -102
    }

    mut total = 0
    mut hdr_end = -1
    while hdr_end < 0 {
        if total >= ex.resp_cap { return -106 }
        let nr = http_wire_read_ex_ct(fd, tls, ex, total, ex.resp_cap - total, ct, cts)
        if nr < 0 {
            if nr == -110 { return -110 }
            if total == 0 { ex.exec_tmp[1] = 1 }
            if nr == -104 { return -104 }
            return -103
        }
        if nr == 0 {
            if total == 0 { ex.exec_tmp[1] = 1; return -103 }
            return -105
        }
        mut scan_from = total - 3
        if scan_from < 0 { scan_from = 0 }
        total += nr
        hdr_end = http_find_crlfcrlf(ex.resp_buf, scan_from, total)
    }

    let perr = http_parse_response_headers(ex, hdr_end)
    if perr != 0 { return perr }

    let st = ex.meta[0]
    let body_start = hdr_end + 4
    let is_bodyless = method == 5 || st == 204 || st == 304 || (st >= 100 && st < 200)

    if is_bodyless {
        ex.meta[2] = body_start
        ex.meta[3] = 0
        if ex.meta[9] == 0 { ex.exec_tmp[0] = 1 }
        return 0
    }

    if ex.meta[12] != 0 {
        let cerr = http_read_chunked_inplace_ct(fd, tls, ex, body_start, total, ct, cts)
        if cerr != 0 { return cerr }
        if ex.meta[9] == 0 { ex.exec_tmp[0] = 1 }
        return 0
    }

    let cl = ex.meta[11]
    if cl >= 0 {
        if body_start + cl > ex.resp_cap { return -106 }
        while total < body_start + cl {
            let nr = http_wire_read_ex_ct(fd, tls, ex, total, ex.resp_cap - total, ct, cts)
            if nr == -110 || nr == -104 { return nr }
            if nr < 0 { return -103 }
            if nr == 0 { return -105 }
            total += nr
        }
        ex.meta[2] = body_start
        ex.meta[3] = cl
        if ex.meta[9] == 0 { ex.exec_tmp[0] = 1 }
        return 0
    }

    while total < ex.resp_cap {
        let nr = http_wire_read_ex_ct(fd, tls, ex, total, ex.resp_cap - total, ct, cts)
        if nr == -110 || nr == -104 { return nr }
        if nr < 0 { return -103 }
        if nr == 0 { break }
        total += nr
    }
    ex.meta[2] = body_start
    ex.meta[3] = total - body_start
    ex.meta[9] = 1
    ex.exec_tmp[0] = 0
    return 0
}

fn http_is_retryable_status(c: HttpClient, st: int) -> int {
    if st == 408 || st == 429 || st == 502 || st == 503 || st == 504 { return 1 }
    if st == 500 && c.cfg.retry_on_500 != 0 { return 1 }
    return 0
}

fn http_can_retry_method(c: HttpClient, method: int) -> int {
    if http_is_idempotent(method) != 0 || c.cfg.retry_non_idempotent != 0 { return 1 }
    return 0
}

// ---------------------------------------------------------------------------
// 6. Client Request Execution API (CT, Keep-Alive, Backoff/Jitter, CB, RateLimit, Bulkhead)
// ---------------------------------------------------------------------------

fn http_client_send_inner(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    mut ex: HttpExchange,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    let body_off = ex.meta[14]
    let body_len = ex.meta[15]
    let t_start = clock_ns()
    let total_deadline = t_start + c.cfg.total_timeout_ms * 1000000

    let req_len = http_build_request(c, method, path, content_type, body, body_off, body_len, ex)
    if req_len < 0 {
        ex.meta[1] = req_len
        ex.meta[8] = clock_ns() - t_start
        return req_len
    }

    mut attempts = 0
    mut attempt_idx = 0
    mut stale_retried = 0
    mut count_first_req = 1

    mut lease_out = ex.lease_tmp
    mut rel_out = ex.rel_tmp
    while 1 {
        let cr0 = http_cts_cancel_reason_with_native(cts, ct)
        if cr0 != 0 {
            http_record_metric(c.factory, 14)
            ex.meta[1] = -110
            ex.meta[19] = cr0
            ex.meta[7] = attempts
            ex.meta[8] = clock_ns() - t_start
            return -110
        }
        let now = clock_ns()
        if now >= total_deadline {
            ex.meta[1] = -104
            ex.meta[7] = attempts
            ex.meta[8] = now - t_start
            return -104
        }

        let wait_deadline = now + c.cfg.connect_timeout_ms * 1000000
        mut lease_rc = -1
        while 1 {
            let cr1 = http_cts_cancel_reason_with_native(cts, ct)
            if cr1 != 0 {
                http_record_metric(c.factory, 14)
                ex.meta[1] = -110
                ex.meta[19] = cr1
                ex.meta[7] = attempts
                ex.meta[8] = clock_ns() - t_start
                return -110
            }
            let lnow = clock_ns()
            lease_rc = c.factory.pool.lock(st => http_pool_lease_step_locked(st, c, lnow, count_first_req, lease_out))
            count_first_req = 0
            if lease_rc == 2 {
                http_close_conn(ex.lease_tmp[0], ex.lease_tmp[1])
            } else if lease_rc == -1 {
                if clock_ns() >= wait_deadline || clock_ns() >= total_deadline {
                    ex.meta[1] = -109
                    ex.meta[7] = attempts
                    ex.meta[8] = clock_ns() - t_start
                    return -109
                }
                io_sleep(1)
            } else {
                break
            }
        }

        if lease_rc == -2 {
            ex.meta[1] = -107
            ex.meta[7] = attempts
            ex.meta[8] = clock_ns() - t_start
            return -107
        }

        mut fd = ex.lease_tmp[0]
        mut tls = ex.lease_tmp[1]
        let created_ns = ex.lease_tmp[2]
        let was_reused = lease_rc == 1
        if was_reused { ex.meta[6] = 1 } else { ex.meta[6] = 0 }

        // Enforce HttpCts shared attempt budget before dispatching or dialing
        let att_ovr = http_cts_charge_attempt_depth(cts, 0)
        mut err = 0
        if att_ovr != 0 {
            ex.meta[19] = att_ovr
            err = -110
        } else if fd < 0 {
            let cmo = http_rem_timeout_ms(total_deadline, c.cfg.connect_timeout_ms)
            if cmo <= 0 {
                err = -104
            } else {
                fd = io_net_dial(c.cfg.host, c.cfg.port, cmo)
                if fd < 0 {
                    err = -101
                } else {
                    let ar0 = http_cts_attach_fd_depth(cts, fd, 0)
                    if ar0 != 0 {
                        ex.meta[19] = ar0
                        err = -110
                    } else if c.cfg.is_tls != 0 {
                        if c.factory.tls_ctx <= 0 {
                            err = -108
                        } else {
                            tls = io_tls_start(c.factory.tls_ctx, fd, c.cfg.host)
                            if tls <= 0 {
                                err = -108
                            } else {
                                let hmo = http_rem_timeout_ms(total_deadline, c.cfg.connect_timeout_ms)
                                let hs = io_tls_net(tls, 0, ex.req_buf, 0, 0, hmo)
                                if hs != 1 { err = -108 }
                                if err == 0 {
                                    let cr_tls = http_cts_cancel_reason_with_native(cts, ct)
                                    if cr_tls != 0 { ex.meta[19] = cr_tls; err = -110 }
                                }
                            }
                        }
                    }
                }
            }
        } else {
            let ar1 = http_cts_attach_fd_depth(cts, fd, 0)
            if ar1 != 0 {
                ex.meta[19] = ar1
                err = -110
            }
        }

        if err != -110 { attempts += 1 }
        if err == 0 {
            ex.meta[20] = total_deadline
            err = http_execute_attempt_ct(c, fd, tls, method, req_len, ex, ct, cts)
        } else {
            ex.exec_tmp[0] = 0
            ex.exec_tmp[1] = 0
        }
        if fd >= 0 {
            http_cts_detach_fd_depth(cts, fd, 0)
        }

        let cr_post = http_cts_cancel_reason_with_native(cts, ct)
        let is_cancelled = err == -110 || cr_post != 0
        if is_cancelled {
            err = -110
            if ex.meta[19] == 0 {
                if cr_post != 0 { ex.meta[19] = cr_post } else { ex.meta[19] = 1 }
            }
        }
        let is_stale_retry = !is_cancelled && err != 0 && was_reused && ex.exec_tmp[1] != 0 && stale_retried == 0
        let keep_alive = !is_cancelled && err == 0 && ex.exec_tmp[0] != 0
        mut cb_out = 0
        if is_cancelled || is_stale_retry {
            cb_out = 2
        } else if err != 0 || http_is_retryable_status(c, ex.meta[0]) != 0 {
            cb_out = 1
        }

        mut keep_i = 0
        if keep_alive { keep_i = 1 }
        rel_out[0] = fd
        rel_out[1] = tls
        rel_out[2] = created_ns
        rel_out[3] = clock_ns()
        rel_out[4] = keep_i
        rel_out[5] = cb_out
        c.factory.pool.lock(st => http_pool_release_locked(st, c, rel_out))
        if rel_out[0] >= 0 || rel_out[1] > 0 {
            http_close_conn(rel_out[0], rel_out[1])
        }

        if is_cancelled {
            http_record_metric(c.factory, 14)
            ex.meta[1] = -110
            ex.meta[7] = attempts
            ex.meta[8] = clock_ns() - t_start
            return -110
        }

        if is_stale_retry {
            stale_retried = 1
            http_record_metric(c.factory, 6)
        } else {
            let transient_fail = err != 0 || http_is_retryable_status(c, ex.meta[0]) != 0
            if transient_fail == 0 {
                ex.meta[1] = 0
                ex.meta[7] = attempts
                ex.meta[8] = clock_ns() - t_start
                return 0
            }

            let can_retry = http_can_retry_method(c, method) != 0 && err != -106 && err != -105 && attempt_idx < c.cfg.max_retries
            if can_retry == 0 || clock_ns() >= total_deadline {
                ex.meta[1] = err
                ex.meta[7] = attempts
                ex.meta[8] = clock_ns() - t_start
                return err
            }

            // Google SRE / Envoy Retry Budget check before spending a retry
            let rb_cfg = c.cfg.retry_budget
            if rb_cfg.ratio_pct > 0 {
                let rb_ok = c.factory.pool.lock(st => http_rb_try_consume_locked(st, c))
                if rb_ok == 0 {
                    ex.meta[1] = err
                    ex.meta[7] = attempts
                    ex.meta[8] = clock_ns() - t_start
                    return err
                }
            }

            http_record_metric(c.factory, 7)
            let rem_ms = (total_deadline - clock_ns()) / 1000000
            if rem_ms <= 0 {
                ex.meta[1] = err
                ex.meta[7] = attempts
                ex.meta[8] = clock_ns() - t_start
                return err
            }

            mut delay = 0
            if c.cfg.respect_retry_after != 0 && ex.meta[13] >= 0 {
                delay = ex.meta[13]
                http_record_metric(c.factory, 15)
            } else {
                delay = http_compute_retry_delay_ms(
                    c.cfg.retry_backoff_mode,
                    c.cfg.retry_jitter_mode,
                    c.cfg.retry_base_ms,
                    c.cfg.retry_max_delay_ms,
                    attempt_idx,
                    ex.meta[18],
                    clock_ns()
                )
            }
            ex.meta[18] = delay
            mut sl = delay
            if rem_ms < sl { sl = rem_ms }
            let sl_cr = http_sleep_cts(sl, ct, cts)
            if sl_cr != 0 {
                http_record_metric(c.factory, 14)
                ex.meta[1] = -110
                ex.meta[19] = sl_cr
                ex.meta[7] = attempts
                ex.meta[8] = clock_ns() - t_start
                return -110
            }
            attempt_idx += 1
        }
    }
    return 0
}

fn http_client_send_core(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    mut ex: HttpExchange,
    mut ct: CancelToken,
    cts: HttpCts
) -> int {
    http_exchange_reset(ex)
    let pre_cr = http_cts_cancel_reason_with_native(cts, ct)
    if pre_cr != 0 {
        http_record_metric(c.factory, 14)
        ex.meta[1] = -110
        ex.meta[19] = pre_cr
        return -110
    }

    mut gate_held = 0
    let ac_cfg = c.cfg.aimd
    let rb_cfg = c.cfg.retry_budget
    let need_gate = c.cfg.rate_limit_rps > 0 || c.cfg.bulkhead_max_concurrent > 0 || ac_cfg.enabled != 0 || rb_cfg.ratio_pct > 0
    if need_gate {
        let rl_deadline = clock_ns() + c.cfg.rate_limit_wait_ms * 1000000
        while 1 {
            let cr = http_cts_cancel_reason_with_native(cts, ct)
            if cr != 0 {
                http_record_metric(c.factory, 14)
                ex.meta[1] = -110
                ex.meta[19] = cr
                return -110
            }
            let rnow = clock_ns()
            let gate = c.factory.pool.lock(st => http_resilience_enter_locked(st, c, rnow))
            if gate == 0 {
                if c.cfg.bulkhead_max_concurrent > 0 || ac_cfg.enabled != 0 { gate_held = 1 }
                break
            }
            if gate == -112 {
                ex.meta[1] = -112
                return -112
            }
            if c.cfg.rate_limit_wait_ms <= 0 || clock_ns() >= rl_deadline {
                http_record_metric(c.factory, 12)
                ex.meta[1] = -111
                return -111
            }
            let sl_cr = http_sleep_cts(5, ct, cts)
            if sl_cr != 0 {
                http_record_metric(c.factory, 14)
                ex.meta[1] = -110
                ex.meta[19] = sl_cr
                return -110
            }
        }
    }

    let rc = http_client_send_inner(c, method, path, content_type, body, ex, ct, cts)
    if gate_held != 0 {
        mut info = ex.exec_tmp
        info[0] = rc
        info[1] = ex.meta[0]
        info[2] = ex.meta[8]
        c.factory.pool.lock(st => http_resilience_finish_locked(st, c, info))
    }
    return rc
}

// --- HttpToken (`*_tok`) API with instant io_shutdown, link2, causes & budgets ---

pub fn http_client_send_tok(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    body_len: int,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    ex.meta[14] = 0
    ex.meta[15] = body_len
    mut no_ct = ex.no_ct
    return http_client_send_core(c, method, path, content_type, body, ex, no_ct, tok.cts)
}

pub fn http_client_get_tok(c: HttpClient, path: str, mut ex: HttpExchange, tok: HttpToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    mut no_ct = ex.no_ct
    return http_client_send_core(c, 1, path, "", ex.req_buf, ex, no_ct, tok.cts)
}

pub fn http_client_head_tok(c: HttpClient, path: str, mut ex: HttpExchange, tok: HttpToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    mut no_ct = ex.no_ct
    return http_client_send_core(c, 5, path, "", ex.req_buf, ex, no_ct, tok.cts)
}

pub fn http_client_delete_tok(c: HttpClient, path: str, mut ex: HttpExchange, tok: HttpToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    mut no_ct = ex.no_ct
    return http_client_send_core(c, 4, path, "", ex.req_buf, ex, no_ct, tok.cts)
}

pub fn http_client_post_bytes_tok(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    mut no_ct = ex.no_ct
    return http_client_send_core(c, 2, path, content_type, body, ex, no_ct, tok.cts)
}

pub fn http_client_put_bytes_tok(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    mut no_ct = ex.no_ct
    return http_client_send_core(c, 3, path, content_type, body, ex, no_ct, tok.cts)
}

// --- Native Rush CancelToken (`*_ct`) API ---

pub fn http_client_send_ct(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    body_len: int,
    mut ex: HttpExchange,
    mut ct: CancelToken
) -> int {
    ex.meta[14] = 0
    ex.meta[15] = body_len
    return http_client_send_core(c, method, path, content_type, body, ex, ct, ex.no_cts)
}

pub fn http_client_get_ct(c: HttpClient, path: str, mut ex: HttpExchange, mut ct: CancelToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    return http_client_send_core(c, 1, path, "", ex.req_buf, ex, ct, ex.no_cts)
}

pub fn http_client_head_ct(c: HttpClient, path: str, mut ex: HttpExchange, mut ct: CancelToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    return http_client_send_core(c, 5, path, "", ex.req_buf, ex, ct, ex.no_cts)
}

pub fn http_client_delete_ct(c: HttpClient, path: str, mut ex: HttpExchange, mut ct: CancelToken) -> int {
    ex.meta[14] = 0
    ex.meta[15] = 0
    return http_client_send_core(c, 4, path, "", ex.req_buf, ex, ct, ex.no_cts)
}

pub fn http_client_post_bytes_ct(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    mut ct: CancelToken
) -> int {
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    return http_client_send_core(c, 2, path, content_type, body, ex, ct, ex.no_cts)
}

pub fn http_client_put_bytes_ct(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    mut ct: CancelToken
) -> int {
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    return http_client_send_core(c, 3, path, content_type, body, ex, ct, ex.no_cts)
}

pub fn http_client_send(
    c: HttpClient,
    method: int,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange
) -> int {
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    mut no_ct = ex.no_ct
    return http_client_send_core(c, method, path, content_type, body, ex, no_ct, ex.no_cts)
}

pub fn http_client_get(c: HttpClient, path: str, mut ex: HttpExchange) -> int {
    return http_client_send(c, 1, path, "", ex.req_buf, 0, 0, ex)
}

pub fn http_client_head(c: HttpClient, path: str, mut ex: HttpExchange) -> int {
    return http_client_send(c, 5, path, "", ex.req_buf, 0, 0, ex)
}

pub fn http_client_delete(c: HttpClient, path: str, mut ex: HttpExchange) -> int {
    return http_client_send(c, 4, path, "", ex.req_buf, 0, 0, ex)
}

pub fn http_client_post_bytes(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange
) -> int {
    return http_client_send(c, 2, path, content_type, body, body_off, body_len, ex)
}

pub fn http_client_put_bytes(
    c: HttpClient,
    path: str,
    content_type: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange
) -> int {
    return http_client_send(c, 3, path, content_type, body, body_off, body_len, ex)
}

// ---------------------------------------------------------------------------
// 7. Polly Hedging & Fallback Strategies
// ---------------------------------------------------------------------------

struct HttpHedgeRunner {
    m_ex1: Mutex<HttpExchange>,
    m_ex2: Mutex<HttpExchange>
}

struct HttpHedgeArg {
    path: str,
    worker_id: int,
    m_ex: Mutex<HttpExchange>,
    tok: HttpToken
}

pub fn http_hedge_runner_new(req_cap: int, resp_cap: int, max_hdrs: int) -> HttpHedgeRunner {
    return HttpHedgeRunner {
        m_ex1: mutex(http_exchange_new(req_cap, resp_cap, max_hdrs)),
        m_ex2: mutex(http_exchange_new(req_cap, resp_cap, max_hdrs))
    }
}

fn http_exchange_copy_req_hdrs(src: HttpExchange, mut dst: HttpExchange) -> int {
    let chlen = src.meta[5]
    dst.meta[5] = chlen
    if chlen > 0 && chlen <= dst.custom_hdr_cap {
        buf_copy(dst.custom_hdrs, 0, src.custom_hdrs, 0, chlen)
    }
    return 0
}

fn http_exchange_copy_resp(src: HttpExchange, mut dst: HttpExchange) -> int {
    mut bytes_end = src.meta[2] + src.meta[3]
    if bytes_end > dst.resp_cap { bytes_end = dst.resp_cap }
    if bytes_end > 0 {
        buf_copy(dst.resp_buf, 0, src.resp_buf, 0, bytes_end)
    }
    mut hc = src.meta[4]
    if hc > dst.max_hdrs { hc = dst.max_hdrs }
    mut i = 0
    while i < hc {
        dst.hdr_noff[i] = src.hdr_noff[i]
        dst.hdr_nlen[i] = src.hdr_nlen[i]
        dst.hdr_voff[i] = src.hdr_voff[i]
        dst.hdr_vlen[i] = src.hdr_vlen[i]
        i += 1
    }
    buf_copy(dst.meta, 0, src.meta, 0, 20)
    dst.meta[4] = hc
    return 0
}

fn http_hedge_worker_tok(c: HttpClient, arg: HttpHedgeArg, ch) -> int {
    let rc = arg.m_ex.lock(ex => http_client_get_tok(c, arg.path, ex, arg.tok))
    let st = arg.m_ex.lock(ex => ex.meta[0])
    if rc == 0 && st < 500 {
        ch.send(arg.worker_id)
    } else {
        ch.send(10 + arg.worker_id)
    }
    return rc
}

pub fn http_client_get_hedged_tok(
    c: HttpClient,
    path: str,
    runner: HttpHedgeRunner,
    mut ex_out: HttpExchange,
    mut tok: HttpToken
) -> int {
    let r0 = http_tok_reason(tok)
    if r0 != 0 {
        http_record_metric(c.factory, 14)
        ex_out.meta[1] = -110
        ex_out.meta[19] = r0
        return -110
    }
    runner.m_ex1.lock(s => http_exchange_copy_req_hdrs(ex_out, s))
    let ch = chan(4)

    mut p_cts = tok.cts
    mut cts1 = http_cts_new()
    http_cts_link(cts1, p_cts)
    mut tok1 = http_cts_token(cts1)
    mut m1 = runner.m_ex1
    let arg1 = HttpHedgeArg { path: path, worker_id: 1, m_ex: m1, tok: tok1 }
    let t1 = spawn http_hedge_worker_tok(c, arg1, ch)

    mut wait_delay = c.cfg.hedge_delay_ms
    if wait_delay < 0 { wait_delay = 0 }
    let wait_deadline = clock_ns() + wait_delay * 1000000
    mut first = -2
    while 1 {
        let cr = http_tok_reason(tok)
        if cr != 0 {
            http_cts_cancel(cts1)
            let _r1 = await t1
            http_record_metric(c.factory, 14)
            ex_out.meta[1] = -110
            ex_out.meta[19] = cr
            ch.close()
            return -110
        }
        let v = ch.try_recv()
        if v != -1 {
            first = v
            break
        }
        if clock_ns() >= wait_deadline { break }
        io_sleep(2)
    }

    if first == 1 {
        let rc1 = await t1
        runner.m_ex1.lock(s => http_exchange_copy_resp(s, ex_out))
        ex_out.meta[16] = 0
        ch.close()
        return rc1
    }

    // Launch hedged second attempt with instant io_shutdown cancellation of slower branch
    mut pending = 1
    if first == 11 { pending = 0 }
    http_record_metric(c.factory, 17)
    runner.m_ex2.lock(s => http_exchange_copy_req_hdrs(ex_out, s))
    mut cts2 = http_cts_new()
    http_cts_link(cts2, p_cts)
    mut tok2 = http_cts_token(cts2)
    mut m2 = runner.m_ex2
    let arg2 = HttpHedgeArg { path: path, worker_id: 2, m_ex: m2, tok: tok2 }
    let t2 = spawn http_hedge_worker_tok(c, arg2, ch)
    pending += 1

    mut winner = 0
    while pending > 0 && winner == 0 {
        let cr = http_tok_reason(tok)
        if cr != 0 {
            http_cts_cancel(cts1)
            http_cts_cancel(cts2)
            let _a1 = await t1
            let _a2 = await t2
            http_record_metric(c.factory, 14)
            ex_out.meta[1] = -110
            ex_out.meta[19] = cr
            ch.close()
            return -110
        }
        let msg = ch.try_recv()
        if msg == -1 {
            io_sleep(2)
        } else if msg == 1 {
            winner = 1
            http_cts_cancel(cts2)
        } else if msg == 2 {
            winner = 2
            http_cts_cancel(cts1)
        } else {
            pending -= 1
        }
    }

    let rc1 = await t1
    let rc2 = await t2
    ch.close()

    if winner == 2 {
        runner.m_ex2.lock(s => http_exchange_copy_resp(s, ex_out))
        ex_out.meta[16] = 1
        http_record_metric(c.factory, 18)
        return rc2
    }
    if winner == 1 {
        runner.m_ex1.lock(s => http_exchange_copy_resp(s, ex_out))
        ex_out.meta[16] = 0
        return rc1
    }

    runner.m_ex2.lock(s => http_exchange_copy_resp(s, ex_out))
    ex_out.meta[16] = 0
    return rc2
}

pub fn http_client_get_hedged_ct(
    c: HttpClient,
    path: str,
    runner: HttpHedgeRunner,
    mut ex_out: HttpExchange,
    mut ct: CancelToken
) -> int {
    mut bridge = http_cts_new()
    http_cts_link_native(bridge, ct)
    mut tok = http_cts_token(bridge)
    return http_client_get_hedged_tok(c, path, runner, ex_out, tok)
}

pub fn http_client_get_with_fallback_tok(
    primary: HttpClient,
    fallback: HttpClient,
    path: str,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    let rc1 = http_client_get_tok(primary, path, ex, tok)
    if rc1 == 0 && http_resp_status(ex) < 500 {
        ex.meta[17] = 0
        return 0
    }
    let cr = http_tok_reason(tok)
    if rc1 == -110 || cr != 0 {
        ex.meta[1] = -110
        if ex.meta[19] == 0 && cr != 0 { ex.meta[19] = cr }
        return -110
    }
    http_record_metric(primary.factory, 19)
    let rc2 = http_client_get_tok(fallback, path, ex, tok)
    if rc2 == 0 { ex.meta[17] = 1 }
    return rc2
}

pub fn http_client_get_with_fallback_ct(
    primary: HttpClient,
    fallback: HttpClient,
    path: str,
    mut ex: HttpExchange,
    mut ct: CancelToken
) -> int {
    let rc1 = http_client_get_ct(primary, path, ex, ct)
    if rc1 == 0 && http_resp_status(ex) < 500 {
        ex.meta[17] = 0
        return 0
    }
    if rc1 == -110 || ct.cancel_check() {
        ex.meta[1] = -110
        return -110
    }
    http_record_metric(primary.factory, 19)
    let rc2 = http_client_get_ct(fallback, path, ex, ct)
    if rc2 == 0 { ex.meta[17] = 1 }
    return rc2
}

// ---------------------------------------------------------------------------
// 15. `HttpStream` — Zero-Alloc Streaming Response Reader (CL + Chunked + Keep-Alive)
// ---------------------------------------------------------------------------
//
// `st` i64_buf(16):
//   [0]=fd, [1]=tls, [2]=created_ns, [3]=open(1/0),
//   [4]=mode (0=empty, 1=content-length, 2=chunked, 3=eof),
//   [5]=remaining, [6]=buf_pos, [7]=buf_end, [8]=eof(1/0),
//   [9]=close_conn(1/0), [10]=err, [11]=chunk_state (0=size, 1=data, 2=crlf, 3=done),
//   [12]=total_read, [13]=deadline_ns

struct HttpStream {
    client: HttpClient,
    ex: HttpExchange,
    cts: HttpCts,
    st: i64_buf
}

fn http_stream_err_ret(mut c: HttpClient, mut ex: HttpExchange, err: int) -> HttpStream {
    mut st = i64_buf(16)
    st[0] = -1
    st[3] = 0
    st[8] = 1
    st[10] = err
    ex.meta[1] = err
    mut e_cts = ex.no_cts
    return HttpStream { client: c, ex: ex, cts: e_cts, st: st }
}

fn http_wire_read_into_ct(
    fd: int,
    tls: int,
    mut dst: u8_buf,
    off: int,
    cap: int,
    deadline_ns: int,
    cts: HttpCts
) -> int {
    while 1 {
        let cr = http_cts_reason_depth(cts, 0)
        if cr != 0 { return -110 }
        let rem_ms = (deadline_ns - clock_ns()) / 1000000
        if rem_ms <= 0 { return -104 }
        mut sl = rem_ms
        if atomic_load(cts.active_flag) != 0 && atomic_load(cts.has_native) == 0 && atomic_load(cts.deadline_ns) == 0 {
            if sl > 200 { sl = 200 }
        } else if sl > 25 {
            sl = 25
        }
        mut nr = 0
        if tls > 0 {
            nr = io_tls_net(tls, 1, dst, off, cap, sl)
        } else {
            nr = io_net_read(fd, dst, off, cap, sl)
        }
        if nr > 0 {
            let br = http_cts_charge_bytes_depth(cts, nr, 0)
            if br != 0 { return -110 }
            return nr
        }
        if nr != -60 {
            let cr2 = http_cts_reason_depth(cts, 0)
            if cr2 != 0 { return -110 }
            return nr
        }
    }
    return -103
}

fn http_stream_open_core(
    mut c: HttpClient,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    mut ex: HttpExchange,
    cts: HttpCts,
    mut st: i64_buf
) -> int {
    let body_off = packed_ob >> 24
    let body_len = packed_ob & 16777215
    http_exchange_reset(ex)
    ex.meta[14] = body_off
    ex.meta[15] = body_len
    st[0] = -1
    st[1] = 0
    st[3] = 0
    st[8] = 1
    st[12] = 0
    let req_len = http_build_request(c, method, path, "", body, body_off, body_len, ex)
    if req_len < 0 { st[10] = req_len; ex.meta[1] = req_len; return req_len }

    let t_start = clock_ns()
    let total_deadline = t_start + c.cfg.total_timeout_ms * 1000000
    ex.meta[20] = total_deadline

    let enter_rc = c.factory.pool.lock(pst => http_resilience_enter_locked(pst, c, t_start))
    if enter_rc != 0 { st[10] = enter_rc; ex.meta[1] = enter_rc; return enter_rc }

    mut lease_out = ex.lease_tmp
    mut lease_rc = -1
    let wait_dl = t_start + c.cfg.connect_timeout_ms * 1000000
    mut first_count = 1
    while 1 {
        let cr0 = http_cts_reason_depth(cts, 0)
        if cr0 != 0 {
            mut fin = i64_buf(4); fin[0] = -110
            c.factory.pool.lock(pst => http_resilience_finish_locked(pst, c, fin))
            st[10] = -110
            ex.meta[1] = -110
            ex.meta[19] = cr0
            return -110
        }
        let lnow = clock_ns()
        lease_rc = c.factory.pool.lock(pst => http_pool_lease_step_locked(pst, c, lnow, first_count, lease_out))
        first_count = 0
        if lease_rc == 2 {
            http_close_conn(ex.lease_tmp[0], ex.lease_tmp[1])
        } else if lease_rc == -1 {
            if clock_ns() >= wait_dl || clock_ns() >= total_deadline {
                mut fin = i64_buf(4); fin[0] = -109
                c.factory.pool.lock(pst => http_resilience_finish_locked(pst, c, fin))
                st[10] = -109
                ex.meta[1] = -109
                return -109
            }
            io_sleep(1)
        } else {
            break
        }
    }

    if lease_rc == -2 {
        mut fin = i64_buf(4); fin[0] = -107
        c.factory.pool.lock(pst => http_resilience_finish_locked(pst, c, fin))
        st[10] = -107
        ex.meta[1] = -107
        return -107
    }

    mut fd = ex.lease_tmp[0]
    mut tls = ex.lease_tmp[1]
    let created_ns = ex.lease_tmp[2]
    if lease_rc == 1 { ex.meta[6] = 1 } else { ex.meta[6] = 0 }

    mut err = 0
    if fd < 0 {
        let cmo = http_rem_timeout_ms(total_deadline, c.cfg.connect_timeout_ms)
        if cmo <= 0 {
            err = -104
        } else {
            fd = io_net_dial(c.cfg.host, c.cfg.port, cmo)
            if fd < 0 {
                err = -101
            } else {
                let ar = http_cts_attach_fd_depth(cts, fd, 0)
                if ar != 0 {
                    err = -110
                } else if c.cfg.is_tls != 0 {
                    if c.factory.tls_ctx <= 0 { err = -108 }
                    else {
                        tls = io_tls_start(c.factory.tls_ctx, fd, c.cfg.host)
                        if tls <= 0 { err = -108 }
                        else {
                            let hmo = http_rem_timeout_ms(total_deadline, c.cfg.connect_timeout_ms)
                            if io_tls_net(tls, 0, ex.req_buf, 0, 0, hmo) != 1 { err = -108 }
                        }
                    }
                }
            }
        }
    } else {
        if http_cts_attach_fd_depth(cts, fd, 0) != 0 { err = -110 }
    }

    mut no_ct = ex.no_ct
    if err == 0 {
        let wn = http_wire_write_ex_ct(fd, tls, ex, req_len, no_ct, cts)
        if wn < 0 { err = -102 }
        if wn == -110 || wn == -104 { err = wn }
    }

    mut total = 0
    mut hdr_end = -1
    if err == 0 {
        while 1 {
            if total >= ex.resp_cap { err = -106; break }
            let nr = http_wire_read_ex_ct(fd, tls, ex, total, ex.resp_cap - total, no_ct, cts)
            if nr == -110 || nr == -104 { err = nr; break }
            if nr < 0 { err = -103; break }
            if nr == 0 { err = -105; break }
            mut sf = total - 3
            if sf < 0 { sf = 0 }
            total += nr
            hdr_end = http_find_crlfcrlf(ex.resp_buf, sf, total)
            if hdr_end >= 0 { break }
        }
    }
    if err == 0 {
        if http_parse_response_headers(ex, hdr_end) != 0 { err = -105 }
    }

    if err != 0 {
        if fd >= 0 { http_cts_detach_fd_depth(cts, fd, 0) }
        mut rel_out = ex.rel_tmp
        rel_out[0] = fd
        rel_out[1] = tls
        rel_out[2] = created_ns
        rel_out[3] = clock_ns()
        rel_out[4] = 0
        rel_out[5] = 1
        c.factory.pool.lock(pst => http_pool_release_locked(pst, c, rel_out))
        if rel_out[0] >= 0 || rel_out[1] > 0 {
            http_close_conn(rel_out[0], rel_out[1])
        }
        mut fin = i64_buf(4); fin[0] = err
        c.factory.pool.lock(pst => http_resilience_finish_locked(pst, c, fin))
        st[10] = err
        ex.meta[1] = err
        return err
    }

    let status = ex.meta[0]
    let body_start = hdr_end + 4
    let cl = ex.meta[11]
    let chunked = ex.meta[12]
    let no_body = method == 5 || status == 204 || status == 304 || (status >= 100 && status < 200)

    mut mode = 3
    mut rem = 0
    mut eof = 0
    if no_body {
        mode = 0
        eof = 1
    } else if chunked != 0 {
        mode = 2
    } else if cl >= 0 {
        mode = 1
        rem = cl
        if rem == 0 { eof = 1 }
    }

    st[0] = fd
    st[1] = tls
    st[2] = created_ns
    st[3] = 1
    st[4] = mode
    st[5] = rem
    st[6] = body_start
    st[7] = total
    st[8] = eof
    st[9] = ex.meta[9]
    st[10] = 0
    st[11] = 0
    st[12] = 0
    st[13] = total_deadline
    return 0
}

pub fn http_stream_open_send_tok(
    mut c: HttpClient,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    mut tok: HttpToken
) -> HttpStream {
    mut cts = tok.cts
    mut st = i64_buf(16)
    let packed = (body_off << 24) + (body_len & 16777215)
    let rc = http_stream_open_core(c, method, path, body, packed, ex, cts, st)
    if rc != 0 {
        return http_stream_err_ret(c, ex, rc)
    }
    return HttpStream { client: c, ex: ex, cts: cts, st: st }
}

pub fn http_stream_open_get_tok(mut c: HttpClient, path: str, mut ex: HttpExchange, mut tok: HttpToken) -> HttpStream {
    return http_stream_open_send_tok(c, 1, path, ex.req_buf, 0, 0, ex, tok)
}

pub fn http_stream_open_get(mut c: HttpClient, path: str, mut ex: HttpExchange) -> HttpStream {
    mut nc = ex.no_cts
    mut tok = HttpToken { cts: nc }
    return http_stream_open_send_tok(c, 1, path, ex.req_buf, 0, 0, ex, tok)
}

fn http_stream_compact_core(mut ex: HttpExchange, mut st: i64_buf) -> int {
    let pos = st[6]
    let end = st[7]
    let avail = end - pos
    if pos > 0 {
        if avail > 0 {
            buf_copy(ex.resp_buf, 0, ex.resp_buf, pos, avail)
        }
        st[6] = 0
        st[7] = avail
    }
    return 0
}

fn http_stream_fill_core(mut ex: HttpExchange, cts: HttpCts, mut st: i64_buf) -> int {
    http_stream_compact_core(ex, st)
    let end = st[7]
    if end >= ex.resp_cap {
        st[10] = -106
        return -106
    }
    let nr = http_wire_read_into_ct(st[0], st[1], ex.resp_buf, end, ex.resp_cap - end, st[13], cts)
    if nr > 0 {
        st[7] = end + nr
    } else if nr < 0 {
        st[10] = nr
    }
    return nr
}

fn http_stream_read_core(
    mut ex: HttpExchange,
    cts: HttpCts,
    mut st: i64_buf,
    mut dst: u8_buf,
    off: int,
    max_len: int
) -> int {
    if st[3] == 0 { return -105 }
    if st[10] != 0 { return st[10] }
    if st[8] != 0 { return 0 }
    if max_len <= 0 { return 0 }

    let mode = st[4]
    if mode == 0 {
        st[8] = 1
        return 0
    }

    mut written = 0
    if mode == 1 {
        while written < max_len && st[5] > 0 {
            let avail = st[7] - st[6]
            if avail > 0 {
                mut take = max_len - written
                if take > avail { take = avail }
                if take > st[5] { take = st[5] }
                buf_copy(dst, off + written, ex.resp_buf, st[6], take)
                st[6] = st[6] + take
                st[5] = st[5] - take
                st[12] = st[12] + take
                written += take
                if st[5] == 0 { st[8] = 1; break }
            } else {
                mut want = max_len - written
                if want > st[5] { want = st[5] }
                let nr = http_wire_read_into_ct(st[0], st[1], dst, off + written, want, st[13], cts)
                if nr == -110 || nr == -104 { st[10] = nr; return nr }
                if nr < 0 { st[10] = -103; return -103 }
                if nr == 0 { st[10] = -105; return -105 }
                st[5] = st[5] - nr
                st[12] = st[12] + nr
                written += nr
                if st[5] == 0 { st[8] = 1 }
                break
            }
        }
        return written
    }

    if mode == 3 {
        let avail = st[7] - st[6]
        if avail > 0 {
            mut take = max_len
            if take > avail { take = avail }
            buf_copy(dst, off, ex.resp_buf, st[6], take)
            st[6] = st[6] + take
            st[12] = st[12] + take
            return take
        }
        let nr = http_wire_read_into_ct(st[0], st[1], dst, off, max_len, st[13], cts)
        if nr == -110 || nr == -104 { st[10] = nr; return nr }
        if nr < 0 { st[10] = -103; return -103 }
        if nr == 0 { st[8] = 1; st[9] = 1; return 0 }
        st[12] = st[12] + nr
        return nr
    }

    while written < max_len && st[8] == 0 {
        let cst = st[11]
        if cst == 0 {
            mut eol = http_find_crlf(ex.resp_buf, st[6], st[7])
            while eol < 0 {
                let nr = http_stream_fill_core(ex, cts, st)
                if nr <= 0 {
                    if nr == 0 { st[10] = -105 }
                    if written > 0 { return written }
                    if st[10] != 0 { return st[10] }
                    return -105
                }
                eol = http_find_crlf(ex.resp_buf, st[6], st[7])
            }
            let csz = http_parse_hex_line(ex.resp_buf, st[6], eol - st[6])
            if csz < 0 { st[10] = -105; return -105 }
            st[6] = eol + 2
            if csz == 0 {
                while 1 {
                    mut teol = http_find_crlf(ex.resp_buf, st[6], st[7])
                    while teol < 0 {
                        let nr = http_stream_fill_core(ex, cts, st)
                        if nr <= 0 {
                            if st[10] == 0 { st[10] = -105 }
                            if written > 0 { return written }
                            return st[10]
                        }
                        teol = http_find_crlf(ex.resp_buf, st[6], st[7])
                    }
                    let line_len = teol - st[6]
                    st[6] = teol + 2
                    if line_len == 0 { break }
                }
                st[11] = 3
                st[8] = 1
                break
            }
            st[5] = csz
            st[11] = 1
        } else if cst == 1 {
            let avail = st[7] - st[6]
            if avail > 0 {
                mut take = max_len - written
                if take > avail { take = avail }
                if take > st[5] { take = st[5] }
                buf_copy(dst, off + written, ex.resp_buf, st[6], take)
                st[6] = st[6] + take
                st[5] = st[5] - take
                st[12] = st[12] + take
                written += take
                if st[5] == 0 { st[11] = 2 }
            } else {
                let nr = http_stream_fill_core(ex, cts, st)
                if nr <= 0 {
                    if nr == 0 { st[10] = -105 }
                    if written > 0 { return written }
                    if st[10] != 0 { return st[10] }
                    return -105
                }
            }
        } else if cst == 2 {
            while st[7] - st[6] < 2 {
                let nr = http_stream_fill_core(ex, cts, st)
                if nr <= 0 {
                    if nr == 0 { st[10] = -105 }
                    if written > 0 { return written }
                    if st[10] != 0 { return st[10] }
                    return -105
                }
            }
            let pos = st[6]
            if ex.resp_buf[pos] != 13 || ex.resp_buf[pos + 1] != 10 {
                st[10] = -105
                if written > 0 { return written }
                return -105
            }
            st[6] = pos + 2
            st[11] = 0
        } else {
            st[8] = 1
        }
    }
    return written
}

fn http_stream_close_core(
    mut c: HttpClient,
    mut ex: HttpExchange,
    cts: HttpCts,
    mut st: i64_buf
) -> int {
    if st[3] == 0 { return 0 }
    st[3] = 0
    let fd = st[0]
    let tls = st[1]
    if fd >= 0 {
        http_cts_detach_fd_depth(cts, fd, 0)
    }
    let keep = st[8] != 0 && st[9] == 0 && st[10] == 0
    mut keep_i = 0
    if keep { keep_i = 1 }
    mut cb_out = 0
    if st[10] == -110 { cb_out = 2 }
    else if st[10] != 0 || http_is_retryable_status(c, ex.meta[0]) != 0 { cb_out = 1 }

    mut rel_out = ex.rel_tmp
    rel_out[0] = fd
    rel_out[1] = tls
    rel_out[2] = st[2]
    rel_out[3] = clock_ns()
    rel_out[4] = keep_i
    rel_out[5] = cb_out
    c.factory.pool.lock(pst => http_pool_release_locked(pst, c, rel_out))
    if rel_out[0] >= 0 || rel_out[1] > 0 {
        http_close_conn(rel_out[0], rel_out[1])
    }
    mut fin = i64_buf(4)
    fin[0] = st[10]
    fin[1] = ex.meta[0]
    c.factory.pool.lock(pst => http_resilience_finish_locked(pst, c, fin))
    st[0] = -1
    st[1] = 0
    return 0
}

pub fn http_stream_read(mut s: HttpStream, mut dst: u8_buf, off: int, max_len: int) -> int {
    return http_stream_read_core(s.ex, s.cts, s.st, dst, off, max_len)
}

pub fn http_stream_close(mut s: HttpStream) -> int {
    return http_stream_close_core(s.client, s.ex, s.cts, s.st)
}

pub fn http_stream_is_open(s: HttpStream) -> int { return s.st[3] }
pub fn http_stream_status(s: HttpStream) -> int { return s.ex.meta[0] }
pub fn http_stream_err(s: HttpStream) -> int { return s.st[10] }
pub fn http_stream_total_read(s: HttpStream) -> int { return s.st[12] }

// ---------------------------------------------------------------------------
// 16. `HttpAsyncPool` — Zero-Alloc M:N kqueue Worker Pool, `HttpExchange`-Slots & `batch_get`
// ---------------------------------------------------------------------------
//
// `HttpAsyncState.cfg` (i64_buf(4)):
//   [0]=max_slots, [1]=req_cap, [2]=resp_cap, [3]=max_hdrs
//
// `slot_meta` (max_slots * 24):
//   [0]=state(0=free,1=queued,2=running,3=done,4=awaited), [1]=method,
//   [2]=path_len, [3]=req_body_len, [4]=rc, [5]=status,
//   [6]=resp_body_off, [7]=resp_body_len, [8]=hdr_count, [9]=was_reused,
//   [10]=attempts, [11]=latency_ns, [12]=retry_after_ms, [13]=cancel_reason,
//   [14]=flags(bit0=use_batch_cts, bit1=fail_fast, bit2=use_ext_cts),
//   [15]=resp_total_bytes

struct HttpAsyncState {
    cfg: i64_buf,
    req_arena: u8_buf,
    resp_arena: u8_buf,
    hdr_spans: i64_buf,
    slot_meta: i64_buf,
    work_q: i64_buf,
    done_q: i64_buf,
    ext_cts: HttpCts,
    has_ext_cts: int,
    ci_scratch: u8_buf
}

struct HttpAsyncPool {
    client: HttpClient,
    max_slots: int,
    req_cap: int,
    resp_cap: int,
    max_hdrs: int,
    num_workers: int,
    state: Mutex<HttpAsyncState>,
    batch_cts: HttpCts,
    empty_buf: u8_buf,
    work_cnt: atomic_i64,
    done_cnt: atomic_i64,
    stop_flag: atomic_i64,
    workers_alive: atomic_i64,
    started_flag: atomic_i64
}

fn http_ring_push(mut q: i64_buf, val: int) -> int {
    let tail = q[1]
    let cap = q[2]
    q[3 + (tail % cap)] = val
    q[1] = tail + 1
    return 0
}

fn http_ring_pop(mut q: i64_buf) -> int {
    let head = q[0]
    let tail = q[1]
    if head >= tail { return -1 }
    let cap = q[2]
    let val = q[3 + (head % cap)]
    q[0] = head + 1
    if head + 1 == tail {
        q[0] = 0
        q[1] = 0
    }
    return val
}

fn http_ring_pop_target(mut q: i64_buf, target: int) -> int {
    let head = q[0]
    let tail = q[1]
    let cap = q[2]
    mut i = head
    while i < tail {
        if q[3 + (i % cap)] == target {
            mut j = i
            while j > head {
                q[3 + (j % cap)] = q[3 + ((j - 1) % cap)]
                j -= 1
            }
            q[0] = head + 1
            if head + 1 == tail {
                q[0] = 0
                q[1] = 0
            }
            return 1
        }
        i += 1
    }
    return 0
}

fn http_async_pop_work_locked(
    mut st: HttpAsyncState,
    mut w_body: u8_buf,
    mut w_info: i64_buf
) -> int {
    let sid = http_ring_pop(st.work_q)
    if sid < 0 { return -1 }
    let base = sid * 24
    st.slot_meta[base] = 2
    let req_cap = st.cfg[1]
    let plen = st.slot_meta[base + 2]
    let blen = st.slot_meta[base + 3]
    let flags = st.slot_meta[base + 14]
    w_info[0] = sid
    w_info[1] = st.slot_meta[base + 1]
    w_info[2] = plen
    w_info[3] = blen
    w_info[4] = flags & 1
    w_info[5] = (flags >> 1) & 1
    mut use_ext = (flags >> 2) & 1
    if st.has_ext_cts == 0 { use_ext = 0 }
    w_info[7] = use_ext
    if plen + blen > 0 {
        buf_copy(w_body, 0, st.req_arena, sid * req_cap, plen + blen)
    }
    return sid
}

fn http_async_finish_slot_locked(
    mut st: HttpAsyncState,
    w_ex: HttpExchange,
    w_info: i64_buf
) -> int {
    let sid = w_info[0]
    let base = sid * 24
    let rscap = st.cfg[2]
    let mh = st.cfg[3]
    let boff_src = w_ex.meta[2]
    let blen_src = w_ex.meta[3]

    mut tot = 0
    mut boff_save = 0
    mut blen_save = 0
    mut hc = 0
    if blen_src >= 0 && boff_src >= 0 {
        if boff_src + blen_src <= rscap {
            tot = boff_src + blen_src
            boff_save = boff_src
            blen_save = blen_src
            if tot > 0 {
                buf_copy(st.resp_arena, sid * rscap, w_ex.resp_buf, 0, tot)
            }
            hc = w_ex.meta[4]
            if hc > mh { hc = mh }
            mut h = 0
            while h < hc {
                let hs = (sid * mh + h) * 4
                st.hdr_spans[hs] = w_ex.hdr_noff[h]
                st.hdr_spans[hs + 1] = w_ex.hdr_nlen[h]
                st.hdr_spans[hs + 2] = w_ex.hdr_voff[h]
                st.hdr_spans[hs + 3] = w_ex.hdr_vlen[h]
                h += 1
            }
        } else if blen_src <= rscap {
            tot = blen_src
            boff_save = 0
            blen_save = blen_src
            if blen_src > 0 {
                buf_copy(st.resp_arena, sid * rscap, w_ex.resp_buf, boff_src, blen_src)
            }
        } else {
            tot = rscap
            boff_save = 0
            blen_save = rscap
            buf_copy(st.resp_arena, sid * rscap, w_ex.resp_buf, boff_src, rscap)
        }
    }

    st.slot_meta[base + 4] = w_info[6]
    st.slot_meta[base + 5] = w_ex.meta[0]
    st.slot_meta[base + 6] = boff_save
    st.slot_meta[base + 7] = blen_save
    st.slot_meta[base + 8] = hc
    st.slot_meta[base + 9] = w_ex.meta[6]
    st.slot_meta[base + 10] = w_ex.meta[7]
    st.slot_meta[base + 11] = w_ex.meta[8]
    st.slot_meta[base + 12] = w_ex.meta[13]
    st.slot_meta[base + 13] = w_ex.meta[19]
    st.slot_meta[base + 15] = tot
    st.slot_meta[base] = 3
    http_ring_push(st.done_q, sid)
    return 0
}

fn http_cts_link_p2(mut child: HttpCts, mut p2: HttpCts) -> int {
    child.p2 = p2
    atomic_store(child.has_p2, 1)
    return 0
}

fn http_async_link_ext_locked(mut st: HttpAsyncState, mut w_cts: HttpCts) -> int {
    if st.has_ext_cts != 0 {
        return http_cts_link(w_cts, st.ext_cts)
    }
    return 0
}

fn http_async_worker(pool: HttpAsyncPool, wid: int) -> int {
    mut w_ex = http_exchange_new(pool.req_cap, pool.resp_cap, pool.max_hdrs)
    mut w_cts = http_cts_new()
    mut w_body = u8_buf(pool.req_cap)
    mut w_info = i64_buf(10)
    mut bcts = http_cts_wrap(pool.batch_cts, 0)

    while 1 {
        mut spins = 0
        while atomic_load(pool.work_cnt) == 0 && atomic_load(pool.stop_flag) == 0 {
            if spins < 8192 {
                io_sleep(0)
                spins += 1
            } else {
                io_sleep(1)
            }
        }
        if atomic_load(pool.stop_flag) != 0 { break }

        let sid = pool.state.lock(st => http_async_pop_work_locked(st, w_body, w_info))
        if sid < 0 {
            io_sleep(0)
        } else {
            let _dec = atomic_add(pool.work_cnt, -1)
            let method = w_info[1]
            let plen = w_info[2]
            let blen = w_info[3]
            let use_batch = w_info[4]
            let fail_fast = w_info[5]
            let use_ext = w_info[7]
            let path = str_from_u8(w_body, 0, plen)

            http_exchange_reset(w_ex)
            w_ex.meta[14] = plen
            w_ex.meta[15] = blen
            mut no_ct = w_ex.no_ct

            let _rst = http_cts_try_reset(w_cts)
            if use_ext != 0 {
                let _lc = pool.state.lock(st => http_async_link_ext_locked(st, w_cts))
            }
            if use_batch != 0 {
                let _lp2 = http_cts_link_p2(w_cts, bcts)
            }

            let rc = http_client_send_core(pool.client, method, path, "", w_body, w_ex, no_ct, w_cts)
            w_info[6] = rc
            if fail_fast != 0 && (rc != 0 || w_ex.meta[0] >= 500) {
                let _c = http_cts_cancel(bcts)
            }
            let _rst2 = http_cts_try_reset(w_cts)
            pool.state.lock(st => http_async_finish_slot_locked(st, w_ex, w_info))
            let _inc = atomic_add(pool.done_cnt, 1)
        }
    }
    let _prev = atomic_add(pool.workers_alive, -1)
    return wid & 0
}

pub fn http_async_pool_new(
    mut client: HttpClient,
    num_workers: int,
    max_slots: int,
    req_cap: int,
    resp_cap: int,
    max_hdrs: int
) -> HttpAsyncPool {
    mut nw = num_workers
    if nw <= 0 { nw = 1 }
    mut ms = max_slots
    if ms < nw { ms = nw }
    mut rq_cap = req_cap
    if rq_cap < 256 { rq_cap = 256 }
    mut rs_cap = resp_cap
    if rs_cap < 512 { rs_cap = 512 }
    mut mh = max_hdrs
    if mh < 8 { mh = 8 }

    mut cfg_b = i64_buf(4)
    cfg_b[0] = ms
    cfg_b[1] = rq_cap
    cfg_b[2] = rs_cap
    cfg_b[3] = mh

    let qcap = ms + 4
    mut wq = i64_buf(qcap + 4)
    wq[2] = qcap
    mut dq = i64_buf(qcap + 4)
    dq[2] = qcap
    mut st = HttpAsyncState {
        cfg: cfg_b,
        req_arena: u8_buf(ms * rq_cap),
        resp_arena: u8_buf(ms * rs_cap),
        hdr_spans: i64_buf(ms * mh * 4),
        slot_meta: i64_buf(ms * 24),
        work_q: wq,
        done_q: dq,
        ext_cts: http_cts_make_internal(0),
        has_ext_cts: 0,
        ci_scratch: u8_buf(256)
    }
    mut bcts = http_cts_new()

    return HttpAsyncPool {
        client: client,
        max_slots: ms,
        req_cap: rq_cap,
        resp_cap: rs_cap,
        max_hdrs: mh,
        num_workers: nw,
        state: mutex(st),
        batch_cts: bcts,
        empty_buf: u8_buf(1),
        work_cnt: atomic_i64(0),
        done_cnt: atomic_i64(0),
        stop_flag: atomic_i64(0),
        workers_alive: atomic_i64(0),
        started_flag: atomic_i64(0)
    }
}

fn http_async_ensure_workers(pool: HttpAsyncPool) -> int {
    if atomic_cas(pool.started_flag, 0, 1) == 1 {
        let _wset = atomic_add(pool.workers_alive, pool.num_workers)
        mut i = 0
        while i < pool.num_workers {
            let _w = spawn http_async_worker(pool, i)
            i += 1
        }
    }
    return 0
}

fn http_cts_wrap(c: HttpCts, depth: int) -> HttpCts {
    let h1 = depth < 4 && atomic_load(c.has_p1) != 0
    let h2 = depth < 4 && atomic_load(c.has_p2) != 0
    if h1 && h2 {
        mut w1 = http_cts_wrap(c.p1, depth + 1)
        mut w2 = http_cts_wrap(c.p2, depth + 1)
        return HttpCts {
            active_flag: c.active_flag, state: c.state, deadline_ns: c.deadline_ns,
            byte_budget: c.byte_budget, used_bytes: c.used_bytes,
            attempt_budget: c.attempt_budget, used_attempts: c.used_attempts,
            fd_mu: c.fd_mu, has_p1: c.has_p1, has_p2: c.has_p2,
            has_native: atomic_i64(0), native_ct: cancel_token(0), p1: w1, p2: w2
        }
    }
    if h1 {
        mut w1 = http_cts_wrap(c.p1, depth + 1)
        return HttpCts {
            active_flag: c.active_flag, state: c.state, deadline_ns: c.deadline_ns,
            byte_budget: c.byte_budget, used_bytes: c.used_bytes,
            attempt_budget: c.attempt_budget, used_attempts: c.used_attempts,
            fd_mu: c.fd_mu, has_p1: c.has_p1, has_p2: c.has_p2,
            has_native: atomic_i64(0), native_ct: cancel_token(0), p1: w1
        }
    }
    if h2 {
        mut w2 = http_cts_wrap(c.p2, depth + 1)
        return HttpCts {
            active_flag: c.active_flag, state: c.state, deadline_ns: c.deadline_ns,
            byte_budget: c.byte_budget, used_bytes: c.used_bytes,
            attempt_budget: c.attempt_budget, used_attempts: c.used_attempts,
            fd_mu: c.fd_mu, has_p1: c.has_p1, has_p2: c.has_p2,
            has_native: atomic_i64(0), native_ct: cancel_token(0), p2: w2
        }
    }
    return HttpCts {
        active_flag: c.active_flag, state: c.state, deadline_ns: c.deadline_ns,
        byte_budget: c.byte_budget, used_bytes: c.used_bytes,
        attempt_budget: c.attempt_budget, used_attempts: c.used_attempts,
        fd_mu: c.fd_mu, has_p1: c.has_p1, has_p2: c.has_p2,
        has_native: atomic_i64(0), native_ct: cancel_token(0)
    }
}

fn http_async_set_cts_locked(mut st: HttpAsyncState, mut c: HttpCts, act: int) -> int {
    st.has_ext_cts = act
    st.ext_cts = c
    return 0
}

pub fn http_async_set_cts(pool: HttpAsyncPool, cts: HttpCts) -> int {
    let act = atomic_load(cts.active_flag)
    mut wc = http_cts_wrap(cts, 0)
    return pool.state.lock(st => http_async_set_cts_locked(st, wc, act))
}

pub fn http_async_clear_cts(pool: HttpAsyncPool) -> int {
    return pool.state.lock(st => {
        st.has_ext_cts = 0
        0
    })
}

pub fn http_async_cancel_all(pool: HttpAsyncPool) -> int {
    return http_cts_cancel(pool.batch_cts)
}

fn http_async_init_slot_locked(
    mut st: HttpAsyncState,
    sid: int,
    method: int,
    plen: int,
    blen: int,
    flags: int
) -> int {
    let base = sid * 24
    st.slot_meta[base] = 1
    st.slot_meta[base + 1] = method
    st.slot_meta[base + 2] = plen
    st.slot_meta[base + 3] = blen
    st.slot_meta[base + 4] = 0
    st.slot_meta[base + 5] = 0
    st.slot_meta[base + 6] = 0
    st.slot_meta[base + 7] = 0
    st.slot_meta[base + 8] = 0
    st.slot_meta[base + 9] = 0
    st.slot_meta[base + 10] = 0
    st.slot_meta[base + 11] = 0
    st.slot_meta[base + 12] = -1
    st.slot_meta[base + 13] = 0
    st.slot_meta[base + 14] = flags
    st.slot_meta[base + 15] = 0
    return 0
}

fn http_async_find_free_slot_locked(st: HttpAsyncState) -> int {
    let max_slots = st.cfg[0]
    mut sid = -1
    mut i = 0
    while i < max_slots {
        if st.slot_meta[i * 24] == 0 {
            sid = i
            break
        }
        i += 1
    }
    return sid
}

fn http_async_submit_locked(
    mut st: HttpAsyncState,
    path: str,
    body: u8_buf,
    packed: int,
    blen: int
) -> int {
    let sid = http_async_find_free_slot_locked(st)
    if sid < 0 { return -109 }
    let plen = len(path)
    let method = packed & 255
    let flags = (packed >> 8) & 255
    let boff = packed >> 16
    let req_cap = st.cfg[1]
    http_async_init_slot_locked(st, sid, method, plen, blen, flags)
    let roff = sid * req_cap
    if plen > 0 { let _w = u8_write_str(st.req_arena, roff, path) }
    if blen > 0 { buf_copy(st.req_arena, roff + plen, body, boff, blen) }
    http_ring_push(st.work_q, sid)
    return sid
}

fn http_async_submit_bytes_locked(
    mut st: HttpAsyncState,
    paths_buf: u8_buf,
    poff: int,
    plen: int,
    packed_fo: int
) -> int {
    let req_cap = st.cfg[1]
    if plen > req_cap { return -106 }
    let sid = http_async_find_free_slot_locked(st)
    if sid < 0 { return -109 }
    let flags = packed_fo & 255
    let orig_idx = packed_fo >> 8
    http_async_init_slot_locked(st, sid, 1, plen, 0, flags)
    st.slot_meta[sid * 24 + 16] = orig_idx
    if plen > 0 {
        buf_copy(st.req_arena, sid * req_cap, paths_buf, poff, plen)
    }
    http_ring_push(st.work_q, sid)
    return sid
}

fn http_async_submit_core(
    pool: HttpAsyncPool,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    flags: int
) -> int {
    if atomic_load(pool.stop_flag) != 0 { return -110 }
    if len(path) + body_len > pool.req_cap { return -106 }
    let _ew = http_async_ensure_workers(pool)
    let packed = method + (flags << 8) + (body_off << 16)
    let sid = pool.state.lock(st => http_async_submit_locked(st, path, body, packed, body_len))
    if sid >= 0 {
        let _inc = atomic_add(pool.work_cnt, 1)
    }
    return sid
}

pub fn http_async_submit_send(
    pool: HttpAsyncPool,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int
) -> int {
    return http_async_submit_core(pool, method, path, body, body_off, body_len, 0)
}

pub fn http_async_submit_send_tok(
    pool: HttpAsyncPool,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    tok: HttpToken
) -> int {
    let act = atomic_load(tok.cts.active_flag)
    if act != 0 {
        let _sc = http_async_set_cts(pool, tok.cts)
        return http_async_submit_core(pool, method, path, body, body_off, body_len, 4)
    }
    return http_async_submit_core(pool, method, path, body, body_off, body_len, 0)
}

pub fn http_async_submit_get(pool: HttpAsyncPool, path: str) -> int {
    return http_async_submit_core(pool, 1, path, pool.empty_buf, 0, 0, 0)
}

pub fn http_async_submit_get_tok(pool: HttpAsyncPool, path: str, tok: HttpToken) -> int {
    let act = atomic_load(tok.cts.active_flag)
    if act != 0 {
        let _sc = http_async_set_cts(pool, tok.cts)
        return http_async_submit_core(pool, 1, path, pool.empty_buf, 0, 0, 4)
    }
    return http_async_submit_core(pool, 1, path, pool.empty_buf, 0, 0, 0)
}

fn http_async_copy_slot_to_ex_locked(st: HttpAsyncState, sid: int, mut out_ex: HttpExchange) -> int {
    let base = sid * 24
    let rscap = st.cfg[2]
    let mh = st.cfg[3]
    http_exchange_reset(out_ex)

    let tot = st.slot_meta[base + 15]
    let boff = st.slot_meta[base + 6]
    let blen = st.slot_meta[base + 7]
    if tot > 0 {
        if tot <= out_ex.resp_cap {
            buf_copy(out_ex.resp_buf, 0, st.resp_arena, sid * rscap, tot)
            out_ex.meta[2] = boff
            out_ex.meta[3] = blen
            mut nh = st.slot_meta[base + 8]
            if nh > out_ex.max_hdrs { nh = out_ex.max_hdrs }
            mut h = 0
            while h < nh {
                let hs = (sid * mh + h) * 4
                out_ex.hdr_noff[h] = st.hdr_spans[hs]
                out_ex.hdr_nlen[h] = st.hdr_spans[hs + 1]
                out_ex.hdr_voff[h] = st.hdr_spans[hs + 2]
                out_ex.hdr_vlen[h] = st.hdr_spans[hs + 3]
                h += 1
            }
            out_ex.meta[4] = nh
        } else {
            mut cpy = blen
            if cpy > out_ex.resp_cap { cpy = out_ex.resp_cap }
            if cpy > 0 {
                buf_copy(out_ex.resp_buf, 0, st.resp_arena, sid * rscap + boff, cpy)
            }
            out_ex.meta[2] = 0
            out_ex.meta[3] = cpy
            out_ex.meta[4] = 0
        }
    }

    let rc = st.slot_meta[base + 4]
    out_ex.meta[0] = st.slot_meta[base + 5]
    out_ex.meta[1] = rc
    out_ex.meta[6] = st.slot_meta[base + 9]
    out_ex.meta[7] = st.slot_meta[base + 10]
    out_ex.meta[8] = st.slot_meta[base + 11]
    out_ex.meta[13] = st.slot_meta[base + 12]
    out_ex.meta[19] = st.slot_meta[base + 13]
    return rc
}

pub fn http_async_slot_to_exchange(pool: HttpAsyncPool, slot_id: int, mut out_ex: HttpExchange) -> int {
    if slot_id < 0 || slot_id >= pool.max_slots { return -105 }
    return pool.state.lock(st => http_async_copy_slot_to_ex_locked(st, slot_id, out_ex))
}

pub fn http_async_await(pool: HttpAsyncPool, slot_id: int) -> int {
    if slot_id < 0 || slot_id >= pool.max_slots { return -105 }
    mut spins = 0
    while 1 {
        let rc_hit = pool.state.lock(st => {
            mut hit = 0
            if http_ring_pop_target(st.done_q, slot_id) != 0 {
                st.slot_meta[slot_id * 24] = 4
                hit = 1
            } else if st.slot_meta[slot_id * 24] == 4 {
                hit = 1
            }
            hit
        })
        if rc_hit != 0 {
            let _dec = atomic_add(pool.done_cnt, -1)
            return pool.state.lock(st => st.slot_meta[slot_id * 24 + 4])
        }
        if atomic_load(pool.stop_flag) != 0 { return -110 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -105
}

pub fn http_async_await_into(pool: HttpAsyncPool, slot_id: int, mut out_ex: HttpExchange) -> int {
    if slot_id < 0 || slot_id >= pool.max_slots { return -105 }
    mut spins = 0
    while 1 {
        let hit = pool.state.lock(st => {
            mut ok = 0
            if http_ring_pop_target(st.done_q, slot_id) != 0 || st.slot_meta[slot_id * 24] == 4 {
                let _rc = http_async_copy_slot_to_ex_locked(st, slot_id, out_ex)
                st.slot_meta[slot_id * 24] = 0
                ok = 1
            }
            ok
        })
        if hit != 0 {
            let _dec = atomic_add(pool.done_cnt, -1)
            return out_ex.meta[1]
        }
        if atomic_load(pool.stop_flag) != 0 { return -110 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -105
}

pub fn http_async_await_any(pool: HttpAsyncPool) -> int {
    mut spins = 0
    while 1 {
        if atomic_load(pool.done_cnt) > 0 {
            let sid = pool.state.lock(st => {
                let s = http_ring_pop(st.done_q)
                if s >= 0 { st.slot_meta[s * 24] = 4 }
                s
            })
            if sid >= 0 {
                let _dec = atomic_add(pool.done_cnt, -1)
                return sid
            }
        }
        if atomic_load(pool.stop_flag) != 0 { return -1 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -1
}

pub fn http_async_await_any_into(pool: HttpAsyncPool, mut out_ex: HttpExchange) -> int {
    mut spins = 0
    while 1 {
        if atomic_load(pool.done_cnt) > 0 {
            let sid = pool.state.lock(st => {
                let s = http_ring_pop(st.done_q)
                if s >= 0 {
                    let _rc = http_async_copy_slot_to_ex_locked(st, s, out_ex)
                    st.slot_meta[s * 24] = 0
                }
                s
            })
            if sid >= 0 {
                let _dec = atomic_add(pool.done_cnt, -1)
                return sid
            }
        }
        if atomic_load(pool.stop_flag) != 0 { return -1 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -1
}

pub fn http_async_rc(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 4])
}

pub fn http_async_status(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 5])
}

pub fn http_async_body_len(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 7])
}

pub fn http_async_header_count(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 8])
}

pub fn http_async_cancel_reason(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 13])
}

pub fn http_async_attempts(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 10])
}

pub fn http_async_latency_ns(pool: HttpAsyncPool, slot_id: int) -> int {
    return pool.state.lock(st => st.slot_meta[slot_id * 24 + 11])
}

pub fn http_async_body_eq(pool: HttpAsyncPool, slot_id: int, target: str) -> int {
    return pool.state.lock(st => {
        let base = slot_id * 24
        let bl = st.slot_meta[base + 7]
        mut eq = 0
        if bl == len(target) {
            let off = slot_id * st.cfg[2] + st.slot_meta[base + 6]
            eq = u8_eq(st.resp_arena, off, bl, target)
        }
        eq
    })
}

pub fn http_async_body_copy(pool: HttpAsyncPool, slot_id: int, mut dst: u8_buf, dst_off: int) -> int {
    return pool.state.lock(st => {
        let base = slot_id * 24
        let bl = st.slot_meta[base + 7]
        if bl > 0 {
            let off = slot_id * st.cfg[2] + st.slot_meta[base + 6]
            buf_copy(dst, dst_off, st.resp_arena, off, bl)
        }
        bl
    })
}

pub fn http_async_header_find(pool: HttpAsyncPool, slot_id: int, lower_name: str) -> int {
    return pool.state.lock(st => {
        let rscap = st.cfg[2]
        let mh = st.cfg[3]
        let hc = st.slot_meta[slot_id * 24 + 8]
        mut found = -1
        mut i = 0
        while i < hc {
            let hs = (slot_id * mh + i) * 4
            if http_ascii_eq_ci_buf(
                st.resp_arena,
                slot_id * rscap + st.hdr_spans[hs],
                st.hdr_spans[hs + 1],
                st.ci_scratch,
                lower_name
            ) != 0 {
                found = i
                break
            }
            i += 1
        }
        found
    })
}

pub fn http_async_header_val_eq(pool: HttpAsyncPool, slot_id: int, hidx: int, val: str) -> int {
    return pool.state.lock(st => {
        let rscap = st.cfg[2]
        let mh = st.cfg[3]
        let hc = st.slot_meta[slot_id * 24 + 8]
        mut eq = 0
        if hidx >= 0 && hidx < hc {
            let hs = (slot_id * mh + hidx) * 4
            let vl = st.hdr_spans[hs + 3]
            if vl == len(val) {
                eq = u8_eq(st.resp_arena, slot_id * rscap + st.hdr_spans[hs + 2], vl, val)
            }
        }
        eq
    })
}

pub fn http_async_header_copy(
    pool: HttpAsyncPool,
    slot_id: int,
    hidx: int,
    mut dst: u8_buf,
    dst_off: int
) -> int {
    return pool.state.lock(st => {
        let rscap = st.cfg[2]
        let mh = st.cfg[3]
        let hc = st.slot_meta[slot_id * 24 + 8]
        mut out = -1
        if hidx >= 0 && hidx < hc {
            let hs = (slot_id * mh + hidx) * 4
            let vl = st.hdr_spans[hs + 3]
            if vl > 0 {
                buf_copy(dst, dst_off, st.resp_arena, slot_id * rscap + st.hdr_spans[hs + 2], vl)
            }
            out = vl
        }
        out
    })
}

pub fn http_async_release(pool: HttpAsyncPool, slot_id: int) -> int {
    if slot_id < 0 || slot_id >= pool.max_slots { return -1 }
    return pool.state.lock(st => { st.slot_meta[slot_id * 24] = 0; 0 })
}

fn http_async_submit_batch_item(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    poff: int,
    plen: int,
    packed_fo: int
) -> int {
    let sid = pool.state.lock(st => http_async_submit_bytes_locked(st, paths_buf, poff, plen, packed_fo))
    if sid >= 0 {
        let _inc = atomic_add(pool.work_cnt, 1)
    }
    return sid
}

fn http_async_pop_batch_result_locked(
    mut st: HttpAsyncState,
    mut out_rcs: i64_buf,
    mut out_statuses: i64_buf
) -> int {
    let s = http_ring_pop(st.done_q)
    if s < 0 { return -1 }
    let base = s * 24
    let orig = st.slot_meta[base + 16]
    let rc = st.slot_meta[base + 4]
    let code = st.slot_meta[base + 5]
    out_rcs[orig] = rc
    out_statuses[orig] = code
    st.slot_meta[base] = 0
    if rc == 0 && code < 500 { return 1 }
    return 0
}

fn http_async_batch_get_core(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count: int,
    flags: int,
    mut out_rcs: i64_buf,
    mut out_statuses: i64_buf
) -> int {
    if count <= 0 { return 0 }
    if atomic_load(pool.stop_flag) != 0 { return -110 }
    let _ew = http_async_ensure_workers(pool)
    let _rst = http_cts_try_reset(pool.batch_cts)

    mut next_idx = 0
    mut inflight = 0
    mut ok_count = 0

    while next_idx < count && inflight < pool.max_slots {
        let pfo = flags + (next_idx << 8)
        let sid = http_async_submit_batch_item(pool, paths_buf, path_offs[next_idx], path_lens[next_idx], pfo)
        if sid < 0 { break }
        next_idx += 1
        inflight += 1
    }

    mut spins = 0
    while inflight > 0 {
        mut res = -1
        if atomic_load(pool.done_cnt) > 0 {
            res = pool.state.lock(st => http_async_pop_batch_result_locked(st, out_rcs, out_statuses))
        }
        if res >= 0 {
            let _dec = atomic_add(pool.done_cnt, -1)
            ok_count += res
            inflight -= 1
            spins = 0
            if next_idx < count {
                let pfo = flags + (next_idx << 8)
                let nsid = http_async_submit_batch_item(pool, paths_buf, path_offs[next_idx], path_lens[next_idx], pfo)
                if nsid >= 0 {
                    next_idx += 1
                    inflight += 1
                }
            }
        } else {
            if atomic_load(pool.stop_flag) != 0 { break }
            if spins < 8192 {
                io_sleep(0)
                spins += 1
            } else {
                io_sleep(1)
            }
        }
    }
    return ok_count
}

pub fn http_async_batch_get(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count: int,
    cancel_on_err: int,
    mut out_rcs: i64_buf,
    mut out_statuses: i64_buf
) -> int {
    mut flags = 1
    if cancel_on_err != 0 { flags = 3 }
    return http_async_batch_get_core(pool, paths_buf, path_offs, path_lens, count, flags, out_rcs, out_statuses)
}

pub fn http_async_batch_get_tok(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count: int,
    tok: HttpToken,
    mut out_rcs: i64_buf,
    mut out_statuses: i64_buf
) -> int {
    mut flags = 1
    if atomic_load(tok.cts.active_flag) != 0 {
        let _sc = http_async_set_cts(pool, tok.cts)
        flags = 5
    }
    return http_async_batch_get_core(pool, paths_buf, path_offs, path_lens, count, flags, out_rcs, out_statuses)
}

fn http_async_pop_ex_batch_locked(
    mut st: HttpAsyncState,
    body_wp: int,
    mut out_meta: i64_buf,
    mut out_bodies: u8_buf
) -> int {
    let s = http_ring_pop(st.done_q)
    if s < 0 { return 0 }
    let base = s * 24
    let rscap = st.cfg[2]
    let orig = st.slot_meta[base + 16]
    let rc = st.slot_meta[base + 4]
    let code = st.slot_meta[base + 5]
    let boff = st.slot_meta[base + 6]
    let blen = st.slot_meta[base + 7]
    let hc = st.slot_meta[base + 8]
    let att = st.slot_meta[base + 10]
    let lat = st.slot_meta[base + 11]
    let cr = st.slot_meta[base + 13]

    mut cpy = blen
    let cap = len(out_bodies) - body_wp
    if cpy > cap { cpy = cap }
    if cpy < 0 { cpy = 0 }
    if cpy > 0 {
        buf_copy(out_bodies, body_wp, st.resp_arena, s * rscap + boff, cpy)
    }

    let mo = orig * 8
    out_meta[mo] = rc
    out_meta[mo + 1] = code
    out_meta[mo + 2] = body_wp
    out_meta[mo + 3] = cpy
    out_meta[mo + 4] = hc
    out_meta[mo + 5] = cr
    out_meta[mo + 6] = att
    out_meta[mo + 7] = lat
    st.slot_meta[base] = 0
    if rc == 0 && code < 500 {
        return cpy + 1
    }
    return 0 - (cpy + 1)
}

pub fn http_async_batch_get_ex_tok(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count_ff: int,
    tok: HttpToken,
    mut out_meta: i64_buf,
    mut out_bodies: u8_buf
) -> int {
    mut fail_fast = 0
    mut count = count_ff
    if count_ff < 0 {
        fail_fast = 1
        count = 0 - count_ff
    }
    if count <= 0 { return 0 }
    if atomic_load(pool.stop_flag) != 0 { return -110 }
    let _ew = http_async_ensure_workers(pool)
    let _rst = http_cts_try_reset(pool.batch_cts)

    mut flags = 1
    if fail_fast != 0 { flags += 2 }
    if atomic_load(tok.cts.active_flag) != 0 {
        let _sc = http_async_set_cts(pool, tok.cts)
        flags += 4
    }

    mut next_idx = 0
    mut inflight = 0
    mut ok_count = 0
    mut body_wp = 0

    while next_idx < count && inflight < pool.max_slots {
        let pfo = flags + (next_idx << 8)
        let sid = http_async_submit_batch_item(pool, paths_buf, path_offs[next_idx], path_lens[next_idx], pfo)
        if sid < 0 { break }
        next_idx += 1
        inflight += 1
    }

    mut spins = 0
    while inflight > 0 {
        mut tag = 0
        if atomic_load(pool.done_cnt) > 0 {
            tag = pool.state.lock(st => http_async_pop_ex_batch_locked(st, body_wp, out_meta, out_bodies))
        }
        if tag != 0 {
            let _dec = atomic_add(pool.done_cnt, -1)
            if tag > 0 {
                ok_count += 1
                body_wp += tag - 1
            } else {
                body_wp += (0 - tag) - 1
            }
            inflight -= 1
            spins = 0
            if next_idx < count {
                let pfo = flags + (next_idx << 8)
                let nsid = http_async_submit_batch_item(pool, paths_buf, path_offs[next_idx], path_lens[next_idx], pfo)
                if nsid >= 0 {
                    next_idx += 1
                    inflight += 1
                }
            }
        } else {
            if atomic_load(pool.stop_flag) != 0 { break }
            if spins < 8192 {
                io_sleep(0)
                spins += 1
            } else {
                io_sleep(1)
            }
        }
    }
    return ok_count
}

pub fn http_async_fan_out_get(
    pool: HttpAsyncPool,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count: int,
    cancel_on_err: int,
    mut out_rcs: i64_buf,
    mut out_statuses: i64_buf
) -> int {
    return http_async_batch_get(pool, paths_buf, path_offs, path_lens, count, cancel_on_err, out_rcs, out_statuses)
}

pub fn http_async_pool_close(pool: HttpAsyncPool) -> int {
    atomic_store(pool.stop_flag, 1)
    let _c = http_cts_cancel(pool.batch_cts)
    while atomic_load(pool.workers_alive) > 0 {
        io_sleep(1)
    }
    return 0
}

// ---------------------------------------------------------------------------
// 17. `Http2Conn` — RFC 9113 HTTP/2 Multiplexing + HPACK RFC 7541 + Huffman + TLS ALPN "h2"
// ---------------------------------------------------------------------------
//
// `Http2State.meta` i64_buf(16):
//   [0]=open(1/0), [1]=alpn_h2(1/0), [2]=next_sid(1,3,5..),
//   [3]=conn_send_win(65535), [4]=peer_init_win(65535), [5]=peer_max_frame(16384),
//   [6]=last_goaway_id, [7]=conn_err
//
// `Http2State.stream_meta` (max_streams * 8):
//   [0]=state(0=free, 1=open, 2=done, 3=error, 4=awaited), [1]=stream_id,
//   [2]=status, [3]=err, [4]=body_len, [5]=hdr_count, [6]=hdr_bytes_used, [7]=resp_cap

struct Http2State {
    meta: i64_buf,
    stream_meta: i64_buf,
    body_arena: u8_buf,
    hdr_arena: u8_buf,
    hdr_spans: i64_buf,
    done_q: i64_buf
}

struct Http2Conn {
    host: str,
    port: int,
    is_tls: int,
    max_streams: int,
    resp_cap: int,
    max_hdrs: int,
    fd: int,
    tls: int,
    write_mu: Mutex<u8_buf>,
    tls_io_mu: Mutex<i64_buf>,
    state: Mutex<Http2State>,
    done_cnt: atomic_i64,
    reader_done: atomic_i64,
    reader_started: atomic_i64,
    stop_flag: atomic_i64
}

struct H2ReaderCtx {
    rx_buf: u8_buf,
    hpack_dyn_buf: u8_buf,
    hpack_dyn_meta: i64_buf,
    huff_trie: i64_buf,
    pfd: u8_buf,
    unacked: i64_buf,
    args: i64_buf
}

fn h2_write_u24_be(mut b: u8_buf, p: int, v: int) -> int {
    b[p] = (v >> 16) & 255
    b[p + 1] = (v >> 8) & 255
    b[p + 2] = v & 255
    return p + 3
}

fn h2_write_u32_be(mut b: u8_buf, p: int, v: int) -> int {
    b[p] = (v >> 24) & 255
    b[p + 1] = (v >> 16) & 255
    b[p + 2] = (v >> 8) & 255
    b[p + 3] = v & 255
    return p + 4
}

fn h2_read_u24_be(b: u8_buf, p: int) -> int {
    return ((b[p] & 255) << 16) + ((b[p + 1] & 255) << 8) + (b[p + 2] & 255)
}

fn h2_read_u32_be(b: u8_buf, p: int) -> int {
    return ((b[p] & 255) << 24) + ((b[p + 1] & 255) << 16) + ((b[p + 2] & 255) << 8) + (b[p + 3] & 255)
}

fn h2_huff_init_trie() -> i64_buf {
    // Verified RFC 7541 Appendix B bit lengths (257 symbols, bl = byte - 48, Kraft sum = 2^30)
    let enc = "=GLLLLLLLHNLLNLLLLLLLLNLLLLLLLLL6::<=68;::8;8666555666666678?6<:=67777777777777777777777878=C=>6?56565666577666567655677777?;>=LDFDDFFFGFGGGGGHGHHFGHGGGGEFGFGGHFEDFFGGEGFFHEFGGEEFEGFGGDFFFGFFGJJDCFGFIJJJKKJHICEJKKJKHEEJJLKKKDHDEFEEGFFIIHHJGJKJJKKKKKLKKKKKJN"
    mut lens_b = u8_buf(260)
    let _w = u8_write_str(lens_b, 0, enc)

    mut trie = i64_buf(1600)
    mut i = 0
    while i < 1600 {
        trie[i] = -1
        i += 1
    }

    mut next_node = 1
    mut code = 0
    mut bl = 1
    while bl <= 30 {
        mut sym = 0
        while sym < 257 {
            let slen = (lens_b[sym] & 255) - 48
            if slen == bl {
                mut cur = 0
                mut k = 0
                while k < bl {
                    let bit = (code >> (bl - 1 - k)) & 1
                    let child = trie[cur * 3 + bit]
                    if child < 0 {
                        trie[cur * 3 + bit] = next_node
                        cur = next_node
                        next_node += 1
                    } else {
                        cur = child
                    }
                    k += 1
                }
                trie[cur * 3 + 2] = sym
                code += 1
            }
            sym += 1
        }
        code = code << 1
        bl += 1
    }
    return trie
}

pub fn h2_huffman_decode(
    trie: i64_buf,
    src: u8_buf,
    off: int,
    n: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int
) -> int {
    mut cur = 0
    mut cur_bits = 0
    mut cur_ones = 1
    mut out_n = 0
    mut i = 0
    while i < n {
        let bv = src[off + i] & 255
        mut bpos = 7
        while bpos >= 0 {
            let bit = (bv >> bpos) & 1
            if bit == 0 { cur_ones = 0 }
            cur_bits += 1
            let nxt = trie[cur * 3 + bit]
            if nxt < 0 { return -1 }
            cur = nxt
            let sym = trie[cur * 3 + 2]
            if sym >= 0 {
                if sym == 256 { return -1 }
                if out_n >= dst_cap { return -106 }
                dst[dst_off + out_n] = sym
                out_n += 1
                cur = 0
                cur_bits = 0
                cur_ones = 1
            }
            bpos -= 1
        }
        i += 1
    }
    if cur_bits > 0 {
        if cur_bits > 7 || cur_ones == 0 { return -1 }
    }
    return out_n
}

fn h2_static_name(idx: int) -> str {
    if idx == 1 { return ":authority" }
    if idx == 2 || idx == 3 { return ":method" }
    if idx == 4 || idx == 5 { return ":path" }
    if idx == 6 || idx == 7 { return ":scheme" }
    if idx >= 8 && idx <= 14 { return ":status" }
    if idx == 15 { return "accept-charset" }
    if idx == 16 { return "accept-encoding" }
    if idx == 17 { return "accept-language" }
    if idx == 18 { return "accept-ranges" }
    if idx == 19 { return "accept" }
    if idx == 20 { return "access-control-allow-origin" }
    if idx == 21 { return "age" }
    if idx == 22 { return "allow" }
    if idx == 23 { return "authorization" }
    if idx == 24 { return "cache-control" }
    if idx == 25 { return "content-disposition" }
    if idx == 26 { return "content-encoding" }
    if idx == 27 { return "content-language" }
    if idx == 28 { return "content-length" }
    if idx == 29 { return "content-location" }
    if idx == 30 { return "content-range" }
    if idx == 31 { return "content-type" }
    if idx == 32 { return "cookie" }
    if idx == 33 { return "date" }
    if idx == 34 { return "etag" }
    if idx == 35 { return "expect" }
    if idx == 36 { return "expires" }
    if idx == 37 { return "from" }
    if idx == 38 { return "host" }
    if idx == 39 { return "if-match" }
    if idx == 40 { return "if-modified-since" }
    if idx == 41 { return "if-none-match" }
    if idx == 42 { return "if-range" }
    if idx == 43 { return "if-unmodified-since" }
    if idx == 44 { return "last-modified" }
    if idx == 45 { return "link" }
    if idx == 46 { return "location" }
    if idx == 47 { return "max-forwards" }
    if idx == 48 { return "proxy-authenticate" }
    if idx == 49 { return "proxy-authorization" }
    if idx == 50 { return "range" }
    if idx == 51 { return "referer" }
    if idx == 52 { return "refresh" }
    if idx == 53 { return "retry-after" }
    if idx == 54 { return "server" }
    if idx == 55 { return "set-cookie" }
    if idx == 56 { return "strict-transport-security" }
    if idx == 57 { return "transfer-encoding" }
    if idx == 58 { return "user-agent" }
    if idx == 59 { return "vary" }
    if idx == 60 { return "via" }
    if idx == 61 { return "www-authenticate" }
    return ""
}

fn h2_static_val(idx: int) -> str {
    if idx == 2 { return "GET" }
    if idx == 3 { return "POST" }
    if idx == 4 { return "/" }
    if idx == 5 { return "/index.html" }
    if idx == 6 { return "http" }
    if idx == 7 { return "https" }
    if idx == 8 { return "200" }
    if idx == 9 { return "204" }
    if idx == 10 { return "206" }
    if idx == 11 { return "304" }
    if idx == 12 { return "400" }
    if idx == 13 { return "404" }
    if idx == 14 { return "500" }
    if idx == 16 { return "gzip, deflate" }
    return ""
}

// `hpack_dyn_meta` layout (exclusively owned by H2ReaderCtx):
//   [0]=max_size(4096), [1]=cur_size, [2]=head_idx, [3]=tail_idx, [4]=buf_used,
//   [8 + k*4 .. +3] = noff, nlen, voff, vlen for logical entry k mod 128
fn h2_dyn_evict_to(mut rctx: H2ReaderCtx, target_max: int) -> int {
    mut head = rctx.hpack_dyn_meta[2]
    let tail = rctx.hpack_dyn_meta[3]
    while head < tail && rctx.hpack_dyn_meta[1] > target_max {
        let slot = (head & 127) * 4 + 8
        let esz = rctx.hpack_dyn_meta[slot + 1] + rctx.hpack_dyn_meta[slot + 3] + 32
        rctx.hpack_dyn_meta[1] = rctx.hpack_dyn_meta[1] - esz
        head += 1
    }
    rctx.hpack_dyn_meta[2] = head
    return 0
}

fn h2_dyn_compact(mut rctx: H2ReaderCtx) -> int {
    let head = rctx.hpack_dyn_meta[2]
    let tail = rctx.hpack_dyn_meta[3]
    mut wp = 0
    mut i = head
    while i < tail {
        let slot = (i & 127) * 4 + 8
        let noff = rctx.hpack_dyn_meta[slot]
        let nlen = rctx.hpack_dyn_meta[slot + 1]
        let voff = rctx.hpack_dyn_meta[slot + 2]
        let vlen = rctx.hpack_dyn_meta[slot + 3]
        if nlen > 0 && noff != wp {
            buf_copy(rctx.hpack_dyn_buf, wp, rctx.hpack_dyn_buf, noff, nlen)
        }
        rctx.hpack_dyn_meta[slot] = wp
        wp += nlen
        if vlen > 0 && voff != wp {
            buf_copy(rctx.hpack_dyn_buf, wp, rctx.hpack_dyn_buf, voff, vlen)
        }
        rctx.hpack_dyn_meta[slot + 2] = wp
        wp += vlen
        i += 1
    }
    rctx.hpack_dyn_meta[4] = wp
    return 0
}

fn h2_dyn_insert(mut rctx: H2ReaderCtx, nbuf: u8_buf, noff: int, nlen: int, vlen: int) -> int {
    let esz = nlen + vlen + 32
    let max_sz = rctx.hpack_dyn_meta[0]
    if esz > max_sz {
        h2_dyn_evict_to(rctx, 0)
        return 0
    }
    h2_dyn_evict_to(rctx, max_sz - esz)
    if rctx.hpack_dyn_meta[3] - rctx.hpack_dyn_meta[2] >= 120 {
        let head = rctx.hpack_dyn_meta[2]
        let slot = (head & 127) * 4 + 8
        let osz = rctx.hpack_dyn_meta[slot + 1] + rctx.hpack_dyn_meta[slot + 3] + 32
        rctx.hpack_dyn_meta[1] = rctx.hpack_dyn_meta[1] - osz
        rctx.hpack_dyn_meta[2] = head + 1
    }
    if rctx.hpack_dyn_meta[4] + nlen + vlen > 4096 {
        h2_dyn_compact(rctx)
        if rctx.hpack_dyn_meta[4] + nlen + vlen > 4096 { return 0 }
    }
    let bu = rctx.hpack_dyn_meta[4]
    if nlen > 0 { buf_copy(rctx.hpack_dyn_buf, bu, nbuf, noff, nlen) }
    if vlen > 0 { buf_copy(rctx.hpack_dyn_buf, bu + nlen, nbuf, noff + nlen, vlen) }
    let tail = rctx.hpack_dyn_meta[3]
    let slot = (tail & 127) * 4 + 8
    rctx.hpack_dyn_meta[slot] = bu
    rctx.hpack_dyn_meta[slot + 1] = nlen
    rctx.hpack_dyn_meta[slot + 2] = bu + nlen
    rctx.hpack_dyn_meta[slot + 3] = vlen
    rctx.hpack_dyn_meta[3] = tail + 1
    rctx.hpack_dyn_meta[4] = bu + nlen + vlen
    rctx.hpack_dyn_meta[1] = rctx.hpack_dyn_meta[1] + esz
    return 0
}

fn h2_hpack_read_int(src: u8_buf, pos: int, end: int, prefix_bits: int, mut out_pair: i64_buf) -> int {
    if pos >= end { return -1 }
    let mask = (1 << prefix_bits) - 1
    mut val = src[pos] & mask
    mut p = pos + 1
    if val < mask {
        out_pair[0] = val
        out_pair[1] = p
        return 0
    }
    mut m = 0
    while p < end {
        let b = src[p] & 255
        p += 1
        val += (b & 127) << m
        m += 7
        if (b & 128) == 0 {
            out_pair[0] = val
            out_pair[1] = p
            return 0
        }
        if m > 28 { return -1 }
    }
    return -1
}

fn h2_hpack_write_int(mut dst: u8_buf, p: int, prefix_mask: int, prefix_bits: int, val: int) -> int {
    let max_p = (1 << prefix_bits) - 1
    if val < max_p {
        dst[p] = prefix_mask + val
        return p + 1
    }
    dst[p] = prefix_mask + max_p
    mut rem = val - max_p
    mut q = p + 1
    while rem >= 128 {
        dst[q] = (rem & 127) + 128
        rem = rem >> 7
        q += 1
    }
    dst[q] = rem
    return q + 1
}

fn h2_hpack_write_str(mut dst: u8_buf, p: int, s: str) -> int {
    let sl = len(s)
    mut q = h2_hpack_write_int(dst, p, 0, 7, sl)
    if sl > 0 { q += u8_write_str(dst, q, s) }
    return q
}

fn h2_hpack_read_str(
    rctx: H2ReaderCtx,
    src: u8_buf,
    pos: int,
    end: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int,
    mut out_pair: i64_buf
) -> int {
    if pos >= end { return -1 }
    let is_huff = (src[pos] >> 7) & 1
    mut pr = i64_buf(4)
    if h2_hpack_read_int(src, pos, end, 7, pr) != 0 { return -1 }
    let slen = pr[0]
    let dpos = pr[1]
    if slen < 0 || dpos + slen > end { return -1 }
    mut out_len = slen
    if is_huff != 0 {
        out_len = h2_huffman_decode(rctx.huff_trie, src, dpos, slen, dst, dst_off, dst_cap)
        if out_len < 0 { return -1 }
    } else {
        if slen > dst_cap { return -106 }
        if slen > 0 { buf_copy(dst, dst_off, src, dpos, slen) }
    }
    out_pair[0] = out_len
    out_pair[1] = dpos + slen
    return 0
}

fn h2_hpack_encode_req(
    conn: Http2Conn,
    method: int,
    path: str,
    mut dst: u8_buf,
    off: int
) -> int {
    mut p = off
    if method == 1 {
        dst[p] = 130; p += 1
    } else if method == 2 {
        dst[p] = 131; p += 1
    } else {
        dst[p] = 2; p += 1
        if method == 3 { p = h2_hpack_write_str(dst, p, "PUT") }
        else if method == 4 { p = h2_hpack_write_str(dst, p, "DELETE") }
        else if method == 5 { p = h2_hpack_write_str(dst, p, "HEAD") }
        else { p = h2_hpack_write_str(dst, p, "PATCH") }
    }
    if conn.is_tls != 0 { dst[p] = 135 } else { dst[p] = 134 }
    p += 1
    if path == "/" || len(path) == 0 {
        dst[p] = 132; p += 1
    } else {
        dst[p] = 4; p += 1
        p = h2_hpack_write_str(dst, p, path)
    }
    dst[p] = 1; p += 1
    if (conn.is_tls == 0 && conn.port == 80) || (conn.is_tls != 0 && conn.port == 443) {
        p = h2_hpack_write_str(dst, p, conn.host)
    } else {
        mut ab = u8_buf(len(conn.host) + 12)
        mut ap = u8_write_str(ab, 0, conn.host)
        ab[ap] = 58
        ap += 1 + u8_write_int(ab, ap + 1, conn.port)
        p = h2_hpack_write_str(dst, p, str_from_u8(ab, 0, ap))
    }
    return p - off
}

fn http_append_custom_hdrs_wire(
    custom: u8_buf,
    clen: int,
    mut dst: u8_buf,
    pos: int,
    cap: int,
    is_qpack: int
) -> int {
    if clen <= 0 { return pos }
    mut p = pos
    mut ls = 0
    while ls < clen {
        mut le = ls
        while le < clen && custom[le] != 10 { le += 1 }
        mut lend = le
        if lend > ls && custom[lend - 1] == 13 { lend -= 1 }
        mut colon = ls
        while colon < lend && custom[colon] != 58 { colon += 1 }
        if colon > ls && colon < lend {
            let nlen = colon - ls
            mut vs = colon + 1
            while vs < lend && (custom[vs] == 32 || custom[vs] == 9) { vs += 1 }
            let vlen = lend - vs
            if p + nlen + vlen + 16 > cap { return -106 }
            if is_qpack != 0 {
                p = h2_hpack_write_int(dst, p, 32, 3, nlen)
            } else {
                dst[p] = 0
                p += 1
                p = h2_hpack_write_int(dst, p, 0, 7, nlen)
            }
            mut k = 0
            while k < nlen {
                mut b = custom[ls + k] & 255
                if b >= 65 && b <= 90 { b += 32 }
                dst[p + k] = b
                k += 1
            }
            p += nlen
            p = h2_hpack_write_int(dst, p, 0, 7, vlen)
            if vlen > 0 { buf_copy(dst, p, custom, vs, vlen) }
            p += vlen
        }
        ls = le + 1
    }
    return p
}

fn h2_decode_slot_hdr_entry(
    mut st: Http2State,
    slot: int,
    ha_base: int,
    max_hdrs: int,
    cur_used: int,
    nlen: int,
    vlen: int
) -> int {
    let sm = slot * 8
    let noff = ha_base + cur_used
    let voff = noff + nlen
    if nlen == 7 && u8_eq(st.hdr_arena, noff, 7, ":status") != 0 {
        let code = http_parse_uint(st.hdr_arena, voff, vlen)
        if code > 0 { st.stream_meta[sm + 2] = code }
    }
    let hc = st.stream_meta[sm + 5]
    if hc < max_hdrs {
        let hs = (slot * max_hdrs + hc) * 4
        st.hdr_spans[hs] = noff
        st.hdr_spans[hs + 1] = nlen
        st.hdr_spans[hs + 2] = voff
        st.hdr_spans[hs + 3] = vlen
        st.stream_meta[sm + 5] = hc + 1
    }
    st.stream_meta[sm + 6] = cur_used + nlen + vlen
    return 0
}

// args: [0]=sid, [1]=hstart, [2]=htot, [3]=max_hdrs, [4]=end_stream
fn h2_decode_headers_locked(mut st: Http2State, mut rctx: H2ReaderCtx, src: u8_buf, max_streams: int) -> int {
    let sid = rctx.args[0]
    mut slot = -1
    mut si = 0
    while si < max_streams {
        if st.stream_meta[si * 8] == 1 && st.stream_meta[si * 8 + 1] == sid {
            slot = si
            break
        }
        si += 1
    }
    if slot < 0 { return 0 }

    let sm = slot * 8
    let max_hdrs = rctx.args[3]
    let ha_cap = max_hdrs * 128
    let ha_base = slot * ha_cap
    mut p = rctx.args[1]
    let end = p + rctx.args[2]
    mut pr = i64_buf(4)
    mut sr = i64_buf(4)

    mut err = 0
    while p < end {
        let b = src[p] & 255
        if (b & 128) != 0 {
            if h2_hpack_read_int(src, p, end, 7, pr) != 0 { err = -105; break }
            let idx = pr[0]
            p = pr[1]
            if idx <= 0 { err = -105; break }
            let cur_used = st.stream_meta[sm + 6]
            mut nlen = 0
            mut vlen = 0
            if idx <= 61 {
                let sn = h2_static_name(idx)
                let sv = h2_static_val(idx)
                nlen = len(sn)
                vlen = len(sv)
                if cur_used + nlen + vlen > ha_cap { err = -106; break }
                if nlen > 0 { let _wn = u8_write_str(st.hdr_arena, ha_base + cur_used, sn) }
                if vlen > 0 { let _wv = u8_write_str(st.hdr_arena, ha_base + cur_used + nlen, sv) }
            } else {
                let di = idx - 62
                let dcnt = rctx.hpack_dyn_meta[3] - rctx.hpack_dyn_meta[2]
                if di >= dcnt { err = -105; break }
                let dslot = ((rctx.hpack_dyn_meta[3] - 1 - di) & 127) * 4 + 8
                nlen = rctx.hpack_dyn_meta[dslot + 1]
                vlen = rctx.hpack_dyn_meta[dslot + 3]
                if cur_used + nlen + vlen > ha_cap { err = -106; break }
                if nlen > 0 { buf_copy(st.hdr_arena, ha_base + cur_used, rctx.hpack_dyn_buf, rctx.hpack_dyn_meta[dslot], nlen) }
                if vlen > 0 { buf_copy(st.hdr_arena, ha_base + cur_used + nlen, rctx.hpack_dyn_buf, rctx.hpack_dyn_meta[dslot + 2], vlen) }
            }
            h2_decode_slot_hdr_entry(st, slot, ha_base, max_hdrs, cur_used, nlen, vlen)
        } else if (b & 224) == 32 {
            if h2_hpack_read_int(src, p, end, 5, pr) != 0 { err = -105; break }
            mut nsz = pr[0]
            if nsz > 4096 { nsz = 4096 }
            rctx.hpack_dyn_meta[0] = nsz
            h2_dyn_evict_to(rctx, nsz)
            p = pr[1]
        } else {
            let inc_idx = (b & 64) != 0
            mut pbits = 4
            if inc_idx { pbits = 6 }
            if h2_hpack_read_int(src, p, end, pbits, pr) != 0 { err = -105; break }
            let nidx = pr[0]
            p = pr[1]
            let cur_used = st.stream_meta[sm + 6]
            mut nlen = 0
            if nidx == 0 {
                if h2_hpack_read_str(rctx, src, p, end, st.hdr_arena, ha_base + cur_used, ha_cap - cur_used, sr) != 0 { err = -105; break }
                nlen = sr[0]
                p = sr[1]
            } else if nidx <= 61 {
                let sn = h2_static_name(nidx)
                nlen = len(sn)
                if cur_used + nlen > ha_cap { err = -106; break }
                if nlen > 0 { let _wn = u8_write_str(st.hdr_arena, ha_base + cur_used, sn) }
            } else {
                let di = nidx - 62
                let dcnt = rctx.hpack_dyn_meta[3] - rctx.hpack_dyn_meta[2]
                if di >= dcnt { err = -105; break }
                let dslot = ((rctx.hpack_dyn_meta[3] - 1 - di) & 127) * 4 + 8
                nlen = rctx.hpack_dyn_meta[dslot + 1]
                if cur_used + nlen > ha_cap { err = -106; break }
                if nlen > 0 { buf_copy(st.hdr_arena, ha_base + cur_used, rctx.hpack_dyn_buf, rctx.hpack_dyn_meta[dslot], nlen) }
            }
            if h2_hpack_read_str(rctx, src, p, end, st.hdr_arena, ha_base + cur_used + nlen, ha_cap - cur_used - nlen, sr) != 0 { err = -105; break }
            let vlen = sr[0]
            p = sr[1]
            if inc_idx {
                h2_dyn_insert(rctx, st.hdr_arena, ha_base + cur_used, nlen, vlen)
            }
            h2_decode_slot_hdr_entry(st, slot, ha_base, max_hdrs, cur_used, nlen, vlen)
        }
    }

    if err != 0 {
        st.stream_meta[sm] = 3
        st.stream_meta[sm + 3] = err
        http_ring_push(st.done_q, slot)
        return 1
    }
    if rctx.args[4] != 0 {
        st.stream_meta[sm] = 2
        http_ring_push(st.done_q, slot)
        return 1
    }
    return 0
}

fn h2_wire_write_raw(conn: Http2Conn, mut buf: u8_buf, off: int, n: int) -> int {
    mut sent = 0
    while sent < n {
        if atomic_load(conn.stop_flag) != 0 { return -110 }
        mut wn = 0
        if conn.tls > 0 {
            wn = conn.tls_io_mu.lock(m => io_tls_net(conn.tls, 2, buf, off + sent, n - sent, 2000))
        } else {
            wn = io_net_write(conn.fd, buf, off + sent, n - sent, 2000)
        }
        if wn > 0 { sent += wn }
        else if wn != -60 { return -102 }
    }
    return sent
}

fn h2_wire_write_frame(
    conn: Http2Conn,
    ftype: int,
    flags: int,
    sid: int,
    payload: u8_buf,
    poff: int,
    plen: int
) -> int {
    mut fi = i64_buf(6)
    fi[0] = ftype
    fi[1] = flags
    fi[2] = sid
    fi[3] = poff
    fi[4] = plen
    return conn.write_mu.lock(tx_buf => {
        let len_p = fi[4]
        mut rc = -106
        if 9 + len_p <= len(tx_buf) {
            h2_write_u24_be(tx_buf, 0, len_p)
            tx_buf[3] = fi[0] & 255
            tx_buf[4] = fi[1] & 255
            h2_write_u32_be(tx_buf, 5, fi[2])
            if len_p > 0 {
                buf_copy(tx_buf, 9, payload, fi[3], len_p)
            }
            rc = h2_wire_write_raw(conn, tx_buf, 0, 9 + len_p)
        }
        rc
    })
}

fn h2_wire_read_exact(conn: Http2Conn, mut buf: u8_buf, off: int, need: int, mut pfd: u8_buf) -> int {
    mut got = 0
    while got < need {
        if atomic_load(conn.stop_flag) != 0 { return -110 }
        mut nr = 0
        if conn.tls > 0 {
            nr = conn.tls_io_mu.lock(m => io_tls_net(conn.tls, 1, buf, off + got, need - got, 1))
            if nr == -60 {
                let _pr = io_poll(pfd, 1, 5)
            }
        } else {
            nr = io_net_read(conn.fd, buf, off + got, need - got, 10)
        }
        if nr > 0 {
            got += nr
        } else if nr == 0 {
            return 0
        } else if nr != -60 {
            return -103
        }
    }
    return got
}

fn h2_find_slot_by_sid_locked(st: Http2State, max_streams: int, sid: int) -> int {
    mut i = 0
    while i < max_streams {
        let sm = i * 8
        if st.stream_meta[sm] == 1 && st.stream_meta[sm + 1] == sid {
            return i
        }
        i += 1
    }
    return -1
}

fn h2_fail_all_open_locked(mut st: Http2State, max_streams: int, err: int) -> int {
    st.meta[0] = 0
    st.meta[7] = err
    mut woken = 0
    mut i = 0
    while i < max_streams {
        let sm = i * 8
        if st.stream_meta[sm] == 1 {
            st.stream_meta[sm] = 3
            st.stream_meta[sm + 3] = err
            http_ring_push(st.done_q, i)
            woken += 1
        }
        i += 1
    }
    return woken
}

fn h2_send_window_update(conn: Http2Conn, sid: int, inc: int) -> int {
    mut pl = u8_buf(8)
    let _w = h2_write_u32_be(pl, 0, inc)
    return h2_wire_write_frame(conn, 8, 0, sid, pl, 0, 4)
}

fn h2_handle_headers_payload(conn: Http2Conn, mut rctx: H2ReaderCtx, sid: int, flags: int, hlen: int) -> int {
    mut poff = 0
    mut pad = 0
    if (flags & 8) != 0 {
        if hlen < 1 { return -105 }
        pad = rctx.rx_buf[0] & 255
        poff += 1
    }
    if (flags & 32) != 0 {
        poff += 5
    }
    mut frag_len = hlen - poff - pad
    if frag_len < 0 { return -105 }
    mut hbuf = rctx.rx_buf
    mut htot = frag_len
    mut hstart = poff

    if (flags & 4) == 0 {
        mut big = u8_buf(65536)
        if frag_len > 0 { buf_copy(big, 0, rctx.rx_buf, poff, frag_len) }
        mut done_hdr = 0
        while done_hdr == 0 {
            if h2_wire_read_exact(conn, rctx.rx_buf, 0, 9, rctx.pfd) <= 0 { return -103 }
            let clen = h2_read_u24_be(rctx.rx_buf, 0)
            let ctype = rctx.rx_buf[3] & 255
            let cflags = rctx.rx_buf[4] & 255
            let csid = h2_read_u32_be(rctx.rx_buf, 5) & 2147483647
            if ctype != 9 || csid != sid || clen > len(rctx.rx_buf) { return -105 }
            if clen > 0 {
                if h2_wire_read_exact(conn, rctx.rx_buf, 0, clen, rctx.pfd) <= 0 { return -103 }
                if htot + clen > len(big) { return -106 }
                buf_copy(big, htot, rctx.rx_buf, 0, clen)
                htot += clen
            }
            if (cflags & 4) != 0 { done_hdr = 1 }
        }
        hbuf = big
        hstart = 0
    }

    rctx.args[0] = sid
    rctx.args[1] = hstart
    rctx.args[2] = htot
    rctx.args[3] = conn.max_hdrs
    rctx.args[4] = flags & 1
    let ms = conn.max_streams
    let notify = conn.state.lock(st => h2_decode_headers_locked(st, rctx, hbuf, ms))
    if notify > 0 {
        let _inc = atomic_add(conn.done_cnt, 1)
    }
    return 0
}

fn h2_append_data_locked(
    mut st: Http2State,
    max_streams: int,
    resp_cap: int,
    mut rctx: H2ReaderCtx
) -> int {
    let sid = rctx.args[0]
    let poff = rctx.args[1]
    let plen = rctx.args[2]
    let end_stream = rctx.args[3]
    let slot = h2_find_slot_by_sid_locked(st, max_streams, sid)
    if slot < 0 { return -1 }

    let sm = slot * 8
    let cur_bl = st.stream_meta[sm + 4]
    if cur_bl + plen > resp_cap {
        st.stream_meta[sm] = 3
        st.stream_meta[sm + 3] = -106
        http_ring_push(st.done_q, slot)
        rctx.args[4] = 1
        return slot
    }
    if plen > 0 {
        buf_copy(st.body_arena, slot * resp_cap + cur_bl, rctx.rx_buf, poff, plen)
        st.stream_meta[sm + 4] = cur_bl + plen
    }
    if end_stream != 0 {
        st.stream_meta[sm] = 2
        http_ring_push(st.done_q, slot)
        rctx.args[4] = 1
    } else {
        rctx.args[4] = 0
    }
    return slot
}

fn h2_handle_data_payload(conn: Http2Conn, mut rctx: H2ReaderCtx, sid: int, flags: int, dlen: int) -> int {
    mut poff = 0
    mut pad = 0
    if (flags & 8) != 0 {
        if dlen < 1 { return -105 }
        pad = rctx.rx_buf[0] & 255
        poff += 1
    }
    let plen = dlen - poff - pad
    if plen < 0 { return -105 }

    rctx.args[0] = sid
    rctx.args[1] = poff
    rctx.args[2] = plen
    rctx.args[3] = flags & 1
    rctx.args[4] = 0
    let ms = conn.max_streams
    let rcap = conn.resp_cap
    let slot = conn.state.lock(st => h2_append_data_locked(st, ms, rcap, rctx))
    if rctx.args[4] != 0 {
        let _inc = atomic_add(conn.done_cnt, 1)
    }

    if dlen > 0 {
        rctx.unacked[0] = rctx.unacked[0] + dlen
        if rctx.unacked[0] >= 32768 {
            let inc0 = rctx.unacked[0]
            rctx.unacked[0] = 0
            let _wc = h2_send_window_update(conn, 0, inc0)
        }
        if slot >= 0 && (flags & 1) == 0 {
            rctx.unacked[1 + slot] = rctx.unacked[1 + slot] + dlen
            if rctx.unacked[1 + slot] >= 32768 {
                let incs = rctx.unacked[1 + slot]
                rctx.unacked[1 + slot] = 0
                let _ws = h2_send_window_update(conn, sid, incs)
            }
        }
    }
    return 0
}

fn h2_apply_settings_locked(mut st: Http2State, rx_buf: u8_buf, flen: int) -> int {
    mut sp = 0
    while sp + 6 <= flen {
        let id = ((rx_buf[sp] & 255) << 8) + (rx_buf[sp + 1] & 255)
        let val = h2_read_u32_be(rx_buf, sp + 2)
        if id == 4 { st.meta[4] = val }
        else if id == 5 && val >= 16384 && val <= 65536 { st.meta[5] = val }
        sp += 6
    }
    return 0
}

fn h2_goaway_locked(mut st: Http2State, max_streams: int, last_id: int) -> int {
    st.meta[6] = last_id
    st.meta[0] = 0
    mut woken = 0
    mut i = 0
    while i < max_streams {
        let sm = i * 8
        if st.stream_meta[sm] == 1 && st.stream_meta[sm + 1] > last_id {
            st.stream_meta[sm] = 3
            st.stream_meta[sm + 3] = -103
            http_ring_push(st.done_q, i)
            woken += 1
        }
        i += 1
    }
    return woken
}

fn h2_reader_loop(conn: Http2Conn) -> int {
    mut pfd = u8_buf(8)
    pfd[0] = conn.fd & 255
    pfd[1] = (conn.fd >> 8) & 255
    pfd[2] = (conn.fd >> 16) & 255
    pfd[3] = (conn.fd >> 24) & 255
    pfd[4] = 1
    mut hdm = i64_buf(520)
    hdm[0] = 4096
    mut rctx = H2ReaderCtx {
        rx_buf: u8_buf(65536),
        hpack_dyn_buf: u8_buf(4096),
        hpack_dyn_meta: hdm,
        huff_trie: h2_huff_init_trie(),
        pfd: pfd,
        unacked: i64_buf(conn.max_streams + 2),
        args: i64_buf(8)
    }

    mut dummy = u8_buf(8)
    let ms = conn.max_streams
    while atomic_load(conn.stop_flag) == 0 {
        let hr = h2_wire_read_exact(conn, rctx.rx_buf, 0, 9, rctx.pfd)
        if hr <= 0 { break }
        let flen = h2_read_u24_be(rctx.rx_buf, 0)
        let ftype = rctx.rx_buf[3] & 255
        let fflags = rctx.rx_buf[4] & 255
        let sid = h2_read_u32_be(rctx.rx_buf, 5) & 2147483647
        if flen > len(rctx.rx_buf) { break }
        if flen > 0 {
            let pr = h2_wire_read_exact(conn, rctx.rx_buf, 0, flen, rctx.pfd)
            if pr <= 0 { break }
        }

        if ftype == 4 {
            if (fflags & 1) == 0 {
                let rxb = rctx.rx_buf
                conn.state.lock(st => h2_apply_settings_locked(st, rxb, flen))
                let _ack = h2_wire_write_frame(conn, 4, 1, 0, dummy, 0, 0)
            }
        } else if ftype == 6 {
            if (fflags & 1) == 0 && flen == 8 {
                mut ping_pl = u8_buf(8)
                buf_copy(ping_pl, 0, rctx.rx_buf, 0, 8)
                let _pa = h2_wire_write_frame(conn, 6, 1, 0, ping_pl, 0, 8)
            }
        } else if ftype == 1 {
            if h2_handle_headers_payload(conn, rctx, sid, fflags, flen) != 0 { break }
        } else if ftype == 0 {
            if h2_handle_data_payload(conn, rctx, sid, fflags, flen) != 0 { break }
        } else if ftype == 3 {
            let nw = conn.state.lock(st => {
                let s = h2_find_slot_by_sid_locked(st, ms, sid)
                mut woke = 0
                if s >= 0 {
                    st.stream_meta[s * 8] = 3
                    st.stream_meta[s * 8 + 3] = -105
                    http_ring_push(st.done_q, s)
                    woke = 1
                }
                woke
            })
            if nw > 0 { let _inc = atomic_add(conn.done_cnt, nw) }
        } else if ftype == 7 {
            if flen >= 8 {
                let last_id = h2_read_u32_be(rctx.rx_buf, 0) & 2147483647
                let nw = conn.state.lock(st => h2_goaway_locked(st, ms, last_id))
                if nw > 0 { let _inc = atomic_add(conn.done_cnt, nw) }
            }
        } else if ftype == 8 {
            if flen >= 4 {
                let inc = h2_read_u32_be(rctx.rx_buf, 0) & 2147483647
                if sid == 0 {
                    conn.state.lock(st => { st.meta[3] = st.meta[3] + inc; 0 })
                }
            }
        }
    }

    let nw = conn.state.lock(st => h2_fail_all_open_locked(st, ms, -103))
    if nw > 0 {
        let _inc = atomic_add(conn.done_cnt, nw)
    }
    atomic_store(conn.reader_done, 1)
    return 0
}

fn h2_conn_invalid(host: str, port: int, is_tls: int) -> Http2Conn {
    mut dq = i64_buf(8)
    dq[2] = 4
    mut st = Http2State {
        meta: i64_buf(16),
        stream_meta: i64_buf(8),
        body_arena: u8_buf(1),
        hdr_arena: u8_buf(1),
        hdr_spans: i64_buf(4),
        done_q: dq
    }
    return Http2Conn {
        host: host, port: port, is_tls: is_tls, max_streams: 1, resp_cap: 1, max_hdrs: 1,
        fd: -1, tls: 0,
        write_mu: mutex(u8_buf(1)),
        tls_io_mu: mutex(i64_buf(4)),
        state: mutex(st),
        done_cnt: atomic_i64(0),
        reader_done: atomic_i64(1),
        reader_started: atomic_i64(1),
        stop_flag: atomic_i64(1)
    }
}

fn h2_init_wire_write(fd: int, tls: int, mut buf: u8_buf, n: int) -> int {
    mut sent = 0
    while sent < n {
        mut wn = 0
        if tls > 0 { wn = io_tls_net(tls, 2, buf, sent, n - sent, 2000) }
        else { wn = io_net_write(fd, buf, sent, n - sent, 2000) }
        if wn > 0 { sent += wn }
        else if wn != -60 { return -102 }
    }
    return sent
}

fn h2_ensure_reader(conn: Http2Conn) -> int {
    if atomic_cas(conn.reader_started, 0, 1) == 1 {
        let _rf = spawn h2_reader_loop(conn)
    }
    return 0
}

fn http2_finish_handshake_conn(
    host: str,
    port: int,
    is_tls: int,
    fd: int,
    tls: int,
    alpn_h2: int,
    ms: int,
    rc: int
) -> Http2Conn {
    let mh = 32
    // Send 24B preface + 27B client SETTINGS + 13B conn WINDOW_UPDATE atomically before spawning reader
    mut init_b = u8_buf(96)
    mut p = u8_write_str(init_b, 0, "PRI * HTTP/2.0")
    p = http_write_crlf(init_b, p)
    p = http_write_crlf(init_b, p)
    p += u8_write_str(init_b, p, "SM")
    p = http_write_crlf(init_b, p)
    p = http_write_crlf(init_b, p)
    // SETTINGS frame (9 + 18 = 27B)
    h2_write_u24_be(init_b, p, 18); init_b[p + 3] = 4; init_b[p + 4] = 0; h2_write_u32_be(init_b, p + 5, 0)
    p += 9
    init_b[p] = 0; init_b[p + 1] = 2; h2_write_u32_be(init_b, p + 2, 0)
    init_b[p + 6] = 0; init_b[p + 7] = 4; h2_write_u32_be(init_b, p + 8, 1048576)
    init_b[p + 12] = 0; init_b[p + 13] = 6; h2_write_u32_be(init_b, p + 14, 65536)
    p += 18
    // WINDOW_UPDATE sid=0 inc=983040 (9 + 4 = 13B)
    h2_write_u24_be(init_b, p, 4); init_b[p + 3] = 8; init_b[p + 4] = 0; h2_write_u32_be(init_b, p + 5, 0)
    h2_write_u32_be(init_b, p + 9, 983040)
    p += 13
    if h2_init_wire_write(fd, tls, init_b, p) < 0 {
        http_close_conn(fd, tls)
        return h2_conn_invalid(host, port, is_tls)
    }

    mut m = i64_buf(16)
    m[0] = 1
    m[1] = alpn_h2
    m[2] = 1
    m[3] = 65535
    m[4] = 65535
    m[5] = 16384
    m[6] = 2147483647
    let qcap = ms * 2 + 4
    mut dq = i64_buf(qcap + 4)
    dq[2] = qcap
    mut st = Http2State {
        meta: m,
        stream_meta: i64_buf(ms * 8),
        body_arena: u8_buf(ms * rc),
        hdr_arena: u8_buf(ms * mh * 128),
        hdr_spans: i64_buf(ms * mh * 4),
        done_q: dq
    }

    return Http2Conn {
        host: host, port: port, is_tls: is_tls, max_streams: ms, resp_cap: rc, max_hdrs: mh,
        fd: fd, tls: tls,
        write_mu: mutex(u8_buf(32768)),
        tls_io_mu: mutex(i64_buf(4)),
        state: mutex(st),
        done_cnt: atomic_i64(0),
        reader_done: atomic_i64(0),
        reader_started: atomic_i64(0),
        stop_flag: atomic_i64(0)
    }
}

pub fn http2_connect(
    host: str,
    port: int,
    is_tls: int,
    tls_ctx: int,
    max_streams: int,
    resp_cap: int
) -> Http2Conn {
    mut ms = max_streams
    if ms < 4 { ms = 4 }
    mut rc = resp_cap
    if rc < 1024 { rc = 1024 }

    let fd = io_net_dial(host, port, 5000)
    if fd < 0 { return h2_conn_invalid(host, port, is_tls) }

    mut tls = 0
    mut alpn_h2 = 0
    if is_tls != 0 {
        if tls_ctx <= 0 { io_close(fd); return h2_conn_invalid(host, port, is_tls) }
        tls = io_tls_start(tls_ctx, fd, host)
        if tls <= 0 { io_close(fd); return h2_conn_invalid(host, port, is_tls) }
        let _ar = io_tls_alpn(tls, "h2")
        mut dummy = u8_buf(8)
        if io_tls_net(tls, 0, dummy, 0, 0, 5000) != 1 {
            io_tls_free(tls); io_close(fd); return h2_conn_invalid(host, port, is_tls)
        }
        if io_tls_proto(tls) == "h2" { alpn_h2 = 1 }
    }

    return http2_finish_handshake_conn(host, port, is_tls, fd, tls, alpn_h2, ms, rc)
}

pub fn http2_connect_alpn_probe(
    host: str,
    port: int,
    tls_ctx: int,
    max_streams: int,
    resp_cap: int,
    timeout_ms: int,
    mut probe_out: i64_buf
) -> Http2Conn {
    probe_out[0] = 0
    probe_out[1] = -1
    probe_out[2] = 0

    mut ms = max_streams
    if ms < 4 { ms = 4 }
    mut rc = resp_cap
    if rc < 1024 { rc = 1024 }
    mut tmo = timeout_ms
    if tmo <= 0 { tmo = 5000 }

    let fd = io_net_dial(host, port, tmo)
    if fd < 0 { return h2_conn_invalid(host, port, 1) }
    probe_out[0] = 1

    if tls_ctx <= 0 { io_close(fd); return h2_conn_invalid(host, port, 1) }
    let tls = io_tls_start(tls_ctx, fd, host)
    if tls <= 0 { io_close(fd); return h2_conn_invalid(host, port, 1) }
    let _ar = io_tls_alpn(tls, "h2")
    mut dummy = u8_buf(8)
    if io_tls_net(tls, 0, dummy, 0, 0, tmo) != 1 {
        io_tls_free(tls)
        io_close(fd)
        return h2_conn_invalid(host, port, 1)
    }
    if io_tls_proto(tls) != "h2" {
        probe_out[0] = 2
        probe_out[1] = fd
        probe_out[2] = tls
        return h2_conn_invalid(host, port, 1)
    }

    return http2_finish_handshake_conn(host, port, 1, fd, tls, 1, ms, rc)
}

pub fn http2_is_open(conn: Http2Conn) -> int {
    return conn.state.lock(st => st.meta[0])
}
pub fn http2_is_alpn_h2(conn: Http2Conn) -> int {
    return conn.state.lock(st => st.meta[1])
}

fn http2_submit_core(
    conn: Http2Conn,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    custom_hdrs: u8_buf,
    custom_len: int
) -> int {
    let body_off = packed_ob >> 24
    let body_len = packed_ob & 16777215
    let _er = h2_ensure_reader(conn)
    let ms = conn.max_streams
    let rcap = conn.resp_cap
    mut out_ids = i64_buf(4)
    let alloc_rc = conn.state.lock(st => {
        mut res = -109
        if st.meta[0] == 0 {
            res = -103
        } else {
            mut i = 0
            while i < ms {
                let sm = i * 8
                if st.stream_meta[sm] == 0 {
                    let sid = st.meta[2]
                    st.meta[2] = sid + 2
                    st.stream_meta[sm] = 1
                    st.stream_meta[sm + 1] = sid
                    st.stream_meta[sm + 2] = 0
                    st.stream_meta[sm + 3] = 0
                    st.stream_meta[sm + 4] = 0
                    st.stream_meta[sm + 5] = 0
                    st.stream_meta[sm + 6] = 0
                    st.stream_meta[sm + 7] = rcap
                    out_ids[0] = sid
                    out_ids[1] = st.meta[5]
                    res = i
                    break
                }
                i += 1
            }
        }
        res
    })
    if alloc_rc < 0 { return alloc_rc }

    let slot = alloc_rc
    let sid = out_ids[0]
    mut maxf = out_ids[1]
    if maxf < 1024 { maxf = 16384 }

    mut hdr_b = u8_buf(2048)
    mut hlen = h2_hpack_encode_req(conn, method, path, hdr_b, 0)
    if custom_len > 0 && hlen >= 0 {
        hlen = http_append_custom_hdrs_wire(custom_hdrs, custom_len, hdr_b, hlen, 2048, 0)
    }
    if hlen < 0 {
        conn.state.lock(st => { st.stream_meta[slot * 8] = 0; 0 })
        return hlen
    }
    mut hflags = 4
    if body_len <= 0 { hflags = 5 }
    if h2_wire_write_frame(conn, 1, hflags, sid, hdr_b, 0, hlen) < 0 {
        conn.state.lock(st => { st.stream_meta[slot * 8] = 0; 0 })
        return -102
    }
    if body_len > 0 {
        mut sent = 0
        while sent < body_len {
            mut chunk = body_len - sent
            if chunk > maxf { chunk = maxf }
            mut dflags = 0
            if sent + chunk >= body_len { dflags = 1 }
            if h2_wire_write_frame(conn, 0, dflags, sid, body, body_off + sent, chunk) < 0 {
                conn.state.lock(st => { st.stream_meta[slot * 8] = 0; 0 })
                return -102
            }
            sent += chunk
        }
    }
    return slot
}

pub fn http2_submit(
    conn: Http2Conn,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int
) -> int {
    let packed = (body_off << 24) + (body_len & 16777215)
    return http2_submit_core(conn, method, path, body, packed, body, 0)
}

fn http2_submit_with_hdrs(
    conn: Http2Conn,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    ex: HttpExchange
) -> int {
    return http2_submit_core(conn, method, path, body, packed_ob, ex.custom_hdrs, ex.meta[5])
}

pub fn http2_submit_get(conn: Http2Conn, path: str) -> int {
    mut dummy = u8_buf(1)
    return http2_submit(conn, 1, path, dummy, 0, 0)
}

pub fn http2_cancel_stream(conn: Http2Conn, slot: int) -> int {
    if slot < 0 || slot >= conn.max_streams { return -1 }
    let sid = conn.state.lock(st => {
        let sm = slot * 8
        mut out = -1
        if st.stream_meta[sm] == 1 {
            st.stream_meta[sm] = 3
            st.stream_meta[sm + 3] = -110
            http_ring_push(st.done_q, slot)
            out = st.stream_meta[sm + 1]
        }
        out
    })
    if sid < 0 { return 0 }
    let _inc = atomic_add(conn.done_cnt, 1)
    mut pl = u8_buf(8)
    let _w = h2_write_u32_be(pl, 0, 8)
    let _ws = h2_wire_write_frame(conn, 3, 0, sid, pl, 0, 4)
    return 0
}

pub fn http2_await(conn: Http2Conn, slot: int, timeout_ms: int) -> int {
    if slot < 0 || slot >= conn.max_streams { return -105 }
    let dl = clock_ns() + timeout_ms * 1000000
    mut spins = 0
    while 1 {
        let hit = conn.state.lock(st => {
            mut h = 0
            if http_ring_pop_target(st.done_q, slot) != 0 {
                st.stream_meta[slot * 8] = 4
                h = 1
            } else if st.stream_meta[slot * 8] == 4 {
                h = 1
            }
            h
        })
        if hit != 0 {
            let _dec = atomic_add(conn.done_cnt, -1)
            return conn.state.lock(st => st.stream_meta[slot * 8 + 3])
        }
        if timeout_ms > 0 && clock_ns() >= dl { return -104 }
        if spins < 256 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -105
}

pub fn http2_await_any(conn: Http2Conn, timeout_ms: int) -> int {
    let dl = clock_ns() + timeout_ms * 1000000
    mut spins = 0
    while 1 {
        if atomic_load(conn.done_cnt) > 0 {
            let s = conn.state.lock(st => {
                let d = http_ring_pop(st.done_q)
                if d >= 0 { st.stream_meta[d * 8] = 4 }
                d
            })
            if s >= 0 {
                let _dec = atomic_add(conn.done_cnt, -1)
                return s
            }
        }
        if atomic_load(conn.reader_done) != 0 {
            let s2 = conn.state.lock(st => {
                let d = http_ring_pop(st.done_q)
                if d >= 0 { st.stream_meta[d * 8] = 4 }
                d
            })
            if s2 >= 0 { return s2 }
            return -1
        }
        if timeout_ms > 0 && clock_ns() >= dl { return -104 }
        if spins < 256 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -1
}

pub fn http2_get(conn: Http2Conn, path: str, timeout_ms: int) -> int {
    let slot = http2_submit_get(conn, path)
    if slot < 0 { return slot }
    let _rc = http2_await(conn, slot, timeout_ms)
    return slot
}

pub fn http2_slot_status(conn: Http2Conn, slot: int) -> int {
    return conn.state.lock(st => st.stream_meta[slot * 8 + 2])
}
pub fn http2_slot_err(conn: Http2Conn, slot: int) -> int {
    return conn.state.lock(st => st.stream_meta[slot * 8 + 3])
}
pub fn http2_slot_body_len(conn: Http2Conn, slot: int) -> int {
    return conn.state.lock(st => st.stream_meta[slot * 8 + 4])
}

pub fn http2_slot_body_eq(conn: Http2Conn, slot: int, target: str) -> int {
    let rcap = conn.resp_cap
    return conn.state.lock(st => {
        let bl = st.stream_meta[slot * 8 + 4]
        mut eq = 0
        if bl == len(target) { eq = u8_eq(st.body_arena, slot * rcap, bl, target) }
        eq
    })
}

pub fn http2_slot_body_copy(conn: Http2Conn, slot: int, mut dst: u8_buf, off: int) -> int {
    let rcap = conn.resp_cap
    return conn.state.lock(st => {
        let bl = st.stream_meta[slot * 8 + 4]
        if bl > 0 { buf_copy(dst, off, st.body_arena, slot * rcap, bl) }
        bl
    })
}

pub fn http2_slot_header_find(conn: Http2Conn, slot: int, lower_name: str) -> int {
    let mh = conn.max_hdrs
    mut scratch = u8_buf(64)
    return conn.state.lock(st => {
        let hc = st.stream_meta[slot * 8 + 5]
        mut found = -1
        mut i = 0
        while i < hc {
            let hs = (slot * mh + i) * 4
            if http_ascii_eq_ci_buf(st.hdr_arena, st.hdr_spans[hs], st.hdr_spans[hs + 1], scratch, lower_name) != 0 {
                found = i
                break
            }
            i += 1
        }
        found
    })
}

pub fn http2_slot_header_copy(conn: Http2Conn, slot: int, hidx: int, mut dst: u8_buf, off: int) -> int {
    let mh = conn.max_hdrs
    return conn.state.lock(st => {
        mut out = -1
        if hidx >= 0 && hidx < st.stream_meta[slot * 8 + 5] {
            let hs = (slot * mh + hidx) * 4
            let vlen = st.hdr_spans[hs + 3]
            if vlen > 0 { buf_copy(dst, off, st.hdr_arena, st.hdr_spans[hs + 2], vlen) }
            out = vlen
        }
        out
    })
}

pub fn http2_slot_release(conn: Http2Conn, slot: int) -> int {
    if slot < 0 || slot >= conn.max_streams { return -1 }
    let popped = conn.state.lock(st => {
        let hit = http_ring_pop_target(st.done_q, slot)
        st.stream_meta[slot * 8] = 0
        hit
    })
    if popped != 0 {
        let _dec = atomic_add(conn.done_cnt, -1)
    }
    return 0
}

fn http2_copy_slot_to_ex_locked(
    st: Http2State,
    slot: int,
    rcap: int,
    mh: int,
    mut out_ex: HttpExchange
) -> int {
    let sm = slot * 8
    let ha_cap = mh * 128
    let ha_base = slot * ha_cap
    let hbytes = st.stream_meta[sm + 6]
    let blen = st.stream_meta[sm + 4]
    let err = st.stream_meta[sm + 3]
    let code = st.stream_meta[sm + 2]
    mut hc = st.stream_meta[sm + 5]

    http_exchange_reset(out_ex)
    mut boff = 0
    mut bcpy = blen
    if hbytes + blen <= out_ex.resp_cap {
        if hbytes > 0 {
            buf_copy(out_ex.resp_buf, 0, st.hdr_arena, ha_base, hbytes)
        }
        if blen > 0 {
            buf_copy(out_ex.resp_buf, hbytes, st.body_arena, slot * rcap, blen)
        }
        boff = hbytes
        if hc > out_ex.max_hdrs { hc = out_ex.max_hdrs }
        mut h = 0
        while h < hc {
            let hs = (slot * mh + h) * 4
            out_ex.hdr_noff[h] = st.hdr_spans[hs] - ha_base
            out_ex.hdr_nlen[h] = st.hdr_spans[hs + 1]
            out_ex.hdr_voff[h] = st.hdr_spans[hs + 2] - ha_base
            out_ex.hdr_vlen[h] = st.hdr_spans[hs + 3]
            h += 1
        }
    } else {
        if bcpy > out_ex.resp_cap { bcpy = out_ex.resp_cap }
        if bcpy > 0 {
            buf_copy(out_ex.resp_buf, 0, st.body_arena, slot * rcap, bcpy)
        }
        hc = 0
    }

    out_ex.meta[0] = code
    out_ex.meta[1] = err
    out_ex.meta[2] = boff
    out_ex.meta[3] = bcpy
    out_ex.meta[4] = hc
    out_ex.meta[7] = 1
    if err == -110 { out_ex.meta[19] = 1 }
    return err
}

pub fn http2_slot_to_exchange(conn: Http2Conn, slot: int, mut out_ex: HttpExchange) -> int {
    if slot < 0 || slot >= conn.max_streams { return -105 }
    let rcap = conn.resp_cap
    let mh = conn.max_hdrs
    return conn.state.lock(st => http2_copy_slot_to_ex_locked(st, slot, rcap, mh, out_ex))
}

pub fn http2_await_tok(conn: Http2Conn, slot: int, timeout_ms: int, tok: HttpToken) -> int {
    if slot < 0 || slot >= conn.max_streams { return -105 }
    let dl = clock_ns() + timeout_ms * 1000000
    mut spins = 0
    while 1 {
        let hit = conn.state.lock(st => {
            mut h = 0
            if http_ring_pop_target(st.done_q, slot) != 0 {
                st.stream_meta[slot * 8] = 4
                h = 1
            } else if st.stream_meta[slot * 8] == 4 {
                h = 1
            }
            h
        })
        if hit != 0 {
            let _dec = atomic_add(conn.done_cnt, -1)
            return conn.state.lock(st => st.stream_meta[slot * 8 + 3])
        }
        if http_tok_reason(tok) != 0 {
            let _cs = http2_cancel_stream(conn, slot)
            return -110
        }
        if timeout_ms > 0 && clock_ns() >= dl { return -104 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -105
}

fn http2_await_into_locked(
    mut st: Http2State,
    slot: int,
    rcap: int,
    mh: int,
    mut out_ex: HttpExchange
) -> int {
    if http_ring_pop_target(st.done_q, slot) != 0 || st.stream_meta[slot * 8] == 4 {
        let _rc = http2_copy_slot_to_ex_locked(st, slot, rcap, mh, out_ex)
        st.stream_meta[slot * 8] = 0
        return 1
    }
    return 0
}

pub fn http2_await_into(conn: Http2Conn, slot: int, timeout_ms: int, mut out_ex: HttpExchange) -> int {
    if slot < 0 || slot >= conn.max_streams { return -105 }
    let rcap = conn.resp_cap
    let mh = conn.max_hdrs
    let dl = clock_ns() + timeout_ms * 1000000
    mut spins = 0
    while 1 {
        let hit = conn.state.lock(st => http2_await_into_locked(st, slot, rcap, mh, out_ex))
        if hit != 0 {
            let _dec = atomic_add(conn.done_cnt, -1)
            return out_ex.meta[1]
        }
        if timeout_ms > 0 && clock_ns() >= dl { return -104 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -105
}

fn http2_await_any_into_locked(
    mut st: Http2State,
    rcap: int,
    mh: int,
    mut out_ex: HttpExchange
) -> int {
    let d = http_ring_pop(st.done_q)
    if d >= 0 {
        let _rc = http2_copy_slot_to_ex_locked(st, d, rcap, mh, out_ex)
        st.stream_meta[d * 8] = 0
    }
    return d
}

pub fn http2_await_any_into(conn: Http2Conn, timeout_ms: int, mut out_ex: HttpExchange) -> int {
    let rcap = conn.resp_cap
    let mh = conn.max_hdrs
    let dl = clock_ns() + timeout_ms * 1000000
    mut spins = 0
    while 1 {
        if atomic_load(conn.done_cnt) > 0 {
            let s = conn.state.lock(st => http2_await_any_into_locked(st, rcap, mh, out_ex))
            if s >= 0 {
                let _dec = atomic_add(conn.done_cnt, -1)
                return s
            }
        }
        if atomic_load(conn.reader_done) != 0 {
            let s2 = conn.state.lock(st => http2_await_any_into_locked(st, rcap, mh, out_ex))
            if s2 >= 0 { return s2 }
            return -1
        }
        if timeout_ms > 0 && clock_ns() >= dl { return -104 }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return -1
}

pub fn http2_batch_get_tok(
    conn: Http2Conn,
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    count_ff: int,
    tok: HttpToken,
    mut out_meta: i64_buf,
    mut out_bodies: u8_buf
) -> int {
    mut fail_fast = 0
    mut count = count_ff
    if count_ff < 0 {
        fail_fast = 1
        count = 0 - count_ff
    }
    if count <= 0 { return 0 }
    if http_tok_reason(tok) != 0 { return 0 }

    mut slot_to_idx = i64_buf(conn.max_streams)
    mut si = 0
    while si < conn.max_streams { slot_to_idx[si] = -1; si += 1 }

    mut tmp_ex = http_exchange_new(256, conn.resp_cap + conn.max_hdrs * 128, conn.max_hdrs)
    mut next_idx = 0
    mut inflight = 0
    mut ok_count = 0
    mut body_wp = 0
    mut aborted = 0

    while next_idx < count && inflight < conn.max_streams {
        if http_tok_reason(tok) != 0 { aborted = 1; break }
        let p = str_from_u8(paths_buf, path_offs[next_idx], path_lens[next_idx])
        let sl = http2_submit_get(conn, p)
        if sl < 0 { break }
        slot_to_idx[sl] = next_idx
        next_idx += 1
        inflight += 1
    }

    while inflight > 0 {
        if aborted == 0 && http_tok_reason(tok) != 0 {
            aborted = 1
            mut k = 0
            while k < conn.max_streams {
                if slot_to_idx[k] >= 0 { let _cs = http2_cancel_stream(conn, k) }
                k += 1
            }
        }
        let sl = http2_await_any_into(conn, 50, tmp_ex)
        if sl >= 0 {
            let orig = slot_to_idx[sl]
            slot_to_idx[sl] = -1
            let rc = tmp_ex.meta[1]
            let code = tmp_ex.meta[0]
            let boff = tmp_ex.meta[2]
            let blen = tmp_ex.meta[3]
            let hc = tmp_ex.meta[4]
            let cr = tmp_ex.meta[19]

            mut cpy = blen
            let cap = len(out_bodies) - body_wp
            if cpy > cap { cpy = cap }
            if cpy < 0 { cpy = 0 }
            if cpy > 0 { buf_copy(out_bodies, body_wp, tmp_ex.resp_buf, boff, cpy) }

            let mo = orig * 8
            out_meta[mo] = rc
            out_meta[mo + 1] = code
            out_meta[mo + 2] = body_wp
            out_meta[mo + 3] = cpy
            out_meta[mo + 4] = hc
            out_meta[mo + 5] = cr
            out_meta[mo + 6] = 1
            out_meta[mo + 7] = 0
            body_wp += cpy

            if rc == 0 && code < 500 {
                ok_count += 1
            } else if fail_fast != 0 && aborted == 0 {
                aborted = 1
                mut k = 0
                while k < conn.max_streams {
                    if slot_to_idx[k] >= 0 { let _cs = http2_cancel_stream(conn, k) }
                    k += 1
                }
            }
            inflight -= 1

            if aborted == 0 && next_idx < count {
                let p = str_from_u8(paths_buf, path_offs[next_idx], path_lens[next_idx])
                let nsl = http2_submit_get(conn, p)
                if nsl >= 0 {
                    slot_to_idx[nsl] = next_idx
                    next_idx += 1
                    inflight += 1
                }
            }
        } else if sl != -104 {
            break
        }
    }
    return ok_count
}

pub fn http2_close(conn: Http2Conn) -> int {
    if atomic_load(conn.stop_flag) == 0 {
        mut pl = u8_buf(8)
        let _w1 = h2_write_u32_be(pl, 0, 0)
        let _w2 = h2_write_u32_be(pl, 4, 0)
        let _ga = h2_wire_write_frame(conn, 7, 0, 0, pl, 0, 8)
    }
    atomic_store(conn.stop_flag, 1)
    conn.state.lock(st => { st.meta[0] = 0; 0 })
    if conn.fd >= 0 {
        io_shutdown(conn.fd, 2)
    }
    if atomic_load(conn.reader_started) != 0 {
        while atomic_load(conn.reader_done) == 0 {
            io_sleep(1)
        }
    }
    if conn.tls > 0 { io_tls_free(conn.tls) }
    if conn.fd >= 0 { io_close(conn.fd) }
    return 0
}

// ---------------------------------------------------------------------------
// 18. `Http3Conn` — RFC 9114 HTTP/3 + QPACK RFC 9204 + OpenSSL 3.5 QUIC (RFC 9000)
// ---------------------------------------------------------------------------

pub fn http_proto_h1() -> int { return 1 }
pub fn http_proto_h2() -> int { return 2 }
pub fn http_proto_h3() -> int { return 3 }

// RFC 9000 §16 QUIC variable-length integer codec
pub fn h3_varint_len(v: int) -> int {
    if v < 64 { return 1 }
    if v < 16384 { return 2 }
    if v < 1073741824 { return 4 }
    return 8
}

pub fn h3_write_varint(mut buf: u8_buf, off: int, v: int) -> int {
    if v < 64 {
        buf[off] = v & 63
        return off + 1
    }
    if v < 16384 {
        buf[off] = ((v >> 8) & 63) + 64
        buf[off + 1] = v & 255
        return off + 2
    }
    if v < 1073741824 {
        buf[off] = ((v >> 24) & 63) + 128
        buf[off + 1] = (v >> 16) & 255
        buf[off + 2] = (v >> 8) & 255
        buf[off + 3] = v & 255
        return off + 4
    }
    buf[off] = ((v >> 56) & 63) + 192
    buf[off + 1] = (v >> 48) & 255
    buf[off + 2] = (v >> 40) & 255
    buf[off + 3] = (v >> 32) & 255
    buf[off + 4] = (v >> 24) & 255
    buf[off + 5] = (v >> 16) & 255
    buf[off + 6] = (v >> 8) & 255
    buf[off + 7] = v & 255
    return off + 8
}

pub fn h3_read_varint(buf: u8_buf, off: int, end: int, mut out: i64_buf) -> int {
    if off >= end { return -1 }
    let first = buf[off] & 255
    let tag = (first >> 6) & 3
    let nbytes = 1 << tag
    if off + nbytes > end { return -1 }
    mut v = first & 63
    mut i = 1
    while i < nbytes {
        v = (v << 8) + (buf[off + i] & 255)
        i += 1
    }
    out[0] = v
    return off + nbytes
}

// RFC 9204 Appendix A QPACK Static Table (indices 0..98)
fn h3_qpack_static_name(idx: int) -> str {
    if idx == 0 { return ":authority" }
    if idx == 1 { return ":path" }
    if idx == 2 { return "age" }
    if idx == 3 { return "content-disposition" }
    if idx == 4 { return "content-length" }
    if idx == 5 { return "cookie" }
    if idx == 6 { return "date" }
    if idx == 7 { return "etag" }
    if idx == 8 { return "if-modified-since" }
    if idx == 9 { return "if-none-match" }
    if idx == 10 { return "last-modified" }
    if idx == 11 { return "link" }
    if idx == 12 { return "location" }
    if idx == 13 { return "referer" }
    if idx == 14 { return "set-cookie" }
    if idx >= 15 && idx <= 21 { return ":method" }
    if idx == 22 || idx == 23 { return ":scheme" }
    if idx >= 24 && idx <= 28 { return ":status" }
    if idx == 29 || idx == 30 { return "accept" }
    if idx == 31 { return "accept-encoding" }
    if idx == 32 { return "accept-ranges" }
    if idx == 33 || idx == 34 || idx == 75 { return "access-control-allow-headers" }
    if idx == 35 { return "access-control-allow-origin" }
    if idx >= 36 && idx <= 41 { return "cache-control" }
    if idx == 42 || idx == 43 { return "content-encoding" }
    if idx >= 44 && idx <= 54 { return "content-type" }
    if idx == 55 { return "range" }
    if idx >= 56 && idx <= 58 { return "strict-transport-security" }
    if idx == 59 || idx == 60 { return "vary" }
    if idx == 61 { return "x-content-type-options" }
    if idx == 62 { return "x-xss-protection" }
    if idx >= 63 && idx <= 71 { return ":status" }
    if idx == 72 { return "accept-language" }
    if idx == 73 || idx == 74 { return "access-control-allow-credentials" }
    if idx >= 76 && idx <= 78 { return "access-control-allow-methods" }
    if idx == 79 { return "access-control-expose-headers" }
    if idx == 80 { return "access-control-request-headers" }
    if idx == 81 || idx == 82 { return "access-control-request-method" }
    if idx == 83 { return "alt-svc" }
    if idx == 84 { return "authorization" }
    if idx == 85 { return "content-security-policy" }
    if idx == 86 { return "early-data" }
    if idx == 87 { return "expect-ct" }
    if idx == 88 { return "forwarded" }
    if idx == 89 { return "if-range" }
    if idx == 90 { return "origin" }
    if idx == 91 { return "purpose" }
    if idx == 92 { return "server" }
    if idx == 93 { return "timing-allow-origin" }
    if idx == 94 { return "upgrade-insecure-requests" }
    if idx == 95 { return "user-agent" }
    if idx == 96 { return "x-forwarded-for" }
    if idx == 97 || idx == 98 { return "x-frame-options" }
    return ""
}

fn h3_qpack_static_val(idx: int) -> str {
    if idx == 1 { return "/" }
    if idx == 2 || idx == 4 { return "0" }
    if idx == 15 { return "CONNECT" }
    if idx == 16 { return "DELETE" }
    if idx == 17 { return "GET" }
    if idx == 18 { return "HEAD" }
    if idx == 19 { return "OPTIONS" }
    if idx == 20 { return "POST" }
    if idx == 21 { return "PUT" }
    if idx == 22 { return "http" }
    if idx == 23 { return "https" }
    if idx == 24 { return "103" }
    if idx == 25 { return "200" }
    if idx == 26 { return "304" }
    if idx == 27 { return "404" }
    if idx == 28 { return "503" }
    if idx == 29 { return "*/*" }
    if idx == 30 || idx == 44 { return "application/dns-message" }
    if idx == 31 { return "gzip, deflate, br" }
    if idx == 32 { return "bytes" }
    if idx == 33 { return "cache-control" }
    if idx == 34 || idx == 80 { return "content-type" }
    if idx == 35 || idx == 75 || idx == 93 { return "*" }
    if idx == 36 { return "max-age=0" }
    if idx == 37 { return "max-age=2592000" }
    if idx == 38 { return "max-age=604800" }
    if idx == 39 { return "no-cache" }
    if idx == 40 { return "no-store" }
    if idx == 41 { return "public, max-age=31536000" }
    if idx == 42 { return "br" }
    if idx == 43 { return "gzip" }
    if idx == 45 { return "application/javascript" }
    if idx == 46 { return "application/json" }
    if idx == 47 { return "application/x-www-form-urlencoded" }
    if idx == 48 { return "image/gif" }
    if idx == 49 { return "image/jpeg" }
    if idx == 50 { return "image/png" }
    if idx == 51 { return "text/css" }
    if idx == 52 { return "text/html; charset=utf-8" }
    if idx == 53 { return "text/plain" }
    if idx == 54 { return "text/plain;charset=utf-8" }
    if idx == 55 { return "bytes=0-" }
    if idx == 56 { return "max-age=31536000" }
    if idx == 57 { return "max-age=31536000; includesubdomains" }
    if idx == 58 { return "max-age=31536000; includesubdomains; preload" }
    if idx == 59 { return "accept-encoding" }
    if idx == 60 { return "origin" }
    if idx == 61 { return "nosniff" }
    if idx == 62 { return "1; mode=block" }
    if idx == 63 { return "100" }
    if idx == 64 { return "204" }
    if idx == 65 { return "206" }
    if idx == 66 { return "302" }
    if idx == 67 { return "400" }
    if idx == 68 { return "403" }
    if idx == 69 { return "421" }
    if idx == 70 { return "425" }
    if idx == 71 { return "500" }
    if idx == 73 { return "FALSE" }
    if idx == 74 { return "TRUE" }
    if idx == 76 || idx == 81 { return "get" }
    if idx == 77 { return "get, post, options" }
    if idx == 78 { return "options" }
    if idx == 79 { return "content-length" }
    if idx == 82 { return "post" }
    if idx == 83 { return "clear" }
    if idx == 85 { return "script-src 'none'; object-src 'none'; base-uri 'none'" }
    if idx == 86 || idx == 94 { return "1" }
    if idx == 91 { return "prefetch" }
    if idx == 97 { return "deny" }
    if idx == 98 { return "sameorigin" }
    return ""
}

fn h3_qpack_encode_req(
    host: str,
    port: int,
    method: int,
    path: str,
    mut dst: u8_buf,
    off: int
) -> int {
    mut p = off
    dst[p] = 0
    dst[p + 1] = 0
    p += 2

    // :method
    if method == 1 { dst[p] = 209; p += 1 }
    else if method == 2 { dst[p] = 212; p += 1 }
    else if method == 3 { dst[p] = 213; p += 1 }
    else if method == 4 { dst[p] = 208; p += 1 }
    else if method == 5 { dst[p] = 210; p += 1 }
    else {
        dst[p] = 95; dst[p + 1] = 0; p += 2
        p = h2_hpack_write_str(dst, p, "PATCH")
    }

    // :scheme https (idx 23 -> 0xC0 + 23 = 215)
    dst[p] = 215
    p += 1

    // :path (idx 1 -> 0xC0 + 1 = 193 when "/", else 0x50 + 1 = 81 + string)
    if path == "/" || len(path) == 0 {
        dst[p] = 193
        p += 1
    } else {
        dst[p] = 81
        p += 1
        p = h2_hpack_write_str(dst, p, path)
    }

    // :authority (idx 0 -> 0x50 + 0 = 80 + string)
    dst[p] = 80
    p += 1
    if port == 443 || port <= 0 {
        p = h2_hpack_write_str(dst, p, host)
    } else {
        mut ap = len(host)
        if p + 8 + ap > len(dst) { return -106 }
        mut ab = u8_buf(ap + 12)
        mut w = u8_write_str(ab, 0, host)
        ab[w] = 58
        w += 1 + u8_write_int(ab, w + 1, port)
        p = h2_hpack_write_int(dst, p, 0, 7, w)
        buf_copy(dst, p, ab, 0, w)
        p += w
    }
    return p - off
}

fn h3_qpack_read_pref_str(
    trie: i64_buf,
    pbits: int,
    hshift: int,
    src: u8_buf,
    pos: int,
    end: int,
    mut dst: u8_buf,
    mut out_meta: i64_buf
) -> int {
    // out_meta[0]=dst_off, out_meta[1]=dst_cap -> writes [2]=out_len, [3]=next_pos
    if pos >= end { return -1 }
    let is_huff = (src[pos] >> hshift) & 1
    mut pr = i64_buf(4)
    if h2_hpack_read_int(src, pos, end, pbits, pr) != 0 { return -1 }
    let slen = pr[0]
    let dpos = pr[1]
    if slen < 0 || dpos + slen > end { return -1 }
    let doff = out_meta[0]
    let dcap = out_meta[1]
    mut olen = slen
    if is_huff != 0 {
        olen = h2_huffman_decode(trie, src, dpos, slen, dst, doff, dcap)
        if olen < 0 { return -1 }
    } else {
        if slen > dcap { return -106 }
        if slen > 0 { buf_copy(dst, doff, src, dpos, slen) }
    }
    out_meta[2] = olen
    out_meta[3] = dpos + slen
    return 0
}

fn h3_qpack_record_hdr(mut ex: HttpExchange, noff: int, nlen: int, vlen: int) -> int {
    let voff = noff + nlen
    if nlen == 7 && u8_eq(ex.resp_buf, noff, 7, ":status") != 0 {
        let code = http_parse_uint(ex.resp_buf, voff, vlen)
        if code > 0 { ex.meta[0] = code }
    }
    let hc = ex.meta[4]
    if hc < ex.max_hdrs {
        ex.hdr_noff[hc] = noff
        ex.hdr_nlen[hc] = nlen
        ex.hdr_voff[hc] = voff
        ex.hdr_vlen[hc] = vlen
        ex.meta[4] = hc + 1
    }
    return voff + vlen
}

fn h3_qpack_decode_block(
    trie: i64_buf,
    src: u8_buf,
    off: int,
    flen: int,
    mut ex: HttpExchange,
    hdr_wp_in: int
) -> int {
    let end = off + flen
    if flen < 2 { return -105 }
    mut pr = i64_buf(4)
    if h2_hpack_read_int(src, off, end, 8, pr) != 0 { return -105 }
    if pr[0] != 0 { return -105 }
    mut p = pr[1]
    if h2_hpack_read_int(src, p, end, 7, pr) != 0 { return -105 }
    p = pr[1]

    mut wp = hdr_wp_in
    mut sm = i64_buf(4)

    while p < end {
        let b = src[p] & 255
        if (b & 128) != 0 {
            if (b & 64) == 0 { return -105 }
            if h2_hpack_read_int(src, p, end, 6, pr) != 0 { return -105 }
            let idx = pr[0]
            p = pr[1]
            let sn = h3_qpack_static_name(idx)
            let sv = h3_qpack_static_val(idx)
            let nl = len(sn)
            let vl = len(sv)
            if wp + nl + vl > ex.resp_cap { return -106 }
            if nl > 0 { let _wn = u8_write_str(ex.resp_buf, wp, sn) }
            if vl > 0 { let _wv = u8_write_str(ex.resp_buf, wp + nl, sv) }
            wp = h3_qpack_record_hdr(ex, wp, nl, vl)
        } else if (b & 192) == 64 {
            if (b & 16) == 0 { return -105 }
            if h2_hpack_read_int(src, p, end, 4, pr) != 0 { return -105 }
            let nidx = pr[0]
            p = pr[1]
            let sn = h3_qpack_static_name(nidx)
            let nl = len(sn)
            if wp + nl > ex.resp_cap { return -106 }
            if nl > 0 { let _wn = u8_write_str(ex.resp_buf, wp, sn) }
            sm[0] = wp + nl
            sm[1] = ex.resp_cap - (wp + nl)
            if h3_qpack_read_pref_str(trie, 7, 7, src, p, end, ex.resp_buf, sm) != 0 { return -105 }
            let vl = sm[2]
            p = sm[3]
            wp = h3_qpack_record_hdr(ex, wp, nl, vl)
        } else if (b & 224) == 32 {
            sm[0] = wp
            sm[1] = ex.resp_cap - wp
            if h3_qpack_read_pref_str(trie, 3, 3, src, p, end, ex.resp_buf, sm) != 0 { return -105 }
            let nl = sm[2]
            p = sm[3]
            sm[0] = wp + nl
            sm[1] = ex.resp_cap - (wp + nl)
            if h3_qpack_read_pref_str(trie, 7, 7, src, p, end, ex.resp_buf, sm) != 0 { return -105 }
            let vl = sm[2]
            p = sm[3]
            wp = h3_qpack_record_hdr(ex, wp, nl, vl)
        } else {
            return -105
        }
    }
    return wp
}

struct Http3Conn {
    host: str,
    port: int,
    qconn: int,
    ctrl_strm: int,
    timeout_ms: int,
    huff_trie: i64_buf,
    open_flag: atomic_i64,
    streams_served: atomic_i64
}

pub fn http3_ctx_new(mode: int, cert_or_ca: str, key: str) -> int {
    return io_quic_ctx(mode, cert_or_ca, key, "h3")
}

pub fn http3_ctx_close(ctx: int) -> int {
    if ctx <= 0 { return 0 }
    return io_quic_close(ctx)
}

pub fn http3_connect(host: str, port: int, quic_ctx: int, timeout_ms: int) -> Http3Conn {
    mut tmo = timeout_ms
    if tmo <= 0 { tmo = 5000 }
    let qconn = io_quic_dial(quic_ctx, host, port, tmo)
    if qconn < 0 {
        mut t0 = i64_buf(4)
        return Http3Conn {
            host: host, port: port, qconn: -1, ctrl_strm: -1, timeout_ms: tmo,
            huff_trie: t0, open_flag: atomic_i64(0), streams_served: atomic_i64(0)
        }
    }
    mut trie = h2_huff_init_trie()

    // Open RFC 9114 §6.2.1 unidirectional control stream + SETTINGS frame
    let cs = io_quic_stream(qconn, 1)
    mut ctrl = -1
    if cs >= 0 {
        mut sb = u8_buf(24)
        mut p = 0
        sb[p] = 0; p += 1
        sb[p] = 4; p += 1
        sb[p] = 9; p += 1
        p = h3_write_varint(sb, p, 1)
        p = h3_write_varint(sb, p, 0)
        p = h3_write_varint(sb, p, 6)
        p = h3_write_varint(sb, p, 65536)
        p = h3_write_varint(sb, p, 7)
        p = h3_write_varint(sb, p, 0)
        // Update actual SETTINGS payload length at sb[2]
        sb[2] = (p - 3) & 255
        if io_quic_write(cs, sb, 0, p, 0, tmo) == p {
            ctrl = cs
        } else {
            io_quic_close(cs)
        }
    }

    return Http3Conn {
        host: host, port: port, qconn: qconn, ctrl_strm: ctrl, timeout_ms: tmo,
        huff_trie: trie, open_flag: atomic_i64(1), streams_served: atomic_i64(0)
    }
}

pub fn http3_is_open(conn: Http3Conn) -> int {
    return atomic_load(conn.open_flag)
}

pub fn http3_streams_served(conn: Http3Conn) -> int {
    return atomic_load(conn.streams_served)
}

fn h3_quic_read_ct(
    strm: int,
    mut buf: u8_buf,
    off: int,
    max_len: int,
    dl_ns: int,
    cts: HttpCts,
    mut ex: HttpExchange
) -> int {
    if max_len <= 0 { return -106 }
    while 1 {
        let cr = http_cts_reason(cts)
        if cr != 0 { ex.meta[19] = cr; return -110 }
        mut slice = 20
        if dl_ns > 0 {
            let rem_ns = dl_ns - clock_ns()
            if rem_ns <= 0 { return -104 }
            let rem_ms = (rem_ns + 999999) / 1000000
            if rem_ms < slice { slice = rem_ms }
            if slice <= 0 { slice = 1 }
        }
        let nr = io_quic_read(strm, buf, off, max_len, slice)
        if nr > 0 {
            let bcr = http_cts_charge_bytes_depth(cts, nr, 0)
            if bcr != 0 { ex.meta[19] = bcr; return -110 }
            return nr
        }
        if nr == 0 { return 0 }
        if nr != -60 { return -103 }
    }
    return -103
}

fn h3_ensure_bytes(
    strm: int,
    mut rx: u8_buf,
    cap: int,
    mut state: i64_buf,
    need: int,
    cts: HttpCts,
    mut ex: HttpExchange
) -> int {
    // state[0]=rx_pos, state[1]=rx_avail, state[2]=dl_ns, state[3]=eof
    while state[1] - state[0] < need {
        if state[3] != 0 { return -105 }
        let rp = state[0]
        let ra = state[1]
        if rp > 0 {
            let rem = ra - rp
            if rem > 0 { buf_copy(rx, 0, rx, rp, rem) }
            state[0] = 0
            state[1] = rem
        }
        if cap - state[1] <= 0 { return -106 }
        let nr = h3_quic_read_ct(strm, rx, state[1], cap - state[1], state[2], cts, ex)
        if nr < 0 { return nr }
        if nr == 0 { state[3] = 1 }
        else { state[1] = state[1] + nr }
    }
    return 0
}

fn h3_read_stream_varint(
    strm: int,
    mut rx: u8_buf,
    cap: int,
    mut state: i64_buf,
    mut out_v: i64_buf,
    cts: HttpCts,
    mut ex: HttpExchange
) -> int {
    if state[1] - state[0] < 1 {
        if state[3] != 0 { return 1 }
        if state[0] > 0 { state[0] = 0; state[1] = 0 }
        let nr = h3_quic_read_ct(strm, rx, state[1], cap - state[1], state[2], cts, ex)
        if nr < 0 { return nr }
        if nr == 0 { state[3] = 1; return 1 }
        state[1] = state[1] + nr
    }
    let first = rx[state[0]] & 255
    let nbytes = 1 << ((first >> 6) & 3)
    let er = h3_ensure_bytes(strm, rx, cap, state, nbytes, cts, ex)
    if er != 0 { return er }
    let nextp = h3_read_varint(rx, state[0], state[1], out_v)
    if nextp < 0 { return -105 }
    state[0] = nextp
    return 0
}

fn h3_write_req_frames(
    conn: Http3Conn,
    strm: int,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    mut ex: HttpExchange
) -> int {
    let body_off = packed_ob >> 24
    let body_len = packed_ob & 16777215
    mut qlen = h3_qpack_encode_req(conn.host, conn.port, method, path, ex.req_buf, 16)
    if qlen < 0 { return qlen }
    if ex.meta[5] > 0 {
        let qend = http_append_custom_hdrs_wire(ex.custom_hdrs, ex.meta[5], ex.req_buf, 16 + qlen, ex.req_cap, 1)
        if qend < 0 { return qend }
        qlen = qend - 16
    }
    let flen_bytes = h3_varint_len(qlen)
    let hdr_start = 16 - 1 - flen_bytes
    ex.req_buf[hdr_start] = 1
    let _wv = h3_write_varint(ex.req_buf, hdr_start + 1, qlen)
    let hdr_frame_len = 1 + flen_bytes + qlen

    if body_len <= 0 {
        if io_quic_write(strm, ex.req_buf, hdr_start, hdr_frame_len, 1, conn.timeout_ms) != hdr_frame_len {
            return -102
        }
        return 0
    }

    let dl_bytes = h3_varint_len(body_len)
    if hdr_start + hdr_frame_len + 1 + dl_bytes + body_len <= ex.req_cap {
        mut dp = hdr_start + hdr_frame_len
        ex.req_buf[dp] = 0
        dp = h3_write_varint(ex.req_buf, dp + 1, body_len)
        buf_copy(ex.req_buf, dp, body, body_off, body_len)
        let tot_w = (dp + body_len) - hdr_start
        if io_quic_write(strm, ex.req_buf, hdr_start, tot_w, 1, conn.timeout_ms) != tot_w {
            return -102
        }
        return 0
    }

    if io_quic_write(strm, ex.req_buf, hdr_start, hdr_frame_len, 0, conn.timeout_ms) != hdr_frame_len {
        return -102
    }
    ex.req_buf[0] = 0
    let df_len = h3_write_varint(ex.req_buf, 1, body_len)
    if io_quic_write(strm, ex.req_buf, 0, df_len, 0, conn.timeout_ms) != df_len { return -102 }
    if io_quic_write(strm, body, body_off, body_len, 1, conn.timeout_ms) != body_len { return -102 }
    return 0
}

fn h3_drain_unknown_frame(
    strm: int,
    mut ex: HttpExchange,
    mut state: i64_buf,
    flen: int,
    cts: HttpCts
) -> int {
    mut rem = flen
    while rem > 0 {
        let have = state[1] - state[0]
        if have > 0 {
            mut sk = rem
            if have < sk { sk = have }
            state[0] = state[0] + sk
            rem -= sk
        } else {
            mut chunk = rem
            if chunk > ex.req_cap { chunk = ex.req_cap }
            state[0] = 0
            state[1] = 0
            let nr = h3_quic_read_ct(strm, ex.req_buf, 0, chunk, state[2], cts, ex)
            if nr < 0 { return nr }
            if nr == 0 { return -105 }
            rem -= nr
        }
    }
    return 0
}

fn h3_read_resp_frames(
    conn: Http3Conn,
    strm: int,
    dl_ns: int,
    cts: HttpCts,
    mut ex: HttpExchange
) -> int {
    let t0 = clock_ns()
    mut state = ex.exec_tmp
    state[0] = 0
    state[1] = 0
    state[2] = dl_ns
    state[3] = 0
    mut iv = ex.lease_tmp
    mut hdr_wp = 0
    mut body_off_out = 0
    mut body_wp = 0
    mut body_started = 0
    mut err = 0

    while 1 {
        let rt = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
        if rt == 1 { break }
        if rt < 0 { err = rt; break }
        let ftype = iv[0]

        let rl = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
        if rl != 0 {
            if rl > 0 { err = -105 } else { err = rl }
            break
        }
        let flen = iv[0]

        if ftype == 1 {
            if flen > ex.req_cap { err = -106; break }
            let eh = h3_ensure_bytes(strm, ex.req_buf, ex.req_cap, state, flen, cts, ex)
            if eh != 0 { err = eh; break }
            if ex.meta[0] >= 100 && ex.meta[0] < 200 {
                hdr_wp = 0
                ex.meta[4] = 0
            }
            let nw = h3_qpack_decode_block(conn.huff_trie, ex.req_buf, state[0], flen, ex, hdr_wp)
            if nw < 0 { err = nw; break }
            hdr_wp = nw
            state[0] = state[0] + flen
        } else if ftype == 0 {
            if body_started == 0 {
                body_off_out = hdr_wp
                body_wp = hdr_wp
                body_started = 1
            }
            mut rem = flen
            let have = state[1] - state[0]
            if have > 0 && rem > 0 {
                mut take = rem
                if have < take { take = have }
                if body_wp + take > ex.resp_cap { err = -106; break }
                buf_copy(ex.resp_buf, body_wp, ex.req_buf, state[0], take)
                state[0] = state[0] + take
                body_wp += take
                rem -= take
            }
            while rem > 0 {
                let space = ex.resp_cap - body_wp
                if space <= 0 { err = -106; break }
                mut want = rem
                if want > space { want = space }
                let nr = h3_quic_read_ct(strm, ex.resp_buf, body_wp, want, state[2], cts, ex)
                if nr < 0 { err = nr; break }
                if nr == 0 { err = -105; break }
                body_wp += nr
                rem -= nr
            }
            if err != 0 { break }
        } else {
            let de = h3_drain_unknown_frame(strm, ex, state, flen, cts)
            if de != 0 { err = de; break }
        }
    }

    io_quic_close(strm)
    if body_started == 0 {
        body_off_out = hdr_wp
        body_wp = hdr_wp
    }
    ex.meta[1] = err
    ex.meta[2] = body_off_out
    ex.meta[3] = body_wp - body_off_out
    ex.meta[7] = 1
    ex.meta[8] = clock_ns() - t0
    if err == 0 {
        let _inc = atomic_add(conn.streams_served, 1)
    }
    return err
}

fn h3_open_async_stream(
    conn: Http3Conn,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    mut ex: HttpExchange,
    cts: HttpCts
) -> int {
    if atomic_load(conn.open_flag) == 0 || conn.qconn < 0 { return -103 }
    let cr0 = http_cts_reason(cts)
    if cr0 != 0 { return -110 }
    if http_cts_charge_attempt_depth(cts, 0) != 0 { return -110 }
    let strm = io_quic_stream(conn.qconn, 0)
    if strm < 0 { return -102 }
    let wrc = h3_write_req_frames(conn, strm, method, path, body, packed_ob, ex)
    if wrc != 0 {
        io_quic_close(strm)
        return wrc
    }
    return strm
}

fn h3_stream_open_core(
    conn: Http3Conn,
    method: int,
    path: str,
    body: u8_buf,
    packed_ob: int,
    mut ex: HttpExchange,
    cts: HttpCts,
    mut st: i64_buf
) -> int {
    http_exchange_reset(ex)
    st[0] = 0
    st[1] = -1
    let strm = h3_open_async_stream(conn, method, path, body, packed_ob, ex, cts)
    if strm < 0 {
        ex.meta[1] = strm
        st[7] = strm
        return strm
    }

    let dl_ns = clock_ns() + conn.timeout_ms * 1000000
    mut state = ex.exec_tmp
    state[0] = 0
    state[1] = 0
    state[2] = dl_ns
    state[3] = 0
    mut iv = ex.lease_tmp
    mut hdr_wp = 0
    mut got_final = 0
    mut err = 0

    while got_final == 0 {
        let rt = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
        if rt == 1 { break }
        if rt < 0 { err = rt; break }
        let ftype = iv[0]

        let rl = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
        if rl != 0 {
            if rl > 0 { err = -105 } else { err = rl }
            break
        }
        let flen = iv[0]

        if ftype == 1 {
            if flen > ex.req_cap { err = -106; break }
            let eh = h3_ensure_bytes(strm, ex.req_buf, ex.req_cap, state, flen, cts, ex)
            if eh != 0 { err = eh; break }
            if ex.meta[0] >= 100 && ex.meta[0] < 200 {
                hdr_wp = 0
                ex.meta[4] = 0
            }
            let nw = h3_qpack_decode_block(conn.huff_trie, ex.req_buf, state[0], flen, ex, hdr_wp)
            if nw < 0 { err = nw; break }
            hdr_wp = nw
            state[0] = state[0] + flen
            if ex.meta[0] == 0 || ex.meta[0] >= 200 { got_final = 1 }
        } else if ftype == 0 {
            // Reached DATA unexpectedly before final headers; treat malformed
            err = -105
            break
        } else {
            let de = h3_drain_unknown_frame(strm, ex, state, flen, cts)
            if de != 0 { err = de; break }
        }
    }

    if err != 0 {
        io_quic_close(strm)
        ex.meta[1] = err
        st[7] = err
        return err
    }

    st[0] = 3
    st[1] = strm
    st[2] = state[0]
    st[3] = state[1]
    st[4] = 0
    st[5] = state[3]
    st[7] = 0
    st[8] = dl_ns
    st[12] = 0
    st[14] = 3
    return 0
}

fn h3_stream_read_core(
    mut ex: HttpExchange,
    cts: HttpCts,
    mut st: i64_buf,
    mut dst: u8_buf,
    off: int,
    max_len: int
) -> int {
    if st[0] != 3 { return -105 }
    if st[7] != 0 { return st[7] }
    if st[5] != 0 { return 0 }
    if max_len <= 0 { return 0 }

    let strm = st[1]
    mut state = ex.exec_tmp
    state[0] = st[2]
    state[1] = st[3]
    state[2] = st[8]
    state[3] = st[5]
    mut iv = ex.lease_tmp
    mut written = 0

    while written < max_len && state[3] == 0 {
        if st[4] > 0 {
            let have = state[1] - state[0]
            if have > 0 {
                mut take = max_len - written
                if take > have { take = have }
                if take > st[4] { take = st[4] }
                buf_copy(dst, off + written, ex.req_buf, state[0], take)
                state[0] = state[0] + take
                st[4] = st[4] - take
                st[12] = st[12] + take
                written += take
            } else {
                mut want = max_len - written
                if want > st[4] { want = st[4] }
                let nr = h3_quic_read_ct(strm, dst, off + written, want, state[2], cts, ex)
                if nr < 0 { st[7] = nr; ex.meta[1] = nr; return nr }
                if nr == 0 { st[7] = -105; ex.meta[1] = -105; return -105 }
                st[4] = st[4] - nr
                st[12] = st[12] + nr
                written += nr
            }
        } else {
            let rt = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
            if rt == 1 {
                state[3] = 1
                break
            }
            if rt < 0 { st[7] = rt; ex.meta[1] = rt; return rt }
            let ftype = iv[0]

            let rl = h3_read_stream_varint(strm, ex.req_buf, ex.req_cap, state, iv, cts, ex)
            if rl != 0 {
                mut err = -105
                if rl < 0 { err = rl }
                st[7] = err
                ex.meta[1] = err
                return err
            }
            let flen = iv[0]

            if ftype == 0 {
                st[4] = flen
            } else {
                let de = h3_drain_unknown_frame(strm, ex, state, flen, cts)
                if de != 0 { st[7] = de; ex.meta[1] = de; return de }
            }
        }
    }

    st[2] = state[0]
    st[3] = state[1]
    st[5] = state[3]
    return written
}

fn h3_stream_close_core(conn: Http3Conn, mut st: i64_buf) -> int {
    if st[14] != 3 && st[0] != 3 { return 0 }
    st[0] = 0
    st[14] = 0
    if st[1] >= 0 {
        io_quic_close(st[1])
        st[1] = -1
    }
    if st[7] == 0 {
        let _inc = atomic_add(conn.streams_served, 1)
    }
    return 0
}

pub fn http3_send_tok(
    conn: Http3Conn,
    method: int,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    let t0 = clock_ns()
    http_exchange_reset(ex)
    if atomic_load(conn.open_flag) == 0 || conn.qconn < 0 {
        ex.meta[1] = -103
        return -103
    }
    let cts = tok.cts
    let cr0 = http_cts_reason(cts)
    if cr0 != 0 {
        ex.meta[1] = -110
        ex.meta[19] = cr0
        return -110
    }
    let acr = http_cts_charge_attempt_depth(cts, 0)
    if acr != 0 {
        ex.meta[1] = -110
        ex.meta[19] = acr
        return -110
    }
    let strm = io_quic_stream(conn.qconn, 0)
    if strm < 0 {
        ex.meta[1] = -102
        return -102
    }
    let packed = (body_off << 24) + (body_len & 16777215)
    let wrc = h3_write_req_frames(conn, strm, method, path, body, packed, ex)
    if wrc != 0 {
        io_quic_close(strm)
        ex.meta[1] = wrc
        return wrc
    }
    let rc = h3_read_resp_frames(conn, strm, t0 + conn.timeout_ms * 1000000, cts, ex)
    ex.meta[8] = clock_ns() - t0
    return rc
}

pub fn http3_get_tok(conn: Http3Conn, path: str, mut ex: HttpExchange, tok: HttpToken) -> int {
    return http3_send_tok(conn, 1, path, ex.req_buf, 0, 0, ex, tok)
}

pub fn http3_get(conn: Http3Conn, path: str, mut ex: HttpExchange) -> int {
    mut ncts = ex.no_cts
    let tok = http_cts_token(ncts)
    return http3_send_tok(conn, 1, path, ex.req_buf, 0, 0, ex, tok)
}

pub fn http3_post_bytes_tok(
    conn: Http3Conn,
    path: str,
    body: u8_buf,
    body_off: int,
    body_len: int,
    mut ex: HttpExchange,
    tok: HttpToken
) -> int {
    return http3_send_tok(conn, 2, path, body, body_off, body_len, ex, tok)
}

struct H3BatchCtx {
    paths_buf: u8_buf,
    path_offs: i64_buf,
    path_lens: i64_buf,
    out_meta: i64_buf,
    out_bodies: u8_buf,
    state: i64_buf
}

fn h3_batch_get_path_locked(st: H3BatchCtx, idx: int, mut dst: u8_buf) -> int {
    let count = st.state[0]
    if idx < 0 || idx >= count { return -1 }
    let poff = st.path_offs[idx]
    let plen = st.path_lens[idx]
    if plen > len(dst) { return -2 }
    if plen > 0 { buf_copy(dst, 0, st.paths_buf, poff, plen) }
    return plen
}

fn h3_batch_store_locked(mut st: H3BatchCtx, idx: int, ex: HttpExchange) -> int {
    let rc = ex.meta[1]
    let code = ex.meta[0]
    let boff = ex.meta[2]
    let blen = ex.meta[3]
    let hc = ex.meta[4]
    let lat = ex.meta[8]
    let cr = ex.meta[19]

    let wp = st.state[1]
    let cap = len(st.out_bodies) - wp
    mut cpy = blen
    if cpy > cap { cpy = cap }
    if cpy < 0 { cpy = 0 }
    if cpy > 0 {
        buf_copy(st.out_bodies, wp, ex.resp_buf, boff, cpy)
    }
    st.state[1] = wp + cpy

    let mo = idx * 8
    st.out_meta[mo] = rc
    st.out_meta[mo + 1] = code
    st.out_meta[mo + 2] = wp
    st.out_meta[mo + 3] = cpy
    st.out_meta[mo + 4] = hc
    st.out_meta[mo + 5] = cr
    st.out_meta[mo + 6] = 1
    st.out_meta[mo + 7] = lat
    if rc == 0 && code < 500 {
        st.state[2] = st.state[2] + 1
    }
    return 0
}

fn h3_batch_worker(
    conn: Http3Conn,
    next_idx: atomic_i64,
    sync_mu: Mutex<H3BatchCtx>,
    tok: HttpToken
) -> int {
    mut w_ex = http_exchange_new(2048, 8192, 32)
    while 1 {
        let idx = atomic_add(next_idx, 1)
        let plen = sync_mu.lock(st => h3_batch_get_path_locked(st, idx, w_ex.req_buf))
        if plen == -1 { break }
        if plen >= 0 {
            let path = str_from_u8(w_ex.req_buf, 0, plen)
            let _rc = http3_get_tok(conn, path, w_ex, tok)
            sync_mu.lock(st => h3_batch_store_locked(st, idx, w_ex))
        }
    }
    sync_mu.lock(st => { st.state[3] = st.state[3] + 1; 0 })
    return 0
}

pub fn http3_batch_get_tok(
    conn: Http3Conn,
    mut paths_buf: u8_buf,
    mut path_offs: i64_buf,
    mut path_lens: i64_buf,
    count_conc: int,
    tok: HttpToken,
    mut out_meta: i64_buf,
    mut out_bodies: u8_buf
) -> int {
    let count = count_conc & 16777215
    if count <= 0 { return 0 }
    mut conc = (count_conc >> 24) & 255
    if conc <= 0 { conc = 8 }
    if conc > count { conc = count }

    mut st_arr = i64_buf(4)
    st_arr[0] = count
    mut ctx = H3BatchCtx {
        paths_buf: paths_buf,
        path_offs: path_offs,
        path_lens: path_lens,
        out_meta: out_meta,
        out_bodies: out_bodies,
        state: st_arr
    }
    let sync_mu = mutex(ctx)
    let next_idx = atomic_i64(0)

    mut w = 0
    while w < conc {
        let _t = spawn h3_batch_worker(conn, next_idx, sync_mu, tok)
        w += 1
    }

    mut spins = 0
    while 1 {
        let done = sync_mu.lock(st => st.state[3])
        if done >= conc { break }
        if spins < 8192 {
            io_sleep(0)
            spins += 1
        } else {
            io_sleep(1)
        }
    }
    return sync_mu.lock(st => st.state[2])
}

pub fn http3_close(conn: Http3Conn) -> int {
    atomic_store(conn.open_flag, 0)
    if conn.ctrl_strm >= 0 { io_quic_close(conn.ctrl_strm) }
    if conn.qconn >= 0 { io_quic_close(conn.qconn) }
    return 0
}

// ---------------------------------------------------------------------------
// 19. Singleton `HttpFactory` & Configured Async / Zero-Alloc / Streaming `Http` Client
// ---------------------------------------------------------------------------

pub fn http_policy_auto() -> int { return 0 }
pub fn http_policy_or_lower() -> int { return 1 }
pub fn http_policy_or_higher() -> int { return 2 }
pub fn http_policy_exact() -> int { return 3 }

struct HttpOptions {
    version: int,       // 0 = auto (H3 -> H2 -> H1.1), 1 = HTTP/1.1, 2 = HTTP/2, 3 = HTTP/3 (QUIC)
    policy: int,        // 0 = auto, 1 = or_lower, 2 = or_higher, 3 = exact
    tls: int,           // 0 = plaintext (v3 always uses QUIC/TLS), 1 = TLS
    timeout_ms: int,    // 0 -> 5000 ms
    retries: int,       // 0 = no retries (http_options() sets 2)
    max_streams: int,   // 0 -> 16
    async_workers: int, // 0 -> 4
    req_buf_cap: int,   // 0 -> 4096
    resp_buf_cap: int,  // 0 -> 65536
    max_hdrs: int,      // 0 -> 32
    insecure: int       // 0 = verify CA / system store, 1 = dev skip verify
}

pub fn http_options() -> HttpOptions {
    return HttpOptions {
        version: 0,
        policy: 0,
        tls: 0,
        timeout_ms: 5000,
        retries: 2,
        max_streams: 16,
        async_workers: 4,
        req_buf_cap: 4096,
        resp_buf_cap: 65536,
        max_hdrs: 32,
        insecure: 0
    }
}

fn http_opts_copy(o: HttpOptions) -> HttpOptions {
    return HttpOptions {
        version: o.version,
        policy: o.policy,
        tls: o.tls,
        timeout_ms: o.timeout_ms,
        retries: o.retries,
        max_streams: o.max_streams,
        async_workers: o.async_workers,
        req_buf_cap: o.req_buf_cap,
        resp_buf_cap: o.resp_buf_cap,
        max_hdrs: o.max_hdrs,
        insecure: o.insecure
    }
}

struct HttpProtoCache {
    hosts: u8_buf,
    meta: i64_buf,
    cap: int
}

fn http_proto_cache_new() -> Mutex<HttpProtoCache> {
    let cap = 64
    mut st = HttpProtoCache {
        hosts: u8_buf(cap * 128),
        meta: i64_buf(cap * 6),
        cap: cap
    }
    return mutex(st)
}

fn http_proto_cache_get_locked(mut c: HttpProtoCache, host: str, mut args: i64_buf) -> int {
    let port = args[0]
    let now_ns = args[1]
    let hlen = len(host)
    args[2] = 0
    args[3] = 0
    if hlen <= 0 || hlen > 128 { return 0 }
    mut i = 0
    while i < c.cap {
        let b = i * 6
        let slen = c.meta[b]
        if slen == hlen && c.meta[b + 1] == port {
            if u8_eq(c.hosts, i * 128, slen, host) != 0 {
                let exp = c.meta[b + 4]
                if exp > 0 && now_ns > exp {
                    c.meta[b] = 0
                    c.meta[b + 2] = 0
                    return 0
                }
                c.meta[b + 5] = now_ns
                args[2] = c.meta[b + 2]
                args[3] = c.meta[b + 3]
                return c.meta[b + 2]
            }
        }
        i += 1
    }
    return 0
}

fn http_proto_cache_get(mu: Mutex<HttpProtoCache>, host: str, port: int, mut out_pair: i64_buf) -> int {
    mut args = i64_buf(4)
    args[0] = port
    args[1] = clock_ns()
    let p = mu.lock(c => http_proto_cache_get_locked(c, host, args))
    out_pair[0] = args[2]
    out_pair[1] = args[3]
    return p
}

fn http_proto_cache_set_locked(mut c: HttpProtoCache, host: str, args: i64_buf) -> int {
    let port = args[0]
    let proto = args[1]
    let alt_port = args[2]
    let exp_ns = args[3]
    let now_ns = args[4]
    let hlen = len(host)
    if hlen <= 0 || hlen > 128 { return 0 }

    mut free_i = -1
    mut old_i = 0
    mut old_ts = now_ns + 1
    mut i = 0
    while i < c.cap {
        let b = i * 6
        let slen = c.meta[b]
        if slen == 0 {
            if free_i < 0 { free_i = i }
        } else {
            if slen == hlen && c.meta[b + 1] == port {
                if u8_eq(c.hosts, i * 128, slen, host) != 0 {
                    c.meta[b + 2] = proto
                    c.meta[b + 3] = alt_port
                    c.meta[b + 4] = exp_ns
                    c.meta[b + 5] = now_ns
                    if proto == 0 { c.meta[b] = 0 }
                    return 1
                }
            }
            if c.meta[b + 5] < old_ts {
                old_ts = c.meta[b + 5]
                old_i = i
            }
        }
        i += 1
    }
    if proto == 0 { return 0 }
    mut slot = free_i
    if slot < 0 { slot = old_i }
    let _w = u8_write_str(c.hosts, slot * 128, host)
    let sb = slot * 6
    c.meta[sb] = hlen
    c.meta[sb + 1] = port
    c.meta[sb + 2] = proto
    c.meta[sb + 3] = alt_port
    c.meta[sb + 4] = exp_ns
    c.meta[sb + 5] = now_ns
    return 1
}

fn http_proto_cache_set(
    mu: Mutex<HttpProtoCache>,
    host: str,
    port: int,
    proto: int,
    alt_port: int,
    ttl_sec: int
) -> int {
    let now = clock_ns()
    mut args = i64_buf(6)
    args[0] = port
    args[1] = proto
    args[2] = alt_port
    mut exp = 0
    if ttl_sec > 0 { exp = now + ttl_sec * 1000000000 }
    args[3] = exp
    args[4] = now
    return mu.lock(c => http_proto_cache_set_locked(c, host, args))
}

fn http_proto_cache_clear_locked(mut c: HttpProtoCache) -> int {
    mut i = 0
    while i < c.cap {
        let b = i * 6
        c.meta[b] = 0
        c.meta[b + 2] = 0
        i += 1
    }
    return 0
}

fn http_proto_cache_clear(mu: Mutex<HttpProtoCache>) -> int {
    return mu.lock(c => http_proto_cache_clear_locked(c))
}

fn http_parse_alt_svc_h3(buf: u8_buf, off: int, vlen: int, def_port: int, mut out_pair: i64_buf) -> int {
    if vlen <= 0 { return 0 }
    let end = off + vlen
    mut s = off
    while s < end && (buf[s] == 32 || buf[s] == 9) { s += 1 }
    mut e = end
    while e > s && (buf[e - 1] == 32 || buf[e - 1] == 9) { e -= 1 }
    if e - s == 5 {
        if (buf[s] & 223) == 67 && (buf[s + 1] & 223) == 76 && (buf[s + 2] & 223) == 69 && (buf[s + 3] & 223) == 65 && (buf[s + 4] & 223) == 82 {
            return -1
        }
    }

    mut p = s
    while p < e {
        while p < e && (buf[p] == 32 || buf[p] == 9 || buf[p] == 44) { p += 1 }
        if p >= e { break }
        mut comma = p
        while comma < e && buf[comma] != 44 { comma += 1 }

        if p + 4 < comma {
            let b0 = buf[p] & 255
            let b1 = buf[p + 1] & 255
            let b2 = buf[p + 2] & 255
            let b3 = buf[p + 3] & 255
            if (b0 == 104 || b0 == 72) && b1 == 51 && b2 == 61 && b3 == 34 {
                mut qp = p + 4
                mut colon = -1
                while qp < comma && buf[qp] != 34 {
                    if buf[qp] == 58 { colon = qp }
                    qp += 1
                }
                if qp < comma && buf[qp] == 34 {
                    mut h3_port = def_port
                    if colon >= 0 && colon + 1 < qp {
                        mut pv = 0
                        mut k = colon + 1
                        mut any_d = 0
                        while k < qp {
                            let ch = buf[k] & 255
                            if ch >= 48 && ch <= 57 {
                                pv = pv * 10 + (ch - 48)
                                any_d = 1
                            } else { any_d = 0; break }
                            k += 1
                        }
                        if any_d != 0 && pv > 0 { h3_port = pv }
                    }
                    mut ma = 86400
                    mut sp = qp + 1
                    while sp < comma {
                        if buf[sp] == 59 {
                            sp += 1
                            while sp < comma && (buf[sp] == 32 || buf[sp] == 9) { sp += 1 }
                            if sp + 3 < comma {
                                let m0 = buf[sp] & 255
                                let m1 = buf[sp + 1] & 255
                                let m2 = buf[sp + 2] & 255
                                if (m0 == 109 || m0 == 77) && (m1 == 97 || m1 == 65) && m2 == 61 {
                                    mut mp = sp + 3
                                    mut mv = 0
                                    mut md = 0
                                    while mp < comma {
                                        let mc = buf[mp] & 255
                                        if mc >= 48 && mc <= 57 {
                                            mv = mv * 10 + (mc - 48)
                                            md = 1
                                        } else { break }
                                        mp += 1
                                    }
                                    if md != 0 { ma = mv }
                                }
                            }
                        }
                        sp += 1
                    }
                    out_pair[0] = h3_port
                    out_pair[1] = ma
                    return 1
                }
            }
        }
        p = comma + 1
    }
    return 0
}

fn http_record_alt_svc(cache: Mutex<HttpProtoCache>, host: str, port: int, mut ex: HttpExchange) -> int {
    if len(host) <= 0 || ex.meta[1] != 0 { return 0 }
    let idx = http_resp_header_find(ex, "alt-svc")
    if idx < 0 { return 0 }
    let vo = ex.hdr_voff[idx]
    let vl = ex.hdr_vlen[idx]
    mut pair = i64_buf(4)
    let r = http_parse_alt_svc_h3(ex.resp_buf, vo, vl, port, pair)
    if r == 1 {
        if pair[1] <= 0 {
            return http_proto_cache_set(cache, host, port, 0, 0, 0)
        }
        return http_proto_cache_set(cache, host, port, 3, pair[0], pair[1])
    }
    if r == -1 {
        return http_proto_cache_set(cache, host, port, 0, 0, 0)
    }
    return 0
}

fn h3_conn_invalid(host: str, port: int) -> Http3Conn {
    mut t0 = i64_buf(4)
    return Http3Conn {
        host: host,
        port: port,
        qconn: -1,
        ctrl_strm: -1,
        timeout_ms: 5000,
        huff_trie: t0,
        open_flag: atomic_i64(0),
        streams_served: atomic_i64(0)
    }
}

fn http_fac_mut_ref(f: HttpClientFactory) -> HttpClientFactory {
    return HttpClientFactory {
        pool: f.pool,
        tls_ctx: f.tls_ctx,
        next_id: f.next_id,
        max_clients: f.max_clients
    }
}

// ---------------------------------------------------------------------------
// 19b. Advanced DelegatingHandler-Style `HttpHandler` Pipeline
// ---------------------------------------------------------------------------

pub fn http_err_status() -> int { return -115 }
pub fn http_err_too_many_redirects() -> int { return -116 }
pub fn http_err_decompress() -> int { return -117 }

struct HttpContext {
    host: str,
    port: int,
    protocol_version: int,
    method: int,
    raw_path: str,
    ex: HttpExchange,
    meta: i64_buf, // [0]=attempt, [1]=start_ns, [2]=elapsed_ns, [3]=rc, [4]=sc, [5]=retry_req, [6]=retry_delay_ms, [7]=max_retries, [8]=body_off, [9]=body_len, [10]=has_path_override, [11]=path_len, [12]=async_sc_done, [13..15]=async, [16]=cur_method, [17]=is_tls, [18]=redirect_count, [19]=clear_body
    path_buf: u8_buf
}

fn http_req_append_custom_line(
    mut ex: HttpExchange,
    name: str,
    prefix: str,
    val: str,
    int_val: int,
    use_int: int
) -> int {
    let nlen = len(name)
    let plen = len(prefix)
    let vlen = len(val)
    let p = ex.meta[5]
    if p + nlen + plen + vlen + 32 > ex.custom_hdr_cap { return -106 }
    mut q = p + u8_write_str(ex.custom_hdrs, p, name)
    ex.custom_hdrs[q] = 58
    ex.custom_hdrs[q + 1] = 32
    q += 2
    if plen > 0 { q += u8_write_str(ex.custom_hdrs, q, prefix) }
    if use_int != 0 {
        q += u8_write_int(ex.custom_hdrs, q, int_val)
    } else if vlen > 0 {
        q += u8_write_str(ex.custom_hdrs, q, val)
    }
    ex.meta[5] = http_write_crlf(ex.custom_hdrs, q)
    return 0
}

fn http_req_append_custom_bytes(
    mut ex: HttpExchange,
    name: str,
    prefix: str,
    src: u8_buf,
    off: int,
    n: int
) -> int {
    let nlen = len(name)
    let plen = len(prefix)
    let p = ex.meta[5]
    if p + nlen + plen + n + 8 > ex.custom_hdr_cap { return -106 }
    mut q = p + u8_write_str(ex.custom_hdrs, p, name)
    ex.custom_hdrs[q] = 58
    ex.custom_hdrs[q + 1] = 32
    q += 2
    if plen > 0 { q += u8_write_str(ex.custom_hdrs, q, prefix) }
    if n > 0 {
        buf_copy(ex.custom_hdrs, q, src, off, n)
        q += n
    }
    ex.meta[5] = http_write_crlf(ex.custom_hdrs, q)
    return 0
}

impl HttpContext {
    pub fn host(self) -> str { return self.host }
    pub fn port(self) -> int { return self.port }
    pub fn version(self) -> int { return self.protocol_version }
    pub fn is_tls(self) -> int { return self.meta[17] }
    pub fn method(self) -> int { return self.meta[16] }
    pub fn set_method(mut self, m: int) -> int {
        self.meta[16] = m
        return 0
    }
    pub fn clear_body(mut self) -> int {
        self.meta[19] = 1
        self.meta[8] = 0
        self.meta[9] = 0
        return 0
    }
    pub fn attempt(self) -> int { return self.meta[0] }
    pub fn elapsed_ns(self) -> int { return self.meta[2] }
    pub fn redirect_count(self) -> int { return self.meta[18] }
    pub fn inc_redirect_count(mut self) -> int {
        let c = self.meta[18] + 1
        self.meta[18] = c
        return c
    }
    pub fn set_max_retries(mut self, max_r: int) -> int {
        if max_r > self.meta[7] { self.meta[7] = max_r }
        return self.meta[7]
    }

    pub fn path(self) -> str {
        if self.meta[10] != 0 {
            return str_from_u8(self.path_buf, 0, self.meta[11])
        }
        return self.raw_path
    }

    pub fn set_path(mut self, p: str) -> int {
        let n = len(p)
        if n > len(self.path_buf) { return -106 }
        if n > 0 { let _w = u8_write_str(self.path_buf, 0, p) }
        self.meta[10] = 1
        self.meta[11] = n
        return 0
    }

    pub fn prepend_path(mut self, prefix: str) -> int {
        let cur = self.path()
        let pl = len(prefix)
        let cl = len(cur)
        if pl + cl > len(self.path_buf) { return -106 }
        mut tmp = u8_buf(len(self.path_buf))
        mut wp = 0
        if pl > 0 { wp += u8_write_str(tmp, wp, prefix) }
        if cl > 0 { wp += u8_write_str(tmp, wp, cur) }
        if wp > 0 { buf_copy(self.path_buf, 0, tmp, 0, wp) }
        self.meta[10] = 1
        self.meta[11] = wp
        return 0
    }

    pub fn set_header(mut self, name: str, val: str) -> int {
        return http_req_add_header(self.ex, name, val)
    }

    pub fn set_header_prefix(mut self, name: str, prefix: str, val: str) -> int {
        return http_req_append_custom_line(self.ex, name, prefix, val, 0, 0)
    }

    pub fn set_header_int(mut self, name: str, prefix: str, v: int) -> int {
        return http_req_append_custom_line(self.ex, name, prefix, "", v, 1)
    }

    pub fn set_header_bytes(mut self, name: str, prefix: str, src: u8_buf, off: int, n: int) -> int {
        return http_req_append_custom_bytes(self.ex, name, prefix, src, off, n)
    }

    pub fn status(self) -> int { return http_resp_status(self.ex) }
    pub fn err(self) -> int { return http_resp_err(self.ex) }
    pub fn rc(self) -> int { return self.meta[3] }
    pub fn is_short_circuit(self) -> int { return self.meta[4] }
    pub fn body_len(self) -> int { return http_resp_body_len(self.ex) }
    pub fn body_off(self) -> int { return http_resp_body_off(self.ex) }
    pub fn body_eq(self, s: str) -> int { return http_resp_body_eq(self.ex, s) }
    pub fn body(self) -> str { return http_resp_body_str(self.ex) }
    pub fn body_copy(self, mut dst: u8_buf, off: int) -> int { return http_resp_body_copy(self.ex, dst, off) }

    pub fn header(mut self, lower_name: str) -> str {
        let idx = http_resp_header_find(self.ex, lower_name)
        if idx < 0 { return "" }
        let vl = self.ex.hdr_vlen[idx]
        if vl <= 0 { return "" }
        return str_from_u8(self.ex.resp_buf, self.ex.hdr_voff[idx], vl)
    }

    pub fn header_eq(mut self, lower_name: str, val: str) -> int {
        let idx = http_resp_header_find(self.ex, lower_name)
        if idx < 0 { return 0 }
        return http_resp_header_val_eq(self.ex, idx, val)
    }

    pub fn set_status(mut self, code: int) -> int {
        self.ex.meta[0] = code
        return 0
    }

    pub fn set_err(mut self, code: int) -> int {
        self.ex.meta[1] = code
        self.meta[3] = code
        return 0
    }

    pub fn respond(mut self, status: int, body: str) -> int {
        let bl = len(body)
        if bl > self.ex.resp_cap { return -106 }
        http_exchange_reset(self.ex)
        if bl > 0 { let _w = u8_write_str(self.ex.resp_buf, 0, body) }
        self.ex.meta[0] = status
        self.ex.meta[1] = 0
        self.ex.meta[2] = 0
        self.ex.meta[3] = bl
        self.meta[3] = 0
        self.meta[4] = 1
        return 1
    }

    pub fn respond_bytes(mut self, status: int, src: u8_buf, off: int, n: int) -> int {
        if n > self.ex.resp_cap { return -106 }
        http_exchange_reset(self.ex)
        if n > 0 { buf_copy(self.ex.resp_buf, 0, src, off, n) }
        self.ex.meta[0] = status
        self.ex.meta[1] = 0
        self.ex.meta[2] = 0
        self.ex.meta[3] = n
        self.meta[3] = 0
        self.meta[4] = 1
        return 1
    }

    pub fn fail(mut self, err_code: int) -> int {
        http_exchange_reset(self.ex)
        self.ex.meta[1] = err_code
        self.meta[3] = err_code
        self.meta[4] = 1
        return 1
    }

    pub fn retry(mut self, delay_ms: int) -> int {
        self.meta[5] = 1
        self.meta[6] = delay_ms
        return 0
    }

    pub fn replace_body_bytes(mut self, src: u8_buf, off: int, n: int) -> int {
        let boff = self.ex.meta[2]
        if boff + n > self.ex.resp_cap { return -106 }
        if n > 0 { buf_copy(self.ex.resp_buf, boff, src, off, n) }
        self.ex.meta[3] = n
        return 0
    }
}

trait HttpHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int { return 0 }
    fn on_response(mut self, mut ctx: HttpContext) -> int { return 0 }
}

struct HttpNoopHandler { dummy: int }
impl HttpHandler for HttpNoopHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int { return 0 }
}

struct HttpHandlerBox {
    slots: dyn HttpHandler[],
    count: int
}

fn http_hbox_new() -> Mutex<HttpHandlerBox> {
    mut b = HttpHandlerBox {
        slots: array(16, dyn HttpHandler(HttpNoopHandler { dummy: 0 })),
        count: 0
    }
    return mutex(b)
}

fn http_hbox_add_locked(mut b: HttpHandlerBox, mut h: dyn HttpHandler) -> int {
    if b.count >= len(b.slots) { return -1 }
    b.slots[b.count] = h
    b.count = b.count + 1
    return b.count
}

fn http_hbox_run_req_locked(mut b: HttpHandlerBox, mut ctx: HttpContext, mut out_exec: i64_buf) -> int {
    mut i = 0
    mut sc = 0
    while i < b.count {
        let r = b.slots[i].on_request(ctx)
        out_exec[0] = i + 1
        if r != 0 { sc = r; break }
        i += 1
    }
    return sc
}

fn http_hbox_run_resp_locked(mut b: HttpHandlerBox, mut ctx: HttpContext, exec_n: int) -> int {
    mut j = exec_n - 1
    while j >= 0 {
        let _r = b.slots[j].on_response(ctx)
        j -= 1
    }
    return 0
}

// --- 7 Built-In Production Handlers ---

struct HttpHeaderHandler {
    name: str,
    val: str
}
pub fn http_header_handler(name: str, val: str) -> HttpHeaderHandler {
    return HttpHeaderHandler { name: name, val: val }
}
impl HttpHandler for HttpHeaderHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let _w = ctx.set_header(self.name, self.val)
        return 0
    }
}

struct HttpBearerAuthHandler {
    tok_buf: Mutex<u8_buf>,
    tok_len: atomic_i64
}
pub fn http_bearer_auth_set_token(h: HttpBearerAuthHandler, token: str) -> int {
    let n = len(token)
    if n > 512 { return -106 }
    let _w = h.tok_buf.lock(tb => {
        if n > 0 { let _x = u8_write_str(tb, 0, token) }
        n
    })
    atomic_store(h.tok_len, n)
    return 0
}
pub fn http_bearer_auth_handler(token: str) -> HttpBearerAuthHandler {
    mut tb = u8_buf(512)
    mut n = len(token)
    if n > 512 { n = 512 }
    if n > 0 { let _x = u8_write_str(tb, 0, token) }
    return HttpBearerAuthHandler { tok_buf: mutex(tb), tok_len: atomic_i64(n) }
}
impl HttpHandler for HttpBearerAuthHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let tlen = atomic_load(self.tok_len)
        if tlen <= 0 { return 0 }
        mut ex = ctx.ex
        return self.tok_buf.lock(tb => http_req_append_custom_bytes(ex, "authorization", "Bearer ", tb, 0, tlen))
    }
}

struct HttpBasePathHandler {
    prefix: str
}
pub fn http_base_path_handler(prefix: str) -> HttpBasePathHandler {
    return HttpBasePathHandler { prefix: prefix }
}
impl HttpHandler for HttpBasePathHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        if ctx.meta[10] == 0 {
            let _p = ctx.prepend_path(self.prefix)
        }
        return 0
    }
}

struct HttpTraceIdHandler {
    header_name: str,
    prefix: str,
    seq: atomic_i64
}
pub fn http_trace_id_handler(header_name: str, prefix: str) -> HttpTraceIdHandler {
    return HttpTraceIdHandler { header_name: header_name, prefix: prefix, seq: atomic_i64(0) }
}
impl HttpHandler for HttpTraceIdHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let id = atomic_add(self.seq, 1) + 1
        let _w = ctx.set_header_int(self.header_name, self.prefix, id)
        return 0
    }
}

struct HttpMetricsHandler {
    stats: Mutex<i64_buf> // [0]=total, [1]=2xx, [2]=4xx, [3]=5xx, [4]=transport_err, [5]=short_circuits, [6]=total_ns, [7]=max_ns
}
pub fn http_metrics_handler() -> HttpMetricsHandler {
    mut b = i64_buf(8)
    return HttpMetricsHandler { stats: mutex(b) }
}
fn http_metrics_record_locked(mut b: i64_buf, args: i64_buf) -> int {
    let err = args[0]
    let status = args[1]
    let sc = args[2]
    let el = args[3]
    b[0] = b[0] + 1
    if sc != 0 { b[5] = b[5] + 1 }
    if err != 0 {
        b[4] = b[4] + 1
    } else if status >= 200 && status < 300 {
        b[1] = b[1] + 1
    } else if status >= 400 && status < 500 {
        b[2] = b[2] + 1
    } else if status >= 500 {
        b[3] = b[3] + 1
    }
    if el > 0 {
        b[6] = b[6] + el
        if el > b[7] { b[7] = el }
    }
    return 0
}
impl HttpHandler for HttpMetricsHandler {
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        mut args = i64_buf(4)
        args[0] = ctx.err()
        args[1] = ctx.status()
        args[2] = ctx.is_short_circuit()
        args[3] = ctx.elapsed_ns()
        return self.stats.lock(b => http_metrics_record_locked(b, args))
    }
}
pub fn http_metrics_total(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[0]) }
pub fn http_metrics_ok_2xx(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[1]) }
pub fn http_metrics_err_4xx(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[2]) }
pub fn http_metrics_err_5xx(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[3]) }
pub fn http_metrics_transport_err(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[4]) }
pub fn http_metrics_short_circuits(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[5]) }
pub fn http_metrics_avg_ns(h: HttpMetricsHandler) -> int {
    return h.stats.lock(b => {
        mut res = 0
        if b[0] > 0 { res = b[6] / b[0] }
        res
    })
}
pub fn http_metrics_max_ns(h: HttpMetricsHandler) -> int { return h.stats.lock(b => b[7]) }

struct HttpCacheState {
    paths: u8_buf,
    bodies: u8_buf,
    meta: i64_buf, // per slot i*5: [0]=plen, [1]=status, [2]=blen, [3]=expires_ns, [4]=used
    cap: int,
    max_body: int,
    next_slot: int,
    hits: int,
    misses: int
}
struct HttpCacheHandler {
    state: Mutex<HttpCacheState>,
    ttl_ms: int
}
pub fn http_cache_handler(max_entries: int, ttl_ms: int) -> HttpCacheHandler {
    mut cap = max_entries
    if cap < 4 { cap = 4 }
    mut mb = 4096
    mut st = HttpCacheState {
        paths: u8_buf(cap * 256),
        bodies: u8_buf(cap * mb),
        meta: i64_buf(cap * 5),
        cap: cap,
        max_body: mb,
        next_slot: 0,
        hits: 0,
        misses: 0
    }
    return HttpCacheHandler { state: mutex(st), ttl_ms: ttl_ms }
}
fn http_cache_get_locked(mut st: HttpCacheState, path: str, mut dst: u8_buf, mut out_m: i64_buf) -> int {
    let plen = len(path)
    let now_ns = out_m[0]
    let dst_cap = out_m[1]
    out_m[2] = 0
    out_m[3] = 0
    if plen <= 0 || plen > 256 { st.misses = st.misses + 1; return 0 }
    mut i = 0
    while i < st.cap {
        let b = i * 5
        if st.meta[b + 4] != 0 && st.meta[b] == plen {
            if u8_eq(st.paths, i * 256, plen, path) != 0 {
                let exp = st.meta[b + 3]
                if exp > 0 && now_ns > exp {
                    st.meta[b + 4] = 0
                    st.misses = st.misses + 1
                    return 0
                }
                let blen = st.meta[b + 2]
                if blen > dst_cap { st.misses = st.misses + 1; return 0 }
                if blen > 0 { buf_copy(dst, 0, st.bodies, i * st.max_body, blen) }
                out_m[2] = st.meta[b + 1]
                out_m[3] = blen
                st.hits = st.hits + 1
                return 1
            }
        }
        i += 1
    }
    st.misses = st.misses + 1
    return 0
}
fn http_cache_put_locked(mut st: HttpCacheState, path: str, src: u8_buf, args: i64_buf) -> int {
    let status = args[0]
    let src_off = args[1]
    let blen = args[2]
    let exp_ns = args[3]
    let plen = len(path)
    if plen <= 0 || plen > 256 || blen < 0 || blen > st.max_body { return 0 }

    mut slot = -1
    mut i = 0
    while i < st.cap {
        let b = i * 5
        if st.meta[b + 4] != 0 && st.meta[b] == plen && u8_eq(st.paths, i * 256, plen, path) != 0 {
            slot = i
            break
        }
        if st.meta[b + 4] == 0 && slot < 0 { slot = i }
        i += 1
    }
    if slot < 0 {
        slot = st.next_slot
        st.next_slot = (st.next_slot + 1) % st.cap
    }
    let _wp = u8_write_str(st.paths, slot * 256, path)
    if blen > 0 { buf_copy(st.bodies, slot * st.max_body, src, src_off, blen) }
    let sb = slot * 5
    st.meta[sb] = plen
    st.meta[sb + 1] = status
    st.meta[sb + 2] = blen
    st.meta[sb + 3] = exp_ns
    st.meta[sb + 4] = 1
    return 1
}
impl HttpHandler for HttpCacheHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        if ctx.method() != 1 { return 0 }
        let p = ctx.path()
        mut m = i64_buf(4)
        m[0] = clock_ns()
        m[1] = ctx.ex.resp_cap
        mut tmp = u8_buf(4096)
        let hit = self.state.lock(st => http_cache_get_locked(st, p, tmp, m))
        if hit != 0 {
            return ctx.respond_bytes(m[2], tmp, 0, m[3])
        }
        return 0
    }
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.method() != 1 || ctx.is_short_circuit() != 0 { return 0 }
        if ctx.err() != 0 || ctx.status() != 200 { return 0 }
        let p = ctx.path()
        mut args = i64_buf(4)
        args[0] = 200
        args[1] = ctx.body_off()
        args[2] = ctx.body_len()
        mut exp = 0
        if self.ttl_ms > 0 { exp = clock_ns() + self.ttl_ms * 1000000 }
        args[3] = exp
        let rbuf = ctx.ex.resp_buf
        let _w = self.state.lock(st => http_cache_put_locked(st, p, rbuf, args))
        return 0
    }
}
pub fn http_cache_hits(h: HttpCacheHandler) -> int { return h.state.lock(st => st.hits) }
pub fn http_cache_misses(h: HttpCacheHandler) -> int { return h.state.lock(st => st.misses) }
pub fn http_cache_clear(h: HttpCacheHandler) -> int {
    return h.state.lock(st => {
        mut i = 0
        while i < st.cap { st.meta[i * 5 + 4] = 0; i += 1 }
        st.hits = 0
        st.misses = 0
        0
    })
}

struct HttpStatusGuardHandler {
    min_err_status: int
}
pub fn http_status_guard_handler(min_err_status: int) -> HttpStatusGuardHandler {
    mut s = min_err_status
    if s <= 0 { s = 400 }
    return HttpStatusGuardHandler { min_err_status: s }
}
impl HttpHandler for HttpStatusGuardHandler {
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.err() == 0 && ctx.status() >= self.min_err_status {
            let _e = ctx.set_err(http_err_status())
        }
        return 0
    }
}

// ---------------------------------------------------------------------------
// 19c. Cookies (RFC 6265), Redirects (RFC 9110), Compression (gzip/zstd), Basic Auth, Query Builder
// ---------------------------------------------------------------------------

struct HttpCookieState {
    cap: int,
    used: i64_buf,
    host_only: i64_buf,
    secure: i64_buf,
    http_only: i64_buf,
    has_exp: i64_buf,
    exp_ms: i64_buf,
    d_off: i64_buf,
    d_len: i64_buf,
    p_off: i64_buf,
    p_len: i64_buf,
    n_off: i64_buf,
    n_len: i64_buf,
    v_off: i64_buf,
    v_len: i64_buf,
    arena: u8_buf,
    arena_pos: int,
    hdr_buf: u8_buf,
    tmp_buf: u8_buf,
    match_idx: i64_buf
}

struct HttpCookieJar {
    max_entries: int,
    st: Mutex<HttpCookieState>
}

pub fn http_cookie_jar(max_entries: int) -> HttpCookieJar {
    mut cap = max_entries
    if cap <= 0 { cap = 64 }
    mut arena_cap = cap * 512
    if arena_cap < 8192 { arena_cap = 8192 }
    return HttpCookieJar {
        max_entries: cap,
        st: mutex(HttpCookieState {
            cap: cap,
            used: i64_buf(cap),
            host_only: i64_buf(cap),
            secure: i64_buf(cap),
            http_only: i64_buf(cap),
            has_exp: i64_buf(cap),
            exp_ms: i64_buf(cap),
            d_off: i64_buf(cap),
            d_len: i64_buf(cap),
            p_off: i64_buf(cap),
            p_len: i64_buf(cap),
            n_off: i64_buf(cap),
            n_len: i64_buf(cap),
            v_off: i64_buf(cap),
            v_len: i64_buf(cap),
            arena: u8_buf(arena_cap),
            arena_pos: 0,
            hdr_buf: u8_buf(4096),
            tmp_buf: u8_buf(4096),
            match_idx: i64_buf(cap)
        })
    }
}

pub fn http_cookie_jar_ref(j: HttpCookieJar) -> HttpCookieJar {
    return HttpCookieJar { max_entries: j.max_entries, st: j.st }
}

fn http_trim_bounds(b: u8_buf, s: int, e: int, mut out: i64_buf) -> int {
    mut a = s
    mut z = e
    while a < z && (b[a] == 32 || b[a] == 9) { a += 1 }
    while z > a && (b[z - 1] == 32 || b[z - 1] == 9) { z -= 1 }
    out[0] = a
    out[1] = z
    return z - a
}

fn http_lower_write_str(s: str, mut dst: u8_buf, off: int) -> int {
    let n = len(s)
    if n <= 0 { return 0 }
    if off + n > len(dst) { return 0 }
    let _w = u8_write_str(dst, off, s)
    mut i = 0
    while i < n {
        let c = dst[off + i]
        if c >= 65 && c <= 90 { dst[off + i] = c + 32 }
        i += 1
    }
    return n
}

fn http_lower_bytes(src: u8_buf, s_off: int, n: int, mut dst: u8_buf, d_off: int) -> int {
    if n <= 0 { return 0 }
    buf_copy(dst, d_off, src, s_off, n)
    mut i = 0
    while i < n {
        let c = dst[d_off + i]
        if c >= 65 && c <= 90 { dst[d_off + i] = c + 32 }
        i += 1
    }
    return n
}

fn http_slice_eq(a: u8_buf, aoff: int, alen: int, b: u8_buf, boff: int, blen: int) -> int {
    if alen != blen { return 0 }
    mut i = 0
    while i < alen {
        if a[aoff + i] != b[boff + i] { return 0 }
        i += 1
    }
    return 1
}

fn http_cookie_domain_matches(
    h_buf: u8_buf,
    h_off: int,
    hlen: int,
    arena: u8_buf,
    d_off: int,
    d_len: int,
    host_only: int
) -> int {
    if d_len <= 0 || hlen <= 0 { return 0 }
    if http_slice_eq(h_buf, h_off, hlen, arena, d_off, d_len) != 0 { return 1 }
    if host_only != 0 { return 0 }
    if hlen <= d_len { return 0 }
    let dot_pos = h_off + hlen - d_len - 1
    if h_buf[dot_pos] != 46 { return 0 }
    return http_slice_eq(h_buf, h_off + hlen - d_len, d_len, arena, d_off, d_len)
}

fn http_cookie_path_matches(
    p_buf: u8_buf,
    plen: int,
    arena: u8_buf,
    p_off: int,
    p_len: int
) -> int {
    if p_len <= 0 { return 1 }
    if plen < p_len { return 0 }
    if http_slice_eq(p_buf, 0, p_len, arena, p_off, p_len) == 0 { return 0 }
    if plen == p_len { return 1 }
    if arena[p_off + p_len - 1] == 47 { return 1 }
    if p_buf[p_len] == 47 { return 1 }
    return 0
}

fn http_cookie_default_path(raw_path: str, mut dst: u8_buf, off: int) -> int {
    let n = len(raw_path)
    if n <= 0 || off + n + 4 > len(dst) {
        dst[off] = 47
        return 1
    }
    let _w = u8_write_str(dst, off, raw_path)
    if dst[off] != 47 {
        dst[off] = 47
        return 1
    }
    let q = u8_find_byte(dst, off, off + n, 63)
    mut pend = off + n
    if q >= 0 { pend = q }
    mut last_sl = -1
    mut i = off
    while i < pend {
        if dst[i] == 47 { last_sl = i }
        i += 1
    }
    if last_sl <= off {
        dst[off] = 47
        return 1
    }
    return last_sl - off
}

fn http_cookie_compact_locked(mut st: HttpCookieState) -> int {
    let acap = len(st.arena)
    mut tmp = u8_buf(acap)
    mut wp = 0
    mut i = 0
    while i < st.cap {
        if st.used[i] != 0 {
            let dl = st.d_len[i]
            let pl = st.p_len[i]
            let nl = st.n_len[i]
            let vl = st.v_len[i]
            if wp + dl + pl + nl + vl <= acap {
                if dl > 0 { buf_copy(tmp, wp, st.arena, st.d_off[i], dl) }
                st.d_off[i] = wp
                wp += dl
                if pl > 0 { buf_copy(tmp, wp, st.arena, st.p_off[i], pl) }
                st.p_off[i] = wp
                wp += pl
                if nl > 0 { buf_copy(tmp, wp, st.arena, st.n_off[i], nl) }
                st.n_off[i] = wp
                wp += nl
                if vl > 0 { buf_copy(tmp, wp, st.arena, st.v_off[i], vl) }
                st.v_off[i] = wp
                wp += vl
            } else {
                st.used[i] = 0
            }
        }
        i += 1
    }
    if wp > 0 { buf_copy(st.arena, 0, tmp, 0, wp) }
    st.arena_pos = wp
    return wp
}

fn http_cookie_upsert_locked(
    mut st: HttpCookieState,
    src: u8_buf,
    meta: i64_buf
) -> int {
    // meta: [0]=d_off, [1]=d_len, [2]=p_off, [3]=p_len, [4]=n_off, [5]=n_len, [6]=v_off, [7]=v_len,
    //       [8]=host_only, [9]=secure, [10]=http_only, [11]=has_exp, [12]=exp_ms, [13]=do_delete
    let d_off = meta[0]
    let d_len = meta[1]
    let p_off = meta[2]
    let p_len = meta[3]
    let n_off = meta[4]
    let n_len = meta[5]
    let v_off = meta[6]
    let v_len = meta[7]
    if n_len <= 0 || d_len <= 0 || p_len <= 0 { return -1 }

    let now_ms = clock_ns() / 1000000
    mut match_slot = -1
    mut free_slot = -1
    mut i = 0
    while i < st.cap {
        if st.used[i] != 0 && st.has_exp[i] != 0 && now_ms >= st.exp_ms[i] {
            st.used[i] = 0
        }
        if st.used[i] != 0 {
            if http_slice_eq(st.arena, st.n_off[i], st.n_len[i], src, n_off, n_len) != 0 &&
               http_slice_eq(st.arena, st.d_off[i], st.d_len[i], src, d_off, d_len) != 0 &&
               http_slice_eq(st.arena, st.p_off[i], st.p_len[i], src, p_off, p_len) != 0 {
                match_slot = i
            }
        } else if free_slot < 0 {
            free_slot = i
        }
        i += 1
    }

    if meta[13] != 0 {
        if match_slot >= 0 { st.used[match_slot] = 0 }
        return 0
    }

    mut slot = match_slot
    if slot < 0 { slot = free_slot }
    if slot < 0 { slot = 0; st.used[0] = 0 }

    let need = d_len + p_len + n_len + v_len
    if st.arena_pos + need > len(st.arena) {
        if match_slot >= 0 { st.used[match_slot] = 0 }
        let _cp = http_cookie_compact_locked(st)
        if st.arena_pos + need > len(st.arena) { return -106 }
    }

    mut wp = st.arena_pos
    buf_copy(st.arena, wp, src, d_off, d_len)
    st.d_off[slot] = wp
    st.d_len[slot] = d_len
    wp += d_len

    buf_copy(st.arena, wp, src, p_off, p_len)
    st.p_off[slot] = wp
    st.p_len[slot] = p_len
    wp += p_len

    buf_copy(st.arena, wp, src, n_off, n_len)
    st.n_off[slot] = wp
    st.n_len[slot] = n_len
    wp += n_len

    if v_len > 0 { buf_copy(st.arena, wp, src, v_off, v_len) }
    st.v_off[slot] = wp
    st.v_len[slot] = v_len
    wp += v_len

    st.arena_pos = wp
    st.used[slot] = 1
    st.host_only[slot] = meta[8]
    st.secure[slot] = meta[9]
    st.http_only[slot] = meta[10]
    st.has_exp[slot] = meta[11]
    st.exp_ms[slot] = meta[12]
    return 0
}

fn http_cookie_parse_int_signed(b: u8_buf, s: int, e: int, mut out_ok: i64_buf) -> int {
    out_ok[0] = 0
    if s >= e { return 0 }
    mut p = s
    mut neg = 0
    if b[p] == 45 {
        neg = 1
        p += 1
    } else if b[p] == 43 {
        p += 1
    }
    if p >= e { return 0 }
    mut acc = 0
    while p < e {
        let d = b[p] - 48
        if d < 0 || d > 9 { return 0 }
        acc = acc * 10 + d
        p += 1
    }
    out_ok[0] = 1
    if neg != 0 { return 0 - acc }
    return acc
}

fn http_cookie_parse_set_locked(
    mut st: HttpCookieState,
    src: u8_buf,
    voff: int,
    vlen: int,
    req_host: str,
    req_path: str
) -> int {
    if vlen <= 0 { return 0 }
    let vend = voff + vlen
    mut semi = u8_find_byte(src, voff, vend, 59)
    if semi < 0 { semi = vend }

    let eq = u8_find_byte(src, voff, semi, 61)
    if eq < 0 { return 0 }

    mut tb = i64_buf(4)
    if http_trim_bounds(src, voff, eq, tb) <= 0 { return 0 }
    let n_s = tb[0]
    let n_l = tb[1] - tb[0]
    let _vl = http_trim_bounds(src, eq + 1, semi, tb)
    let v_s = tb[0]
    let v_l = tb[1] - tb[0]

    // Layout inside st.tmp_buf:
    // [0..512): normalized domain, [512..1024): req_host lowercase, [1024..2048): path, [2048..2560): attr scratch
    mut host_only = 1
    mut d_len = http_lower_write_str(req_host, st.tmp_buf, 0)
    let h_len = http_lower_write_str(req_host, st.tmp_buf, 512)
    mut p_len = http_cookie_default_path(req_path, st.tmp_buf, 1024)
    mut secure = 0
    mut http_only = 0
    mut has_exp = 0
    mut exp_ms = 0
    mut do_del = 0

    mut cur = semi + 1
    while cur < vend {
        mut nxt = u8_find_byte(src, cur, vend, 59)
        if nxt < 0 { nxt = vend }
        if http_trim_bounds(src, cur, nxt, tb) > 0 {
            let as_ = tb[0]
            let ae_ = tb[1]
            let aeq = u8_find_byte(src, as_, ae_, 61)
            if aeq < 0 {
                if http_ascii_eq_ci_buf(src, as_, ae_ - as_, st.hdr_buf, "secure") != 0 {
                    secure = 1
                } else if http_ascii_eq_ci_buf(src, as_, ae_ - as_, st.hdr_buf, "httponly") != 0 {
                    http_only = 1
                }
            } else {
                let _an = http_trim_bounds(src, as_, aeq, tb)
                let an_s = tb[0]
                let an_l = tb[1] - tb[0]
                let _av = http_trim_bounds(src, aeq + 1, ae_, tb)
                let av_s = tb[0]
                let av_e = tb[1]
                let av_l = av_e - av_s
                if http_ascii_eq_ci_buf(src, an_s, an_l, st.hdr_buf, "domain") != 0 {
                    mut ds = av_s
                    mut dl = av_l
                    if dl > 0 && src[ds] == 46 { ds += 1; dl -= 1 }
                    if dl > 0 && dl < 500 {
                        d_len = http_lower_bytes(src, ds, dl, st.tmp_buf, 0)
                        host_only = 0
                    }
                } else if http_ascii_eq_ci_buf(src, an_s, an_l, st.hdr_buf, "path") != 0 {
                    if av_l > 0 && av_l < 1000 && src[av_s] == 47 {
                        buf_copy(st.tmp_buf, 1024, src, av_s, av_l)
                        p_len = av_l
                    }
                } else if http_ascii_eq_ci_buf(src, an_s, an_l, st.hdr_buf, "max-age") != 0 {
                    let sec = http_cookie_parse_int_signed(src, av_s, av_e, tb)
                    if tb[0] != 0 {
                        has_exp = 1
                        if sec <= 0 {
                            do_del = 1
                            exp_ms = 0
                        } else {
                            exp_ms = (clock_ns() / 1000000) + sec * 1000
                        }
                    }
                }
            }
        }
        cur = nxt + 1
    }

    if h_len > 0 && host_only == 0 {
        if http_cookie_domain_matches(st.tmp_buf, 512, h_len, st.tmp_buf, 0, d_len, 0) == 0 {
            return 0
        }
    }

    // Copy domain(0..d_len), path(1024..), name(src), val(src) into tmp_buf[2048..]
    mut pack = i64_buf(16)
    mut cp = 2048
    if cp + d_len + p_len + n_l + v_l > len(st.tmp_buf) { return -106 }
    buf_copy(st.tmp_buf, cp, st.tmp_buf, 0, d_len)
    pack[0] = cp
    pack[1] = d_len
    cp += d_len

    buf_copy(st.tmp_buf, cp, st.tmp_buf, 1024, p_len)
    pack[2] = cp
    pack[3] = p_len
    cp += p_len

    buf_copy(st.tmp_buf, cp, src, n_s, n_l)
    pack[4] = cp
    pack[5] = n_l
    cp += n_l

    if v_l > 0 { buf_copy(st.tmp_buf, cp, src, v_s, v_l) }
    pack[6] = cp
    pack[7] = v_l

    pack[8] = host_only
    pack[9] = secure
    pack[10] = http_only
    pack[11] = has_exp
    pack[12] = exp_ms
    pack[13] = do_del
    return http_cookie_upsert_locked(st, st.tmp_buf, pack)
}

fn http_cookie_collect_resp_locked(mut st: HttpCookieState, mut ctx: HttpContext) -> int {
    let hcnt = ctx.ex.meta[4]
    let rhost = ctx.host()
    let rpath = ctx.path()
    mut i = 0
    while i < hcnt {
        if http_ascii_eq_ci_buf(ctx.ex.resp_buf, ctx.ex.hdr_noff[i], ctx.ex.hdr_nlen[i], st.hdr_buf, "set-cookie") != 0 {
            let _rc = http_cookie_parse_set_locked(st, ctx.ex.resp_buf, ctx.ex.hdr_voff[i], ctx.ex.hdr_vlen[i], rhost, rpath)
        }
        i += 1
    }
    return 0
}

fn http_cookie_apply_req_locked(mut st: HttpCookieState, mut ctx: HttpContext) -> int {
    let rhost = ctx.host()
    let rpath = ctx.path()
    let is_tls = ctx.is_tls()
    let hlen = http_lower_write_str(rhost, st.tmp_buf, 0)
    mut plen = len(rpath)
    if plen <= 0 || 1024 + plen > len(st.tmp_buf) {
        st.tmp_buf[1024] = 47
        plen = 1
    } else {
        let _w = u8_write_str(st.tmp_buf, 1024, rpath)
        let qp = u8_find_byte(st.tmp_buf, 1024, 1024 + plen, 63)
        if qp >= 0 { plen = qp - 1024 }
    }

    let now_ms = clock_ns() / 1000000
    mut mcnt = 0
    mut i = 0
    while i < st.cap {
        if st.used[i] != 0 && st.has_exp[i] != 0 && now_ms >= st.exp_ms[i] {
            st.used[i] = 0
        }
        if st.used[i] != 0 {
            if st.secure[i] == 0 || is_tls != 0 {
                if http_cookie_domain_matches(st.tmp_buf, 0, hlen, st.arena, st.d_off[i], st.d_len[i], st.host_only[i]) != 0 {
                    // Check path against st.tmp_buf[1024..1024+plen]
                    let cpo = st.p_off[i]
                    let cpl = st.p_len[i]
                    mut pok = 0
                    if cpl <= plen && http_slice_eq(st.tmp_buf, 1024, cpl, st.arena, cpo, cpl) != 0 {
                        if plen == cpl || st.arena[cpo + cpl - 1] == 47 || st.tmp_buf[1024 + cpl] == 47 {
                            pok = 1
                        }
                    }
                    if pok != 0 {
                        st.match_idx[mcnt] = i
                        mcnt += 1
                    }
                }
            }
        }
        i += 1
    }
    if mcnt == 0 { return 0 }

    // Order longest path first
    mut a = 0
    while a < mcnt {
        mut best = a
        mut b = a + 1
        while b < mcnt {
            if st.p_len[st.match_idx[b]] > st.p_len[st.match_idx[best]] { best = b }
            b += 1
        }
        if best != a {
            let t = st.match_idx[a]
            st.match_idx[a] = st.match_idx[best]
            st.match_idx[best] = t
        }
        a += 1
    }

    mut wp = 0
    let hcap = len(st.hdr_buf)
    mut k = 0
    while k < mcnt {
        let idx = st.match_idx[k]
        let nl = st.n_len[idx]
        let vl = st.v_len[idx]
        let sep = if k > 0 { 2 } else { 0 }
        if wp + sep + nl + 1 + vl <= hcap {
            if k > 0 {
                st.hdr_buf[wp] = 59
                st.hdr_buf[wp + 1] = 32
                wp += 2
            }
            buf_copy(st.hdr_buf, wp, st.arena, st.n_off[idx], nl)
            wp += nl
            st.hdr_buf[wp] = 61
            wp += 1
            if vl > 0 {
                buf_copy(st.hdr_buf, wp, st.arena, st.v_off[idx], vl)
                wp += vl
            }
        }
        k += 1
    }
    if wp > 0 {
        let _sh = ctx.set_header_bytes("Cookie", "", st.hdr_buf, 0, wp)
    }
    return 0
}

fn http_cookie_set_manual_locked(
    mut st: HttpCookieState,
    dom: str,
    path: str,
    name: str,
    val: str,
    opts: i64_buf
) -> int {
    mut wp = 0
    let dl = http_lower_write_str(dom, st.tmp_buf, wp)
    let d_off = wp
    wp += dl

    mut pstr = path
    if len(pstr) == 0 { pstr = "/" }
    let pl = len(pstr)
    let p_off = wp
    if wp + pl + len(name) + len(val) > len(st.tmp_buf) { return -106 }
    let _wp = u8_write_str(st.tmp_buf, p_off, pstr)
    wp += pl

    let nl = len(name)
    let n_off = wp
    if nl > 0 { let _wn = u8_write_str(st.tmp_buf, n_off, name) }
    wp += nl

    let vl = len(val)
    let v_off = wp
    if vl > 0 { let _wv = u8_write_str(st.tmp_buf, v_off, val) }
    wp += vl

    mut pack = i64_buf(16)
    pack[0] = d_off
    pack[1] = dl
    pack[2] = p_off
    pack[3] = pl
    pack[4] = n_off
    pack[5] = nl
    pack[6] = v_off
    pack[7] = vl
    pack[8] = opts[0]
    pack[9] = opts[1]
    pack[10] = opts[2]
    pack[11] = opts[3]
    pack[12] = opts[4]
    pack[13] = opts[5]
    return http_cookie_upsert_locked(st, st.tmp_buf, pack)
}

fn http_cookie_count_locked(mut st: HttpCookieState) -> int {
    let now_ms = clock_ns() / 1000000
    mut cnt = 0
    mut i = 0
    while i < st.cap {
        if st.used[i] != 0 {
            if st.has_exp[i] != 0 && now_ms >= st.exp_ms[i] {
                st.used[i] = 0
            } else {
                cnt += 1
            }
        }
        i += 1
    }
    return cnt
}

fn http_cookie_get_locked(
    mut st: HttpCookieState,
    dom: str,
    path: str,
    name: str,
    mut out_buf: u8_buf
) -> int {
    let dl = http_lower_write_str(dom, st.tmp_buf, 0)
    mut pstr = path
    if len(pstr) == 0 { pstr = "/" }
    let pl = len(pstr)
    let nl = len(name)
    if pl + nl + 64 > len(st.tmp_buf) { return -1 }
    let _wp = u8_write_str(st.tmp_buf, 512, pstr)
    if nl > 0 { let _wn = u8_write_str(st.tmp_buf, 1024, name) }
    let now_ms = clock_ns() / 1000000
    mut i = 0
    while i < st.cap {
        if st.used[i] != 0 && st.has_exp[i] != 0 && now_ms >= st.exp_ms[i] {
            st.used[i] = 0
        }
        if st.used[i] != 0 {
            if http_slice_eq(st.arena, st.n_off[i], st.n_len[i], st.tmp_buf, 1024, nl) != 0 &&
               http_slice_eq(st.arena, st.d_off[i], st.d_len[i], st.tmp_buf, 0, dl) != 0 &&
               http_slice_eq(st.arena, st.p_off[i], st.p_len[i], st.tmp_buf, 512, pl) != 0 {
                let vl = st.v_len[i]
                if vl > 0 && vl <= len(out_buf) {
                    buf_copy(out_buf, 0, st.arena, st.v_off[i], vl)
                    return vl
                }
                return 0
            }
        }
        i += 1
    }
    return -1
}

fn http_cookie_clear_locked(mut st: HttpCookieState) -> int {
    mut i = 0
    while i < st.cap {
        st.used[i] = 0
        i += 1
    }
    st.arena_pos = 0
    return 0
}

pub fn http_cookie_set_opts(
    jar: HttpCookieJar,
    domain: str,
    path: str,
    name: str,
    value: str,
    max_age_sec: int,
    secure: int,
    http_only: int
) -> int {
    mut opts = i64_buf(8)
    opts[0] = 1
    if secure != 0 { opts[1] = 1 } else { opts[1] = 0 }
    if http_only != 0 { opts[2] = 1 } else { opts[2] = 0 }
    if max_age_sec > 0 {
        opts[3] = 1
        opts[4] = (clock_ns() / 1000000) + max_age_sec * 1000
        opts[5] = 0
    } else if max_age_sec == 0 {
        opts[3] = 1
        opts[4] = 0
        opts[5] = 1
    } else {
        opts[3] = 0
        opts[4] = 0
        opts[5] = 0
    }
    return jar.st.lock(st => http_cookie_set_manual_locked(st, domain, path, name, value, opts))
}

pub fn http_cookie_set(jar: HttpCookieJar, domain: str, path: str, name: str, value: str) -> int {
    return http_cookie_set_opts(jar, domain, path, name, value, -1, 0, 0)
}

pub fn http_cookie_count(jar: HttpCookieJar) -> int {
    return jar.st.lock(st => http_cookie_count_locked(st))
}

pub fn http_cookie_get(jar: HttpCookieJar, domain: str, path: str, name: str) -> str {
    mut out_buf = u8_buf(4096)
    let vl = jar.st.lock(st => http_cookie_get_locked(st, domain, path, name, out_buf))
    if vl <= 0 { return "" }
    return str_from_u8(out_buf, 0, vl)
}

pub fn http_cookie_clear(jar: HttpCookieJar) -> int {
    return jar.st.lock(st => http_cookie_clear_locked(st))
}

impl HttpCookieJar {
    pub fn set(self, domain: str, path: str, name: str, value: str) -> int {
        return http_cookie_set(self, domain, path, name, value)
    }
    pub fn set_opts(self, domain: str, path: str, name: str, value: str, max_age_sec: int, secure: int, http_only: int) -> int {
        return http_cookie_set_opts(self, domain, path, name, value, max_age_sec, secure, http_only)
    }
    pub fn count(self) -> int { return http_cookie_count(self) }
    pub fn get(self, domain: str, path: str, name: str) -> str { return http_cookie_get(self, domain, path, name) }
    pub fn clear(self) -> int { return http_cookie_clear(self) }
}

struct HttpCookieHandler {
    jar: HttpCookieJar
}

pub fn http_cookie_handler(jar: HttpCookieJar) -> HttpCookieHandler {
    return HttpCookieHandler { jar: http_cookie_jar_ref(jar) }
}

impl HttpHandler for HttpCookieHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let _rc = self.jar.st.lock(st => http_cookie_apply_req_locked(st, ctx))
        return 0
    }

    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.is_short_circuit() == 0 && ctx.err() == 0 {
            let _rc = self.jar.st.lock(st => http_cookie_collect_resp_locked(st, ctx))
        }
        return 0
    }
}

// --- Automatic Redirects (RFC 9110) ---

fn http_extract_redirect_path(loc: str, cur_host: str) -> str {
    let n = len(loc)
    if n <= 0 { return "" }
    mut buf = u8_buf(n + 16)
    let _w = u8_write_str(buf, 0, loc)
    if buf[0] == 47 { return loc }

    mut off = -1
    if n >= 7 && u8_eq(buf, 0, 7, "http://") != 0 {
        off = 7
    } else if n >= 8 && u8_eq(buf, 0, 8, "https://") != 0 {
        off = 8
    }
    if off >= 0 {
        mut sl = u8_find_byte(buf, off, n, 47)
        if sl < 0 { sl = n }
        let col = u8_find_byte(buf, off, sl, 58)
        mut ah_end = sl
        if col >= 0 && col < sl { ah_end = col }
        mut tmp = u8_buf(len(cur_host) + 8)
        let ch_len = http_lower_write_str(cur_host, tmp, 0)
        mut loc_h = u8_buf(ah_end - off + 8)
        let lh_len = http_lower_bytes(buf, off, ah_end - off, loc_h, 0)
        if ch_len > 0 && http_slice_eq(tmp, 0, ch_len, loc_h, 0, lh_len) == 0 {
            return ""
        }
        if sl >= n { return "/" }
        return str_from_u8(buf, sl, n - sl)
    }

    // Relative without leading '/': prepend '/'
    mut rel = u8_buf(n + 2)
    rel[0] = 47
    buf_copy(rel, 1, buf, 0, n)
    return str_from_u8(rel, 0, n + 1)
}

struct HttpRedirectHandler {
    max_redirects: int
}

pub fn http_redirect_handler(max_redirects: int) -> HttpRedirectHandler {
    mut m = max_redirects
    if m <= 0 { m = 10 }
    return HttpRedirectHandler { max_redirects: m }
}

impl HttpHandler for HttpRedirectHandler {
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.err() != 0 || ctx.is_short_circuit() != 0 { return 0 }
        let st = ctx.status()
        if st != 301 && st != 302 && st != 303 && st != 307 && st != 308 { return 0 }
        let loc = ctx.header("location")
        if len(loc) == 0 { return 0 }

        if ctx.redirect_count() >= self.max_redirects {
            let _e = ctx.set_err(http_err_too_many_redirects())
            ctx.meta[5] = 0
            return 0
        }

        let next_path = http_extract_redirect_path(loc, ctx.host())
        if len(next_path) == 0 { return 0 }

        if st == 301 || st == 302 || st == 303 {
            let m = ctx.method()
            if m != 1 && m != 5 {
                let _sm = ctx.set_method(1)
                let _cb = ctx.clear_body()
            }
        }
        let _sp = ctx.set_path(next_path)
        let _ir = ctx.inc_redirect_count()
        let _mx = ctx.set_max_retries(ctx.attempt() + self.max_redirects)
        let _rt = ctx.retry(0)
        return 0
    }
}

// --- Native Gzip & Zstd Transparent Decompression ---

struct HttpDecompressState {
    buf: u8_buf,
    tmp: u8_buf
}

struct HttpDecompressHandler {
    max_decompressed_bytes: int,
    accept_val: str,
    st: Mutex<HttpDecompressState>
}

pub fn http_decompress_handler_max(max_bytes: int) -> HttpDecompressHandler {
    mut m = max_bytes
    if m <= 0 { m = 4194304 }
    return HttpDecompressHandler {
        max_decompressed_bytes: m,
        accept_val: "gzip, zstd",
        st: mutex(HttpDecompressState {
            buf: u8_buf(65536),
            tmp: u8_buf(64)
        })
    }
}

pub fn http_decompress_handler() -> HttpDecompressHandler {
    return http_decompress_handler_max(4194304)
}

fn http_decompress_resp_locked(mut st: HttpDecompressState, mut ctx: HttpContext, max_bytes: int) -> int {
    let idx = http_resp_header_find(ctx.ex, "content-encoding")
    if idx < 0 { return 0 }
    let voff = ctx.ex.hdr_voff[idx]
    let vlen = ctx.ex.hdr_vlen[idx]
    mut tb = i64_buf(4)
    let clen = http_trim_bounds(ctx.ex.resp_buf, voff, voff + vlen, tb)
    if clen <= 0 { return 0 }
    let cs = tb[0]

    mut kind = 0
    if http_ascii_eq_ci_buf(ctx.ex.resp_buf, cs, clen, st.tmp, "gzip") != 0 ||
       http_ascii_eq_ci_buf(ctx.ex.resp_buf, cs, clen, st.tmp, "x-gzip") != 0 {
        kind = 1
    } else if http_ascii_eq_ci_buf(ctx.ex.resp_buf, cs, clen, st.tmp, "zstd") != 0 {
        kind = 2
    }
    if kind == 0 { return 0 }

    let blen = ctx.body_len()
    if blen <= 0 { return 0 }
    let boff = ctx.body_off()
    mut max_fit = ctx.ex.resp_cap - boff
    if max_bytes < max_fit { max_fit = max_bytes }
    if max_fit <= 0 {
        let _e = ctx.set_err(http_err_decompress())
        return -1
    }

    mut dec = -1
    if kind == 2 {
        mut need = io_zstd(0, ctx.ex.resp_buf, boff, blen, st.buf)
        if need <= 0 { need = io_zstd(21, ctx.ex.resp_buf, boff, blen, st.buf) }
        if need <= 0 { need = max_fit }
        if need > len(st.buf) && need <= max_fit {
            st.buf = u8_buf(need)
        }
        dec = io_zstd(1, ctx.ex.resp_buf, boff, blen, st.buf)
    } else {
        dec = io_gzip(1, ctx.ex.resp_buf, boff, blen, st.buf)
        if dec < 0 && len(st.buf) < max_fit {
            st.buf = u8_buf(max_fit)
            dec = io_gzip(1, ctx.ex.resp_buf, boff, blen, st.buf)
        }
    }

    if dec < 0 || dec > max_fit {
        let _e = ctx.set_err(http_err_decompress())
        ctx.ex.meta[3] = 0
        return -1
    }
    if ctx.replace_body_bytes(st.buf, 0, dec) != 0 {
        let _e = ctx.set_err(http_err_decompress())
        ctx.ex.meta[3] = 0
        return -1
    }
    return 0
}

impl HttpHandler for HttpDecompressHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let _h = ctx.set_header("Accept-Encoding", self.accept_val)
        return 0
    }

    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.err() != 0 || ctx.is_short_circuit() != 0 { return 0 }
        let mb = self.max_decompressed_bytes
        let _rc = self.st.lock(st => http_decompress_resp_locked(st, ctx, mb))
        return 0
    }
}

// --- RFC 4648 Base64 & Basic Auth ---

pub fn http_base64_encode_into(
    src: u8_buf,
    off: int,
    n: int,
    mut dst: u8_buf,
    dst_off: int
) -> int {
    if n <= 0 { return 0 }
    let need = ((n + 2) / 3) * 4
    if dst_off + need > len(dst) { return -106 }
    mut alpha = u8_buf(68)
    let _wa = u8_write_str(alpha, 0, "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/")
    mut i = 0
    mut w = dst_off
    while i < n {
        let b0 = src[off + i] & 255
        mut b1 = 0
        mut b2 = 0
        let has1 = i + 1 < n
        let has2 = i + 2 < n
        if has1 { b1 = src[off + i + 1] & 255 }
        if has2 { b2 = src[off + i + 2] & 255 }
        let triple = (b0 << 16) + (b1 << 8) + b2
        dst[w] = alpha[(triple >> 18) & 63]
        dst[w + 1] = alpha[(triple >> 12) & 63]
        if has1 {
            dst[w + 2] = alpha[(triple >> 6) & 63]
        } else {
            dst[w + 2] = 61
        }
        if has2 {
            dst[w + 3] = alpha[triple & 63]
        } else {
            dst[w + 3] = 61
        }
        i += 3
        w += 4
    }
    return w - dst_off
}

pub fn http_base64_encode(s: str) -> str {
    let n = len(s)
    if n <= 0 { return "" }
    mut src = u8_buf(n + 4)
    let _w = u8_write_str(src, 0, s)
    mut dst = u8_buf(((n + 2) / 3) * 4 + 4)
    let out_len = http_base64_encode_into(src, 0, n, dst, 0)
    if out_len <= 0 { return "" }
    return str_from_u8(dst, 0, out_len)
}

struct HttpBasicAuthHandler {
    auth_header: str
}

pub fn http_basic_auth_handler(user: str, pass: str) -> HttpBasicAuthHandler {
    let ul = len(user)
    let pl = len(pass)
    mut raw = u8_buf(ul + 1 + pl + 4)
    mut wp = 0
    if ul > 0 { wp += u8_write_str(raw, wp, user) }
    raw[wp] = 58
    wp += 1
    if pl > 0 { wp += u8_write_str(raw, wp, pass) }
    mut dst = u8_buf(((wp + 2) / 3) * 4 + 12)
    let p0 = u8_write_str(dst, 0, "Basic ")
    let bl = http_base64_encode_into(raw, 0, wp, dst, p0)
    return HttpBasicAuthHandler { auth_header: str_from_u8(dst, 0, p0 + bl) }
}

impl HttpHandler for HttpBasicAuthHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        let _h = ctx.set_header("Authorization", self.auth_header)
        return 0
    }
}

// --- RFC 3986 URL Encoder & Query Builder ---

fn http_is_unreserved(c: int) -> int {
    if c >= 65 && c <= 90 { return 1 }
    if c >= 97 && c <= 122 { return 1 }
    if c >= 48 && c <= 57 { return 1 }
    if c == 45 || c == 46 || c == 95 || c == 126 { return 1 }
    return 0
}

pub fn http_url_encode_into(
    src: u8_buf,
    off: int,
    n: int,
    mut dst: u8_buf,
    dst_off: int
) -> int {
    if n <= 0 { return 0 }
    mut hex = u8_buf(20)
    let _wh = u8_write_str(hex, 0, "0123456789ABCDEF")
    let dcap = len(dst)
    mut w = dst_off
    mut i = 0
    while i < n {
        let c = src[off + i] & 255
        if http_is_unreserved(c) != 0 {
            if w + 1 > dcap { return -106 }
            dst[w] = c
            w += 1
        } else {
            if w + 3 > dcap { return -106 }
            dst[w] = 37
            dst[w + 1] = hex[(c >> 4) & 15]
            dst[w + 2] = hex[c & 15]
            w += 3
        }
        i += 1
    }
    return w - dst_off
}

pub fn http_url_encode(s: str) -> str {
    let n = len(s)
    if n <= 0 { return "" }
    mut src = u8_buf(n + 4)
    let _w = u8_write_str(src, 0, s)
    mut dst = u8_buf(n * 3 + 4)
    let ol = http_url_encode_into(src, 0, n, dst, 0)
    if ol <= 0 { return "" }
    return str_from_u8(dst, 0, ol)
}

struct HttpQuery {
    buf: u8_buf,
    pos: int,
    has_q: int
}

pub fn http_query(base_path: str) -> HttpQuery {
    let bl = len(base_path)
    mut cap = 2048
    if bl * 2 + 512 > cap { cap = bl * 2 + 512 }
    mut buf = u8_buf(cap)
    mut pos = 0
    if bl > 0 { pos = u8_write_str(buf, 0, base_path) }
    mut hq = 0
    if pos > 0 && u8_find_byte(buf, 0, pos, 63) >= 0 { hq = 1 }
    return HttpQuery { buf: buf, pos: pos, has_q: hq }
}

fn http_query_ensure(mut buf: u8_buf, cur_pos: int, need: int) -> u8_buf {
    let cap = len(buf)
    if cur_pos + need <= cap { return buf }
    mut ncap = cap * 2
    while ncap < cur_pos + need { ncap = ncap * 2 }
    mut nb = u8_buf(ncap)
    if cur_pos > 0 { buf_copy(nb, 0, buf, 0, cur_pos) }
    return nb
}

impl HttpQuery {
    pub fn add(mut self, key: str, val: str) -> HttpQuery {
        let kl = len(key)
        let vl = len(val)
        let worst = 2 + (kl + vl) * 3 + 8
        mut dst = http_query_ensure(self.buf, self.pos, worst)
        mut p = self.pos
        if self.has_q == 0 { dst[p] = 63 } else { dst[p] = 38 }
        p += 1
        if kl > 0 {
            mut ksrc = u8_buf(kl + 2)
            let _wk = u8_write_str(ksrc, 0, key)
            let ek = http_url_encode_into(ksrc, 0, kl, dst, p)
            if ek > 0 { p += ek }
        }
        dst[p] = 61
        p += 1
        if vl > 0 {
            mut vsrc = u8_buf(vl + 2)
            let _wv = u8_write_str(vsrc, 0, val)
            let ev = http_url_encode_into(vsrc, 0, vl, dst, p)
            if ev > 0 { p += ev }
        }
        return HttpQuery { buf: dst, pos: p, has_q: 1 }
    }

    pub fn add_int(mut self, key: str, val: int) -> HttpQuery {
        let kl = len(key)
        let worst = 2 + kl * 3 + 32
        mut dst = http_query_ensure(self.buf, self.pos, worst)
        mut p = self.pos
        if self.has_q == 0 { dst[p] = 63 } else { dst[p] = 38 }
        p += 1
        if kl > 0 {
            mut ksrc = u8_buf(kl + 2)
            let _wk = u8_write_str(ksrc, 0, key)
            let ek = http_url_encode_into(ksrc, 0, kl, dst, p)
            if ek > 0 { p += ek }
        }
        dst[p] = 61
        p += 1
        p += u8_write_int(dst, p, val)
        return HttpQuery { buf: dst, pos: p, has_q: 1 }
    }

    pub fn len(self) -> int { return self.pos }

    pub fn build(self) -> str {
        if self.pos <= 0 { return "" }
        return str_from_u8(self.buf, 0, self.pos)
    }
}

struct HttpFactory {
    h1_plain: HttpClientFactory,
    h1_tls_sys: HttpClientFactory,
    h1_tls_dev: HttpClientFactory,
    h1_tls_ca: HttpClientFactory,
    h2_tls_sys: int,
    h2_tls_dev: int,
    h2_tls_ca: int,
    h3_ctx_sys: int,
    h3_ctx_dev: int,
    h3_ctx_ca: int,
    proto_cache: Mutex<HttpProtoCache>,
    has_ca: int,
    ca_file: str,
    max_conns: int,
    clients_created: atomic_i64,
    h_box: Mutex<HttpHandlerBox>,
    h_count: atomic_i64
}

fn http_factory_build_core(
    max_conns: int,
    max_clients: int,
    ca_file: str,
    h_box: Mutex<HttpHandlerBox>,
    h_count: atomic_i64
) -> HttpFactory {
    mut mc = max_conns
    if mc < 4 { mc = 4 }
    mut mcl = max_clients
    if mcl < 4 { mcl = 4 }

    mut h1p = http_factory_new(mc, mcl)
    mut h1s = http_factory_new_tls(mc, mcl, 3, "")
    mut h1d = http_factory_new_tls(mc, mcl, 2, "")
    mut has_ca = 0
    mut h1c = http_factory_new(1, 1)
    mut h2c = 0
    mut h3c = 0
    if len(ca_file) > 0 {
        has_ca = 1
        h1c = http_factory_new_tls(mc, mcl, 1, ca_file)
        h2c = io_tls_make(1, ca_file, "")
        h3c = http3_ctx_new(1, ca_file, "")
    }

    let h2s = io_tls_make(3, "", "")
    let h2d = io_tls_make(2, "", "")
    let h3s = http3_ctx_new(3, "", "")
    let h3d = http3_ctx_new(2, "", "")

    return HttpFactory {
        h1_plain: h1p,
        h1_tls_sys: h1s,
        h1_tls_dev: h1d,
        h1_tls_ca: h1c,
        h2_tls_sys: h2s,
        h2_tls_dev: h2d,
        h2_tls_ca: h2c,
        h3_ctx_sys: h3s,
        h3_ctx_dev: h3d,
        h3_ctx_ca: h3c,
        proto_cache: http_proto_cache_new(),
        has_ca: has_ca,
        ca_file: ca_file,
        max_conns: mc,
        clients_created: atomic_i64(0),
        h_box: h_box,
        h_count: h_count
    }
}

pub fn http_factory_with_ca(max_conns: int, max_clients: int, ca_file: str) -> HttpFactory {
    return http_factory_build_core(max_conns, max_clients, ca_file, http_hbox_new(), atomic_i64(0))
}

pub fn http_factory() -> HttpFactory {
    return http_factory_with_ca(64, 64, "")
}

fn http_factory_ref(f: HttpFactory) -> HttpFactory {
    return HttpFactory {
        h1_plain: http_fac_mut_ref(f.h1_plain),
        h1_tls_sys: http_fac_mut_ref(f.h1_tls_sys),
        h1_tls_dev: http_fac_mut_ref(f.h1_tls_dev),
        h1_tls_ca: http_fac_mut_ref(f.h1_tls_ca),
        h2_tls_sys: f.h2_tls_sys,
        h2_tls_dev: f.h2_tls_dev,
        h2_tls_ca: f.h2_tls_ca,
        h3_ctx_sys: f.h3_ctx_sys,
        h3_ctx_dev: f.h3_ctx_dev,
        h3_ctx_ca: f.h3_ctx_ca,
        proto_cache: f.proto_cache,
        has_ca: f.has_ca,
        ca_file: f.ca_file,
        max_conns: f.max_conns,
        clients_created: f.clients_created,
        h_box: f.h_box,
        h_count: f.h_count
    }
}

struct Http {
    version: int,
    timeout_ms: int,
    is_open_flag: int,
    is_tls_flag: int,
    max_streams: int,
    origin_host: str,
    origin_port: int,
    proto_cache: Mutex<HttpProtoCache>,
    h1_cli: HttpClient,
    h1_async: HttpAsyncPool,
    h2: Http2Conn,
    h3: Http3Conn,
    ex: HttpExchange,
    cts: HttpCts,
    post_buf: u8_buf,
    h3_slots: i64_buf,
    stream_st: i64_buf,
    fac_h_box: Mutex<HttpHandlerBox>,
    fac_h_count: atomic_i64,
    cli_h_slots: dyn HttpHandler[],
    cli_h_count: atomic_i64,
    ctx_meta: i64_buf,
    ctx_path_buf: u8_buf
}

fn http_factory_pick_h1_fac(f: HttpFactory, opts: HttpOptions) -> HttpClientFactory {
    if opts.tls == 0 { return http_fac_mut_ref(f.h1_plain) }
    if opts.insecure != 0 { return http_fac_mut_ref(f.h1_tls_dev) }
    if f.has_ca != 0 { return http_fac_mut_ref(f.h1_tls_ca) }
    return http_fac_mut_ref(f.h1_tls_sys)
}

fn http_factory_pick_qctx(f: HttpFactory, opts: HttpOptions) -> int {
    if opts.insecure != 0 { return f.h3_ctx_dev }
    if f.has_ca != 0 { return f.h3_ctx_ca }
    return f.h3_ctx_sys
}

fn http_from_factory_v1(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    mut ms = opts.max_streams
    if ms <= 0 { ms = 16 } else if ms < 4 { ms = 4 }
    mut aw = opts.async_workers
    if aw <= 0 { aw = 4 }
    mut tmo = opts.timeout_ms
    if tmo <= 0 { tmo = 5000 }
    mut rq = opts.req_buf_cap
    if rq <= 0 { rq = 4096 } else if rq < 512 { rq = 512 }
    mut rs = opts.resp_buf_cap
    if rs <= 0 { rs = 65536 } else if rs < 1024 { rs = 1024 }
    mut mh = opts.max_hdrs
    if mh <= 0 { mh = 32 } else if mh < 8 { mh = 8 }
    mut ret = opts.retries
    if ret < 0 { ret = 0 }

    mut fac = http_factory_pick_h1_fac(f, http_opts_copy(opts))
    mut cfg = http_config_default(host, port)
    if opts.tls != 0 { cfg = http_config_tls(host, port) }
    cfg.max_conns_per_server = ms
    cfg.max_retries = ret
    if ret == 0 { cfg.cb_failure_threshold = 0 }
    cfg.attempt_timeout_ms = tmo
    cfg.total_timeout_ms = tmo

    mut cli = http_factory_create_client(fac, cfg)
    mut cli_async = http_factory_create_client(fac, cfg)
    mut hap = http_async_pool_new(cli_async, aw, ms, rq, rs, mh)
    mut h2 = h2_conn_invalid(host, port, 0)
    mut h3 = h3_conn_invalid(host, port)
    mut ex = http_exchange_new(rq, rs, mh)
    mut cts = http_cts_new()
    mut open_ok = 1
    if opts.tls != 0 && fac.tls_ctx <= 0 { open_ok = 0 }

    mut tls_f = 0
    if opts.tls != 0 { tls_f = 1 }

    return Http {
        version: 1,
        timeout_ms: tmo,
        is_open_flag: open_ok,
        is_tls_flag: tls_f,
        max_streams: ms,
        origin_host: host,
        origin_port: port,
        proto_cache: f.proto_cache,
        h1_cli: cli,
        h1_async: hap,
        h2: h2,
        h3: h3,
        ex: ex,
        cts: cts,
        post_buf: u8_buf(rq),
        h3_slots: i64_buf(4),
        stream_st: i64_buf(16),
        fac_h_box: f.h_box,
        fac_h_count: f.h_count,
        cli_h_slots: cli_slots,
        cli_h_count: cli_cnt,
        ctx_meta: i64_buf(24),
        ctx_path_buf: u8_buf(1024)
    }
}

fn http_from_factory_v2_from_conn(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut h2: Http2Conn,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    mut ms = opts.max_streams
    if ms <= 0 { ms = 16 } else if ms < 4 { ms = 4 }
    mut tmo = opts.timeout_ms
    if tmo <= 0 { tmo = 5000 }
    mut rq = opts.req_buf_cap
    if rq <= 0 { rq = 4096 } else if rq < 512 { rq = 512 }
    mut rs = opts.resp_buf_cap
    if rs <= 0 { rs = 65536 } else if rs < 1024 { rs = 1024 }
    mut mh = opts.max_hdrs
    if mh <= 0 { mh = 32 } else if mh < 8 { mh = 8 }

    let open_ok = http2_is_open(h2)
    mut fac = http_fac_mut_ref(f.h1_plain)
    mut cli = http_factory_create_client(fac, http_config_default(host, port))
    mut hap = http_async_pool_new(cli, 1, 2, 256, 512, 8)
    mut cli_main = http_factory_create_client(fac, http_config_default(host, port))
    mut h3 = h3_conn_invalid(host, port)
    mut ex = http_exchange_new(rq, rs + mh * 128, mh)
    mut cts = http_cts_new()

    return Http {
        version: 2,
        timeout_ms: tmo,
        is_open_flag: open_ok,
        is_tls_flag: h2.is_tls,
        max_streams: ms,
        origin_host: host,
        origin_port: port,
        proto_cache: f.proto_cache,
        h1_cli: cli_main,
        h1_async: hap,
        h2: h2,
        h3: h3,
        ex: ex,
        cts: cts,
        post_buf: u8_buf(rq),
        h3_slots: i64_buf(4),
        stream_st: i64_buf(16),
        fac_h_box: f.h_box,
        fac_h_count: f.h_count,
        cli_h_slots: cli_slots,
        cli_h_count: cli_cnt,
        ctx_meta: i64_buf(24),
        ctx_path_buf: u8_buf(1024)
    }
}

fn http_from_factory_v2(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    mut ms = opts.max_streams
    if ms <= 0 { ms = 16 } else if ms < 4 { ms = 4 }
    mut rs = opts.resp_buf_cap
    if rs <= 0 { rs = 65536 } else if rs < 1024 { rs = 1024 }

    mut tls_ctx = 0
    if opts.tls != 0 {
        if opts.insecure != 0 { tls_ctx = f.h2_tls_dev }
        else if f.has_ca != 0 { tls_ctx = f.h2_tls_ca }
        else { tls_ctx = f.h2_tls_sys }
    }
    mut h2 = h2_conn_invalid(host, port, opts.tls)
    if opts.tls == 0 || tls_ctx > 0 {
        h2 = http2_connect(host, port, opts.tls, tls_ctx, ms, rs)
    }
    return http_from_factory_v2_from_conn(f, host, port, http_opts_copy(opts), h2, cli_slots, cli_cnt)
}

fn http_from_factory_v3_from_conn(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut h3: Http3Conn,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    mut ms = opts.max_streams
    if ms <= 0 { ms = 16 } else if ms < 4 { ms = 4 }
    mut tmo = opts.timeout_ms
    if tmo <= 0 { tmo = 5000 }
    mut rq = opts.req_buf_cap
    if rq <= 0 { rq = 4096 } else if rq < 512 { rq = 512 }
    mut rs = opts.resp_buf_cap
    if rs <= 0 { rs = 65536 } else if rs < 1024 { rs = 1024 }
    mut mh = opts.max_hdrs
    if mh <= 0 { mh = 32 } else if mh < 8 { mh = 8 }

    let open_ok = http3_is_open(h3)
    mut fac = http_fac_mut_ref(f.h1_plain)
    mut cli = http_factory_create_client(fac, http_config_default(host, port))
    mut hap = http_async_pool_new(cli, 1, 2, 256, 512, 8)
    mut cli_main = http_factory_create_client(fac, http_config_default(host, port))
    mut h2 = h2_conn_invalid(host, port, 1)
    mut ex = http_exchange_new(rq, rs, mh)
    mut cts = http_cts_new()
    mut slots = i64_buf(ms)
    mut i = 0
    while i < ms { slots[i] = -1; i += 1 }

    return Http {
        version: 3,
        timeout_ms: tmo,
        is_open_flag: open_ok,
        is_tls_flag: 1,
        max_streams: ms,
        origin_host: host,
        origin_port: port,
        proto_cache: f.proto_cache,
        h1_cli: cli_main,
        h1_async: hap,
        h2: h2,
        h3: h3,
        ex: ex,
        cts: cts,
        post_buf: u8_buf(rq),
        h3_slots: slots,
        stream_st: i64_buf(16),
        fac_h_box: f.h_box,
        fac_h_count: f.h_count,
        cli_h_slots: cli_slots,
        cli_h_count: cli_cnt,
        ctx_meta: i64_buf(24),
        ctx_path_buf: u8_buf(1024)
    }
}

fn http_from_factory_v3(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    mut tmo = opts.timeout_ms
    if tmo <= 0 { tmo = 5000 }
    let qctx = http_factory_pick_qctx(f, http_opts_copy(opts))
    mut h3 = h3_conn_invalid(host, port)
    if qctx > 0 {
        h3 = http3_connect(host, port, qctx, tmo)
    }
    return http_from_factory_v3_from_conn(f, host, port, http_opts_copy(opts), h3, cli_slots, cli_cnt)
}

fn http_factory_create_unified(
    f: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    mut cli_slots: dyn HttpHandler[],
    cli_cnt: atomic_i64
) -> Http {
    let pol = opts.policy
    let ver = opts.version
    mut ms = opts.max_streams
    if ms <= 0 { ms = 16 } else if ms < 4 { ms = 4 }
    mut tmo = opts.timeout_ms
    if tmo <= 0 { tmo = 5000 }
    mut rs = opts.resp_buf_cap
    if rs <= 0 { rs = 65536 } else if rs < 1024 { rs = 1024 }

    // 1. Strict Exact policy or explicit version with policy == auto (0)
    if pol == 3 || (pol == 0 && ver > 0) {
        if ver == 3 {
            return http_from_factory_v3(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
        }
        if ver == 2 {
            if pol == 3 && opts.tls != 0 {
                mut h1f = http_factory_pick_h1_fac(f, http_opts_copy(opts))
                mut po = i64_buf(4)
                mut h2_exact = http2_connect_alpn_probe(host, port, h1f.tls_ctx, ms, rs, tmo, po)
                if http2_is_open(h2_exact) == 0 && po[0] == 2 {
                    io_tls_free(po[2])
                    io_close(po[1])
                }
                return http_from_factory_v2_from_conn(f, host, port, http_opts_copy(opts), h2_exact, cli_slots, cli_cnt)
            }
            return http_from_factory_v2(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
        }
        return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
    }

    // 2. Plaintext path without TLS (h2c only when explicitly requested with OrLower)
    if opts.tls == 0 && ver != 3 {
        if ver == 2 && pol == 1 {
            mut h2c_conn = http2_connect(host, port, 0, 0, ms, rs)
            if http2_is_open(h2c_conn) != 0 {
                return http_from_factory_v2_from_conn(f, host, port, http_opts_copy(opts), h2c_conn, cli_slots, cli_cnt)
            }
        }
        return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
    }

    // 3. Auto / OrLower / OrHigher TLS negotiation (C#-style ALPN + Alt-Svc + Per-Origin Cache)
    mut cpair = i64_buf(4)
    let _cg = http_proto_cache_get(f.proto_cache, host, port, cpair)
    let cached_proto = cpair[0]
    let cached_alt_port = cpair[1]

    mut max_v = 3
    if pol == 1 && ver > 0 { max_v = ver }
    let qctx = http_factory_pick_qctx(f, http_opts_copy(opts))

    // 3a. HTTP/3 when Alt-Svc cached h3 or caller asked v3 OrLower
    if max_v >= 3 && (cached_proto == 3 || (pol == 1 && ver == 3)) && qctx > 0 {
        mut h3_port = port
        if cached_proto == 3 && cached_alt_port > 0 { h3_port = cached_alt_port }
        mut probe_tmo = tmo
        if probe_tmo > 400 { probe_tmo = 400 }
        mut h3_conn = http3_connect(host, h3_port, qctx, probe_tmo)
        if http3_is_open(h3_conn) != 0 {
            let _cs = http_proto_cache_set(f.proto_cache, host, port, 3, h3_port, 3600)
            return http_from_factory_v3_from_conn(f, host, port, http_opts_copy(opts), h3_conn, cli_slots, cli_cnt)
        }
        if cached_proto == 3 {
            let _cc = http_proto_cache_set(f.proto_cache, host, port, 0, 0, 0)
        }
    }

    // 3b. Fast path when server is cached HTTP/1.1 only (unless OrHigher probes again)
    if cached_proto == 1 && pol != 2 {
        return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
    }

    // 3c. Zero-RTT TLS ALPN "h2" probe (seeds live socket into H1 pool on fallback -> 0 wasted handshakes)
    if max_v >= 2 {
        mut h1f = http_factory_pick_h1_fac(f, http_opts_copy(opts))
        mut po = i64_buf(4)
        mut h2_conn = http2_connect_alpn_probe(host, port, h1f.tls_ctx, ms, rs, tmo, po)
        if http2_is_open(h2_conn) != 0 {
            let _cs = http_proto_cache_set(f.proto_cache, host, port, 2, port, 3600)
            return http_from_factory_v2_from_conn(f, host, port, http_opts_copy(opts), h2_conn, cli_slots, cli_cnt)
        }
        if po[0] == 2 {
            let ep_hash = http_hash_endpoint(host, port, 1)
            if http_pool_seed_idle(h1f.pool, ep_hash, po[1], po[2]) == 0 {
                io_tls_free(po[2])
                io_close(po[1])
            }
            let _cs = http_proto_cache_set(f.proto_cache, host, port, 1, port, 3600)
            return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
        }
        if po[0] == 1 {
            let _cs = http_proto_cache_set(f.proto_cache, host, port, 1, port, 3600)
            return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
        }
        // po[0] == 0 (TCP refused, e.g. UDP-only QUIC endpoint) -> try HTTP/3 directly
        if max_v >= 3 && cached_proto != 3 && qctx > 0 {
            mut h3_conn = http3_connect(host, port, qctx, tmo)
            if http3_is_open(h3_conn) != 0 {
                let _cs = http_proto_cache_set(f.proto_cache, host, port, 3, port, 3600)
                return http_from_factory_v3_from_conn(f, host, port, http_opts_copy(opts), h3_conn, cli_slots, cli_cnt)
            }
        }
    }

    return http_from_factory_v1(f, host, port, http_opts_copy(opts), cli_slots, cli_cnt)
}

struct HttpFactoryBuilder {
    max_conns: int,
    max_clients: int,
    ca_file: str,
    h_box: Mutex<HttpHandlerBox>,
    h_count: atomic_i64
}

pub fn http_factory_builder() -> HttpFactoryBuilder {
    return HttpFactoryBuilder {
        max_conns: 64,
        max_clients: 64,
        ca_file: "",
        h_box: http_hbox_new(),
        h_count: atomic_i64(0)
    }
}

impl HttpFactoryBuilder {
    pub fn max_conns(self, max_conns: int, max_clients: int) -> HttpFactoryBuilder {
        return HttpFactoryBuilder {
            max_conns: max_conns,
            max_clients: max_clients,
            ca_file: self.ca_file,
            h_box: self.h_box,
            h_count: self.h_count
        }
    }

    pub fn ca_file(self, path: str) -> HttpFactoryBuilder {
        return HttpFactoryBuilder {
            max_conns: self.max_conns,
            max_clients: self.max_clients,
            ca_file: path,
            h_box: self.h_box,
            h_count: self.h_count
        }
    }

    pub fn handler(self, mut h: dyn HttpHandler) -> HttpFactoryBuilder {
        let n = self.h_box.lock(b => http_hbox_add_locked(b, h))
        if n > 0 { atomic_store(self.h_count, n) }
        return HttpFactoryBuilder {
            max_conns: self.max_conns,
            max_clients: self.max_clients,
            ca_file: self.ca_file,
            h_box: self.h_box,
            h_count: self.h_count
        }
    }

    pub fn header(self, name: str, val: str) -> HttpFactoryBuilder {
        return self.handler(http_header_handler(name, val))
    }

    pub fn trace_id(self, header_name: str, prefix: str) -> HttpFactoryBuilder {
        return self.handler(http_trace_id_handler(header_name, prefix))
    }

    pub fn status_guard(self, min_err_status: int) -> HttpFactoryBuilder {
        return self.handler(http_status_guard_handler(min_err_status))
    }

    pub fn build(self) -> HttpFactory {
        return http_factory_build_core(self.max_conns, self.max_clients, self.ca_file, self.h_box, self.h_count)
    }
}

struct HttpClientBuilder {
    factory: HttpFactory,
    host: str,
    port: int,
    opts: HttpOptions,
    cli_h_slots: dyn HttpHandler[],
    cli_h_count: atomic_i64
}

impl HttpClientBuilder {
    pub fn options(mut self, opts: HttpOptions) -> HttpClientBuilder {
        return HttpClientBuilder {
            factory: http_factory_ref(self.factory),
            host: self.host,
            port: self.port,
            opts: http_opts_copy(opts),
            cli_h_slots: self.cli_h_slots,
            cli_h_count: self.cli_h_count
        }
    }

    pub fn handler(mut self, mut h: dyn HttpHandler) -> HttpClientBuilder {
        let n = atomic_load(self.cli_h_count)
        if n < len(self.cli_h_slots) {
            self.cli_h_slots[n] = h
            atomic_store(self.cli_h_count, n + 1)
        }
        return HttpClientBuilder {
            factory: http_factory_ref(self.factory),
            host: self.host,
            port: self.port,
            opts: http_opts_copy(self.opts),
            cli_h_slots: self.cli_h_slots,
            cli_h_count: self.cli_h_count
        }
    }

    pub fn base_path(mut self, prefix: str) -> HttpClientBuilder {
        return self.handler(http_base_path_handler(prefix))
    }

    pub fn header(mut self, name: str, val: str) -> HttpClientBuilder {
        return self.handler(http_header_handler(name, val))
    }

    pub fn bearer_auth(mut self, token: str) -> HttpClientBuilder {
        return self.handler(http_bearer_auth_handler(token))
    }

    pub fn trace_id(mut self, header_name: str, prefix: str) -> HttpClientBuilder {
        return self.handler(http_trace_id_handler(header_name, prefix))
    }

    pub fn cache(mut self, max_entries: int, ttl_ms: int) -> HttpClientBuilder {
        return self.handler(http_cache_handler(max_entries, ttl_ms))
    }

    pub fn status_guard(mut self, min_err_status: int) -> HttpClientBuilder {
        return self.handler(http_status_guard_handler(min_err_status))
    }

    pub fn cookies(mut self) -> HttpClientBuilder {
        return self.handler(http_cookie_handler(http_cookie_jar(64)))
    }

    pub fn cookie_jar(mut self, jar: HttpCookieJar) -> HttpClientBuilder {
        return self.handler(http_cookie_handler(jar))
    }

    pub fn follow_redirects(mut self, max_redirects: int) -> HttpClientBuilder {
        return self.handler(http_redirect_handler(max_redirects))
    }

    pub fn decompress(mut self) -> HttpClientBuilder {
        return self.handler(http_decompress_handler())
    }

    pub fn basic_auth(mut self, user: str, pass: str) -> HttpClientBuilder {
        return self.handler(http_basic_auth_handler(user, pass))
    }

    pub fn build(mut self) -> Http {
        let _inc = atomic_add(self.factory.clients_created, 1)
        return http_factory_create_unified(
            http_factory_ref(self.factory),
            self.host,
            self.port,
            http_opts_copy(self.opts),
            self.cli_h_slots,
            self.cli_h_count
        )
    }
}

impl HttpFactory {
    pub fn client(self, host: str, port: int, opts: HttpOptions) -> Http {
        let _inc = atomic_add(self.clients_created, 1)
        mut empty_slots = array(16, dyn HttpHandler(HttpNoopHandler { dummy: 0 }))
        return http_factory_create_unified(self, host, port, opts, empty_slots, atomic_i64(0))
    }

    pub fn client_default(self, host: str, port: int) -> Http {
        return self.client(host, port, http_options())
    }

    pub fn builder(self, host: str, port: int) -> HttpClientBuilder {
        mut empty_slots = array(16, dyn HttpHandler(HttpNoopHandler { dummy: 0 }))
        return HttpClientBuilder {
            factory: http_factory_ref(self),
            host: host,
            port: port,
            opts: http_options(),
            cli_h_slots: empty_slots,
            cli_h_count: atomic_i64(0)
        }
    }

    pub fn cached_proto(self, host: str, port: int) -> int {
        mut pair = i64_buf(4)
        return http_proto_cache_get(self.proto_cache, host, port, pair)
    }

    pub fn clear_proto_cache(self) -> int {
        return http_proto_cache_clear(self.proto_cache)
    }

    pub fn add_handler(self, mut h: dyn HttpHandler) -> int {
        let n = self.h_box.lock(b => http_hbox_add_locked(b, h))
        if n > 0 { atomic_store(self.h_count, n) }
        return n
    }

    pub fn handler_count(self) -> int {
        return atomic_load(self.h_count)
    }

    pub fn stats(self, mut out_stats: i64_buf) -> int {
        return http_factory_stats(http_fac_mut_ref(self.h1_plain), out_stats)
    }

    pub fn stats_tls(self, is_dev: int, mut out_stats: i64_buf) -> int {
        if is_dev != 0 { return http_factory_stats(http_fac_mut_ref(self.h1_tls_dev), out_stats) }
        if self.has_ca != 0 { return http_factory_stats(http_fac_mut_ref(self.h1_tls_ca), out_stats) }
        return http_factory_stats(http_fac_mut_ref(self.h1_tls_sys), out_stats)
    }

    pub fn reap_idle(self) -> int {
        mut n = http_factory_reap_idle(http_fac_mut_ref(self.h1_plain))
        n += http_factory_reap_idle(http_fac_mut_ref(self.h1_tls_sys))
        n += http_factory_reap_idle(http_fac_mut_ref(self.h1_tls_dev))
        if self.has_ca != 0 { n += http_factory_reap_idle(http_fac_mut_ref(self.h1_tls_ca)) }
        return n
    }

    pub fn clients_created(self) -> int {
        return atomic_load(self.clients_created)
    }

    pub fn close(self) -> int {
        http_factory_close(http_fac_mut_ref(self.h1_plain))
        http_factory_close(http_fac_mut_ref(self.h1_tls_sys))
        http_factory_close(http_fac_mut_ref(self.h1_tls_dev))
        if self.has_ca != 0 { http_factory_close(http_fac_mut_ref(self.h1_tls_ca)) }
        if self.h2_tls_sys > 0 { io_tls_free(self.h2_tls_sys) }
        if self.h2_tls_dev > 0 { io_tls_free(self.h2_tls_dev) }
        if self.h2_tls_ca > 0 { io_tls_free(self.h2_tls_ca) }
        http3_ctx_close(self.h3_ctx_sys)
        http3_ctx_close(self.h3_ctx_dev)
        http3_ctx_close(self.h3_ctx_ca)
        return 0
    }
}

fn http_init_ctx_meta(mut m: i64_buf, attempt: int, off: int, n: int) -> int {
    m[0] = attempt
    m[1] = clock_ns()
    m[2] = 0
    m[3] = 0
    m[4] = 0
    m[5] = 0
    m[6] = 0
    m[8] = off
    m[9] = n
    return 0
}

impl Http {
    pub fn add_handler(mut self, mut h: dyn HttpHandler) -> int {
        let n = atomic_load(self.cli_h_count)
        if n >= len(self.cli_h_slots) { return -1 }
        self.cli_h_slots[n] = h
        atomic_store(self.cli_h_count, n + 1)
        return n + 1
    }

    pub fn handler_count(self) -> int {
        return atomic_load(self.cli_h_count)
    }

    pub fn is_open(self) -> int { return self.is_open_flag }
    pub fn version(self) -> int { return self.version }

    pub fn timeout(mut self, ms: int) -> int {
        mut t = ms
        if t <= 0 { t = 1 }
        self.timeout_ms = t
        self.h1_cli.cfg.attempt_timeout_ms = t
        self.h1_cli.cfg.total_timeout_ms = t
        self.h3.timeout_ms = t
        return 0
    }

    pub fn byte_budget(self, max_bytes: int) -> int {
        return http_cts_set_byte_budget(self.cts, max_bytes)
    }

    pub fn attempt_budget(self, max_attempts: int) -> int {
        return http_cts_set_attempt_budget(self.cts, max_attempts)
    }

    pub fn cancel(self) -> int {
        let _ca = http_async_cancel_all(self.h1_async)
        return http_cts_cancel(self.cts)
    }

    pub fn reset_cancel(self) -> int {
        return http_cts_try_reset(self.cts)
    }

    pub fn cts(mut self) -> HttpCts { return self.cts }

    fn run_req_pipeline(mut self, mut ctx: HttpContext, mut out_exec: i64_buf) -> int {
        out_exec[0] = 0
        out_exec[1] = 0
        mut sc = 0
        if atomic_load(self.fac_h_count) > 0 {
            mut fex = i64_buf(2)
            sc = self.fac_h_box.lock(b => http_hbox_run_req_locked(b, ctx, fex))
            out_exec[0] = fex[0]
        }
        if sc == 0 {
            let cn = atomic_load(self.cli_h_count)
            mut i = 0
            while i < cn {
                let r = self.cli_h_slots[i].on_request(ctx)
                out_exec[1] = i + 1
                if r != 0 { sc = r; break }
                i += 1
            }
        }
        return sc
    }

    fn run_resp_pipeline(mut self, mut ctx: HttpContext, fexec: int, cexec: int) -> int {
        mut j = cexec - 1
        while j >= 0 {
            let _rc = self.cli_h_slots[j].on_response(ctx)
            j -= 1
        }
        if fexec > 0 {
            let _rf = self.fac_h_box.lock(b => http_hbox_run_resp_locked(b, ctx, fexec))
        }
        return 0
    }

    fn await_req_raw(mut self, req_id: int) -> int {
        if self.is_open_flag == 0 { return -103 }
        if req_id < 0 { return req_id }
        let tok = http_cts_token(self.cts)
        if self.version == 1 {
            let rc = http_async_await_into(self.h1_async, req_id, self.ex)
            if rc == 0 { let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex) }
            return rc
        }
        if self.version == 2 {
            let rc = http2_await_tok(self.h2, req_id, self.timeout_ms, tok)
            if rc == -110 {
                http_exchange_reset(self.ex)
                self.ex.meta[1] = -110
                self.ex.meta[19] = http_cts_reason(self.cts)
                http2_slot_release(self.h2, req_id)
                return -110
            }
            if rc == -104 {
                http_exchange_reset(self.ex)
                self.ex.meta[1] = -104
                let _cs = http2_cancel_stream(self.h2, req_id)
                http2_slot_release(self.h2, req_id)
                return -104
            }
            let _cp = http2_slot_to_exchange(self.h2, req_id, self.ex)
            http2_slot_release(self.h2, req_id)
            if self.ex.meta[1] == 0 {
                let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex)
            }
            return self.ex.meta[1]
        }
        if req_id >= self.max_streams { return -105 }
        let strm = self.h3_slots[req_id]
        if strm < 0 { return -105 }
        self.h3_slots[req_id] = -1
        http_exchange_reset(self.ex)
        return h3_read_resp_frames(self.h3, strm, clock_ns() + self.timeout_ms * 1000000, self.cts, self.ex)
    }

    fn send_transport_raw(mut self, method: int, eff_path: str, body: u8_buf, off: int, n: int) -> int {
        let tok = http_cts_token(self.cts)
        if self.version == 1 {
            self.ex.meta[14] = off
            self.ex.meta[15] = n
            mut no_ct = self.ex.no_ct
            let rc = http_client_send_core(self.h1_cli, method, eff_path, "", body, self.ex, no_ct, self.cts)
            if rc == 0 { let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex) }
            return rc
        }
        if self.version == 2 {
            let packed = (off << 24) + (n & 16777215)
            let sl = http2_submit_with_hdrs(self.h2, method, eff_path, body, packed, self.ex)
            if sl < 0 { self.ex.meta[1] = sl; return sl }
            return self.await_req_raw(sl)
        }
        return http3_send_tok(self.h3, method, eff_path, body, off, n, self.ex, tok)
    }

    // --- Non-blocking Async Requests (0 allocations on hot path) ---

    pub fn send_async(mut self, method: int, path: str, body: u8_buf, off: int, n: int) -> int {
        if self.is_open_flag == 0 { return -103 }
        let _ch = http_req_clear_headers(self.ex)
        mut eff_path = path
        mut eff_method = method
        mut eff_off = off
        mut eff_n = n
        let has_h = atomic_load(self.fac_h_count) + atomic_load(self.cli_h_count)
        self.ctx_meta[7] = 3
        self.ctx_meta[10] = 0
        self.ctx_meta[11] = 0
        self.ctx_meta[12] = 0
        self.ctx_meta[15] = 0
        self.ctx_meta[16] = method
        self.ctx_meta[17] = self.is_tls_flag
        self.ctx_meta[18] = 0
        self.ctx_meta[19] = 0
        if has_h > 0 {
            let _im = http_init_ctx_meta(self.ctx_meta, 0, off, n)
            mut ctx = HttpContext {
                host: self.origin_host, port: self.origin_port, protocol_version: self.version,
                method: method, raw_path: path, ex: self.ex, meta: self.ctx_meta, path_buf: self.ctx_path_buf
            }
            mut exec_pair = i64_buf(4)
            let sc = self.run_req_pipeline(ctx, exec_pair)
            eff_path = ctx.path()
            eff_method = self.ctx_meta[16]
            if self.ctx_meta[19] != 0 { eff_off = 0; eff_n = 0 }
            if sc != 0 {
                self.ctx_meta[2] = clock_ns() - self.ctx_meta[1]
                let _ur = self.run_resp_pipeline(ctx, exec_pair[0], exec_pair[1])
                let _ch2 = http_req_clear_headers(self.ex)
                self.ctx_meta[12] = 1
                return 9999
            }
            self.ctx_meta[13] = exec_pair[0]
            self.ctx_meta[14] = exec_pair[1]
            self.ctx_meta[15] = eff_method
        }
        let tok = http_cts_token(self.cts)
        if self.version == 1 {
            let _ch2 = http_req_clear_headers(self.ex)
            return http_async_submit_send_tok(self.h1_async, eff_method, eff_path, body, eff_off, eff_n, tok)
        }
        if self.version == 2 {
            let packed = (eff_off << 24) + (eff_n & 16777215)
            let sl = http2_submit_with_hdrs(self.h2, eff_method, eff_path, body, packed, self.ex)
            let _ch2 = http_req_clear_headers(self.ex)
            return sl
        }
        mut slot = -1
        mut i = 0
        while i < self.max_streams {
            if self.h3_slots[i] < 0 { slot = i; break }
            i += 1
        }
        if slot < 0 { let _ch2 = http_req_clear_headers(self.ex); return -109 }
        let packed = (eff_off << 24) + (eff_n & 16777215)
        let strm = h3_open_async_stream(self.h3, eff_method, eff_path, body, packed, self.ex, self.cts)
        let _ch2 = http_req_clear_headers(self.ex)
        if strm < 0 { return strm }
        self.h3_slots[slot] = strm
        return slot
    }

    pub fn get_async(mut self, path: str) -> int {
        return self.send_async(1, path, self.post_buf, 0, 0)
    }

    pub fn post_bytes_async(mut self, path: str, body: u8_buf, off: int, n: int) -> int {
        return self.send_async(2, path, body, off, n)
    }

    pub fn post_async(mut self, path: str, body: str) -> int {
        let bl = len(body)
        if bl > len(self.post_buf) { return -106 }
        if bl > 0 { let _w = u8_write_str(self.post_buf, 0, body) }
        return self.send_async(2, path, self.post_buf, 0, bl)
    }

    pub fn await_req(mut self, req_id: int) -> int {
        if self.is_open_flag == 0 { return -103 }
        if req_id == 9999 && self.ctx_meta[12] != 0 {
            self.ctx_meta[12] = 0
            return self.ctx_meta[3]
        }
        let rc = self.await_req_raw(req_id)
        if self.ctx_meta[15] != 0 {
            let m = self.ctx_meta[15]
            self.ctx_meta[15] = 0
            self.ctx_meta[3] = rc
            self.ctx_meta[2] = clock_ns() - self.ctx_meta[1]
            mut ctx = HttpContext {
                host: self.origin_host, port: self.origin_port, protocol_version: self.version,
                method: m, raw_path: "", ex: self.ex, meta: self.ctx_meta, path_buf: self.ctx_path_buf
            }
            let _ur = self.run_resp_pipeline(ctx, self.ctx_meta[13], self.ctx_meta[14])
            return self.ctx_meta[3]
        }
        return rc
    }

    pub fn await_any(mut self) -> int {
        if self.is_open_flag == 0 { return -1 }
        if self.ctx_meta[12] != 0 {
            self.ctx_meta[12] = 0
            return 9999
        }
        mut id = -1
        if self.version == 1 {
            id = http_async_await_any_into(self.h1_async, self.ex)
            if id >= 0 { let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex) }
        } else if self.version == 2 {
            id = http2_await_any_into(self.h2, self.timeout_ms, self.ex)
            if id >= 0 { let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex) }
        } else {
            mut i = 0
            while i < self.max_streams {
                let strm = self.h3_slots[i]
                if strm >= 0 {
                    self.h3_slots[i] = -1
                    http_exchange_reset(self.ex)
                    let _rc = h3_read_resp_frames(self.h3, strm, clock_ns() + self.timeout_ms * 1000000, self.cts, self.ex)
                    id = i
                    break
                }
                i += 1
            }
        }
        if id >= 0 && self.ctx_meta[15] != 0 {
            let m = self.ctx_meta[15]
            self.ctx_meta[15] = 0
            self.ctx_meta[3] = self.ex.meta[1]
            self.ctx_meta[2] = clock_ns() - self.ctx_meta[1]
            mut ctx = HttpContext {
                host: self.origin_host, port: self.origin_port, protocol_version: self.version,
                method: m, raw_path: "", ex: self.ex, meta: self.ctx_meta, path_buf: self.ctx_path_buf
            }
            let _ur = self.run_resp_pipeline(ctx, self.ctx_meta[13], self.ctx_meta[14])
        }
        return id
    }

    // --- Direct Non-Blocking Fiber Requests (0 allocations) ---

    pub fn send(mut self, method: int, path: str, body: u8_buf, off: int, n: int) -> int {
        if self.is_open_flag == 0 {
            self.ex.meta[1] = -103
            return -103
        }
        let has_h = atomic_load(self.fac_h_count) + atomic_load(self.cli_h_count)
        if has_h == 0 {
            let _ch = http_req_clear_headers(self.ex)
            return self.send_transport_raw(method, path, body, off, n)
        }
        mut attempt = 0
        self.ctx_meta[7] = 3
        self.ctx_meta[10] = 0
        self.ctx_meta[11] = 0
        self.ctx_meta[16] = method
        self.ctx_meta[17] = self.is_tls_flag
        self.ctx_meta[18] = 0
        self.ctx_meta[19] = 0
        while 1 {
            let _ch = http_req_clear_headers(self.ex)
            mut eff_off = off
            mut eff_n = n
            if self.ctx_meta[19] != 0 {
                eff_off = 0
                eff_n = 0
            }
            let _im = http_init_ctx_meta(self.ctx_meta, attempt, eff_off, eff_n)
            mut ctx = HttpContext {
                host: self.origin_host, port: self.origin_port, protocol_version: self.version,
                method: self.ctx_meta[16], raw_path: path, ex: self.ex, meta: self.ctx_meta, path_buf: self.ctx_path_buf
            }
            mut exec_pair = i64_buf(4)
            let sc = self.run_req_pipeline(ctx, exec_pair)
            if sc == 0 {
                let eff_path = ctx.path()
                let send_m = self.ctx_meta[16]
                mut send_off = eff_off
                mut send_n = eff_n
                if self.ctx_meta[19] != 0 {
                    send_off = 0
                    send_n = 0
                }
                let rc = self.send_transport_raw(send_m, eff_path, body, send_off, send_n)
                self.ctx_meta[3] = rc
            }
            self.ctx_meta[2] = clock_ns() - self.ctx_meta[1]
            let _ur = self.run_resp_pipeline(ctx, exec_pair[0], exec_pair[1])
            let _ch2 = http_req_clear_headers(self.ex)
            if self.ctx_meta[5] != 0 && attempt < self.ctx_meta[7] {
                if self.ctx_meta[6] > 0 { io_sleep(self.ctx_meta[6]) }
                attempt += 1
            } else {
                return self.ctx_meta[3]
            }
        }
        return self.ctx_meta[3]
    }

    pub fn get(mut self, path: str) -> int {
        return self.send(1, path, self.post_buf, 0, 0)
    }

    pub fn head(mut self, path: str) -> int {
        return self.send(5, path, self.post_buf, 0, 0)
    }

    pub fn delete(mut self, path: str) -> int {
        return self.send(4, path, self.post_buf, 0, 0)
    }

    pub fn post_bytes(mut self, path: str, body: u8_buf, off: int, n: int) -> int {
        return self.send(2, path, body, off, n)
    }

    pub fn put_bytes(mut self, path: str, body: u8_buf, off: int, n: int) -> int {
        return self.send(3, path, body, off, n)
    }

    pub fn post(mut self, path: str, body: str) -> int {
        let bl = len(body)
        if bl > len(self.post_buf) { return -106 }
        if bl > 0 { let _w = u8_write_str(self.post_buf, 0, body) }
        return self.send(2, path, self.post_buf, 0, bl)
    }

    pub fn put(mut self, path: str, body: str) -> int {
        let bl = len(body)
        if bl > len(self.post_buf) { return -106 }
        if bl > 0 { let _w = u8_write_str(self.post_buf, 0, body) }
        return self.send(3, path, self.post_buf, 0, bl)
    }

    // --- Parallel Multiplexed Batch (HttpAsyncPool / HTTP/2 / HTTP/3) ---

    pub fn batch_get(
        mut self,
        mut paths_buf: u8_buf,
        mut path_offs: i64_buf,
        mut path_lens: i64_buf,
        count: int,
        mut out_meta: i64_buf,
        mut out_bodies: u8_buf
    ) -> int {
        if self.is_open_flag == 0 || count <= 0 { return 0 }
        let tok = http_cts_token(self.cts)
        if self.version == 2 {
            return http2_batch_get_tok(self.h2, paths_buf, path_offs, path_lens, count, tok, out_meta, out_bodies)
        }
        if self.version == 3 {
            return http3_batch_get_tok(self.h3, paths_buf, path_offs, path_lens, count, tok, out_meta, out_bodies)
        }
        return http_async_batch_get_ex_tok(self.h1_async, paths_buf, path_offs, path_lens, count, tok, out_meta, out_bodies)
    }

    // --- Zero-Alloc Chunked Streaming (HTTP/1.1, HTTP/2, HTTP/3) ---

    pub fn stream_close(mut self) -> int {
        let p = self.stream_st[14]
        if p == 0 { return 0 }
        if p == 1 {
            self.stream_st[14] = 0
            return http_stream_close_core(self.h1_cli, self.ex, self.cts, self.stream_st)
        }
        if p == 2 {
            if self.stream_st[5] == 0 && self.stream_st[1] >= 0 {
                let _cs = http2_cancel_stream(self.h2, self.stream_st[1])
                http2_slot_release(self.h2, self.stream_st[1])
            }
            self.stream_st[14] = 0
            self.stream_st[1] = -1
            return 0
        }
        return h3_stream_close_core(self.h3, self.stream_st)
    }

    pub fn stream_send(mut self, method: int, path: str, body: u8_buf, off: int, n: int) -> int {
        if self.is_open_flag == 0 { return -103 }
        if self.stream_st[14] != 0 { let _sc = self.stream_close() }
        let _ch = http_req_clear_headers(self.ex)
        mut eff_path = path
        mut eff_method = method
        mut eff_off = off
        mut eff_n = n
        let has_h = atomic_load(self.fac_h_count) + atomic_load(self.cli_h_count)
        self.ctx_meta[7] = 3
        self.ctx_meta[10] = 0
        self.ctx_meta[11] = 0
        self.ctx_meta[16] = method
        self.ctx_meta[17] = self.is_tls_flag
        self.ctx_meta[18] = 0
        self.ctx_meta[19] = 0
        if has_h > 0 {
            let _im = http_init_ctx_meta(self.ctx_meta, 0, off, n)
            mut ctx = HttpContext {
                host: self.origin_host, port: self.origin_port, protocol_version: self.version,
                method: method, raw_path: path, ex: self.ex, meta: self.ctx_meta, path_buf: self.ctx_path_buf
            }
            mut exec_pair = i64_buf(4)
            let sc = self.run_req_pipeline(ctx, exec_pair)
            eff_path = ctx.path()
            eff_method = self.ctx_meta[16]
            if self.ctx_meta[19] != 0 { eff_off = 0; eff_n = 0 }
            if sc != 0 {
                let _ch2 = http_req_clear_headers(self.ex)
                return self.ctx_meta[3]
            }
        }
        let packed = (eff_off << 24) + (eff_n & 16777215)
        if self.version == 1 {
            let rc = http_stream_open_core(self.h1_cli, eff_method, eff_path, body, packed, self.ex, self.cts, self.stream_st)
            let _ch2 = http_req_clear_headers(self.ex)
            if rc == 0 {
                self.stream_st[14] = 1
                let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex)
            }
            return rc
        }
        if self.version == 2 {
            let sl = http2_submit_with_hdrs(self.h2, eff_method, eff_path, body, packed, self.ex)
            let _ch2 = http_req_clear_headers(self.ex)
            if sl < 0 { self.ex.meta[1] = sl; return sl }
            self.stream_st[1] = sl
            self.stream_st[2] = 0
            self.stream_st[3] = 0
            self.stream_st[4] = 0
            self.stream_st[5] = 0
            self.stream_st[12] = 0
            self.stream_st[14] = 2
            return 0
        }
        let rc3 = h3_stream_open_core(self.h3, eff_method, eff_path, body, packed, self.ex, self.cts, self.stream_st)
        let _ch2 = http_req_clear_headers(self.ex)
        return rc3
    }

    pub fn stream_get(mut self, path: str) -> int {
        return self.stream_send(1, path, self.post_buf, 0, 0)
    }

    pub fn stream_read(mut self, mut dst: u8_buf, off: int, max_len: int) -> int {
        let p = self.stream_st[14]
        if p == 0 { return -105 }
        if p == 1 {
            return http_stream_read_core(self.ex, self.cts, self.stream_st, dst, off, max_len)
        }
        if p == 2 {
            if self.stream_st[5] == 0 {
                let sl = self.stream_st[1]
                let tok = http_cts_token(self.cts)
                let rc = http2_await_tok(self.h2, sl, self.timeout_ms, tok)
                if rc == -110 || rc == -104 {
                    self.stream_st[5] = 1
                    self.stream_st[7] = rc
                    if rc == -104 { let _cs = http2_cancel_stream(self.h2, sl) }
                    http2_slot_release(self.h2, sl)
                    return rc
                }
                let _cp = http2_slot_to_exchange(self.h2, sl, self.ex)
                http2_slot_release(self.h2, sl)
                if self.ex.meta[1] == 0 {
                    let _as = http_record_alt_svc(self.proto_cache, self.origin_host, self.origin_port, self.ex)
                }
                self.stream_st[5] = 1
                self.stream_st[7] = self.ex.meta[1]
                self.stream_st[4] = self.ex.meta[2]
                self.stream_st[3] = self.ex.meta[3]
                if self.ex.meta[1] != 0 { return self.ex.meta[1] }
            }
            if self.stream_st[7] != 0 { return self.stream_st[7] }
            let cur = self.stream_st[2]
            let rem = self.stream_st[3] - cur
            if rem <= 0 { return 0 }
            mut take = max_len
            if take > rem { take = rem }
            if take > 0 {
                buf_copy(dst, off, self.ex.resp_buf, self.stream_st[4] + cur, take)
                self.stream_st[2] = cur + take
                self.stream_st[12] = self.stream_st[12] + take
            }
            return take
        }
        return h3_stream_read_core(self.ex, self.cts, self.stream_st, dst, off, max_len)
    }

    pub fn stream_total_read(self) -> int { return self.stream_st[12] }

    // --- Response Inspection (zero-copy / string) ---

    pub fn status(self) -> int { return http_resp_status(self.ex) }
    pub fn err(self) -> int { return http_resp_err(self.ex) }
    pub fn cancel_reason(self) -> int { return http_resp_cancel_reason(self.ex) }
    pub fn body_off(self) -> int { return http_resp_body_off(self.ex) }
    pub fn body_len(self) -> int { return http_resp_body_len(self.ex) }
    pub fn body_eq(self, target: str) -> int { return http_resp_body_eq(self.ex, target) }
    pub fn body_copy(self, mut dst: u8_buf, off: int) -> int { return http_resp_body_copy(self.ex, dst, off) }
    pub fn body(self) -> str { return http_resp_body_str(self.ex) }

    pub fn header(mut self, lower_name: str) -> str {
        let idx = http_resp_header_find(self.ex, lower_name)
        if idx < 0 { return "" }
        let vl = self.ex.hdr_vlen[idx]
        if vl <= 0 { return "" }
        return str_from_u8(self.ex.resp_buf, self.ex.hdr_voff[idx], vl)
    }

    pub fn header_eq(mut self, lower_name: str, val: str) -> int {
        let idx = http_resp_header_find(self.ex, lower_name)
        if idx < 0 { return 0 }
        return http_resp_header_val_eq(self.ex, idx, val)
    }

    pub fn close(mut self) -> int {
        let _sc = self.stream_close()
        if self.version == 1 {
            http_async_pool_close(self.h1_async)
        } else if self.version == 2 {
            http2_close(self.h2)
        } else if self.version == 3 {
            mut i = 0
            while i < self.max_streams {
                if self.h3_slots[i] >= 0 {
                    io_quic_close(self.h3_slots[i])
                    self.h3_slots[i] = -1
                }
                i += 1
            }
            http3_close(self.h3)
        }
        self.is_open_flag = 0
        return 0
    }
}
