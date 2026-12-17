// Comprehensive live-loopback tests for http (must run with --io --threads 4).
// Returns 0 on success, non-zero unique error code on failure.

fn tst_write_crlf(mut b: u8_buf, p: int) -> int {
    b[p] = 13; b[p + 1] = 10
    return p + 2
}

fn tst_send_all(fd: int, b: u8_buf, off: int, n: int) -> int {
    mut s = 0
    while s < n {
        let wn = io_net_write(fd, b, off + s, n - s, 3000)
        if wn <= 0 { return -1 }
        s += wn
    }
    return s
}

// Reads one complete HTTP/1.1 request (headers + optional Content-Length body) from fd.
// Returns total bytes read, 0 on clean EOF, or < 0 on error.
// Writes meta_out[0] = hdr_end, meta_out[1] = body_len.
fn tst_read_one_req(fd: int, mut buf: u8_buf, cap: int, mut meta_out: i64_buf) -> int {
    mut tot = 0
    mut hdr_end = -1
    while hdr_end < 0 {
        if tot >= cap { return -1 }
        let nr = io_net_read(fd, buf, tot, cap - tot, 3000)
        if nr < 0 { return -1 }
        if nr == 0 {
            if tot == 0 { return 0 }
            return -1
        }
        mut sf = tot - 3
        if sf < 0 { sf = 0 }
        tot += nr
        hdr_end = http_find_crlfcrlf(buf, sf, tot)
    }
    // Find Content-Length if any
    mut cl = 0
    let first_nl = http_find_crlf(buf, 0, hdr_end)
    mut p = first_nl + 2
    mut tmp = u8_buf(64)
    while first_nl >= 0 && p < hdr_end {
        mut nl = http_find_crlf(buf, p, hdr_end)
        if nl < 0 { nl = hdr_end }
        let col = u8_find_byte(buf, p, nl, 58)
        if col > p {
            if http_ascii_eq_ci_buf(buf, p, col - p, tmp, "content-length") != 0 {
                mut v0 = col + 1
                while v0 < nl && buf[v0] == 32 { v0 += 1 }
                let parsed = http_parse_uint(buf, v0, nl - v0)
                if parsed >= 0 { cl = parsed }
            }
        }
        p = nl + 2
    }
    let bstart = hdr_end + 4
    while tot < bstart + cl {
        let nr = io_net_read(fd, buf, tot, cap - tot, 3000)
        if nr <= 0 { return -1 }
        tot += nr
    }
    meta_out[0] = hdr_end
    meta_out[1] = cl
    return tot
}

// Generic keep-alive echo/counter connection handler
fn srv_ka_conn(fd: int, m_cnt: Mutex<i64_buf>) -> int {
    m_cnt.lock(c => { c[3] = c[3] + 1; 0 })
    mut rbuf = u8_buf(4096)
    mut wbuf = u8_buf(512)
    mut meta = i64_buf(4)
    mut b = u8_buf(64)
    mut handled = 0
    while 1 {
        let rn = tst_read_one_req(fd, rbuf, 4096, meta)
        if rn <= 0 { break }
        handled += 1
        let req_id = m_cnt.lock(c => { let v = c[0]; c[0] = v + 1; v })
        let blen = u8_write_int(b, 0, req_id + 100)

        mut p = u8_write_str(wbuf, 0, "HTTP/1.1 200 OK")
        p = tst_write_crlf(wbuf, p)
        p += u8_write_str(wbuf, p, "Connection: keep-alive")
        p = tst_write_crlf(wbuf, p)
        p += u8_write_str(wbuf, p, "Content-Length: ")
        p += u8_write_int(wbuf, p, blen)
        p = tst_write_crlf(wbuf, p)
        p = tst_write_crlf(wbuf, p)
        buf_copy(wbuf, p, b, 0, blen)
        p += blen
        if tst_send_all(fd, wbuf, 0, p) < 0 { break }
    }
    io_close(fd)
    m_cnt.lock(c => { c[3] = c[3] - 1; 0 })
    return handled
}

fn srv_accept_n_ka(srv: int, n_accepts: int, m_cnt: Mutex<i64_buf>) -> int {
    mut i = 0
    while i < n_accepts {
        let c = io_net_accept(srv, 5000)
        if c < 0 { return -1 }
        m_cnt.lock(cnt => { cnt[1] = cnt[1] + 1; 0 })
        let h = spawn srv_ka_conn(c, m_cnt)
        let _r = await h
        i += 1
    }
    return 0
}

fn test_keep_alive_reuse() -> int {
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 101 }
    let port = io_socket(srv, 1)

    mut raw_cnt = i64_buf(4) // [0]=reqs, [1]=accepts, [2]=stop, [3]=active
    let m_cnt = mutex(raw_cnt)
    let sa = spawn srv_accept_n_ka(srv, 1, m_cnt)

    mut fac = http_factory_new(16, 16)
    let cli = http_factory_create_client(fac, http_config_default("127.0.0.1", port))
    mut ex = http_exchange_new(4096, 8192, 32)

    mut i = 0
    while i < 50 {
        let rc = http_client_get(cli, "/ping", ex)
        if rc != 0 || http_resp_status(ex) != 200 { io_close(srv); return 102 }
        if i > 0 && http_resp_was_reused(ex) != 1 { io_close(srv); return 103 }
        i += 1
    }

    mut st = i64_buf(16)
    http_factory_stats(fac, st)
    // st[0]=reqs(50), st[1]=dials(1), st[2]=reuses(49)
    if st[0] != 50 || st[1] != 1 || st[2] != 49 { io_close(srv); return 104 }

    http_factory_close(fac)
    let _sa = await sa
    io_close(srv)
    let r_tot = m_cnt.lock(c => c[0])
    let a_tot = m_cnt.lock(c => c[1])
    if r_tot != 50 || a_tot != 1 { return 105 }
    return 0
}

// Server handling: (1) chunked GET split across writes, (2) POST body echo + custom header, (3) 204 DELETE
fn srv_proto_conn(fd: int) -> int {
    mut rbuf = u8_buf(4096)
    mut wbuf = u8_buf(512)
    mut meta = i64_buf(4)

    // Req 1: Transfer-Encoding: chunked in 2 fragments!
    if tst_read_one_req(fd, rbuf, 4096, meta) <= 0 { io_close(fd); return -1 }
    mut p = u8_write_str(wbuf, 0, "HTTP/1.1 200 OK")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "Transfer-Encoding: chunked")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "X-Request-Id: abc-123")
    p = tst_write_crlf(wbuf, p)
    p = tst_write_crlf(wbuf, p)
    // Chunk 1: "hello " (6 = 0x6)
    p += u8_write_str(wbuf, p, "6;ext=1")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "hello ")
    p = tst_write_crlf(wbuf, p)
    if tst_send_all(fd, wbuf, 0, p) < 0 { io_close(fd); return -2 }

    io_sleep(5)
    mut p2 = u8_write_str(wbuf, 0, "5")
    p2 = tst_write_crlf(wbuf, p2)
    p2 += u8_write_str(wbuf, p2, "world")
    p2 = tst_write_crlf(wbuf, p2)
    p2 += u8_write_str(wbuf, p2, "0")
    p2 = tst_write_crlf(wbuf, p2)
    p2 = tst_write_crlf(wbuf, p2)
    if tst_send_all(fd, wbuf, 0, p2) < 0 { io_close(fd); return -3 }

    // Req 2: POST echo body len
    if tst_read_one_req(fd, rbuf, 4096, meta) <= 0 { io_close(fd); return -4 }
    let cl = meta[1]
    mut b = u8_buf(32)
    let bl = u8_write_int(b, 0, cl)
    p = u8_write_str(wbuf, 0, "HTTP/1.1 201 Created")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "Content-Length: ")
    p += u8_write_int(wbuf, p, bl)
    p = tst_write_crlf(wbuf, p)
    p = tst_write_crlf(wbuf, p)
    buf_copy(wbuf, p, b, 0, bl)
    p += bl
    if tst_send_all(fd, wbuf, 0, p) < 0 { io_close(fd); return -5 }

    // Req 3: 204 No Content
    if tst_read_one_req(fd, rbuf, 4096, meta) <= 0 { io_close(fd); return -6 }
    p = u8_write_str(wbuf, 0, "HTTP/1.1 204 No Content")
    p = tst_write_crlf(wbuf, p)
    p = tst_write_crlf(wbuf, p)
    if tst_send_all(fd, wbuf, 0, p) < 0 { io_close(fd); return -7 }

    io_close(fd)
    return 0
}

fn srv_accept_one_proto(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    return srv_proto_conn(c)
}

fn test_chunked_headers_post_204() -> int {
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 201 }
    let port = io_socket(srv, 1)
    let stask = spawn srv_accept_one_proto(srv)

    mut fac = http_factory_new(8, 8)
    let cli = http_factory_create_client(fac, http_config_default("127.0.0.1", port))
    mut ex = http_exchange_new(4096, 8192, 32)
    http_req_add_header(ex, "X-Trace", "trace-99")

    // 1. Chunked GET
    if http_client_get(cli, "/chunked", ex) != 0 { return 202 }
    if http_resp_status(ex) != 200 { return 203 }
    if http_resp_body_eq(ex, "hello world") == 0 { return 204 }
    let hidx = http_resp_header_find(ex, "x-request-id")
    if hidx < 0 || http_resp_header_val_eq(ex, hidx, "abc-123") == 0 { return 205 }

    // 2. POST JSON bytes on SAME keep-alive connection
    mut payload = u8_buf(32)
    payload[0] = 123; payload[1] = 34
    mut plen = 2 + u8_write_str(payload, 2, "hello")
    payload[plen] = 34; plen += 1
    plen += u8_write_str(payload, plen, ":12345}")
    if http_client_post_bytes(cli, "/post", "application/json", payload, 0, plen, ex) != 0 { return 206 }
    if http_resp_status(ex) != 201 || http_resp_was_reused(ex) != 1 { return 207 }
    if http_resp_body_eq(ex, "15") == 0 { return 208 }

    // 3. 204 No Content DELETE on SAME keep-alive connection
    if http_client_delete(cli, "/item/1", ex) != 0 { return 209 }
    if http_resp_status(ex) != 204 || http_resp_body_len(ex) != 0 || http_resp_was_reused(ex) != 1 { return 210 }

    http_factory_close(fac)
    if (await stask) != 0 { return 211 }
    io_close(srv)
    return 0
}

fn srv_accept_sequential_2(srv: int) -> int {
    mut raw = i64_buf(4)
    let m_cnt = mutex(raw)
    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { return -1 }
    let h1 = spawn srv_ka_conn(c1, m_cnt)
    let c2 = io_net_accept(srv, 5000)
    if c2 < 0 { return -2 }
    let h2 = spawn srv_ka_conn(c2, m_cnt)
    let _w1 = await h1
    let _w2 = await h2
    return 0
}

fn test_lifetime_and_idle_eviction() -> int {
    // Part A: PooledConnectionLifetime (DNS refresh rotation)
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 301 }
    let port = io_socket(srv, 1)
    let st1 = spawn srv_accept_sequential_2(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.conn_lifetime_ms = 30
    cfg.conn_idle_timeout_ms = 5000
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    if http_client_get(cli, "/a", ex) != 0 || http_resp_status(ex) != 200 { return 302 }
    io_sleep(45)
    if http_client_get(cli, "/b", ex) != 0 || http_resp_status(ex) != 200 { return 303 }
    if http_resp_was_reused(ex) != 0 { return 304 }

    mut stats = i64_buf(16)
    http_factory_stats(fac, stats)
    // stats[1]=dials(2), stats[3]=evict_lifetime(>=1)
    if stats[1] != 2 || stats[3] < 1 { return 305 }
    http_factory_close(fac)
    if (await st1) != 0 { return 306 }
    io_close(srv)

    // Part B: PooledConnectionIdleTimeout + explicit reaper
    let srv2 = io_listen("127.0.0.1", 0, 16)
    if srv2 < 0 { return 307 }
    let port2 = io_socket(srv2, 1)
    let st2 = spawn srv_accept_sequential_2(srv2)

    mut fac2 = http_factory_new(8, 8)
    mut cfg2 = http_config_default("127.0.0.1", port2)
    cfg2.conn_lifetime_ms = 60000
    cfg2.conn_idle_timeout_ms = 30
    let cli2 = http_factory_create_client(fac2, cfg2)

    if http_client_get(cli2, "/c", ex) != 0 || http_resp_status(ex) != 200 { return 308 }
    io_sleep(45)
    if http_client_get(cli2, "/d", ex) != 0 || http_resp_status(ex) != 200 { return 309 }
    http_factory_stats(fac2, stats)
    if stats[1] != 2 || stats[4] < 1 { return 310 }

    http_factory_close(fac2)
    if (await st2) != 0 { return 311 }
    io_close(srv2)
    return 0
}

fn srv_stale_then_good(srv: int) -> int {
    mut rbuf = u8_buf(2048)
    mut wbuf = u8_buf(256)
    mut meta = i64_buf(4)

    // Conn 1: promise keep-alive, send 1 response, wait until client pools it, then CLOSE behind client's back!
    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { return -1 }
    if tst_read_one_req(c1, rbuf, 2048, meta) <= 0 { io_close(c1); return -2 }
    mut p = u8_write_str(wbuf, 0, "HTTP/1.1 200 OK")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "Connection: keep-alive")
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "Content-Length: 2")
    p = tst_write_crlf(wbuf, p)
    p = tst_write_crlf(wbuf, p)
    p += u8_write_str(wbuf, p, "ok")
    tst_send_all(c1, wbuf, 0, p)
    io_close(c1)

    // Conn 2: serve the stale-retry request cleanly
    let c2 = io_net_accept(srv, 5000)
    if c2 < 0 { return -3 }
    if tst_read_one_req(c2, rbuf, 2048, meta) <= 0 { io_close(c2); return -4 }
    tst_send_all(c2, wbuf, 0, p)
    io_close(c2)
    return 0
}

fn test_stale_keepalive_retry() -> int {
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 401 }
    let port = io_socket(srv, 1)
    let st = spawn srv_stale_then_good(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_retries = 0 // Verify stale keep-alive retry succeeds EVEN with max_retries == 0!
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    if http_client_get(cli, "/1", ex) != 0 || http_resp_body_eq(ex, "ok") == 0 { return 402 }
    io_sleep(15)
    if http_client_get(cli, "/2", ex) != 0 || http_resp_body_eq(ex, "ok") == 0 { return 403 }

    mut stats = i64_buf(16)
    http_factory_stats(fac, stats)
    // stats[1]=dials(2), stats[5]=evict_dead or stats[6]=stale_retries (>= 1 either way!)
    if stats[1] != 2 || (stats[5] + stats[6]) < 1 { return 404 }

    http_factory_close(fac)
    if (await st) != 0 { return 405 }
    io_close(srv)
    return 0
}

fn srv_503_sequence(srv: int, fail_count: int) -> int {
    mut rbuf = u8_buf(2048)
    mut wbuf = u8_buf(256)
    mut meta = i64_buf(4)
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut i = 0
    while 1 {
        if tst_read_one_req(c, rbuf, 2048, meta) <= 0 { break }
        mut p = 0
        if i < fail_count {
            p = u8_write_str(wbuf, 0, "HTTP/1.1 503 Unavailable")
            p = tst_write_crlf(wbuf, p)
            p += u8_write_str(wbuf, p, "Content-Length: 4")
            p = tst_write_crlf(wbuf, p)
            p = tst_write_crlf(wbuf, p)
            p += u8_write_str(wbuf, p, "busy")
        } else {
            p = u8_write_str(wbuf, 0, "HTTP/1.1 200 OK")
            p = tst_write_crlf(wbuf, p)
            p += u8_write_str(wbuf, p, "Content-Length: 2")
            p = tst_write_crlf(wbuf, p)
            p = tst_write_crlf(wbuf, p)
            p += u8_write_str(wbuf, p, "ok")
        }
        tst_send_all(c, wbuf, 0, p)
        i += 1
    }
    io_close(c)
    return 0
}

fn test_retries_and_circuit_breaker() -> int {
    // Part A: 503 x 2 -> 200 OK via backoff retries
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 501 }
    let port = io_socket(srv, 1)
    let s1 = spawn srv_503_sequence(srv, 2)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_retries = 3
    cfg.retry_base_ms = 5
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    if http_client_get(cli, "/retry", ex) != 0 { return 502 }
    if http_resp_status(ex) != 200 || http_resp_attempts(ex) != 3 || http_resp_body_eq(ex, "ok") == 0 { return 503 }

    mut stats = i64_buf(16)
    http_factory_stats(fac, stats)
    if stats[7] != 2 { return 504 }
    http_factory_close(fac)
    let _w1 = await s1
    io_close(srv)

    // Part B: Circuit Breaker Closed -> Open -> Half-Open -> Closed
    let srv2 = io_listen("127.0.0.1", 0, 16)
    if srv2 < 0 { return 505 }
    let port2 = io_socket(srv2, 1)
    let s2 = spawn srv_503_sequence(srv2, 2)

    mut fac2 = http_factory_new(8, 8)
    mut cfg2 = http_config_default("127.0.0.1", port2)
    cfg2.max_retries = 0
    cfg2.cb_failure_threshold = 2
    cfg2.cb_break_ms = 40
    let cli2 = http_factory_create_client(fac2, cfg2)

    // 2 failures trip circuit open
    let _r1 = http_client_get(cli2, "/cb", ex)
    if http_resp_status(ex) != 503 { return 506 }
    let _r2 = http_client_get(cli2, "/cb", ex)
    if http_resp_status(ex) != 503 { return 507 }

    // 3rd call must be rejected immediately by Circuit Breaker without hitting server
    if http_client_get(cli2, "/cb", ex) != http_err_circuit_open() { return 508 }

    // Wait past cb_break_ms -> Half-Open probe succeeds (200) -> Closed!
    io_sleep(55)
    if http_client_get(cli2, "/cb", ex) != 0 || http_resp_status(ex) != 200 { return 509 }
    http_factory_stats(fac2, stats)
    if stats[8] != 1 { return 510 }

    http_factory_close(fac2)
    let _w2 = await s2
    io_close(srv2)
    return 0
}

fn conc_worker(cli: HttpClient, reqs: int) -> int {
    mut ex = http_exchange_new(2048, 4096, 16)
    mut i = 0
    while i < reqs {
        let rc = http_client_get(cli, "/fast", ex)
        if rc != 0 || http_resp_status(ex) != 200 { return -1 }
        i += 1
    }
    return reqs
}

fn srv_accept_until_stop(srv: int, m_cnt: Mutex<i64_buf>) -> int {
    mut empty_polls = 0
    while m_cnt.lock(c => c[2]) == 0 {
        let c = io_net_accept(srv, 30)
        if c >= 0 {
            m_cnt.lock(cnt => { cnt[1] = cnt[1] + 1; 0 })
            let _h = spawn srv_ka_conn(c, m_cnt)
            empty_polls = 0
        } else {
            empty_polls += 1
            if empty_polls > 200 { break }
        }
    }
    while m_cnt.lock(c => c[3]) > 0 {
        io_sleep(2)
    }
    return 0
}

fn test_concurrent_factory_pool() -> int {
    let srv = io_listen("127.0.0.1", 0, 32)
    if srv < 0 { return 601 }
    let port = io_socket(srv, 1)
    mut raw_cnt = i64_buf(4) // [0]=reqs, [1]=accepts, [2]=stop, [3]=active
    let m_cnt = mutex(raw_cnt)

    mut fac = http_factory_new(16, 16)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_conns_per_server = 4
    let cli = http_factory_create_client(fac, cfg)

    let srv_t = spawn srv_accept_until_stop(srv, m_cnt)
    let w0 = spawn conc_worker(cli, 25)
    let w1 = spawn conc_worker(cli, 25)
    let w2 = spawn conc_worker(cli, 25)
    let w3 = spawn conc_worker(cli, 25)

    let tot = (await w0) + (await w1) + (await w2) + (await w3)
    http_factory_close(fac)
    m_cnt.lock(c => { c[2] = 1; 0 })
    let _sw = await srv_t
    io_close(srv)

    if tot != 100 { return 602 }
    mut stats = i64_buf(16)
    http_factory_stats(fac, stats)
    // stats[0]=100 reqs, stats[1]<=4 dials, stats[2]>=96 reuses!
    if stats[0] != 100 || stats[1] > 4 || stats[2] < 96 { return 603 }
    let r_tot = m_cnt.lock(c => c[0])
    if r_tot != 100 { return 604 }
    return 0
}

// ---------- Suite 7: CancelToken in-flight, backoff cancel, byte budget ----------
fn tst_send_simple_resp(fd: int, status_line: str, hdrs: str, body: str) -> int {
    mut b = u8_buf(512)
    mut p = u8_write_str(b, 0, status_line)
    p = tst_write_crlf(b, p)
    if len(hdrs) > 0 {
        p += u8_write_str(b, p, hdrs)
        p = tst_write_crlf(b, p)
    }
    p += u8_write_str(b, p, "Connection: keep-alive")
    p = tst_write_crlf(b, p)
    p += u8_write_str(b, p, "Content-Length: ")
    p += u8_write_int(b, p, len(body))
    p = tst_write_crlf(b, p)
    p = tst_write_crlf(b, p)
    if len(body) > 0 { p += u8_write_str(b, p, body) }
    return tst_send_all(fd, b, 0, p)
}

fn srv_ct_suite(srv: int, mode: int) -> int {
    // mode 0: accept conn1 (hang 300ms on req1 then close), accept conn2 (fast 200 OK)
    // mode 1: return 503 on req1 then close
    // mode 2: return 200 OK with 24-byte body
    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    if tst_read_one_req(c1, rb, 2048, meta) <= 0 { io_close(c1); return -2 }

    if mode == 0 {
        io_sleep(250)
        io_close(c1)
        let c2 = io_net_accept(srv, 5000)
        if c2 < 0 { return -3 }
        if tst_read_one_req(c2, rb, 2048, meta) <= 0 { io_close(c2); return -4 }
        let _s = tst_send_simple_resp(c2, "HTTP/1.1 200 OK", "", "ok")
        io_close(c2)
        return 0
    } else if mode == 1 {
        let _s = tst_send_simple_resp(c1, "HTTP/1.1 503 Service Unavailable", "", "busy")
        io_close(c1)
        return 0
    }
    let _s = tst_send_simple_resp(c1, "HTTP/1.1 200 OK", "", "0123456789abcdef01234567")
    io_close(c1)
    return 0
}

fn cli_get_ct_worker(c: HttpClient, path: str, m_out: Mutex<i64_buf>, mut ct: CancelToken) -> int {
    mut ex = http_exchange_new(2048, 4096, 16)
    let rc = http_client_get_ct(c, path, ex, ct)
    let att = http_resp_attempts(ex)
    m_out.lock(o => { o[0] = rc; o[1] = att; o[2] = http_resp_status(ex); 0 })
    return rc
}

fn test_ct_inflight_and_backoff_cancel() -> int {
    // Part A: in-flight hung server cancelled -> -110, CB not tripped, pool not poisoned
    let srv_a = io_listen("127.0.0.1", 0, 8)
    if srv_a < 0 { return 701 }
    let port_a = io_socket(srv_a, 1)
    let st_a = spawn srv_ct_suite(srv_a, 0)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port_a)
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 1
    cfg.attempt_timeout_ms = 2000
    cfg.total_timeout_ms = 3000
    let cli = http_factory_create_client(fac, cfg)

    mut cts_a = cancel_token(0)
    mut child_a = cancel_child(cts_a, 0)
    let m_a = mutex(i64_buf(4))
    let t_a = spawn cli_get_ct_worker(cli, "/hang", m_a, child_a)
    io_sleep(35)
    cts_a.cancel_trigger()
    let rc_a = await t_a
    if rc_a != -110 { io_close(srv_a); return 702 }

    // Follow-up fast request must succeed (CB was NOT tripped by cancellation, hung socket was closed)
    mut ex = http_exchange_new(2048, 4096, 16)
    let rc_a2 = http_client_get(cli, "/ok", ex)
    if rc_a2 != 0 || http_resp_status(ex) != 200 || http_resp_was_reused(ex) != 0 { io_close(srv_a); return 703 }
    let _sa = await st_a
    io_close(srv_a)

    // Part B: cancel during long retry backoff sleep
    let srv_b = io_listen("127.0.0.1", 0, 8)
    if srv_b < 0 { return 704 }
    let port_b = io_socket(srv_b, 1)
    let st_b = spawn srv_ct_suite(srv_b, 1)

    mut cfg_b = http_config_default("127.0.0.1", port_b)
    cfg_b.max_retries = 3
    cfg_b.retry_base_ms = 800
    cfg_b.retry_backoff_mode = http_backoff_constant()
    cfg_b.retry_jitter_mode = http_jitter_none()
    let cli_b = http_factory_create_client(fac, cfg_b)

    mut cts_b = cancel_token(0)
    mut child_b = cancel_child(cts_b, 0)
    let m_b = mutex(i64_buf(4))
    let t0_b = clock_ns()
    let t_b = spawn cli_get_ct_worker(cli_b, "/503", m_b, child_b)
    io_sleep(45)
    cts_b.cancel_trigger()
    let rc_b = await t_b
    let dt_b = (clock_ns() - t0_b) / 1000000
    let att_b = m_b.lock(o => o[1])
    if rc_b != -110 || att_b != 1 || dt_b >= 300 { io_close(srv_b); return 705 }
    let _sb = await st_b
    io_close(srv_b)

    // Part C: CancelToken byte budget exceeded via cancel_charge
    let srv_c = io_listen("127.0.0.1", 0, 8)
    if srv_c < 0 { return 706 }
    let port_c = io_socket(srv_c, 1)
    let st_c = spawn srv_ct_suite(srv_c, 2)
    mut cfg_c = http_config_default("127.0.0.1", port_c)
    cfg_c.max_retries = 0
    let cli_c = http_factory_create_client(fac, cfg_c)
    mut cts_c = cancel_token(12)
    mut child_c = cancel_child(cts_c, 12)
    let rc_c = http_client_get_ct(cli_c, "/big", ex, child_c)
    if rc_c != -110 { io_close(srv_c); return 707 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[14] < 3 { io_close(srv_c); return 708 }
    let _sc = await st_c
    http_factory_close(fac)
    io_close(srv_c)
    return 0
}

// ---------- Suite 8: Retry-After + Backoff/Jitter strategies ----------
fn srv_retry_after(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -2 }
    if tst_send_simple_resp(c, "HTTP/1.1 429 Too Many Requests", "Retry-After: 0", "slow") < 0 { io_close(c); return -3 }
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -4 }
    if tst_send_simple_resp(c, "HTTP/1.1 200 OK", "", "after-429") < 0 { io_close(c); return -5 }
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -6 }
    if tst_send_simple_resp(c, "HTTP/1.1 429 Too Many Requests", "Retry-After: 2", "stop") < 0 { io_close(c); return -7 }
    io_close(c)
    return 0
}

fn test_retry_after_and_jitter_modes() -> int {
    // Pure delay math checks
    if http_compute_retry_delay_ms(0, 0, 50, 500, 2, 0, 1) != 50 { return 801 }
    if http_compute_retry_delay_ms(1, 0, 50, 500, 2, 0, 1) != 150 { return 802 }
    if http_compute_retry_delay_ms(2, 0, 50, 500, 3, 0, 1) != 400 { return 803 }
    let d_eq = http_compute_retry_delay_ms(2, http_jitter_equal(), 100, 1000, 1, 0, 999)
    if d_eq < 100 || d_eq > 200 { return 804 }
    let d_dec = http_compute_retry_delay_ms(2, http_jitter_decorrelated(), 50, 500, 1, 100, 777)
    if d_dec < 50 || d_dec > 300 { return 805 }

    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 806 }
    let port = io_socket(srv, 1)
    let st = spawn srv_retry_after(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_standard_resilience("127.0.0.1", port)
    cfg.retry_base_ms = 500
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    let t0 = clock_ns()
    let rc = http_client_get(cli, "/ra", ex)
    let dt_ms = (clock_ns() - t0) / 1000000
    // Retry-After: 0 bypasses 500ms retry_base_ms!
    if rc != 0 || http_resp_status(ex) != 200 || http_resp_attempts(ex) != 2 || dt_ms >= 250 { return 807 }
    if http_resp_body_eq(ex, "after-429") == 0 { return 808 }

    // Standalone Retry-After: 2 inspection (max_retries = 0)
    mut cfg2 = http_config_default("127.0.0.1", port)
    cfg2.max_retries = 0
    let cli2 = http_factory_create_client(fac, cfg2)
    let rc2 = http_client_get(cli2, "/ra2", ex)
    if rc2 != 0 || http_resp_status(ex) != 429 || http_resp_retry_after_ms(ex) != 2000 { return 809 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[15] < 1 { return 810 }

    http_factory_close(fac)
    if (await st) != 0 { return 811 }
    io_close(srv)
    return 0
}

// ---------- Suite 9: Sliding-Window Failure-Ratio Circuit Breaker ----------
fn srv_ratio_cb(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    mut step = 0
    while 1 {
        if tst_read_one_req(c, rb, 2048, meta) <= 0 { break }
        step += 1
        if step <= 2 {
            let _s = tst_send_simple_resp(c, "HTTP/1.1 200 OK", "", "ok")
        } else if step <= 4 {
            let _s = tst_send_simple_resp(c, "HTTP/1.1 503 Service Unavailable", "", "bad")
        } else {
            let _s = tst_send_simple_resp(c, "HTTP/1.1 200 OK", "", "recovered")
        }
    }
    io_close(c)
    return 0
}

fn test_sliding_window_ratio_circuit_breaker() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 901 }
    let port = io_socket(srv, 1)
    let st = spawn srv_ratio_cb(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_standard_resilience("127.0.0.1", port)
    cfg.max_retries = 0
    cfg.cb_failure_ratio_pct = 50
    cfg.cb_min_throughput = 4
    cfg.cb_sampling_ms = 10000
    cfg.cb_break_ms = 60
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    // 200, 200, 503, 503 => 2/4 = 50% >= 50%, total=4 >= min_throughput => OPEN!
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 200 { return 902 }
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 200 { return 903 }
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 503 { return 904 }
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 503 { return 905 }

    // 5th must short-circuit immediately with -107!
    if http_client_get(cli, "/r", ex) != -107 { return 906 }

    // Wait past cb_break_ms -> Half-Open probe -> 200 OK -> Closed!
    io_sleep(75)
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 200 || http_resp_body_eq(ex, "recovered") == 0 { return 907 }
    if http_client_get(cli, "/r", ex) != 0 || http_resp_status(ex) != 200 { return 908 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[16] < 1 || stats[8] < 1 { return 909 }

    http_factory_close(fac)
    if (await st) != 0 { return 910 }
    io_close(srv)
    return 0
}

// ---------- Suite 10: Token Bucket Rate Limiter & Bulkhead Concurrency Limiter ----------
fn srv_delay_conn(fd: int, delay_ms: int) -> int {
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    while 1 {
        if tst_read_one_req(fd, rb, 2048, meta) <= 0 { break }
        if delay_ms > 0 { io_sleep(delay_ms) }
        if tst_send_simple_resp(fd, "HTTP/1.1 200 OK", "", "ok") < 0 { break }
    }
    io_close(fd)
    return 0
}

fn srv_delay_accept(srv: int, delay_ms: int, m_stop: Mutex<i64_buf>) -> int {
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let c = io_net_accept(srv, 30)
        if c >= 0 { spawn srv_delay_conn(c, delay_ms) }
    }
    return 0
}

fn bh_slow_worker(c: HttpClient) -> int {
    mut ex = http_exchange_new(2048, 4096, 16)
    return http_client_get(c, "/slow", ex)
}

fn test_rate_limiter_and_bulkhead() -> int {
    // Part A: Token Bucket Rate Limiter (burst=2, 50 rps)
    let srv1 = io_listen("127.0.0.1", 0, 8)
    if srv1 < 0 { return 1001 }
    let port1 = io_socket(srv1, 1)
    let m1 = mutex(i64_buf(2))
    let ac1 = spawn srv_delay_accept(srv1, 0, m1)

    mut fac = http_factory_new(8, 8)
    mut cfg_rl = http_config_default("127.0.0.1", port1)
    cfg_rl.max_retries = 0
    cfg_rl.rate_limit_rps = 50
    cfg_rl.rate_limit_burst = 2
    cfg_rl.rate_limit_wait_ms = 0
    let cli_rl = http_factory_create_client(fac, cfg_rl)
    mut ex = http_exchange_new(2048, 4096, 16)

    if http_client_get(cli_rl, "/rl1", ex) != 0 { m1.lock(s => { s[0] = 1; 0 }); return 1002 }
    if http_client_get(cli_rl, "/rl2", ex) != 0 { m1.lock(s => { s[0] = 1; 0 }); return 1003 }
    if http_client_get(cli_rl, "/rl3", ex) != -111 { m1.lock(s => { s[0] = 1; 0 }); return 1004 }
    io_sleep(30)
    if http_client_get(cli_rl, "/rl4", ex) != 0 { m1.lock(s => { s[0] = 1; 0 }); return 1005 }
    m1.lock(s => { s[0] = 1; 0 })
    let _ac1 = await ac1
    io_close(srv1)

    // Part B: Bulkhead Concurrency Isolation (max_concurrent = 1)
    let srv2 = io_listen("127.0.0.1", 0, 8)
    if srv2 < 0 { return 1006 }
    let port2 = io_socket(srv2, 1)
    let m2 = mutex(i64_buf(2))
    let ac2 = spawn srv_delay_accept(srv2, 90, m2)

    mut cfg_bh = http_config_default("127.0.0.1", port2)
    cfg_bh.max_retries = 0
    cfg_bh.bulkhead_max_concurrent = 1
    let cli_bh = http_factory_create_client(fac, cfg_bh)

    let w1 = spawn bh_slow_worker(cli_bh)
    io_sleep(20)
    if http_client_get(cli_bh, "/bh2", ex) != -112 { m2.lock(s => { s[0] = 1; 0 }); return 1007 }
    if (await w1) != 0 { m2.lock(s => { s[0] = 1; 0 }); return 1008 }
    if http_client_get(cli_bh, "/bh3", ex) != 0 { m2.lock(s => { s[0] = 1; 0 }); return 1009 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[12] < 1 || stats[13] < 1 { m2.lock(s => { s[0] = 1; 0 }); return 1010 }

    m2.lock(s => { s[0] = 1; 0 })
    let _ac2 = await ac2
    http_factory_close(fac)
    io_close(srv2)
    return 0
}

// ---------- Suite 11: Hedged Request Tail-Latency Mitigation ----------
fn srv_hedge_conn(fd: int, is_first: int) -> int {
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    if tst_read_one_req(fd, rb, 2048, meta) <= 0 { io_close(fd); return -1 }
    if is_first != 0 {
        io_sleep(240)
        let _s = tst_send_simple_resp(fd, "HTTP/1.1 200 OK", "", "slow")
    } else {
        io_sleep(5)
        let _s = tst_send_simple_resp(fd, "HTTP/1.1 200 OK", "", "fast-hedge")
    }
    io_close(fd)
    return 0
}

fn srv_hedge_pair(srv: int) -> int {
    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { return -1 }
    let t1 = spawn srv_hedge_conn(c1, 1)
    let c2 = io_net_accept(srv, 5000)
    if c2 < 0 { let _r = await t1; return -2 }
    let t2 = spawn srv_hedge_conn(c2, 0)
    let _r1 = await t1
    let _r2 = await t2
    return 0
}

fn test_hedging_tail_latency() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1101 }
    let port = io_socket(srv, 1)
    let st = spawn srv_hedge_pair(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_standard_resilience("127.0.0.1", port)
    cfg.hedge_delay_ms = 35
    cfg.max_retries = 0
    cfg.attempt_timeout_ms = 2000
    cfg.total_timeout_ms = 2000
    mut cli = http_factory_create_client(fac, cfg)
    mut runner = http_hedge_runner_new(2048, 4096, 16)
    mut ex = http_exchange_new(2048, 4096, 16)
    mut ct = cancel_token(0)

    let t0 = clock_ns()
    let rc = http_client_get_hedged_ct(cli, "/hedge", runner, ex, ct)
    let dt_ms = (clock_ns() - t0) / 1000000
    if rc != 0 || http_resp_status(ex) != 200 { return 1102 }
    if http_resp_body_eq(ex, "fast-hedge") == 0 { return 1103 }
    if http_resp_hedged_win(ex) != 1 || dt_ms >= 180 { return 1104 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[17] < 1 || stats[18] < 1 { return 1105 }

    http_factory_close(fac)
    if (await st) != 0 { return 1106 }
    io_close(srv)
    return 0
}

// ---------- Suite 12: Fallback Client Strategy ----------
fn srv_one_resp(srv: int, status_line: str, body: str) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -2 }
    let _s = tst_send_simple_resp(c, status_line, "", body)
    io_close(c)
    return 0
}

fn test_fallback_client() -> int {
    let srv_p = io_listen("127.0.0.1", 0, 8)
    let srv_f = io_listen("127.0.0.1", 0, 8)
    if srv_p < 0 || srv_f < 0 { return 1201 }
    let port_p = io_socket(srv_p, 1)
    let port_f = io_socket(srv_f, 1)
    let sp = spawn srv_one_resp(srv_p, "HTTP/1.1 503 Service Unavailable", "down")
    let sf = spawn srv_one_resp(srv_f, "HTTP/1.1 200 OK", "backup-ok")

    mut fac = http_factory_new(8, 8)
    mut cfg_p = http_config_default("127.0.0.1", port_p)
    cfg_p.max_retries = 0
    mut cfg_f = http_config_default("127.0.0.1", port_f)
    cfg_f.max_retries = 0
    let cli_p = http_factory_create_client(fac, cfg_p)
    let cli_f = http_factory_create_client(fac, cfg_f)
    mut ex = http_exchange_new(2048, 4096, 16)
    mut ct = cancel_token(0)

    let rc = http_client_get_with_fallback_ct(cli_p, cli_f, "/fb", ex, ct)
    if rc != 0 || http_resp_status(ex) != 200 || http_resp_body_eq(ex, "backup-ok") == 0 { return 1202 }
    if http_resp_fallback_used(ex) != 1 { return 1203 }

    mut stats = i64_buf(20)
    http_factory_stats(fac, stats)
    if stats[19] < 1 { return 1204 }

    // Pre-cancelled ct must NOT invoke fallback!
    mut pre_ct = cancel_token(0)
    pre_ct.cancel_trigger()
    let rc_cancel = http_client_get_with_fallback_ct(cli_p, cli_f, "/fb2", ex, pre_ct)
    if rc_cancel != -110 { return 1205 }

    http_factory_close(fac)
    if (await sp) != 0 || (await sf) != 0 { return 1206 }
    io_close(srv_p)
    io_close(srv_f)
    return 0
}

// ---------- Suite 13: Zero-alloc HttpCts (io_shutdown, link2, causes, TryReset, budgets) ----------
fn srv_cts_suite(srv: int) -> int {
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    mut dummy = u8_buf(8)

    // Conn 1: hang until peer shuts down socket (or max 500ms)
    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { return -1 }
    if tst_read_one_req(c1, rb, 2048, meta) <= 0 { io_close(c1); return -2 }
    mut wait_loops = 0
    while wait_loops < 25 {
        let nr = io_net_read(c1, dummy, 0, 8, 20)
        if nr == 0 || (nr < 0 && nr != -60) { break }
        wait_loops += 1
    }
    io_close(c1)

    // Conn 2: 200 OK ("ok"), then 200 OK (24-byte body), then 503
    let c2 = io_net_accept(srv, 5000)
    if c2 < 0 { return -3 }
    if tst_read_one_req(c2, rb, 2048, meta) <= 0 { io_close(c2); return -4 }
    let _s1 = tst_send_simple_resp(c2, "HTTP/1.1 200 OK", "", "ok")
    if tst_read_one_req(c2, rb, 2048, meta) <= 0 { io_close(c2); return -5 }
    let _s2 = tst_send_simple_resp(c2, "HTTP/1.1 200 OK", "", "0123456789abcdef01234567")
    io_close(c2)

    // Conn 3: 503 after byte-budget abort closed Conn 2 cleanly
    let c3 = io_net_accept(srv, 5000)
    if c3 < 0 { return -6 }
    if tst_read_one_req(c3, rb, 2048, meta) <= 0 { io_close(c3); return -7 }
    let _s3 = tst_send_simple_resp(c3, "HTTP/1.1 503 Service Unavailable", "", "busy")
    io_close(c3)
    return 0
}

fn cli_get_tok_worker(c: HttpClient, path: str, tok: HttpToken, m_out: Mutex<i64_buf>) -> int {
    mut ex = http_exchange_new(2048, 4096, 16)
    let rc = http_client_get_tok(c, path, ex, tok)
    let rsn = http_resp_cancel_reason(ex)
    m_out.lock(o => { o[0] = rc; o[1] = rsn; 0 })
    return rc
}

fn test_http_cts_instant_shutdown_link2_budgets_reset() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1301 }
    let port = io_socket(srv, 1)
    let st = spawn srv_cts_suite(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.attempt_timeout_ms = 2000
    cfg.total_timeout_ms = 3000
    cfg.max_retries = 3
    cfg.retry_base_ms = 5
    cfg.cb_failure_threshold = 0
    let cli = http_factory_create_client(fac, cfg)

    // 1. Multi-parent link2 + instant io_shutdown wakeup (< 100 ms)
    mut p1 = http_cts_new()
    mut p2 = http_cts_new()
    mut child = http_cts_new()
    http_cts_link2(child, p1, p2)
    let tok = http_cts_token(child)
    let m_out = mutex(i64_buf(4))

    let t0 = clock_ns()
    let w = spawn cli_get_tok_worker(cli, "/hang", tok, m_out)
    io_sleep(25)
    http_cts_cancel(p1)
    let rc1 = await w
    let dt_ms = (clock_ns() - t0) / 1000000
    let rsn1 = m_out.lock(o => o[1])
    if rc1 != -110 || rsn1 != http_cancel_manual() || dt_ms >= 100 { io_close(srv); return 1302 }
    if http_cts_is_cancelled(p2) != 0 { io_close(srv); return 1303 }

    // 2. TryReset reuses exact same HttpCts zero-alloc!
    if http_cts_try_reset(child) != 1 { io_close(srv); return 1304 }
    mut ex = http_exchange_new(2048, 4096, 16)
    let tok_ok = http_cts_token(child)
    if http_client_get_tok(cli, "/ok", ex, tok_ok) != 0 || http_resp_body_eq(ex, "ok") == 0 { io_close(srv); return 1305 }

    // 3. Atomic byte budget overflow -> http_cancel_byte_budget()
    if http_cts_try_reset(child) != 1 { io_close(srv); return 1306 }
    http_cts_set_byte_budget(child, 12)
    let tok_b = http_cts_token(child)
    let rcb = http_client_get_tok(cli, "/big", ex, tok_b)
    if rcb != -110 || http_resp_cancel_reason(ex) != http_cancel_byte_budget() { io_close(srv); return 1307 }

    // 4. Atomic attempt budget -> stops retries cleanly with http_cancel_attempt_budget()
    if http_cts_try_reset(child) != 1 { io_close(srv); return 1308 }
    http_cts_set_byte_budget(child, 0)
    http_cts_set_attempt_budget(child, 1)
    let tok_a = http_cts_token(child)
    let rca = http_client_get_tok(cli, "/503", ex, tok_a)
    if rca != -110 || http_resp_attempts(ex) != 1 || http_resp_cancel_reason(ex) != http_cancel_attempt_budget() {
        io_close(srv)
        return 1309
    }

    http_factory_close(fac)
    if (await st) != 0 { return 1310 }
    io_close(srv)
    return 0
}

// ---------- Suite 14: Google SRE / Envoy Retry Budget (retry storm protection) ----------
fn srv_always_503(srv: int, m_stop: Mutex<i64_buf>) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        if tst_read_one_req(c, rb, 2048, meta) <= 0 { break }
        if tst_send_simple_resp(c, "HTTP/1.1 503 Service Unavailable", "", "down") < 0 { break }
    }
    io_close(c)
    return 0
}

fn test_retry_budget_storm_protection() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1401 }
    let port = io_socket(srv, 1)
    let m_stop = mutex(i64_buf(2))
    let st = spawn srv_always_503(srv, m_stop)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg = http_config_set_retry_budget(cfg, 20, 2, 2)
    cfg.max_retries = 3
    cfg.retry_base_ms = 5
    cfg.retry_jitter_mode = 0
    cfg.cb_failure_threshold = 0
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    // Req 1: starts with 2 retry tokens -> executes 1 initial + 2 retries = 3 attempts, 3rd retry denied by budget!
    let _r1 = http_client_get(cli, "/rb1", ex)
    if http_resp_status(ex) != 503 || http_resp_attempts(ex) != 3 { return 1402 }

    // Req 2: budget has only 0.2 tokens (< 1.0) -> immediate 1 attempt with 0 retries!
    let _r2 = http_client_get(cli, "/rb2", ex)
    if http_resp_status(ex) != 503 || http_resp_attempts(ex) != 1 { return 1403 }
    if http_client_retry_budget(cli) != 0 { return 1404 }

    mut stats = i64_buf(24)
    http_factory_stats(fac, stats)
    if stats[20] < 2 { return 1405 }

    m_stop.lock(s => { s[0] = 1; 0 })
    http_factory_close(fac)
    if (await st) != 0 { return 1406 }
    io_close(srv)
    return 0
}

// ---------- Suite 15: Netflix / Envoy AIMD Adaptive Concurrency Limiter ----------
fn srv_aimd_pattern(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    mut step = 0
    while 1 {
        if tst_read_one_req(c, rb, 2048, meta) <= 0 { break }
        step += 1
        if step <= 3 || step >= 7 {
            let _s = tst_send_simple_resp(c, "HTTP/1.1 200 OK", "", "ok")
        } else {
            let _s = tst_send_simple_resp(c, "HTTP/1.1 503 Service Unavailable", "", "hot")
        }
    }
    io_close(c)
    return 0
}

fn test_aimd_adaptive_concurrency() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1501 }
    let port = io_socket(srv, 1)
    let st = spawn srv_aimd_pattern(srv)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg = http_config_set_aimd(cfg, 1, 8, 2, 16, 1000, 75)
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 0
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    mut i = 0
    while i < 3 {
        if http_client_get(cli, "/a", ex) != 0 || http_resp_status(ex) != 200 { return 1502 }
        i += 1
    }
    let l_up = http_client_aimd_limit(cli)
    if l_up != 11 { return 1503 }

    i = 0
    while i < 3 {
        if http_client_get(cli, "/a", ex) != 0 || http_resp_status(ex) != 503 { return 1504 }
        i += 1
    }
    let l_down = http_client_aimd_limit(cli)
    if l_down >= 8 || l_down < 2 { return 1505 }

    i = 0
    while i < 3 {
        if http_client_get(cli, "/a", ex) != 0 || http_resp_status(ex) != 200 { return 1506 }
        i += 1
    }
    let l_rec = http_client_aimd_limit(cli)
    if l_rec <= l_down { return 1507 }

    http_factory_close(fac)
    if (await st) != 0 { return 1508 }
    io_close(srv)
    return 0
}

// ---------- Suite 16: Live Loopback TLS Keep-Alive & Instant Cancellation ----------
fn srv_tls_read_req(tls: int, mut buf: u8_buf, cap: int) -> int {
    mut tot = 0
    while tot < cap {
        let nr = io_tls_net(tls, 1, buf, tot, cap - tot, 3000)
        if nr <= 0 {
            if tot == 0 && nr == 0 { return 0 }
            return -1
        }
        mut sf = tot - 3
        if sf < 0 { sf = 0 }
        tot += nr
        if http_find_crlfcrlf(buf, sf, tot) >= 0 { return tot }
    }
    return -1
}

fn srv_tls_write_all(tls: int, mut b: u8_buf, n: int) -> int {
    mut s = 0
    while s < n {
        let wn = io_tls_net(tls, 2, b, s, n - s, 3000)
        if wn <= 0 { return -1 }
        s += wn
    }
    return s
}

fn srv_tls_loopback(srv: int, cert: str, key: str) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }

    let c1 = io_net_accept(srv, 5000)
    if c1 < 0 { io_tls_free(ctx); return -11 }
    let t1 = io_tls_start(ctx, c1, "")
    if t1 <= 0 { io_close(c1); io_tls_free(ctx); return -12 }
    mut dummy = u8_buf(8)
    if io_tls_net(t1, 0, dummy, 0, 0, 3000) != 1 { io_tls_free(t1); io_close(c1); io_tls_free(ctx); return -13 }

    mut rb = u8_buf(2048)
    mut wb = u8_buf(256)
    mut p = u8_write_str(wb, 0, "HTTP/1.1 200 OK")
    p = tst_write_crlf(wb, p)
    p += u8_write_str(wb, p, "Connection: keep-alive")
    p = tst_write_crlf(wb, p)
    p += u8_write_str(wb, p, "Content-Length: 6")
    p = tst_write_crlf(wb, p)
    p = tst_write_crlf(wb, p)
    p += u8_write_str(wb, p, "tls-ok")

    mut i = 0
    while i < 5 {
        if srv_tls_read_req(t1, rb, 2048) <= 0 { io_tls_free(t1); io_close(c1); io_tls_free(ctx); return -14 }
        if srv_tls_write_all(t1, wb, p) < 0 { io_tls_free(t1); io_close(c1); io_tls_free(ctx); return -15 }
        i += 1
    }
    io_tls_free(t1)
    io_close(c1)

    // Conn 2: hang after TLS handshake & request read until peer cancels/shutdown
    let c2 = io_net_accept(srv, 5000)
    if c2 < 0 { io_tls_free(ctx); return -16 }
    let t2 = io_tls_start(ctx, c2, "")
    if t2 <= 0 { io_close(c2); io_tls_free(ctx); return -17 }
    if io_tls_net(t2, 0, dummy, 0, 0, 3000) != 1 { io_tls_free(t2); io_close(c2); io_tls_free(ctx); return -18 }
    if srv_tls_read_req(t2, rb, 2048) <= 0 { io_tls_free(t2); io_close(c2); io_tls_free(ctx); return -19 }
    mut w = 0
    while w < 25 {
        let nr = io_tls_net(t2, 1, dummy, 0, 8, 20)
        if nr == 0 || (nr < 0 && nr != -60) { break }
        w += 1
    }
    io_tls_free(t2)
    io_close(c2)
    io_tls_free(ctx)
    return 0
}

fn test_live_tls_keepalive_and_cancel() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1601 }
    let port = io_socket(srv, 1)
    let st = spawn srv_tls_loopback(srv, cert, key)

    mut fac = http_factory_new_tls(8, 8, 1, cert)
    if fac.tls_ctx <= 0 { io_close(srv); return 1602 }
    mut cfg = http_config_tls("127.0.0.1", port)
    cfg.max_retries = 0
    let cli = http_factory_create_client(fac, cfg)
    mut ex = http_exchange_new(2048, 4096, 16)

    mut i = 0
    while i < 5 {
        let rc = http_client_get(cli, "/tls", ex)
        if rc != 0 || http_resp_status(ex) != 200 || http_resp_body_eq(ex, "tls-ok") == 0 {
            http_factory_close(fac); io_close(srv); return 1603
        }
        if i > 0 && http_resp_was_reused(ex) != 1 {
            http_factory_close(fac); io_close(srv); return 1604
        }
        i += 1
    }

    mut stats = i64_buf(24)
    http_factory_stats(fac, stats)
    if stats[1] != 1 || stats[2] != 4 { http_factory_close(fac); io_close(srv); return 1605 }

    // Cancel hung TLS response instantaneously via HttpCts
    mut cts = http_cts_new()
    let tok = http_cts_token(cts)
    let m_out = mutex(i64_buf(4))
    let t0 = clock_ns()
    let wk = spawn cli_get_tok_worker(cli, "/tls-hang", tok, m_out)
    io_sleep(30)
    http_cts_cancel(cts)
    let rc_cancel = await wk
    let dt_ms = (clock_ns() - t0) / 1000000
    if rc_cancel != -110 || dt_ms >= 150 { http_factory_close(fac); io_close(srv); return 1606 }

    http_factory_close(fac)
    if (await st) != 0 { io_close(srv); return 1607 }
    io_close(srv)
    return 0
}

// ---------- Suite 17: HttpStream Zero-Alloc Streaming (CL 64 KiB + Chunked 32 KiB + Keep-Alive) ----------
fn srv_stream_cl_and_chunked(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -2 }

    // 1. Content-Length: 65536 bytes streamed over keep-alive
    let cl_tot = 65536
    mut hdr = u8_buf(256)
    mut p = u8_write_str(hdr, 0, "HTTP/1.1 200 OK")
    p = tst_write_crlf(hdr, p)
    p += u8_write_str(hdr, p, "Connection: keep-alive")
    p = tst_write_crlf(hdr, p)
    p += u8_write_str(hdr, p, "Content-Length: 65536")
    p = tst_write_crlf(hdr, p)
    p = tst_write_crlf(hdr, p)
    if tst_send_all(c, hdr, 0, p) < 0 { io_close(c); return -3 }

    mut pay = u8_buf(cl_tot)
    mut i = 0
    while i < cl_tot {
        pay[i] = 65 + (i % 26)
        i += 1
    }
    if tst_send_all(c, pay, 0, cl_tot) < 0 { io_close(c); return -4 }

    // 2. Second request on SAME TCP connection -> Transfer-Encoding: chunked (32 * 1024 = 32768B)
    if tst_read_one_req(c, rb, 2048, meta) <= 0 { io_close(c); return -5 }
    mut hp = u8_write_str(hdr, 0, "HTTP/1.1 200 OK")
    hp = tst_write_crlf(hdr, hp)
    hp += u8_write_str(hdr, hp, "Connection: keep-alive")
    hp = tst_write_crlf(hdr, hp)
    hp += u8_write_str(hdr, hp, "Transfer-Encoding: chunked")
    hp = tst_write_crlf(hdr, hp)
    hp = tst_write_crlf(hdr, hp)
    if tst_send_all(c, hdr, 0, hp) < 0 { io_close(c); return -6 }

    mut cbuf = u8_buf(1040)
    mut k = 0
    while k < 32 {
        mut cp = u8_write_str(cbuf, 0, "400")
        cp = tst_write_crlf(cbuf, cp)
        mut j = 0
        while j < 1024 {
            cbuf[cp + j] = 97 + ((k * 1024 + j) % 26)
            j += 1
        }
        cp += 1024
        cp = tst_write_crlf(cbuf, cp)
        if tst_send_all(c, cbuf, 0, cp) < 0 { io_close(c); return -7 }
        k += 1
    }
    cbuf[0] = 48; cbuf[1] = 13; cbuf[2] = 10; cbuf[3] = 13; cbuf[4] = 10
    let _z = tst_send_all(c, cbuf, 0, 5)
    io_close(c)
    return 0
}

fn tst_str_bytes(s: str) -> u8_buf {
    mut b = u8_buf(len(s) + 1)
    let _w = u8_write_str(b, 0, s)
    return b
}

fn test_http_stream_cl_and_chunked() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1701 }
    let port = io_socket(srv, 1)
    let st = spawn srv_stream_cl_and_chunked(srv)

    mut fac = http_factory_new(4, 4)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_retries = 0
    mut cli = http_factory_create_client(fac, cfg)
    // Intentionally tiny 2 KiB HttpExchange buffer to prove true streaming!
    mut ex = http_exchange_new(1024, 2048, 16)

    mut s1 = http_stream_open_get(cli, "/big-cl", ex)
    if http_stream_is_open(s1) != 1 || http_stream_status(s1) != 200 { http_factory_close(fac); io_close(srv); return 1702 }

    mut chunk = u8_buf(512)
    mut pos1 = 0
    while 1 {
        let nr = http_stream_read(s1, chunk, 0, 512)
        if nr < 0 { http_stream_close(s1); http_factory_close(fac); io_close(srv); return 1703 }
        if nr == 0 { break }
        mut j = 0
        while j < nr {
            if chunk[j] != 65 + ((pos1 + j) % 26) {
                http_stream_close(s1); http_factory_close(fac); io_close(srv); return 1704
            }
            j += 1
        }
        pos1 += nr
    }
    if pos1 != 65536 || http_stream_total_read(s1) != 65536 { http_stream_close(s1); http_factory_close(fac); io_close(srv); return 1705 }
    http_stream_close(s1)

    // Second stream must reuse the SAME pooled keep-alive socket and decode chunked streaming
    mut s2 = http_stream_open_get(cli, "/big-chunked", ex)
    if http_stream_is_open(s2) != 1 || http_stream_status(s2) != 200 || http_resp_was_reused(ex) != 1 {
        http_stream_close(s2); http_factory_close(fac); io_close(srv); return 1706
    }
    mut pos2 = 0
    while 1 {
        let nr = http_stream_read(s2, chunk, 0, 333)
        if nr < 0 { http_stream_close(s2); http_factory_close(fac); io_close(srv); return 1707 }
        if nr == 0 { break }
        mut j = 0
        while j < nr {
            if chunk[j] != 97 + ((pos2 + j) % 26) {
                http_stream_close(s2); http_factory_close(fac); io_close(srv); return 1708
            }
            j += 1
        }
        pos2 += nr
    }
    if pos2 != 32768 || http_stream_total_read(s2) != 32768 { http_stream_close(s2); http_factory_close(fac); io_close(srv); return 1709 }
    http_stream_close(s2)

    mut stats = i64_buf(24)
    http_factory_stats(fac, stats)
    if stats[1] != 1 || stats[2] != 1 { http_factory_close(fac); io_close(srv); return 1710 }

    http_factory_close(fac)
    if (await st) != 0 { io_close(srv); return 1711 }
    io_close(srv)
    return 0
}

// ---------- Suite 18: HttpAsyncPool (0-alloc M:N workers) & Fail-Fast Fan-Out ----------
fn srv_async_conn(c: int) -> int {
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    while 1 {
        if tst_read_one_req(c, rb, 2048, meta) <= 0 { break }
        if u8_find(rb, 0, meta[0], "/fail503") >= 0 {
            if tst_send_simple_resp(c, "HTTP/1.1 503 Service Unavailable", "", "boom") < 0 { break }
        } else if u8_find(rb, 0, meta[0], "/slow") >= 0 {
            io_sleep(40)
            // Keep checking peer shutdown for 2s
            mut w = 0
            mut dummy = u8_buf(8)
            while w < 100 {
                let nr = io_net_read(c, dummy, 0, 8, 20)
                if nr == 0 || (nr < 0 && nr != -60) { break }
                w += 1
            }
            break
        } else {
            if tst_send_simple_resp(c, "HTTP/1.1 200 OK", "", "async-ok") < 0 { break }
        }
    }
    io_close(c)
    return 0
}

fn srv_async_accept(srv: int, m_stop: Mutex<i64_buf>) -> int {
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let c = io_net_accept(srv, 40)
        if c >= 0 { spawn srv_async_conn(c) }
    }
    return 0
}

fn test_http_async_pool_and_fan_out() -> int {
    let srv = io_listen("127.0.0.1", 0, 16)
    if srv < 0 { return 1801 }
    let port = io_socket(srv, 1)
    let m_stop = mutex(i64_buf(2))
    let st = spawn srv_async_accept(srv, m_stop)

    mut fac = http_factory_new(8, 8)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 0
    cfg.total_timeout_ms = 5000
    mut cli = http_factory_create_client(fac, cfg)

    let pool = http_async_pool_new(cli, 4, 8, 512, 1024, 16)

    // 1. Submit 6 concurrent GETs, await out-of-order and check results
    mut sids = i64_buf(8)
    mut i = 0
    while i < 6 {
        sids[i] = http_async_submit_get(pool, "/item")
        if sids[i] < 0 { return 1802 }
        i += 1
    }
    // Wait for slot 5 before slot 0 to verify out-of-order ready queue
    if http_async_await(pool, sids[5]) != 0 || http_async_body_eq(pool, sids[5], "async-ok") == 0 { return 1803 }
    http_async_release(pool, sids[5])
    i = 0
    while i < 5 {
        if http_async_await(pool, sids[i]) != 0 || http_async_status(pool, sids[i]) != 200 || http_async_body_eq(pool, sids[i], "async-ok") == 0 {
            return 1804
        }
        http_async_release(pool, sids[i])
        i += 1
    }

    // 2. Fan-out 12 GETs (12 > max_slots=8 -> proves sliding window submission!)
    mut pbuf = u8_buf(512)
    mut poffs = i64_buf(16)
    mut plens = i64_buf(16)
    mut wp = 0
    i = 0
    while i < 12 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/ok-item")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut rcs = i64_buf(16)
    mut sts = i64_buf(16)
    let oks = http_async_fan_out_get(pool, pbuf, poffs, plens, 12, 0, rcs, sts)
    if oks != 12 { return 1805 }

    // 3. Fail-fast fan-out: 3 `/slow` + 1 `/fail503` -> must abort siblings via io_shutdown quickly!
    wp = 0
    i = 0
    while i < 3 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/slow")
        plens[i] = ln
        wp += ln
        i += 1
    }
    poffs[3] = wp
    plens[3] = u8_write_str(pbuf, wp, "/fail503")
    let t0 = clock_ns()
    let ff_oks = http_async_fan_out_get(pool, pbuf, poffs, plens, 4, 1, rcs, sts)
    let el_ms = (clock_ns() - t0) / 1000000
    if ff_oks != 0 || sts[3] != 503 || el_ms >= 600 { return 1806 }
    mut cancelled = 0
    i = 0
    while i < 3 {
        if rcs[i] == -110 { cancelled += 1 }
        i += 1
    }
    if cancelled < 1 { return 1807 }

    http_async_pool_close(pool)
    http_factory_close(fac)
    m_stop.lock(s => { s[0] = 1; 0 })
    if (await st) != 0 { return 1808 }
    io_close(srv)
    return 0
}

// ---------- Suite 19: HTTP/2 (`h2c`) Single-Socket Multiplexing + HPACK + Huffman ----------
fn srv_h2_read_exact(fd: int, tls: int, mut b: u8_buf, off: int, n: int) -> int {
    mut got = 0
    while got < n {
        mut nr = 0
        if tls > 0 { nr = io_tls_net(tls, 1, b, off + got, n - got, 4000) }
        else { nr = io_net_read(fd, b, off + got, n - got, 4000) }
        if nr <= 0 { return nr }
        got += nr
    }
    return got
}

fn srv_h2_write_frame(
    fd: int,
    tls: int,
    ftype: int,
    flags: int,
    sid: int,
    pl: u8_buf,
    plen: int
) -> int {
    mut fb = u8_buf(9 + plen)
    h2_write_u24_be(fb, 0, plen)
    fb[3] = ftype
    fb[4] = flags
    h2_write_u32_be(fb, 5, sid)
    if plen > 0 { buf_copy(fb, 9, pl, 0, plen) }
    if tls > 0 { return srv_tls_write_all(tls, fb, 9 + plen) }
    return tst_send_all(fd, fb, 0, 9 + plen)
}

fn srv_h2_hex_byte(hi: int, lo: int) -> int {
    mut a = hi - 48
    if hi >= 97 { a = hi - 87 }
    mut b = lo - 48
    if lo >= 97 { b = lo - 87 }
    return (a << 4) + b
}

fn srv_h2_write_hex(hex: str, mut dst: u8_buf, off: int) -> int {
    let n = len(hex) / 2
    mut hb = tst_str_bytes(hex)
    mut i = 0
    while i < n {
        dst[off + i] = srv_h2_hex_byte(hb[i * 2], hb[i * 2 + 1])
        i += 1
    }
    return n
}

fn srv_h2_loop(fd: int, tls: int, total_expected: int, expect_cancel_sid: int) -> int {
    mut rx = u8_buf(4096)
    mut dummy = u8_buf(8)
    // Expect 24-byte HTTP/2 connection preface
    if srv_h2_read_exact(fd, tls, rx, 0, 24) != 24 { return -1 }
    if u8_eq(rx, 0, 14, "PRI * HTTP/2.0") == 0 { return -2 }

    // Send empty server SETTINGS
    if srv_h2_write_frame(fd, tls, 4, 0, 0, dummy, 0) < 0 { return -3 }

    mut sids = i64_buf(32)
    mut cnt = 0
    mut got_rst = 0
    if expect_cancel_sid <= 0 { got_rst = 1 }
    while cnt < total_expected || got_rst == 0 {
        if srv_h2_read_exact(fd, tls, rx, 0, 9) != 9 { return -4 }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(fd, tls, rx, 0, flen) != flen { return -5 }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(fd, tls, 4, 1, 0, dummy, 0)
        } else if ftype == 1 {
            sids[cnt] = sid
            cnt += 1
        } else if ftype == 3 && sid == expect_cancel_sid {
            got_rst = 1
        }
    }

    // Reply OUT OF ORDER (reverse order) testing:
    //   - Indexed `:status: 200` (0x88)
    //   - Literal + Incremental Indexing (`0x40`): `"x-h2-dyn"` = `"h2-ok"` (first reply), then Indexed dynamic idx 62 (`0xbe`)!
    //   - Huffman-encoded header (`"custom-key": "custom-value"` from RFC 7541 C.4!)
    //   - Two DATA frames per stream ending with END_STREAM
    mut hpl = u8_buf(256)
    mut dpl = u8_buf(64)
    mut i = cnt - 1
    mut first_rep = 1
    while i >= 0 {
        let sid = sids[i]
        if sid != expect_cancel_sid {
            mut hp = 0
            hpl[hp] = 136; hp += 1 // 0x88 = :status: 200
            if first_rep != 0 {
                // 0x40 literal + inc index: x-h2-dyn = h2-ok
                hpl[hp] = 64; hp += 1
                hpl[hp] = 8; hp += 1; hp += u8_write_str(hpl, hp, "x-h2-dyn")
                hpl[hp] = 5; hp += 1; hp += u8_write_str(hpl, hp, "h2-ok")
                first_rep = 0
            } else {
                // Indexed dynamic entry #62 (`0x80 + 62 = 190 = 0xbe`)
                hpl[hp] = 190; hp += 1
            }
            // Literal without indexing + Huffman name "custom-key" & value "custom-value" (RFC 7541 C.4.1/C.4.2)
            hpl[hp] = 0; hp += 1
            hpl[hp] = 128 + 7; hp += 1
            hp += srv_h2_write_hex("25a849e95ba97d", hpl, hp)
            // Wait: use exact C.4.1 8-byte "custom-key" = 25a849e95ba97d7f
            hp -= 7
            hpl[hp - 1] = 128 + 8
            hp += srv_h2_write_hex("25a849e95ba97d7f", hpl, hp)
            hpl[hp] = 128 + 9; hp += 1
            hp += srv_h2_write_hex("25a849e95bb8e8b4bf", hpl, hp)

            if srv_h2_write_frame(fd, tls, 1, 4, sid, hpl, hp) < 0 { return -6 }

            // Frame 1 of DATA: "s-"
            mut dp1 = u8_write_str(dpl, 0, "s-")
            if srv_h2_write_frame(fd, tls, 0, 0, sid, dpl, dp1) < 0 { return -7 }
            // Frame 2 of DATA: "<sid>" + END_STREAM
            let dp2 = u8_write_int(dpl, 0, sid)
            if srv_h2_write_frame(fd, tls, 0, 1, sid, dpl, dp2) < 0 { return -8 }
        }
        i -= 1
    }

    // Wait briefly until client closes or sends GOAWAY
    mut w = 0
    while w < 50 {
        mut nr = 0
        if tls > 0 { nr = io_tls_net(tls, 1, rx, 0, 64, 20) }
        else { nr = io_net_read(fd, rx, 0, 64, 20) }
        if nr == 0 || (nr < 0 && nr != -60) { break }
        w += 1
    }
    return 0
}

fn srv_h2c_single(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    let rc = srv_h2_loop(c, 0, 12, 11)
    io_close(c)
    return rc
}

fn test_http2_hpack_huffman_and_h2c_multiplex() -> int {
    // 1. Verify RFC 7541 Appendix C.4 Huffman vectors directly
    let trie = h2_huff_init_trie()
    mut src = u8_buf(64)
    mut dst = u8_buf(64)
    let n1 = srv_h2_write_hex("f1e3c2e5f23a6ba0ab90f4ff", src, 0)
    let d1 = h2_huffman_decode(trie, src, 0, n1, dst, 0, 64)
    if d1 != 15 || u8_eq(dst, 0, 15, "www.example.com") == 0 { return 1901 }

    let n2 = srv_h2_write_hex("d07abe941054d444a8200595040b8166e082a62d1bff", src, 0)
    let d2 = h2_huffman_decode(trie, src, 0, n2, dst, 0, 64)
    if d2 != 29 || u8_eq(dst, 0, 29, "Mon, 21 Oct 2013 20:13:21 GMT") == 0 { return 1902 }

    // 2. Live single-socket HTTP/2 `h2c` server with 12 concurrent streams (out-of-order + RST_STREAM + HPACK dyn/Huff)
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 1903 }
    let port = io_socket(srv, 1)
    let st = spawn srv_h2c_single(srv)

    let conn = http2_connect("127.0.0.1", port, 0, 0, 16, 2048)
    if http2_is_open(conn) != 1 || http2_is_alpn_h2(conn) != 0 { io_close(srv); return 1904 }

    mut slots = i64_buf(16)
    mut i = 0
    while i < 12 {
        slots[i] = http2_submit_get(conn, "/h2")
        if slots[i] < 0 { http2_close(conn); io_close(srv); return 1905 }
        i += 1
    }

    // Cancel slot 5 (stream_id 11) via RST_STREAM
    http2_cancel_stream(conn, slots[5])
    if http2_await(conn, slots[5], 3000) != -110 || http2_slot_err(conn, slots[5]) != -110 {
        http2_close(conn); io_close(srv); return 1906
    }

    // Verify all 11 remaining streams receive out-of-order 200 OK + dynamic & Huffman headers + split DATA!
    mut exp_b = u8_buf(32)
    mut hdr_b = u8_buf(64)
    i = 0
    while i < 12 {
        if i != 5 {
            let sl = slots[i]
            let rc = http2_await(conn, sl, 5000)
            if rc != 0 || http2_slot_status(conn, sl) != 200 {
                http2_close(conn); io_close(srv); return 1907
            }
            let exp_sid = 1 + i * 2
            mut ep = u8_write_str(exp_b, 0, "s-")
            ep += u8_write_int(exp_b, ep, exp_sid)
            if http2_slot_body_len(conn, sl) != ep || http2_slot_body_eq(conn, sl, str_from_u8(exp_b, 0, ep)) == 0 {
                http2_close(conn); io_close(srv); return 1908
            }
            let h1 = http2_slot_header_find(conn, sl, "x-h2-dyn")
            if h1 < 0 || http2_slot_header_copy(conn, sl, h1, hdr_b, 0) != 5 || u8_eq(hdr_b, 0, 5, "h2-ok") == 0 {
                http2_close(conn); io_close(srv); return 1909
            }
            let h2 = http2_slot_header_find(conn, sl, "custom-key")
            if h2 < 0 || http2_slot_header_copy(conn, sl, h2, hdr_b, 0) != 12 || u8_eq(hdr_b, 0, 12, "custom-value") == 0 {
                http2_close(conn); io_close(srv); return 1910
            }
        }
        http2_slot_release(conn, slots[i])
        i += 1
    }

    http2_close(conn)
    if (await st) != 0 { io_close(srv); return 1911 }
    io_close(srv)
    return 0
}

// ---------- Suite 20: HTTP/2 Over TLS (`h2`) with Live ALPN `"h2"` Negotiation ----------
fn srv_h2_tls_single(srv: int, cert: str, key: str) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    if io_tls_alpn(ctx, "h2") != 0 { io_tls_free(ctx); return -11 }

    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -12 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -13 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }
    if io_tls_proto(t) != "h2" { io_tls_free(t); io_close(c); io_tls_free(ctx); return -15 }

    let rc = srv_h2_loop(c, t, 8, -1)
    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return rc
}

fn test_http2_tls_alpn_h2() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 2001 }
    let port = io_socket(srv, 1)
    let st = spawn srv_h2_tls_single(srv, cert, key)

    let cli_ctx = io_tls_make(1, cert, "")
    if cli_ctx <= 0 { io_close(srv); return 2002 }

    let conn = http2_connect("127.0.0.1", port, 1, cli_ctx, 16, 2048)
    if http2_is_open(conn) != 1 || http2_is_alpn_h2(conn) != 1 {
        io_tls_free(cli_ctx); io_close(srv); return 2003
    }

    mut slots = i64_buf(8)
    mut i = 0
    while i < 8 {
        slots[i] = http2_submit_get(conn, "/tls-h2")
        if slots[i] < 0 { http2_close(conn); io_tls_free(cli_ctx); io_close(srv); return 2004 }
        i += 1
    }

    mut exp_b = u8_buf(32)
    i = 0
    while i < 8 {
        let sl = slots[i]
        if http2_await(conn, sl, 5000) != 0 || http2_slot_status(conn, sl) != 200 {
            http2_close(conn); io_tls_free(cli_ctx); io_close(srv); return 2005
        }
        let exp_sid = 1 + i * 2
        mut ep = u8_write_str(exp_b, 0, "s-")
        ep += u8_write_int(exp_b, ep, exp_sid)
        if http2_slot_body_len(conn, sl) != ep || http2_slot_body_eq(conn, sl, str_from_u8(exp_b, 0, ep)) == 0 {
            http2_close(conn); io_tls_free(cli_ctx); io_close(srv); return 2006
        }
        http2_slot_release(conn, sl)
        i += 1
    }

    http2_close(conn)
    io_tls_free(cli_ctx)
    if (await st) != 0 { io_close(srv); return 2007 }
    io_close(srv)
    return 0
}

// ---------- Suite 21: Zero-Alloc HttpAsyncPool HttpExchange-Slots, HttpCts & batch_get ----------
fn srv_async2_conn(c: int) -> int {
    mut rb = u8_buf(2048)
    mut meta = i64_buf(4)
    while 1 {
        if tst_read_one_req(c, rb, 2048, meta) <= 0 { break }
        if u8_find(rb, 0, meta[0], "/fail503") >= 0 {
            if tst_send_simple_resp(c, "HTTP/1.1 503 Service Unavailable", "X-Async-Slot: err", "boom") < 0 { break }
        } else if u8_find(rb, 0, meta[0], "/slow") >= 0 {
            io_sleep(40)
            mut w = 0
            mut dummy = u8_buf(8)
            while w < 100 {
                let nr = io_net_read(c, dummy, 0, 8, 20)
                if nr == 0 || (nr < 0 && nr != -60) { break }
                w += 1
            }
            break
        } else if u8_find(rb, 0, meta[0], "/echo") >= 0 {
            let bl = meta[1]
            let hs = meta[0] + 4
            let bstr = str_from_u8(rb, hs, bl)
            if tst_send_simple_resp(c, "HTTP/1.1 201 Created", "Content-Type: text/plain", bstr) < 0 { break }
        } else {
            if tst_send_simple_resp(c, "HTTP/1.1 200 OK", "Content-Type: text/plain", "slot-ok") < 0 { break }
        }
    }
    io_close(c)
    return 0
}

fn srv_async2_accept(srv: int, m_stop: Mutex<i64_buf>) -> int {
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let c = io_net_accept(srv, 40)
        if c >= 0 { spawn srv_async2_conn(c) }
    }
    return 0
}

fn cancel_after_delay(cts: HttpCts, ms: int) -> int {
    io_sleep(ms)
    return http_cts_cancel(cts)
}

fn test_http_async_exchange_slots_cts_and_batch_get() -> int {
    let srv = io_listen("127.0.0.1", 0, 32)
    if srv < 0 { return 2101 }
    let port = io_socket(srv, 1)
    let m_stop = mutex(i64_buf(2))
    let st = spawn srv_async2_accept(srv, m_stop)

    mut fac = http_factory_new(8, 16)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 0
    cfg.total_timeout_ms = 5000
    mut cli = http_factory_create_client(fac, cfg)

    let pool = http_async_pool_new(cli, 4, 8, 512, 1024, 16)
    mut ex = http_exchange_new(512, 1024, 16)

    // 1. submit_get + await_into: full HttpExchange-slot parity (status, body, headers)
    let s0 = http_async_submit_get(pool, "/item")
    if s0 < 0 { return 2102 }
    if http_async_await_into(pool, s0, ex) != 0 { return 2103 }
    let hct = http_resp_header_find(ex, "content-type")
    if http_resp_status(ex) != 200 || http_resp_body_eq(ex, "slot-ok") == 0 || hct < 0 || http_resp_header_val_eq(ex, hct, "text/plain") == 0 {
        return 2104
    }

    // 2. submit_send (POST body) + await_any + per-slot header accessors + slot_to_exchange + await_any_into
    mut post_b = tst_str_bytes("hi-slot")
    let s1 = http_async_submit_send(pool, 2, "/echo", post_b, 0, len("hi-slot"))
    if s1 < 0 { return 2105 }
    let rd1 = http_async_await_any(pool)
    if rd1 != s1 || http_async_status(pool, rd1) != 201 || http_async_body_eq(pool, rd1, "hi-slot") == 0 {
        return 2106
    }
    let shct = http_async_header_find(pool, rd1, "content-type")
    if shct < 0 || http_async_header_val_eq(pool, rd1, shct, "text/plain") == 0 { return 2107 }
    if http_async_slot_to_exchange(pool, rd1, ex) != 0 || http_resp_body_eq(ex, "hi-slot") == 0 { return 2108 }
    http_async_release(pool, rd1)

    let s2 = http_async_submit_get(pool, "/a2")
    let rd2 = http_async_await_any_into(pool, ex)
    if rd2 != s2 || http_resp_status(ex) != 200 || http_resp_body_eq(ex, "slot-ok") == 0 { return 2109 }

    // 3. Zero-alloc batch_get (12 items > max_slots=8) & batch_get_ex_tok (packed bodies + metadata)
    mut pbuf = u8_buf(512)
    mut poffs = i64_buf(16)
    mut plens = i64_buf(16)
    mut wp = 0
    mut i = 0
    while i < 12 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/batch-ok")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut rcs = i64_buf(16)
    mut sts = i64_buf(16)
    let b_oks = http_async_batch_get(pool, pbuf, poffs, plens, 12, 0, rcs, sts)
    if b_oks != 12 { return 2110 }

    mut ok_cts = http_cts_new_timeout(4000)
    let ok_tok = http_cts_token(ok_cts)
    mut out_meta = i64_buf(16 * 8)
    mut out_bodies = u8_buf(1024)
    let bex_oks = http_async_batch_get_ex_tok(pool, pbuf, poffs, plens, 10, ok_tok, out_meta, out_bodies)
    if bex_oks != 10 { return 2111 }
    i = 0
    while i < 10 {
        let mo = i * 8
        if out_meta[mo] != 0 || out_meta[mo + 1] != 200 || out_meta[mo + 3] != 7 || out_meta[mo + 4] < 2 {
            return 2112
        }
        if u8_eq(out_bodies, out_meta[mo + 2], 7, "slot-ok") == 0 { return 2113 }
        i += 1
    }

    // 4. External HttpCts cancellation during submit_get_tok + batch_get_tok on /slow (< 300 ms)
    mut ext_cts = http_cts_new()
    let ext_tok = http_cts_token(ext_cts)
    let ss0 = http_async_submit_get_tok(pool, "/slow", ext_tok)
    let ss1 = http_async_submit_get_tok(pool, "/slow", ext_tok)
    if ss0 < 0 || ss1 < 0 { return 2114 }
    let t0 = clock_ns()
    let cf1 = spawn cancel_after_delay(ext_cts, 50)
    let rc0 = http_async_await_into(pool, ss0, ex)
    let cr0 = http_resp_cancel_reason(ex)
    let rc1 = http_async_await_into(pool, ss1, ex)
    let dt0 = (clock_ns() - t0) / 1000000
    let _cf1 = await cf1
    if rc0 != -110 || rc1 != -110 || cr0 != http_cancel_manual() || dt0 >= 300 { return 2115 }

    mut ext2 = http_cts_new()
    let ext2_tok = http_cts_token(ext2)
    wp = 0
    i = 0
    while i < 4 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/slow")
        plens[i] = ln
        wp += ln
        i += 1
    }
    let t1 = clock_ns()
    let cf2 = spawn cancel_after_delay(ext2, 50)
    let c_oks = http_async_batch_get_tok(pool, pbuf, poffs, plens, 4, ext2_tok, rcs, sts)
    let dt1 = (clock_ns() - t1) / 1000000
    let _cf2 = await cf2
    if c_oks != 0 || dt1 >= 300 { return 2116 }
    i = 0
    while i < 4 {
        if rcs[i] != -110 { return 2117 }
        i += 1
    }

    // 5. External HttpCts byte_budget enforced across batch_get_ex_tok (20B budget for 12 x ~90B responses)
    mut bcts = http_cts_new()
    http_cts_set_byte_budget(bcts, 20)
    let btok = http_cts_token(bcts)
    wp = 0
    i = 0
    while i < 12 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/bb")
        plens[i] = ln
        wp += ln
        i += 1
    }
    let bb_oks = http_async_batch_get_ex_tok(pool, pbuf, poffs, plens, 12, btok, out_meta, out_bodies)
    if bb_oks >= 12 { return 2118 }
    mut bb_cancelled = 0
    i = 0
    while i < 12 {
        if out_meta[i * 8] == -110 { bb_cancelled += 1 }
        i += 1
    }
    if bb_cancelled < 1 { return 2119 }

    http_async_clear_cts(pool)
    http_async_pool_close(pool)
    http_factory_close(fac)
    m_stop.lock(s => { s[0] = 1; 0 })
    if (await st) != 0 { return 2120 }
    io_close(srv)
    return 0
}

// ---------- Suite 22: HTTP/2 HttpExchange-Slots, HttpCts Stream Cancel & batch_get_tok ----------
fn srv_h2_v2_reply(fd: int, sid: int, first_rep: int) -> int {
    mut hpl = u8_buf(256)
    mut dpl = u8_buf(64)
    mut hp = 0
    hpl[hp] = 136; hp += 1 // :status: 200
    if first_rep != 0 {
        hpl[hp] = 64; hp += 1
        hpl[hp] = 8; hp += 1; hp += u8_write_str(hpl, hp, "x-h2-dyn")
        hpl[hp] = 5; hp += 1; hp += u8_write_str(hpl, hp, "h2-ok")
    } else {
        hpl[hp] = 190; hp += 1 // indexed dynamic entry #62
    }
    // Huffman "custom-key": "custom-value"
    hpl[hp] = 0; hp += 1
    hpl[hp] = 128 + 8; hp += 1
    hp += srv_h2_write_hex("25a849e95ba97d7f", hpl, hp)
    hpl[hp] = 128 + 9; hp += 1
    hp += srv_h2_write_hex("25a849e95bb8e8b4bf", hpl, hp)
    if srv_h2_write_frame(fd, 0, 1, 4, sid, hpl, hp) < 0 { return -1 }

    let dp = u8_write_str(dpl, 0, "h2-ex-ok")
    if srv_h2_write_frame(fd, 0, 0, 1, sid, dpl, dp) < 0 { return -2 }
    return 0
}

fn srv_h2_v2_single(srv: int) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -1 }
    mut rx = u8_buf(4096)
    mut dummy = u8_buf(8)
    if srv_h2_read_exact(c, 0, rx, 0, 24) != 24 { io_close(c); return -2 }
    if srv_h2_write_frame(c, 0, 4, 0, 0, dummy, 0) < 0 { io_close(c); return -3 }

    mut first_rep = 1
    mut rst_seen = 0
    while 1 {
        if srv_h2_read_exact(c, 0, rx, 0, 9) != 9 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(c, 0, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(c, 0, 4, 1, 0, dummy, 0)
        } else if ftype == 1 {
            // Stream 5 (`sid == 5`) stays open until RST_STREAM from http2_await_tok
            if sid != 5 {
                if srv_h2_v2_reply(c, sid, first_rep) < 0 { break }
                first_rep = 0
            }
        } else if ftype == 3 && sid == 5 {
            rst_seen = 1
        } else if ftype == 7 {
            break
        }
    }
    io_close(c)
    if rst_seen == 1 { return 0 }
    return -9
}

fn test_http2_exchange_cts_and_batch_get() -> int {
    let srv = io_listen("127.0.0.1", 0, 8)
    if srv < 0 { return 2201 }
    let port = io_socket(srv, 1)
    let st = spawn srv_h2_v2_single(srv)

    let conn = http2_connect("127.0.0.1", port, 0, 0, 16, 2048)
    if http2_is_open(conn) != 1 { io_close(srv); return 2202 }
    mut ex = http_exchange_new(512, 2048, 32)

    // 1. submit + await_into -> full HttpExchange (status, body, dynamic & Huffman headers)
    let s1 = http2_submit_get(conn, "/one")
    if s1 < 0 { http2_close(conn); io_close(srv); return 2203 }
    if http2_await_into(conn, s1, 4000, ex) != 0 { http2_close(conn); io_close(srv); return 2204 }
    let hd = http_resp_header_find(ex, "x-h2-dyn")
    let hk = http_resp_header_find(ex, "custom-key")
    if http_resp_status(ex) != 200 || http_resp_body_eq(ex, "h2-ex-ok") == 0 || hd < 0 || http_resp_header_val_eq(ex, hd, "h2-ok") == 0 || hk < 0 || http_resp_header_val_eq(ex, hk, "custom-value") == 0 {
        http2_close(conn); io_close(srv); return 2205
    }

    // 2. submit + await_any_into
    let s2 = http2_submit_get(conn, "/two")
    let d2 = http2_await_any_into(conn, 4000, ex)
    if d2 != s2 || http_resp_status(ex) != 200 || http_resp_body_eq(ex, "h2-ex-ok") == 0 {
        http2_close(conn); io_close(srv); return 2206
    }

    // 3. Stream 5 (sid=5): http2_await_tok cancelled via HttpCts -> sends RST_STREAM and returns -110
    let s3 = http2_submit_get(conn, "/slow")
    if s3 < 0 { http2_close(conn); io_close(srv); return 2207 }
    mut c_cts = http_cts_new()
    let c_tok = http_cts_token(c_cts)
    let t0 = clock_ns()
    let cf = spawn cancel_after_delay(c_cts, 40)
    let r3 = http2_await_tok(conn, s3, 4000, c_tok)
    let dt = (clock_ns() - t0) / 1000000
    let _cf = await cf
    http2_slot_release(conn, s3)
    if r3 != -110 || dt >= 300 { http2_close(conn); io_close(srv); return 2208 }

    // 4. http2_batch_get_tok: 12 concurrent GETs over 1 HTTP/2 socket
    mut pbuf = u8_buf(512)
    mut poffs = i64_buf(16)
    mut plens = i64_buf(16)
    mut wp = 0
    mut i = 0
    while i < 12 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/batch")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut ok_cts = http_cts_new_timeout(5000)
    let ok_tok = http_cts_token(ok_cts)
    mut out_meta = i64_buf(16 * 8)
    mut out_bodies = u8_buf(1024)
    let oks = http2_batch_get_tok(conn, pbuf, poffs, plens, 12, ok_tok, out_meta, out_bodies)
    if oks != 12 { http2_close(conn); io_close(srv); return 2209 }
    i = 0
    while i < 12 {
        let mo = i * 8
        if out_meta[mo] != 0 || out_meta[mo + 1] != 200 || out_meta[mo + 3] != 8 || u8_eq(out_bodies, out_meta[mo + 2], 8, "h2-ex-ok") == 0 {
            http2_close(conn); io_close(srv); return 2210
        }
        i += 1
    }

    http2_close(conn)
    if (await st) != 0 { io_close(srv); return 2211 }
    io_close(srv)
    return 0
}

// ---------- Suite 23: HTTP/3 Over OpenSSL 3.5 QUIC + QPACK RFC 9204 + Multiplexing + HttpCts ----------
fn srv_h3_write_item_resp(strm: int) -> int {
    // QPACK HEADERS:
    //   [0, 0] prefix
    //   217 (0xC0 + 25 = :status: 200)
    //   238 (0xC0 + 46 = content-type: application/json)
    //   Literal Huffman name "custom-key" (8B) & value "custom-value" (9B)
    mut hpl = u8_buf(128)
    mut hp = 0
    hpl[hp] = 0; hpl[hp + 1] = 0; hp += 2
    hpl[hp] = 217; hp += 1
    hpl[hp] = 238; hp += 1
    hpl[hp] = 47; hpl[hp + 1] = 1; hp += 2
    hp += srv_h2_write_hex("25a849e95ba97d7f", hpl, hp)
    hpl[hp] = 128 + 9; hp += 1
    hp += srv_h2_write_hex("25a849e95bb8e8b4bf", hpl, hp)

    mut out = u8_buf(256)
    mut p = h3_write_varint(out, 0, 1) // HEADERS
    p = h3_write_varint(out, p, hp)
    buf_copy(out, p, hpl, 0, hp)
    p += hp

    // GREASE frame (type=0x21=33, len=3, "xyz") to prove clean skipping
    p = h3_write_varint(out, p, 33)
    p = h3_write_varint(out, p, 3)
    p += u8_write_str(out, p, "xyz")

    // DATA frame 1: "h3-"
    p = h3_write_varint(out, p, 0)
    p = h3_write_varint(out, p, 3)
    p += u8_write_str(out, p, "h3-")

    // DATA frame 2: "ok"
    p = h3_write_varint(out, p, 0)
    p = h3_write_varint(out, p, 2)
    p += u8_write_str(out, p, "ok")

    return io_quic_write(strm, out, 0, p, 1, 3000)
}

fn srv_h3_stream_worker(strm: int) -> int {
    mut rx = u8_buf(4096)
    let n0 = io_quic_read(strm, rx, 0, 4096, 3000)
    if n0 <= 0 { io_quic_close(strm); return 0 }
    if rx[0] == 0 {
        // Control uni-stream (0x00 + SETTINGS)
        io_quic_close(strm)
        return 0
    }
    mut tot = n0
    while tot < 4096 {
        let m = io_quic_read(strm, rx, tot, 4096 - tot, 3000)
        if m <= 0 { break }
        tot += m
    }

    mut out = u8_buf(512)
    if u8_find(rx, 0, tot, "/slow") >= 0 {
        io_sleep(350)
        mut p = h3_write_varint(out, 0, 1)
        p = h3_write_varint(out, p, 3)
        out[p] = 0; out[p + 1] = 0; out[p + 2] = 217
        p += 3
        let _w = io_quic_write(strm, out, 0, p, 1, 500)
    } else if u8_find(rx, 0, tot, "/echo") >= 0 {
        // Parse HEADERS then DATA frames to extract posted body
        mut iv = i64_buf(2)
        mut rp = h3_read_varint(rx, 0, tot, iv)
        rp = h3_read_varint(rx, rp, tot, iv)
        rp += iv[0]
        mut bpos = 0
        mut blen = 0
        if rp < tot {
            rp = h3_read_varint(rx, rp, tot, iv)
            if rp >= 0 && iv[0] == 0 {
                rp = h3_read_varint(rx, rp, tot, iv)
                if rp >= 0 { bpos = rp; blen = iv[0] }
            }
        }
        mut p = h3_write_varint(out, 0, 1)
        p = h3_write_varint(out, p, 8)
        // [0, 0] + Literal static name ref :status (idx 24 -> 01 0 1 15, + 9) + len 3 + "201"
        out[p] = 0; out[p + 1] = 0; out[p + 2] = 95; out[p + 3] = 9
        out[p + 4] = 3; p += 5
        p += u8_write_str(out, p, "201")
        p = h3_write_varint(out, p, 0)
        p = h3_write_varint(out, p, blen)
        if blen > 0 { buf_copy(out, p, rx, bpos, blen); p += blen }
        let _w = io_quic_write(strm, out, 0, p, 1, 3000)
    } else if u8_find(rx, 0, tot, "/item") >= 0 {
        let _w = srv_h3_write_item_resp(strm)
    } else {
        mut p = h3_write_varint(out, 0, 1)
        p = h3_write_varint(out, p, 3)
        out[p] = 0; out[p + 1] = 0; out[p + 2] = 217; p += 3
        p = h3_write_varint(out, p, 0)
        p = h3_write_varint(out, p, 4)
        p += u8_write_str(out, p, "m-ok")
        let _w = io_quic_write(strm, out, 0, p, 1, 3000)
    }
    io_quic_close(strm)
    return 1
}

fn srv_h3_accept_loop(lis: int, cert: str, key: str, m_stop: Mutex<i64_buf>) -> int {
    let qconn = io_quic_accept(lis, 5000)
    if qconn < 0 { return -1 }
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let s = io_quic_accept_stream(qconn, 50)
        if s >= 0 {
            spawn srv_h3_stream_worker(s)
        } else if s != -60 {
            break
        }
    }
    io_quic_close(qconn)
    return 0
}

fn test_http3_quic_qpack_multiplex_and_cts() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    let sctx = http3_ctx_new(0, cert, key)
    let cctx = http3_ctx_new(2, "", "")
    if sctx <= 0 || cctx <= 0 { return 2301 }

    let lis = io_quic_listen(sctx, "127.0.0.1", 0)
    if lis < 0 { http3_ctx_close(cctx); http3_ctx_close(sctx); return 2302 }
    let port = io_quic_port(lis)
    let m_stop = mutex(i64_buf(2))
    let st = spawn srv_h3_accept_loop(lis, cert, key, m_stop)

    let conn = http3_connect("127.0.0.1", port, cctx, 4000)
    if http3_is_open(conn) != 1 {
        m_stop.lock(s => { s[0] = 1; 0 })
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx)
        return 2303
    }

    mut ex = http_exchange_new(2048, 8192, 32)

    // 1. GET /item: QPACK static + literal Huffman headers + GREASE skip + 2 DATA chunks
    if http3_get(conn, "/item", ex) != 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2304
    }
    let hct = http_resp_header_find(ex, "content-type")
    let hck = http_resp_header_find(ex, "custom-key")
    if http_resp_status(ex) != 200 || http_resp_body_eq(ex, "h3-ok") == 0 || hct < 0 || http_resp_header_val_eq(ex, hct, "application/json") == 0 || hck < 0 || http_resp_header_val_eq(ex, hck, "custom-value") == 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2305
    }

    // 2. POST /echo with body + 201 status via QPACK literal static name ref
    mut ok_cts = http_cts_new_timeout(4000)
    let ok_tok = http_cts_token(ok_cts)
    mut pdata = tst_str_bytes("quic-post")
    if http3_post_bytes_tok(conn, "/echo", pdata, 0, len("quic-post"), ex, ok_tok) != 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2306
    }
    if http_resp_status(ex) != 201 || http_resp_body_eq(ex, "quic-post") == 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2307
    }

    // 3. Concurrent multiplexed QUIC batch_get_tok: 16 requests across 8 workers over 1 QUIC conn
    mut pbuf = u8_buf(512)
    mut poffs = i64_buf(16)
    mut plens = i64_buf(16)
    mut wp = 0
    mut i = 0
    while i < 16 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/multi")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut out_meta = i64_buf(16 * 8)
    mut out_bodies = u8_buf(1024)
    let oks = http3_batch_get_tok(conn, pbuf, poffs, plens, 16, ok_tok, out_meta, out_bodies)
    if oks != 16 || http3_streams_served(conn) < 18 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2308
    }
    i = 0
    while i < 16 {
        let mo = i * 8
        if out_meta[mo] != 0 || out_meta[mo + 1] != 200 || out_meta[mo + 3] != 4 || u8_eq(out_bodies, out_meta[mo + 2], 4, "m-ok") == 0 {
            http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
            http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2309
        }
        i += 1
    }

    // 4. HttpCts manual cancel on /slow (< 250 ms) + byte_budget enforcement
    mut s_cts = http_cts_new()
    let s_tok = http_cts_token(s_cts)
    let t0 = clock_ns()
    let cf = spawn cancel_after_delay(s_cts, 40)
    let rc_s = http3_get_tok(conn, "/slow", ex, s_tok)
    let dt_s = (clock_ns() - t0) / 1000000
    let _cf = await cf
    if rc_s != -110 || http_resp_cancel_reason(ex) != http_cancel_manual() || dt_s >= 250 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2310
    }

    mut bb_cts = http_cts_new()
    http_cts_set_byte_budget(bb_cts, 2)
    let bb_tok = http_cts_token(bb_cts)
    let rc_b = http3_get_tok(conn, "/item", ex, bb_tok)
    if rc_b != -110 || http_resp_cancel_reason(ex) != http_cancel_byte_budget() {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _sw = await st
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2311
    }

    http3_close(conn)
    m_stop.lock(s => { s[0] = 1; 0 })
    if (await st) != 0 { http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx); return 2312 }
    http3_ctx_close(cctx)
    io_quic_close(lis)
    http3_ctx_close(sctx)
    return 0
}

// ---------- Suite 24: Unified `Http` & `HttpOptions` Facade Across HTTP/1.1, HTTP/2 (TLS) & HTTP/3 (QUIC) ----------
fn srv_h2_tls_facade(srv: int, cert: str, key: str) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    if io_tls_alpn(ctx, "h2") != 0 { io_tls_free(ctx); return -11 }

    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -12 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -13 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }
    if io_tls_proto(t) != "h2" { io_tls_free(t); io_close(c); io_tls_free(ctx); return -15 }

    mut rx = u8_buf(4096)
    if srv_h2_read_exact(c, t, rx, 0, 24) != 24 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -16 }
    if srv_h2_write_frame(c, t, 4, 0, 0, dummy, 0) < 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -17 }

    mut hpl = u8_buf(256)
    mut dpl = u8_buf(256)
    while 1 {
        if srv_h2_read_exact(c, t, rx, 0, 9) != 9 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(c, t, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(c, t, 4, 1, 0, dummy, 0)
        } else if ftype == 1 && (fflags & 1) != 0 {
            mut hp = 0
            hpl[hp] = 136; hp += 1 // :status: 200
            hpl[hp] = 0; hp += 1
            hpl[hp] = 12; hp += 1; hp += u8_write_str(hpl, hp, "content-type")
            hpl[hp] = 10; hp += 1; hp += u8_write_str(hpl, hp, "text/plain")
            if srv_h2_write_frame(c, t, 1, 4, sid, hpl, hp) < 0 { break }
            let dp = u8_write_str(dpl, 0, "slot-ok")
            if srv_h2_write_frame(c, t, 0, 1, sid, dpl, dp) < 0 { break }
        } else if ftype == 0 && (fflags & 1) != 0 {
            mut hp = 0
            hpl[hp] = 8; hp += 1 // literal without indexing :status
            hpl[hp] = 3; hp += 1; hp += u8_write_str(hpl, hp, "201")
            if srv_h2_write_frame(c, t, 1, 4, sid, hpl, hp) < 0 { break }
            if flen > 0 { buf_copy(dpl, 0, rx, 0, flen) }
            if srv_h2_write_frame(c, t, 0, 1, sid, dpl, flen) < 0 { break }
        } else if ftype == 7 {
            break
        }
    }
    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return 0
}

fn facade_exercise(
    factory: HttpFactory,
    port: int,
    opts: HttpOptions,
    exp_ct: str,
    exp_get: str,
    exp_batch: str,
    check_budget: int
) -> int {
    mut h = factory.client("127.0.0.1", port, opts)
    if h.is_open() != 1 { return 1 }
    h.timeout(4000)

    // 1. Concurrent non-blocking async: get_async + await_any + await_req
    let a0 = h.get_async("/item")
    let a1 = h.get_async("/item")
    if a0 < 0 || a1 < 0 { h.close(); return 2 }
    let first = h.await_any()
    if first < 0 || h.status() != 200 || h.body() != exp_get {
        h.close(); return 3
    }
    if h.header("content-type") != exp_ct || h.header_eq("content-type", exp_ct) == 0 {
        h.close(); return 4
    }
    mut other = a1
    if first == a1 { other = a0 }
    if h.await_req(other) != 0 || h.status() != 200 || h.body() != exp_get {
        h.close(); return 5
    }

    // 2. Direct fiber-async POST
    if h.post("/echo", "unified-ok") != 0 || h.status() != 201 || h.body_eq("unified-ok") == 0 {
        h.close(); return 6
    }

    // 3. Parallel multiplexed batch_get
    mut pbuf = u8_buf(256)
    mut poffs = i64_buf(8)
    mut plens = i64_buf(8)
    mut wp = 0
    mut i = 0
    while i < 8 {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/multi")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut out_meta = i64_buf(64)
    mut out_bodies = u8_buf(512)
    let oks = h.batch_get(pbuf, poffs, plens, 8, out_meta, out_bodies)
    if oks != 8 { h.close(); return 7 }
    i = 0
    while i < 8 {
        let mo = i * 8
        if out_meta[mo] != 0 || out_meta[mo + 1] != 200 || out_meta[mo + 3] != len(exp_batch) {
            h.close(); return 8
        }
        if u8_eq(out_bodies, out_meta[mo + 2], len(exp_batch), exp_batch) == 0 {
            h.close(); return 9
        }
        i += 1
    }

    // 4. Zero-alloc chunked streaming (2-byte chunks across all 3 protocols)
    if h.stream_get("/item") != 0 { h.close(); return 10 }
    mut chunk = u8_buf(4)
    mut acc = u8_buf(64)
    mut tot = 0
    while 1 {
        let nr = h.stream_read(chunk, 0, 2)
        if nr < 0 { h.stream_close(); h.close(); return 11 }
        if nr == 0 { break }
        buf_copy(acc, tot, chunk, 0, nr)
        tot += nr
    }
    if h.status() != 200 || h.header("content-type") != exp_ct {
        h.stream_close(); h.close(); return 12
    }
    if tot != len(exp_get) || h.stream_total_read() != tot || u8_eq(acc, 0, tot, exp_get) == 0 {
        h.stream_close(); h.close(); return 13
    }
    h.stream_close()

    if check_budget != 0 {
        h.byte_budget(2)
        if h.get("/item") != -110 || h.cancel_reason() != http_cancel_byte_budget() {
            h.close(); return 14
        }
    }

    h.close()
    return 0
}

fn test_singleton_factory_unified_async_streaming_v1_v2_v3() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    // ONE application singleton factory shared across all clients & protocols
    let factory = http_factory_with_ca(32, 32, cert)

    // 1. Shared keep-alive pool proof across 2 clients + unified HTTP/1.1 facade
    let s1 = io_listen("127.0.0.1", 0, 16)
    if s1 < 0 { factory.close(); return 2401 }
    let p1 = io_socket(s1, 1)
    let st1_stop = mutex(i64_buf(2))
    let st1 = spawn srv_async2_accept(s1, st1_stop)

    let o_def = HttpOptions {}
    let o1 = HttpOptions { version: 1 }
    mut c1 = factory.client("127.0.0.1", p1, o_def)
    mut c2 = factory.client("127.0.0.1", p1, o1)
    if c1.get("/item") != 0 || c1.status() != 200 { c1.close(); c2.close(); factory.close(); return 2405 }
    c1.close()
    if c2.get("/item") != 0 || c2.status() != 200 { c2.close(); factory.close(); return 2406 }
    c2.close()
    mut fstats = i64_buf(24)
    factory.stats(fstats)
    if fstats[1] != 1 || fstats[2] < 1 {
        st1_stop.lock(s => { s[0] = 1; 0 }); let _w = await st1; io_close(s1); factory.close(); return 2407
    }

    let r1 = facade_exercise(factory, p1, o1, "text/plain", "slot-ok", "slot-ok", 0)
    st1_stop.lock(s => { s[0] = 1; 0 })
    let _w1 = await st1
    io_close(s1)
    if r1 != 0 { factory.close(); return 2410 + r1 }

    // 2. HTTP/2 over TLS ALPN "h2" via SAME factory & facade_exercise (only opts changed!)
    let s2 = io_listen("127.0.0.1", 0, 8)
    if s2 < 0 { factory.close(); return 2402 }
    let p2 = io_socket(s2, 1)
    let st2 = spawn srv_h2_tls_facade(s2, cert, key)

    let o2 = HttpOptions { version: 2, tls: 1, timeout_ms: 4000 }
    let r2 = facade_exercise(factory, p2, o2, "text/plain", "slot-ok", "slot-ok", 0)
    if (await st2) != 0 { io_close(s2); factory.close(); return 2430 }
    io_close(s2)
    if r2 != 0 { factory.close(); return 2430 + r2 }

    // 3. HTTP/3 over OpenSSL 3.5 QUIC via SAME factory & facade_exercise (only opts changed!)
    let sc3 = http3_ctx_new(0, cert, key)
    if sc3 <= 0 { factory.close(); return 2403 }
    let lis3 = io_quic_listen(sc3, "127.0.0.1", 0)
    if lis3 < 0 { http3_ctx_close(sc3); factory.close(); return 2404 }
    let p3 = io_quic_port(lis3)
    let st3_stop = mutex(i64_buf(2))
    let st3 = spawn srv_h3_accept_loop(lis3, cert, key, st3_stop)

    let o3 = HttpOptions { ..http_options(), version: 3, insecure: 1 }
    let r3 = facade_exercise(factory, p3, o3, "application/json", "h3-ok", "m-ok", 1)
    st3_stop.lock(s => { s[0] = 1; 0 })
    if (await st3) != 0 { io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2450 }
    io_quic_close(lis3)
    http3_ctx_close(sc3)
    if factory.clients_created() < 5 { factory.close(); return 2469 }
    factory.close()
    if r3 != 0 { return 2450 + r3 }

    return 0
}

// ---------- Suite 25: C#-Style Auto Protocol Negotiation (ALPN + Alt-Svc + Per-Origin Cache + Policies) ----------
fn srv_h2_tls_altsvc(srv: int, cert: str, key: str, h3_port: int) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    if io_tls_alpn(ctx, "h2") != 0 { io_tls_free(ctx); return -11 }

    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -12 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -13 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }

    mut rx = u8_buf(4096)
    if srv_h2_read_exact(c, t, rx, 0, 24) != 24 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -16 }
    if srv_h2_write_frame(c, t, 4, 0, 0, dummy, 0) < 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -17 }

    mut alt_val = u8_buf(64)
    mut av_p = u8_write_str(alt_val, 0, "h3=")
    alt_val[av_p] = 34; av_p += 1 // '"'
    alt_val[av_p] = 58; av_p += 1 // ':'
    av_p += u8_write_int(alt_val, av_p, h3_port)
    alt_val[av_p] = 34; av_p += 1 // '"'
    av_p += u8_write_str(alt_val, av_p, "; ma=3600")

    mut hpl = u8_buf(256)
    mut dpl = u8_buf(256)
    while 1 {
        if srv_h2_read_exact(c, t, rx, 0, 9) != 9 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(c, t, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(c, t, 4, 1, 0, dummy, 0)
        } else if ftype == 1 && (fflags & 1) != 0 {
            mut hp = 0
            hpl[hp] = 136; hp += 1 // :status: 200
            hpl[hp] = 0; hp += 1
            hpl[hp] = 7; hp += 1; hp += u8_write_str(hpl, hp, "alt-svc")
            hpl[hp] = av_p; hp += 1
            buf_copy(hpl, hp, alt_val, 0, av_p); hp += av_p
            if srv_h2_write_frame(c, t, 1, 4, sid, hpl, hp) < 0 { break }
            let dp = u8_write_str(dpl, 0, "h2-alt")
            if srv_h2_write_frame(c, t, 0, 1, sid, dpl, dp) < 0 { break }
        } else if ftype == 7 {
            break
        }
    }
    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return 0
}

fn srv_h1_tls_single_accept(srv: int, cert: str, key: str, expect_req: int) -> int {
    // Plain TLS server without ALPN "h2"; accepts EXACTLY ONE TCP connection!
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -11 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -12 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -13 }

    if expect_req != 0 {
        mut rb = u8_buf(2048)
        if srv_tls_read_req(t, rb, 2048) <= 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }
        mut wb = u8_buf(256)
        mut p = u8_write_str(wb, 0, "HTTP/1.1 200 OK")
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "Connection: close")
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "Content-Length: 9")
        p = tst_write_crlf(wb, p)
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "h1-tls-ok")
        if srv_tls_write_all(t, wb, p) < 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -15 }
    } else {
        mut rb = u8_buf(64)
        let _r = io_tls_net(t, 1, rb, 0, 64, 1000)
    }

    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return 0
}

fn test_auto_protocol_negotiation_alpn_altsvc_and_policies() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    let factory = http_factory_with_ca(32, 32, cert)
    let auto_tls = HttpOptions { tls: 1, insecure: 1, timeout_ms: 4000 }

    // 1 + 2. H2 TLS server advertises Alt-Svc: h3=":PORT_H3"; ma=3600 -> auto H2 then auto-upgrade H3!
    let sc3 = http3_ctx_new(0, cert, key)
    if sc3 <= 0 { factory.close(); return 2501 }
    let lis3 = io_quic_listen(sc3, "127.0.0.1", 0)
    if lis3 < 0 { http3_ctx_close(sc3); factory.close(); return 2502 }
    let p_h3 = io_quic_port(lis3)
    let st3_stop = mutex(i64_buf(2))
    let st3 = spawn srv_h3_accept_loop(lis3, cert, key, st3_stop)

    let s_h2 = io_listen("127.0.0.1", 0, 8)
    if s_h2 < 0 { st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2503 }
    let p_h2 = io_socket(s_h2, 1)
    let st_h2 = spawn srv_h2_tls_altsvc(s_h2, cert, key, p_h3)

    mut c_auto1 = factory.client("127.0.0.1", p_h2, auto_tls)
    if c_auto1.is_open() != 1 || c_auto1.version() != 2 || factory.cached_proto("127.0.0.1", p_h2) != 2 {
        c_auto1.close(); let _wh = await st_h2; io_close(s_h2)
        st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2504
    }
    if c_auto1.get("/item") != 0 || c_auto1.status() != 200 || c_auto1.body_eq("h2-alt") == 0 {
        c_auto1.close(); let _wh = await st_h2; io_close(s_h2)
        st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2505
    }
    // Alt-Svc: h3=":p_h3" must have promoted origin (127.0.0.1, p_h2) in factory cache to H3!
    if factory.cached_proto("127.0.0.1", p_h2) != 3 {
        c_auto1.close(); let _wh = await st_h2; io_close(s_h2)
        st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2506
    }
    c_auto1.close()
    if (await st_h2) != 0 {
        io_close(s_h2); st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2507
    }
    io_close(s_h2)

    // Second client on SAME (127.0.0.1, p_h2) with SAME auto_tls automatically connects via HTTP/3 (QUIC)!
    mut c_auto2 = factory.client("127.0.0.1", p_h2, auto_tls)
    if c_auto2.is_open() != 1 || c_auto2.version() != 3 {
        c_auto2.close(); st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2508
    }
    if c_auto2.get("/item") != 0 || c_auto2.status() != 200 || c_auto2.body_eq("h3-ok") == 0 {
        c_auto2.close(); st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3; io_quic_close(lis3); http3_ctx_close(sc3); factory.close()
        return 2509
    }
    c_auto2.close()
    st3_stop.lock(s => { s[0] = 1; 0 })
    if (await st3) != 0 { io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2512 }
    io_quic_close(lis3)
    http3_ctx_close(sc3)

    // 4. Direct auto on UDP-only QUIC port p_h3b (no TCP listener on p_h3b) -> falls through TCP refused to H3!
    let sc3b = http3_ctx_new(0, cert, key)
    if sc3b <= 0 { factory.close(); return 2524 }
    let lis3b = io_quic_listen(sc3b, "127.0.0.1", 0)
    if lis3b < 0 { http3_ctx_close(sc3b); factory.close(); return 2525 }
    let p_h3b = io_quic_port(lis3b)
    let st3b_stop = mutex(i64_buf(2))
    let st3b = spawn srv_h3_accept_loop(lis3b, cert, key, st3b_stop)

    mut c_udp_h3 = factory.client("127.0.0.1", p_h3b, auto_tls)
    if c_udp_h3.is_open() != 1 || c_udp_h3.version() != 3 || factory.cached_proto("127.0.0.1", p_h3b) != 3 {
        c_udp_h3.close(); st3b_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3b; io_quic_close(lis3b); http3_ctx_close(sc3b); factory.close()
        return 2510
    }
    if c_udp_h3.get("/item") != 0 || c_udp_h3.status() != 200 || c_udp_h3.body_eq("h3-ok") == 0 {
        c_udp_h3.close(); st3b_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3b; io_quic_close(lis3b); http3_ctx_close(sc3b); factory.close()
        return 2511
    }
    c_udp_h3.close()
    st3b_stop.lock(s => { s[0] = 1; 0 })
    if (await st3b) != 0 { io_quic_close(lis3b); http3_ctx_close(sc3b); factory.close(); return 2526 }
    io_quic_close(lis3b)
    http3_ctx_close(sc3b)

    // 3. Single-accept TLS H1.1 server (no ALPN "h2") -> auto fallback seeds live TLS socket (0 extra handshakes)!
    let s_h1 = io_listen("127.0.0.1", 0, 8)
    if s_h1 < 0 { factory.close(); return 2513 }
    let p_h1 = io_socket(s_h1, 1)
    let st_h1 = spawn srv_h1_tls_single_accept(s_h1, cert, key, 1)

    mut c_h1 = factory.client("127.0.0.1", p_h1, auto_tls)
    if c_h1.is_open() != 1 || c_h1.version() != 1 || factory.cached_proto("127.0.0.1", p_h1) != 1 {
        c_h1.close(); let _w = await st_h1; io_close(s_h1); factory.close(); return 2514
    }
    if c_h1.get("/item") != 0 || c_h1.status() != 200 || c_h1.body_eq("h1-tls-ok") == 0 {
        c_h1.close(); let _w = await st_h1; io_close(s_h1); factory.close(); return 2515
    }
    c_h1.close()
    if (await st_h1) != 0 { io_close(s_h1); factory.close(); return 2516 }
    io_close(s_h1)

    // 5. OrLower from version=3 against H2-only server (no QUIC) -> gracefully falls back to H2!
    let s_h2_only = io_listen("127.0.0.1", 0, 8)
    if s_h2_only < 0 { factory.close(); return 2517 }
    let p_h2_only = io_socket(s_h2_only, 1)
    let st_h2_only = spawn srv_h2_tls_facade(s_h2_only, cert, key)

    let opts_or_lower = HttpOptions {
        version: 3,
        policy: http_policy_or_lower(),
        tls: 1,
        insecure: 1,
        timeout_ms: 300
    }
    mut c_or_low = factory.client("127.0.0.1", p_h2_only, opts_or_lower)
    if c_or_low.is_open() != 1 || c_or_low.version() != 2 {
        c_or_low.close(); let _w = await st_h2_only; io_close(s_h2_only); factory.close(); return 2518
    }
    if c_or_low.get("/item") != 0 || c_or_low.status() != 200 || c_or_low.body_eq("slot-ok") == 0 {
        c_or_low.close(); let _w = await st_h2_only; io_close(s_h2_only); factory.close(); return 2519
    }
    c_or_low.close()
    if (await st_h2_only) != 0 { io_close(s_h2_only); factory.close(); return 2520 }
    io_close(s_h2_only)

    // 6. Exact policy v2 against TLS H1.1-only server -> refuses downgrade (is_open == 0)!
    let s_ex = io_listen("127.0.0.1", 0, 8)
    if s_ex < 0 { factory.close(); return 2521 }
    let p_ex = io_socket(s_ex, 1)
    let st_ex = spawn srv_h1_tls_single_accept(s_ex, cert, key, 0)

    let opts_exact = HttpOptions {
        version: 2,
        policy: http_policy_exact(),
        tls: 1,
        insecure: 1,
        timeout_ms: 3000
    }
    mut c_ex = factory.client("127.0.0.1", p_ex, opts_exact)
    let ex_open = c_ex.is_open()
    c_ex.close()
    let _we = await st_ex
    io_close(s_ex)
    if ex_open != 0 { factory.close(); return 2522 }

    factory.clear_proto_cache()
    if factory.cached_proto("127.0.0.1", p_h2) != 0 { factory.close(); return 2523 }
    factory.close()
    return 0
}


// ---------- Suite 26: Advanced `HttpHandler` Pipeline (Onion, Header Injection across H1/H2/H3, Cache, 401 Refresh+Retry, StatusGuard, Mock) ----------
struct RefreshOn401Handler {
    auth: HttpBearerAuthHandler,
    new_tok: str
}
impl HttpHandler for RefreshOn401Handler {
    fn on_response(mut self, mut ctx: HttpContext) -> int {
        if ctx.status() == 401 && ctx.attempt() == 0 {
            let _s = http_bearer_auth_set_token(self.auth, self.new_tok)
            let _r = ctx.retry(0)
        }
        return 0
    }
}

struct MockReplyHandler {
    trigger_path: str,
    code: int,
    body: str
}
impl HttpHandler for MockReplyHandler {
    fn on_request(mut self, mut ctx: HttpContext) -> int {
        if ctx.path() == self.trigger_path {
            return ctx.respond(self.code, self.body)
        }
        return 0
    }
}

fn srv_h1_handler_check(srv: int, cached_hits: atomic_i64) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -10 }
    mut rb = u8_buf(4096)
    mut wb = u8_buf(512)
    mut rm = i64_buf(4)
    while 1 {
        let nr = tst_read_one_req(c, rb, 4096, rm)
        if nr <= 0 { break }
        mut code = 400
        mut cstr = "400 Bad Request"
        mut rbody = "bad"
        if u8_find(rb, 0, nr, "/api/v1/cached") >= 0 {
            let _h = atomic_add(cached_hits, 1)
            code = 200; cstr = "200 OK"; rbody = "cached-v1"
        } else if u8_find(rb, 0, nr, "/api/v1/secret") >= 0 {
            if u8_find(rb, 0, nr, "Bearer fresh-tok") >= 0 {
                code = 200; cstr = "200 OK"; rbody = "authed-ok"
            } else {
                code = 401; cstr = "401 Unauthorized"; rbody = "unauth"
            }
        } else if u8_find(rb, 0, nr, "/api/v1/err503") >= 0 {
            code = 503; cstr = "503 Service Unavailable"; rbody = "busy"
        } else if u8_find(rb, 0, nr, "/api/v1/check") >= 0
            && u8_find(rb, 0, nr, "Bearer tok-1") >= 0
            && u8_find(rb, 0, nr, "x-custom: yes") >= 0
            && u8_find(rb, 0, nr, "x-trace-id: tr-") >= 0 {
            code = 200; cstr = "200 OK"; rbody = "h1-mw-ok"
        }
        mut p = u8_write_str(wb, 0, "HTTP/1.1 ")
        p += u8_write_str(wb, p, cstr)
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "Connection: keep-alive")
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "Content-Length: ")
        p += u8_write_int(wb, p, len(rbody))
        p = tst_write_crlf(wb, p)
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, rbody)
        if tst_send_all(c, wb, 0, p) < 0 { break }
    }
    io_close(c)
    return 0
}

fn srv_h2_tls_handler_check(srv: int, cert: str, key: str) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    if io_tls_alpn(ctx, "h2") != 0 { io_tls_free(ctx); return -11 }

    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -12 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -13 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }

    mut rx = u8_buf(4096)
    if srv_h2_read_exact(c, t, rx, 0, 24) != 24 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -16 }
    if srv_h2_write_frame(c, t, 4, 0, 0, dummy, 0) < 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -17 }

    mut hpl = u8_buf(256)
    mut dpl = u8_buf(256)
    while 1 {
        if srv_h2_read_exact(c, t, rx, 0, 9) != 9 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(c, t, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(c, t, 4, 1, 0, dummy, 0)
        } else if ftype == 1 && (fflags & 1) != 0 {
            mut ok = 0
            if u8_find(rx, 0, flen, "/api/v1/check") >= 0
                && u8_find(rx, 0, flen, "Bearer tok-1") >= 0
                && u8_find(rx, 0, flen, "x-custom") >= 0
                && u8_find(rx, 0, flen, "yes") >= 0
                && u8_find(rx, 0, flen, "x-trace-id") >= 0
                && u8_find(rx, 0, flen, "tr-") >= 0 {
                ok = 1
            }
            mut hp = 0
            if ok != 0 {
                hpl[hp] = 136; hp += 1 // :status 200
            } else {
                hpl[hp] = 8; hp += 1; hpl[hp] = 3; hp += 1; hp += u8_write_str(hpl, hp, "400")
            }
            if srv_h2_write_frame(c, t, 1, 4, sid, hpl, hp) < 0 { break }
            mut rbody = "bad"
            if ok != 0 { rbody = "h2-mw-ok" }
            let dp = u8_write_str(dpl, 0, rbody)
            if srv_h2_write_frame(c, t, 0, 1, sid, dpl, dp) < 0 { break }
        } else if ftype == 7 {
            break
        }
    }
    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return 0
}

fn srv_h3_handler_worker(strm: int) -> int {
    mut rx = u8_buf(4096)
    let n0 = io_quic_read(strm, rx, 0, 4096, 3000)
    if n0 <= 0 { io_quic_close(strm); return 0 }
    if rx[0] == 0 { io_quic_close(strm); return 0 }
    mut tot = n0
    while tot < 4096 {
        let m = io_quic_read(strm, rx, tot, 4096 - tot, 3000)
        if m <= 0 { break }
        tot += m
    }
    mut ok = 0
    if u8_find(rx, 0, tot, "/api/v1/check") >= 0
        && u8_find(rx, 0, tot, "Bearer tok-1") >= 0
        && u8_find(rx, 0, tot, "x-custom") >= 0
        && u8_find(rx, 0, tot, "yes") >= 0
        && u8_find(rx, 0, tot, "x-trace-id") >= 0
        && u8_find(rx, 0, tot, "tr-") >= 0 {
        ok = 1
    }
    mut out = u8_buf(256)
    mut p = h3_write_varint(out, 0, 1)
    if ok != 0 {
        p = h3_write_varint(out, p, 3)
        out[p] = 0; out[p + 1] = 0; out[p + 2] = 217; p += 3
        p = h3_write_varint(out, p, 0)
        p = h3_write_varint(out, p, 8)
        p += u8_write_str(out, p, "h3-mw-ok")
    } else {
        p = h3_write_varint(out, p, 8)
        out[p] = 0; out[p + 1] = 0; out[p + 2] = 95; out[p + 3] = 9; out[p + 4] = 3; p += 5
        p += u8_write_str(out, p, "400")
        p = h3_write_varint(out, p, 0)
        p = h3_write_varint(out, p, 3)
        p += u8_write_str(out, p, "bad")
    }
    let _w = io_quic_write(strm, out, 0, p, 1, 3000)
    io_quic_close(strm)
    return 0
}

fn srv_h3_handler_accept_loop(lis: int, m_stop: Mutex<i64_buf>) -> int {
    let qconn = io_quic_accept(lis, 5000)
    if qconn < 0 { return -1 }
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let s = io_quic_accept_stream(qconn, 50)
        if s >= 0 { spawn srv_h3_handler_worker(s) }
        else if s != -60 { break }
    }
    io_quic_close(qconn)
    return 0
}

fn test_advanced_http_handlers_onion_auth_cache_retry_h1_h2_h3() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    let factory = http_factory_with_ca(32, 32, cert)
    mut metrics = http_metrics_handler()
    if factory.add_handler(metrics) != 1 { factory.close(); return 2601 }
    if factory.add_handler(http_trace_id_handler("x-trace-id", "tr-")) != 2 { factory.close(); return 2602 }
    if factory.handler_count() != 2 { factory.close(); return 2603 }

    mut base_h = http_base_path_handler("/api/v1")
    mut auth_h = http_bearer_auth_handler("tok-1")
    mut auth_clone = HttpBearerAuthHandler { tok_buf: auth_h.tok_buf, tok_len: auth_h.tok_len }
    mut custom_h = http_header_handler("x-custom", "yes")
    mut cache_h = http_cache_handler(8, 5000)
    mut refresh_h = RefreshOn401Handler { auth: auth_clone, new_tok: "fresh-tok" }
    mut guard_h = http_status_guard_handler(400)
    mut mock_h = MockReplyHandler { trigger_path: "/api/v1/mock", code: 202, body: "mocked-mw" }

    // 1. HTTP/1.1: header injection + base-path + Cache HIT + 401 refresh & replay + StatusGuard + Mock short-circuit
    let s1 = io_listen("127.0.0.1", 0, 8)
    if s1 < 0 { factory.close(); return 2604 }
    let p1 = io_socket(s1, 1)
    let cached_hits = atomic_i64(0)
    let st1 = spawn srv_h1_handler_check(s1, cached_hits)

    let o1 = HttpOptions { version: 1, retries: 0, timeout_ms: 4000 }
    mut c1 = factory.client("127.0.0.1", p1, o1)
    if c1.is_open() != 1 { c1.close(); io_close(s1); factory.close(); return 2605 }
    c1.add_handler(base_h)
    c1.add_handler(auth_h)
    c1.add_handler(custom_h)
    c1.add_handler(guard_h)
    c1.add_handler(refresh_h)
    c1.add_handler(cache_h)
    c1.add_handler(mock_h)
    if c1.handler_count() != 7 { c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2606 }

    if c1.get("/check") != 0 || c1.status() != 200 || c1.body_eq("h1-mw-ok") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2607
    }

    // Cache miss -> hits server once; second call -> short-circuit hit (server count stays 1!)
    if c1.get("/cached") != 0 || c1.status() != 200 || c1.body_eq("cached-v1") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2608
    }
    if c1.get("/cached") != 0 || c1.status() != 200 || c1.body_eq("cached-v1") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2609
    }
    // /check missed (1) + first /cached missed (2); second /cached hit (1) while server hits stayed 1
    if atomic_load(cached_hits) != 1 || http_cache_misses(cache_h) != 2 || http_cache_hits(cache_h) != 1 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2610
    }

    // Mock short-circuit inside client pipeline (unwinds metrics short_circuits counter!)
    if c1.get("/mock") != 0 || c1.status() != 202 || c1.body_eq("mocked-mw") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2611
    }
    if http_metrics_short_circuits(metrics) != 2 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2612
    }

    // Custom 401 -> RefreshOn401Handler rotates token -> transparent replay returns 200 "authed-ok"!
    if c1.get("/secret") != 0 || c1.status() != 200 || c1.body_eq("authed-ok") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2613
    }

    // HttpStatusGuardHandler marks 503 as error (-115) while preserving status == 503
    if c1.get("/err503") != http_err_status() || c1.status() != 503 || c1.err() != http_err_status() {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2614
    }
    c1.close()
    if (await st1) != 0 { io_close(s1); factory.close(); return 2615 }
    io_close(s1)

    // Restore token for HTTP/2 & HTTP/3 header checks
    http_bearer_auth_set_token(auth_h, "tok-1")

    // 2. HTTP/2 (TLS ALPN "h2"): same factory + client handlers inject path & headers via HPACK
    let s2 = io_listen("127.0.0.1", 0, 8)
    if s2 < 0 { factory.close(); return 2616 }
    let p2 = io_socket(s2, 1)
    let st2 = spawn srv_h2_tls_handler_check(s2, cert, key)

    let o2 = HttpOptions { version: 2, tls: 1, insecure: 1, timeout_ms: 4000 }
    mut c2 = factory.client("127.0.0.1", p2, o2)
    if c2.is_open() != 1 { c2.close(); let _w = await st2; io_close(s2); factory.close(); return 2617 }
    c2.add_handler(http_base_path_handler("/api/v1"))
    c2.add_handler(auth_h)
    c2.add_handler(http_header_handler("x-custom", "yes"))
    if c2.get("/check") != 0 || c2.status() != 200 || c2.body_eq("h2-mw-ok") == 0 {
        c2.close(); let _w = await st2; io_close(s2); factory.close(); return 2618
    }
    c2.close()
    if (await st2) != 0 { io_close(s2); factory.close(); return 2619 }
    io_close(s2)

    // 3. HTTP/3 (QUIC): same factory + client handlers inject path & headers via QPACK
    let sc3 = http3_ctx_new(0, cert, key)
    if sc3 <= 0 { factory.close(); return 2620 }
    let lis3 = io_quic_listen(sc3, "127.0.0.1", 0)
    if lis3 < 0 { http3_ctx_close(sc3); factory.close(); return 2621 }
    let p3 = io_quic_port(lis3)
    let st3_stop = mutex(i64_buf(2))
    let st3 = spawn srv_h3_handler_accept_loop(lis3, st3_stop)

    let o3 = HttpOptions { version: 3, insecure: 1, timeout_ms: 4000 }
    mut c3 = factory.client("127.0.0.1", p3, o3)
    if c3.is_open() != 1 {
        c3.close(); st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3
        io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2622
    }
    c3.add_handler(http_base_path_handler("/api/v1"))
    c3.add_handler(auth_h)
    c3.add_handler(http_header_handler("x-custom", "yes"))
    if c3.get("/check") != 0 || c3.status() != 200 || c3.body_eq("h3-mw-ok") == 0 {
        c3.close(); st3_stop.lock(s => { s[0] = 1; 0 }); let _w = await st3
        io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2623
    }
    c3.close()
    st3_stop.lock(s => { s[0] = 1; 0 })
    if (await st3) != 0 { io_quic_close(lis3); http3_ctx_close(sc3); factory.close(); return 2624 }
    io_quic_close(lis3)
    http3_ctx_close(sc3)

    // Verify HttpMetricsHandler captured all attempts (including retry attempt 0 = 401 & attempt 1 = 200, plus guard -115)
    if http_metrics_total(metrics) < 9 || http_metrics_ok_2xx(metrics) < 7 || http_metrics_transport_err(metrics) < 1 || http_metrics_max_ns(metrics) <= 0 {
        factory.close()
        return 2625
    }

    factory.close()
    return 0
}


// ---------- Suite 27: Fluent `HttpFactoryBuilder` & `HttpClientBuilder` Alternative ----------
fn test_factory_and_client_builders_fluent_api() -> int {
    if io_argc() < 2 { return 0 }
    let cert = io_arg(0)
    let key = io_arg(1)

    mut metrics = http_metrics_handler()
    let factory = http_factory_builder()
        .max_conns(32, 32)
        .ca_file(cert)
        .handler(metrics)
        .trace_id("x-trace-id", "tr-")
        .build()
    if factory.handler_count() != 2 { factory.close(); return 2701 }

    // Client #1: HTTP/1.1 via fluent factory.builder(...) + external HttpOptions
    let s1 = io_listen("127.0.0.1", 0, 8)
    if s1 < 0 { factory.close(); return 2702 }
    let p1 = io_socket(s1, 1)
    let cached_hits = atomic_i64(0)
    let st1 = spawn srv_h1_handler_check(s1, cached_hits)

    let o1 = HttpOptions {
        version: 1,
        retries: 0,
        timeout_ms: 4000
    }
    mut c1 = factory.builder("127.0.0.1", p1)
        .options(o1)
        .base_path("/api/v1")
        .bearer_auth("tok-1")
        .header("x-custom", "yes")
        .cache(8, 5000)
        .status_guard(400)
        .build()
    if c1.is_open() != 1 || c1.handler_count() != 5 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2703
    }
    if c1.get("/check") != 0 || c1.status() != 200 || c1.body_eq("h1-mw-ok") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2704
    }
    if c1.get("/cached") != 0 || c1.status() != 200 || c1.body_eq("cached-v1") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2705
    }
    if c1.get("/cached") != 0 || c1.status() != 200 || c1.body_eq("cached-v1") == 0 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2706
    }
    if atomic_load(cached_hits) != 1 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2707
    }
    if c1.get("/err503") != http_err_status() || c1.status() != 503 {
        c1.close(); let _w = await st1; io_close(s1); factory.close(); return 2708
    }
    c1.close()
    if (await st1) != 0 { io_close(s1); factory.close(); return 2709 }
    io_close(s1)

    // Client #2: HTTPS auto-negotiated HTTP/2 (NO version in opts!) via fluent factory.builder(...)
    let s2 = io_listen("127.0.0.1", 0, 8)
    if s2 < 0 { factory.close(); return 2710 }
    let p2 = io_socket(s2, 1)
    let st2 = spawn srv_h2_tls_handler_check(s2, cert, key)

    let o2 = HttpOptions {
        tls: 1,
        insecure: 1,
        timeout_ms: 4000
    }
    mut c2 = factory.builder("127.0.0.1", p2)
        .options(o2)
        .base_path("/api/v1")
        .bearer_auth("tok-1")
        .header("x-custom", "yes")
        .build()
    if c2.is_open() != 1 || c2.version() != 2 {
        c2.close(); let _w = await st2; io_close(s2); factory.close(); return 2711
    }
    if c2.get("/check") != 0 || c2.status() != 200 || c2.body_eq("h2-mw-ok") == 0 {
        c2.close(); let _w = await st2; io_close(s2); factory.close(); return 2712
    }
    c2.close()
    if (await st2) != 0 { io_close(s2); factory.close(); return 2713 }
    io_close(s2)

    if factory.clients_created() != 2 { factory.close(); return 2714 }
    if http_metrics_total(metrics) < 5 || http_metrics_ok_2xx(metrics) < 4 || http_metrics_short_circuits(metrics) < 1 || http_metrics_transport_err(metrics) < 1 {
        factory.close(); return 2715
    }

    factory.close()
    return 0
}

struct TstCompFixture {
    buf: u8_buf,
    len: int
}

fn tst_make_comp_fixture(s: str, is_zstd: int) -> TstCompFixture {
    let sl = len(s)
    mut src = u8_buf(sl + 8)
    let ml = u8_write_str(src, 0, s)
    mut dst = u8_buf(sl + 256)
    mut cn = 0
    if is_zstd != 0 {
        cn = io_zstd(5, src, 0, ml, dst)
    } else {
        cn = io_gzip(6, src, 0, ml, dst)
    }
    return TstCompFixture { buf: dst, len: cn }
}

fn srv_h1_suite28(srv: int, gz: TstCompFixture, zs: TstCompFixture) -> int {
    let c = io_net_accept(srv, 5000)
    if c < 0 { return -10 }
    mut rb = u8_buf(8192)
    mut wb = u8_buf(8192)
    mut comp_dst = u8_buf(2048)
    mut rm = i64_buf(4)
    while 1 {
        let nr = tst_read_one_req(c, rb, 8192, rm)
        if nr <= 0 { break }
        let hdr_end = rm[0]
        let bstart = hdr_end + 4
        let blen = rm[1]
        mut code = 400
        mut cstr = "400 Bad Request"
        mut eh1 = ""
        mut eh2 = ""
        mut eh3 = ""
        mut use_bytes = 0
        mut body_bytes_len = 0
        mut rbody = "bad"

        if u8_find(rb, 0, hdr_end, "GET /auth ") >= 0 {
            if u8_find(rb, 0, hdr_end, "Basic dXNlcjpzM2NyM3Q=") >= 0
                && u8_find(rb, 0, hdr_end, "gzip, zstd") >= 0 {
                code = 200; cstr = "200 OK"; rbody = "auth-ok"
            } else {
                code = 401; cstr = "401 Unauthorized"; rbody = "no-auth"
            }
        } else if u8_find(rb, 0, hdr_end, "GET /set-cookies ") >= 0 {
            code = 200; cstr = "200 OK"; rbody = "cookies-set"
            eh1 = "Set-Cookie: sid=abc123; Path=/app; HttpOnly"
            eh2 = "Set-Cookie: theme=dark; Path=/"
            eh3 = "Set-Cookie: sec=topsecret; Path=/; Secure"
        } else if u8_find(rb, 0, hdr_end, "GET /app/check-cookies?") >= 0 {
            let p_sid = u8_find(rb, 0, hdr_end, "sid=abc123")
            let p_thm = u8_find(rb, 0, hdr_end, "theme=dark")
            let p_sec = u8_find(rb, 0, hdr_end, "sec=topsecret")
            if p_sid >= 0 && p_thm >= 0 && p_sid < p_thm && p_sec < 0 {
                code = 200; cstr = "200 OK"; rbody = "app-cookies-ok"
            }
        } else if u8_find(rb, 0, hdr_end, "GET /other/check-cookies ") >= 0 {
            if u8_find(rb, 0, hdr_end, "theme=dark") >= 0
                && u8_find(rb, 0, hdr_end, "sid=abc123") < 0
                && u8_find(rb, 0, hdr_end, "sec=topsecret") < 0 {
                code = 200; cstr = "200 OK"; rbody = "other-cookies-ok"
            }
        } else if u8_find(rb, 0, hdr_end, "GET /del-cookie ") >= 0 {
            code = 200; cstr = "200 OK"; rbody = "deleted"
            eh1 = "Set-Cookie: theme=gone; Path=/; Max-Age=0"
        } else if u8_find(rb, 0, hdr_end, "GET /app/after-del ") >= 0 {
            if u8_find(rb, 0, hdr_end, "sid=abc123") >= 0 && u8_find(rb, 0, hdr_end, "theme=") < 0 {
                code = 200; cstr = "200 OK"; rbody = "after-del-ok"
            }
        } else if u8_find(rb, 0, hdr_end, "POST /redir-302 ") >= 0 {
            if blen == 9 && u8_eq(rb, bstart, 9, "payload-1") != 0 {
                code = 302; cstr = "302 Found"; rbody = "go"
                eh1 = "Set-Cookie: rtoken=r99; Path=/"
                eh2 = "Location: /redir-target"
            }
        } else if u8_find(rb, 0, hdr_end, "GET /redir-target ") >= 0 {
            if blen == 0 && u8_find(rb, 0, hdr_end, "rtoken=r99") >= 0 {
                code = 200; cstr = "200 OK"; rbody = "redir-302-get-ok"
            }
        } else if u8_find(rb, 0, hdr_end, "POST /redir-307 ") >= 0 {
            if blen == 14 && u8_eq(rb, bstart, 14, "keep-this-body") != 0 {
                code = 307; cstr = "307 Temporary Redirect"; rbody = "temp"
                eh1 = "Location: /redir-307-target"
            }
        } else if u8_find(rb, 0, hdr_end, "POST /redir-307-target ") >= 0 {
            if blen == 14 && u8_eq(rb, bstart, 14, "keep-this-body") != 0 {
                code = 200; cstr = "200 OK"; rbody = "redir-307-post-ok"
            }
        } else if u8_find(rb, 0, hdr_end, "GET /loop ") >= 0 {
            code = 302; cstr = "302 Found"; rbody = "loop"
            eh1 = "Location: /loop"
        } else if u8_find(rb, 0, hdr_end, "GET /gzip ") >= 0 {
            if gz.len > 0 {
                code = 200; cstr = "200 OK"
                eh1 = "Content-Encoding: gzip"
                buf_copy(comp_dst, 0, gz.buf, 0, gz.len)
                use_bytes = 1
                body_bytes_len = gz.len
            }
        } else if u8_find(rb, 0, hdr_end, "GET /zstd ") >= 0 {
            if zs.len > 0 {
                code = 200; cstr = "200 OK"
                eh1 = "Content-Encoding: zstd"
                buf_copy(comp_dst, 0, zs.buf, 0, zs.len)
                use_bytes = 1
                body_bytes_len = zs.len
            }
        } else if u8_find(rb, 0, hdr_end, "GET /bad-gzip ") >= 0 {
            code = 200; cstr = "200 OK"; rbody = "not-valid-gzip"
            eh1 = "Content-Encoding: gzip"
        }

        mut bl = len(rbody)
        if use_bytes != 0 { bl = body_bytes_len }
        mut p = u8_write_str(wb, 0, "HTTP/1.1 ")
        p += u8_write_str(wb, p, cstr)
        p = tst_write_crlf(wb, p)
        if len(eh1) > 0 { p += u8_write_str(wb, p, eh1); p = tst_write_crlf(wb, p) }
        if len(eh2) > 0 { p += u8_write_str(wb, p, eh2); p = tst_write_crlf(wb, p) }
        if len(eh3) > 0 { p += u8_write_str(wb, p, eh3); p = tst_write_crlf(wb, p) }
        p += u8_write_str(wb, p, "Connection: keep-alive")
        p = tst_write_crlf(wb, p)
        p += u8_write_str(wb, p, "Content-Length: ")
        p += u8_write_int(wb, p, bl)
        p = tst_write_crlf(wb, p)
        p = tst_write_crlf(wb, p)
        if use_bytes != 0 {
            buf_copy(wb, p, comp_dst, 0, bl)
            p += bl
        } else {
            p += u8_write_str(wb, p, rbody)
        }
        if tst_send_all(c, wb, 0, p) < 0 { break }
    }
    io_close(c)
    return 0
}

fn srv_h2_tls_suite28(srv: int, cert: str, key: str, h2zs: TstCompFixture) -> int {
    let ctx = io_tls_make(0, cert, key)
    if ctx <= 0 { return -10 }
    if io_tls_alpn(ctx, "h2") != 0 { io_tls_free(ctx); return -11 }

    let c = io_net_accept(srv, 5000)
    if c < 0 { io_tls_free(ctx); return -12 }
    let t = io_tls_start(ctx, c, "")
    if t <= 0 { io_close(c); io_tls_free(ctx); return -13 }
    mut dummy = u8_buf(8)
    if io_tls_net(t, 0, dummy, 0, 0, 5000) != 1 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -14 }

    mut rx = u8_buf(4096)
    if srv_h2_read_exact(c, t, rx, 0, 24) != 24 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -16 }
    if srv_h2_write_frame(c, t, 4, 0, 0, dummy, 0) < 0 { io_tls_free(t); io_close(c); io_tls_free(ctx); return -17 }

    mut hpl = u8_buf(256)
    mut dpl = u8_buf(512)
    while 1 {
        if srv_h2_read_exact(c, t, rx, 0, 9) != 9 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if srv_h2_read_exact(c, t, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            let _sa = srv_h2_write_frame(c, t, 4, 1, 0, dummy, 0)
        } else if ftype == 1 && (fflags & 1) != 0 {
            mut ok = 0
            if u8_find(rx, 0, flen, "/secure-check") >= 0
                && u8_find(rx, 0, flen, "sec=topsecret") >= 0
                && u8_find(rx, 0, flen, "rtoken=r99") >= 0 {
                ok = 1
            }
            mut hp = 0
            if ok != 0 {
                hpl[hp] = 136; hp += 1 // :status 200
                hpl[hp] = 0; hp += 1
                hpl[hp] = 16; hp += 1
                hp += u8_write_str(hpl, hp, "content-encoding")
                hpl[hp] = 4; hp += 1
                hp += u8_write_str(hpl, hp, "zstd")
            } else {
                hpl[hp] = 8; hp += 1; hpl[hp] = 3; hp += 1; hp += u8_write_str(hpl, hp, "400")
            }
            if srv_h2_write_frame(c, t, 1, 4, sid, hpl, hp) < 0 { break }
            if ok != 0 {
                if h2zs.len > 0 { buf_copy(dpl, 0, h2zs.buf, 0, h2zs.len) }
                if h2zs.len <= 0 || srv_h2_write_frame(c, t, 0, 1, sid, dpl, h2zs.len) < 0 { break }
            } else {
                let dp = u8_write_str(dpl, 0, "bad")
                if srv_h2_write_frame(c, t, 0, 1, sid, dpl, dp) < 0 { break }
            }
        } else if ftype == 7 {
            break
        }
    }
    io_tls_free(t)
    io_close(c)
    io_tls_free(ctx)
    return 0
}

fn test_cookies_redirects_gzip_zstd_basic_auth_and_query() -> int {
    // 1. URL Encoder + Query Builder + Base64
    let enc = http_url_encode("hello world+a/b?c=1&d=~_.-")
    if enc != "hello%20world%2Ba%2Fb%3Fc%3D1%26d%3D~_.-" { return 2801 }

    let q1 = http_query("/search").add("q", "a b").add_int("page", 2).add("tag", "c++").build()
    if q1 != "/search?q=a%20b&page=2&tag=c%2B%2B" { return 2802 }

    let q2 = http_query("/items?active=1").add("sort", "a&b").build()
    if q2 != "/items?active=1&sort=a%26b" { return 2803 }

    if http_base64_encode("user:s3cr3t") != "dXNlcjpzM2NyM3Q=" { return 2804 }

    // 2. Live HTTP/1.1 tests: Basic Auth, Cookies, Redirects, Gzip, Zstd
    let gz_fx = tst_make_comp_fixture("hello-gzip-decompressed-body-1234567890", 0)
    let zs_fx = tst_make_comp_fixture("hello-zstd-decompressed-body-abcdefghij", 1)
    let h2_zs_fx = tst_make_comp_fixture("h2-tls-zstd-secure-ok", 1)
    if gz_fx.len <= 0 || zs_fx.len <= 0 || h2_zs_fx.len <= 0 { return 2805 }

    let s1 = io_listen("127.0.0.1", 0, 8)
    if s1 < 0 { return 2805 }
    let p1 = io_socket(s1, 1)
    let st1 = spawn srv_h1_suite28(s1, gz_fx, zs_fx)

    let cert = io_arg(0)
    let key = io_arg(1)
    let factory = http_factory_builder().ca_file(cert).build()
    let jar = http_cookie_jar(32)

    mut c1 = factory.builder("127.0.0.1", p1)
        .options(HttpOptions { timeout_ms: 3000 })
        .basic_auth("user", "s3cr3t")
        .cookie_jar(http_cookie_jar_ref(jar))
        .follow_redirects(4)
        .decompress()
        .build()
    if c1.is_open() == 0 { c1.close(); io_close(s1); factory.close(); return 2806 }

    if c1.get("/auth") != 0 || c1.status() != 200 || c1.body_eq("auth-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2807
    }

    if c1.get("/set-cookies") != 0 || c1.status() != 200 || jar.count() != 3 {
        c1.close(); io_close(s1); factory.close(); return 2808
    }
    if jar.get("127.0.0.1", "/app", "sid") != "abc123" || jar.get("127.0.0.1", "/", "sec") != "topsecret" {
        c1.close(); io_close(s1); factory.close(); return 2809
    }

    // Plaintext HTTP/1.1: Secure cookie omitted, longest Path (/app) first
    if c1.get("/app/check-cookies?x=1") != 0 || c1.status() != 200 || c1.body_eq("app-cookies-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2810
    }
    if c1.get("/other/check-cookies") != 0 || c1.status() != 200 || c1.body_eq("other-cookies-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2811
    }

    // Max-Age=0 deletion
    if c1.get("/del-cookie") != 0 || c1.status() != 200 || jar.count() != 2 {
        c1.close(); io_close(s1); factory.close(); return 2812
    }
    if c1.get("/app/after-del") != 0 || c1.status() != 200 || c1.body_eq("after-del-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2813
    }

    // 302 POST -> GET (clears body + picks up Set-Cookie on 302)
    if c1.post("/redir-302", "payload-1") != 0 || c1.status() != 200 || c1.body_eq("redir-302-get-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2814
    }

    // 307 POST -> POST (preserves method and body)
    if c1.post("/redir-307", "keep-this-body") != 0 || c1.status() != 200 || c1.body_eq("redir-307-post-ok") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2815
    }

    // Redirect loop guard -> http_err_too_many_redirects() == -116
    if c1.get("/loop") != http_err_too_many_redirects() {
        c1.close(); io_close(s1); factory.close(); return 2816
    }

    // Live gzip and zstd decompression
    if c1.get("/gzip") != 0 || c1.status() != 200 || c1.body_eq("hello-gzip-decompressed-body-1234567890") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2817
    }
    if c1.get("/zstd") != 0 || c1.status() != 200 || c1.body_eq("hello-zstd-decompressed-body-abcdefghij") == 0 {
        c1.close(); io_close(s1); factory.close(); return 2818
    }

    // Invalid gzip -> http_err_decompress() == -117
    if c1.get("/bad-gzip") != http_err_decompress() {
        c1.close(); io_close(s1); factory.close(); return 2819
    }

    c1.close()
    if (await st1) != 0 { io_close(s1); factory.close(); return 2820 }
    io_close(s1)

    // 3. Shared cookie jar across HTTPS H2 (ALPN "h2") sends Secure cookie + zstd decode
    if io_argc() < 2 { factory.close(); return 2821 }
    let s2 = io_listen("127.0.0.1", 0, 8)
    if s2 < 0 { factory.close(); return 2822 }
    let p2 = io_socket(s2, 1)
    let st2 = spawn srv_h2_tls_suite28(s2, cert, key, h2_zs_fx)

    mut c2 = factory.builder("127.0.0.1", p2)
        .options(HttpOptions { tls: 1, timeout_ms: 3000 })
        .cookie_jar(http_cookie_jar_ref(jar))
        .decompress()
        .build()
    if c2.is_open() == 0 || c2.version() != 2 {
        c2.close(); io_close(s2); factory.close(); return 2823
    }
    if c2.get("/secure-check") != 0 || c2.status() != 200 || c2.body_eq("h2-tls-zstd-secure-ok") == 0 {
        c2.close(); io_close(s2); factory.close(); return 2824
    }

    c2.close()
    if (await st2) != 0 { io_close(s2); factory.close(); return 2825 }
    io_close(s2)
    factory.close()
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_keep_alive_reuse()
    if rc != 0 { return rc }
    rc = test_chunked_headers_post_204()
    if rc != 0 { return rc }
    rc = test_lifetime_and_idle_eviction()
    if rc != 0 { return rc }
    rc = test_stale_keepalive_retry()
    if rc != 0 { return rc }
    rc = test_retries_and_circuit_breaker()
    if rc != 0 { return rc }
    rc = test_concurrent_factory_pool()
    if rc != 0 { return rc }
    rc = test_ct_inflight_and_backoff_cancel()
    if rc != 0 { return rc }
    rc = test_retry_after_and_jitter_modes()
    if rc != 0 { return rc }
    rc = test_sliding_window_ratio_circuit_breaker()
    if rc != 0 { return rc }
    rc = test_rate_limiter_and_bulkhead()
    if rc != 0 { return rc }
    rc = test_hedging_tail_latency()
    if rc != 0 { return rc }
    rc = test_fallback_client()
    if rc != 0 { return rc }
    rc = test_http_cts_instant_shutdown_link2_budgets_reset()
    if rc != 0 { return rc }
    rc = test_retry_budget_storm_protection()
    if rc != 0 { return rc }
    rc = test_aimd_adaptive_concurrency()
    if rc != 0 { return rc }
    rc = test_live_tls_keepalive_and_cancel()
    if rc != 0 { return rc }
    rc = test_http_stream_cl_and_chunked()
    if rc != 0 { return rc }
    rc = test_http_async_pool_and_fan_out()
    if rc != 0 { return rc }
    rc = test_http2_hpack_huffman_and_h2c_multiplex()
    if rc != 0 { return rc }
    rc = test_http2_tls_alpn_h2()
    if rc != 0 { return rc }
    rc = test_http_async_exchange_slots_cts_and_batch_get()
    if rc != 0 { return rc }
    rc = test_http2_exchange_cts_and_batch_get()
    if rc != 0 { return rc }
    rc = test_http3_quic_qpack_multiplex_and_cts()
    if rc != 0 { return rc }
    rc = test_singleton_factory_unified_async_streaming_v1_v2_v3()
    if rc != 0 { return rc }
    rc = test_auto_protocol_negotiation_alpn_altsvc_and_policies()
    if rc != 0 { return rc }
    rc = test_advanced_http_handlers_onion_auth_cache_retry_h1_h2_h3()
    if rc != 0 { return rc }
    rc = test_factory_and_client_builders_fluent_api()
    if rc != 0 { return rc }
    rc = test_cookies_redirects_gzip_zstd_basic_auth_and_query()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
