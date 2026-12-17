// Native Apple Silicon throughput/latency benchmark for http (JIT + AOT, --io --threads 4)
// Concatenate `../../src/lib.r` before this file when running with `rush --io --threads 4`.

fn hb_crlf(mut b: u8_buf, p: int) -> int {
    b[p] = 13; b[p + 1] = 10
    return p + 2
}

fn hb_build_resp(mut b: u8_buf, close_conn: int) -> int {
    mut p = u8_write_str(b, 0, "HTTP/1.1 200 OK")
    p = hb_crlf(b, p)
    p += u8_write_str(b, p, "Content-Type: application/json")
    p = hb_crlf(b, p)
    if close_conn != 0 {
        p += u8_write_str(b, p, "Connection: close")
    } else {
        p += u8_write_str(b, p, "Connection: keep-alive")
    }
    p = hb_crlf(b, p)
    p += u8_write_str(b, p, "Content-Length: 16")
    p = hb_crlf(b, p)
    p = hb_crlf(b, p)
    b[p] = 123; p += 1 // '{'
    b[p] = 34; p += 1  // '"'
    p += u8_write_str(b, p, "ok")
    b[p] = 34; p += 1  // '"'
    p += u8_write_str(b, p, ":true,")
    b[p] = 34; p += 1  // '"'
    p += u8_write_str(b, p, "v")
    b[p] = 34; p += 1  // '"'
    p += u8_write_str(b, p, ":12}")
    return p
}

fn hb_send_all(fd: int, b: u8_buf, n: int) -> int {
    mut s = 0
    while s < n {
        let wn = io_net_write(fd, b, s, n - s, 5000)
        if wn <= 0 { return -1 }
        s += wn
    }
    return s
}

fn hb_read_req(fd: int, mut rbuf: u8_buf, cap: int) -> int {
    mut tot = 0
    while tot < cap {
        let nr = io_net_read(fd, rbuf, tot, cap - tot, 5000)
        if nr <= 0 {
            if tot == 0 && nr == 0 { return 0 }
            return -1
        }
        mut sf = tot - 3
        if sf < 0 { sf = 0 }
        tot += nr
        if http_find_crlfcrlf(rbuf, sf, tot) >= 0 {
            return tot
        }
    }
    return -1
}

fn hb_srv_conn(fd: int, close_conn: int) -> int {
    mut rbuf = u8_buf(1024)
    mut wbuf = u8_buf(256)
    let wlen = hb_build_resp(wbuf, close_conn)
    while 1 {
        let rn = hb_read_req(fd, rbuf, 1024)
        if rn <= 0 { break }
        if hb_send_all(fd, wbuf, wlen) < 0 { break }
        if close_conn != 0 { break }
    }
    io_close(fd)
    return 0
}

fn hb_accept_loop(srv: int, close_conn: int, m_stop: Mutex<i64_buf>) -> int {
    while 1 {
        let done = m_stop.lock(s => s[0])
        if done != 0 { break }
        let c = io_net_accept(srv, 50)
        if c >= 0 {
            spawn hb_srv_conn(c, close_conn)
        }
    }
    return 0
}

fn hb_print_row(mut out: u8_buf, label: str, n: int, ns: int, dials: int, reuses: int) -> int {
    mut p = 0
    p += u8_write_str(out, p, label)
    while p < 30 {
        out[p] = 32
        p += 1
    }
    let ms = ns / 1000000
    let rps = (n * 1000000000) / ns
    let us_x10 = (ns * 10) / (n * 1000)
    let us_w = us_x10 / 10
    let us_f = us_x10 % 10

    p += u8_write_int(out, p, rps)
    p += u8_write_str(out, p, " req/s | ")
    p += u8_write_int(out, p, us_w)
    out[p] = 46; p += 1
    p += u8_write_int(out, p, us_f)
    p += u8_write_str(out, p, " us/req | ")
    p += u8_write_int(out, p, ms)
    p += u8_write_str(out, p, " ms | dials=")
    p += u8_write_int(out, p, dials)
    p += u8_write_str(out, p, " reuses=")
    p += u8_write_int(out, p, reuses)
    out[p] = 10; p += 1
    io_write(1, out, 0, p)
    return 0
}

// Mode 1: Naive baseline (fresh io_net_dial + new buffers + Connection: close per req)
fn bench_baseline_close(port: int, n: int, mut out: u8_buf) -> int {
    mut i = 0
    // Tiny warmup
    while i < 20 {
        let fd = io_net_dial("127.0.0.1", port, 3000)
        if fd < 0 { return -1 }
        mut req = u8_buf(128)
        mut p = u8_write_str(req, 0, "GET /ping HTTP/1.1")
        p = hb_crlf(req, p)
        p += u8_write_str(req, p, "Host: 127.0.0.1")
        p = hb_crlf(req, p)
        p += u8_write_str(req, p, "Connection: close")
        p = hb_crlf(req, p)
        p = hb_crlf(req, p)
        if hb_send_all(fd, req, p) < 0 { io_close(fd); return -2 }
        mut resp = u8_buf(512)
        mut tot = 0
        while tot < 512 {
            let nr = io_net_read(fd, resp, tot, 512 - tot, 3000)
            if nr <= 0 { break }
            tot += nr
        }
        io_close(fd)
        i += 1
    }

    let t0 = clock_ns()
    i = 0
    while i < n {
        let fd = io_net_dial("127.0.0.1", port, 3000)
        if fd < 0 { return -3 }
        mut req = u8_buf(128)
        mut p = u8_write_str(req, 0, "GET /ping HTTP/1.1")
        p = hb_crlf(req, p)
        p += u8_write_str(req, p, "Host: 127.0.0.1")
        p = hb_crlf(req, p)
        p += u8_write_str(req, p, "Connection: close")
        p = hb_crlf(req, p)
        p = hb_crlf(req, p)
        if hb_send_all(fd, req, p) < 0 { io_close(fd); return -4 }
        mut resp = u8_buf(512)
        mut tot = 0
        while tot < 512 {
            let nr = io_net_read(fd, resp, tot, 512 - tot, 3000)
            if nr <= 0 { break }
            tot += nr
        }
        if tot < 20 { io_close(fd); return -5 }
        io_close(fd)
        i += 1
    }
    let dt = clock_ns() - t0
    hb_print_row(out, "Baseline (dial + close):", n, dt, n, 0)
    return 0
}

// Mode 2: http HttpClientFactory Keep-Alive, 1 worker, 1 reusable HttpExchange
fn bench_pooled_single(port: int, n: int, mut out: u8_buf) -> int {
    mut fac = http_factory_new(8, 8)
    let cli = http_factory_create_client(fac, http_config_default("127.0.0.1", port))
    mut ex = http_exchange_new(1024, 2048, 16)

    mut i = 0
    while i < 100 {
        if http_client_get(cli, "/ping", ex) != 0 { http_factory_close(fac); return -11 }
        i += 1
    }

    mut st0 = i64_buf(12)
    http_factory_stats(fac, st0)

    let t0 = clock_ns()
    i = 0
    while i < n {
        if http_client_get(cli, "/ping", ex) != 0 { http_factory_close(fac); return -12 }
        if http_resp_status(ex) != 200 || http_resp_body_len(ex) != 16 { http_factory_close(fac); return -13 }
        i += 1
    }
    let dt = clock_ns() - t0

    mut st1 = i64_buf(12)
    http_factory_stats(fac, st1)
    let dials = st1[1] - st0[1]
    let reuses = st1[2] - st0[2]
    hb_print_row(out, "http (1w, pooled):", n, dt, dials, reuses)
    http_factory_close(fac)
    return 0
}

// Mode 3: http HttpClientFactory Keep-Alive, 4 concurrent workers, 4 pooled sockets
fn bench_worker(cli: HttpClient, iters: int) -> int {
    mut ex = http_exchange_new(1024, 2048, 16)
    mut i = 0
    while i < iters {
        if http_client_get(cli, "/ping", ex) != 0 { return -21 }
        if http_resp_status(ex) != 200 || http_resp_body_len(ex) != 16 { return -22 }
        i += 1
    }
    return 0
}

fn bench_pooled_concurrent(port: int, per_worker: int, mut out: u8_buf) -> int {
    mut fac = http_factory_new(8, 16)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_conns_per_server = 4
    let cli = http_factory_create_client(fac, cfg)

    // Warmup all 4 pooled sockets
    let w1 = spawn bench_worker(cli, 25)
    let w2 = spawn bench_worker(cli, 25)
    let w3 = spawn bench_worker(cli, 25)
    let w4 = spawn bench_worker(cli, 25)
    if (await w1) != 0 || (await w2) != 0 || (await w3) != 0 || (await w4) != 0 {
        http_factory_close(fac)
        return -23
    }

    mut st0 = i64_buf(12)
    http_factory_stats(fac, st0)

    let t0 = clock_ns()
    let t1 = spawn bench_worker(cli, per_worker)
    let t2 = spawn bench_worker(cli, per_worker)
    let t3 = spawn bench_worker(cli, per_worker)
    let t4 = spawn bench_worker(cli, per_worker)
    if (await t1) != 0 || (await t2) != 0 || (await t3) != 0 || (await t4) != 0 {
        http_factory_close(fac)
        return -24
    }
    let dt = clock_ns() - t0

    mut st1 = i64_buf(12)
    http_factory_stats(fac, st1)
    let dials = st1[1] - st0[1]
    let reuses = st1[2] - st0[2]
    hb_print_row(out, "http (4w, pooled):", per_worker * 4, dt, dials, reuses)
    http_factory_close(fac)
    return 0
}

// Mode 4: http HttpAsyncPool (4 pre-spawned kqueue fibers, single-lock await_any_into -> HttpExchange)
fn bench_async_pool(port: int, n: int, mut out: u8_buf) -> int {
    mut fac = http_factory_new(8, 16)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_conns_per_server = 8
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 0
    mut cli = http_factory_create_client(fac, cfg)
    let pool = http_async_pool_new(cli, 4, 16, 256, 512, 16)
    mut ex = http_exchange_new(256, 512, 16)

    // Warmup 64 pipelined requests so workers & sockets are hot
    mut w_done = 0
    mut w_sent = 0
    mut w_inflight = 0
    while w_done < 64 {
        while w_sent < 64 && w_inflight < 16 {
            let s = http_async_submit_get(pool, "/ping")
            if s < 0 { http_async_pool_close(pool); http_factory_close(fac); return -31 }
            w_sent += 1
            w_inflight += 1
        }
        let d = http_async_await_any_into(pool, ex)
        if d < 0 { http_async_pool_close(pool); http_factory_close(fac); return -32 }
        if http_resp_err(ex) != 0 || http_resp_status(ex) != 200 {
            http_async_pool_close(pool); http_factory_close(fac); return -33
        }
        w_inflight -= 1
        w_done += 1
    }

    mut st0 = i64_buf(12)
    http_factory_stats(fac, st0)

    let t0 = clock_ns()
    mut done = 0
    mut sent = 0
    mut inflight = 0
    while done < n {
        while sent < n && inflight < 16 {
            let s = http_async_submit_get(pool, "/ping")
            if s < 0 { http_async_pool_close(pool); http_factory_close(fac); return -34 }
            sent += 1
            inflight += 1
        }
        let d = http_async_await_any_into(pool, ex)
        if d < 0 { http_async_pool_close(pool); http_factory_close(fac); return -35 }
        if http_resp_err(ex) != 0 || http_resp_status(ex) != 200 || http_resp_body_len(ex) != 16 {
            http_async_pool_close(pool); http_factory_close(fac); return -36
        }
        inflight -= 1
        done += 1
    }
    let dt = clock_ns() - t0

    mut st1 = i64_buf(12)
    http_factory_stats(fac, st1)
    let dials = st1[1] - st0[1]
    let reuses = st1[2] - st0[2]
    hb_print_row(out, "http (4w, async):", n, dt, dials, reuses)
    http_async_pool_close(pool)
    http_factory_close(fac)
    return 0
}

// Mode 5: http HttpAsyncPool batch_get (0-alloc sliding-window batch of 100 x 50 = 5,000 GETs)
fn bench_async_batch_get(port: int, total: int, mut out: u8_buf) -> int {
    mut fac = http_factory_new(8, 16)
    mut cfg = http_config_default("127.0.0.1", port)
    cfg.max_conns_per_server = 8
    cfg.max_retries = 0
    cfg.cb_failure_threshold = 0
    mut cli = http_factory_create_client(fac, cfg)
    let pool = http_async_pool_new(cli, 4, 16, 256, 512, 16)

    let bsz = 100
    mut pbuf = u8_buf(bsz * 8)
    mut poffs = i64_buf(bsz)
    mut plens = i64_buf(bsz)
    mut wp = 0
    mut i = 0
    while i < bsz {
        poffs[i] = wp
        let ln = u8_write_str(pbuf, wp, "/ping")
        plens[i] = ln
        wp += ln
        i += 1
    }
    mut rcs = i64_buf(bsz)
    mut sts = i64_buf(bsz)

    // Warmup 1 batch
    if http_async_batch_get(pool, pbuf, poffs, plens, bsz, 0, rcs, sts) != bsz {
        http_async_pool_close(pool); http_factory_close(fac); return -37
    }

    mut st0 = i64_buf(12)
    http_factory_stats(fac, st0)

    let rounds = total / bsz
    let t0 = clock_ns()
    mut r = 0
    while r < rounds {
        let oks = http_async_batch_get(pool, pbuf, poffs, plens, bsz, 0, rcs, sts)
        if oks != bsz {
            http_async_pool_close(pool); http_factory_close(fac); return -38
        }
        r += 1
    }
    let dt = clock_ns() - t0

    mut st1 = i64_buf(12)
    http_factory_stats(fac, st1)
    let dials = st1[1] - st0[1]
    let reuses = st1[2] - st0[2]
    hb_print_row(out, "http (4w, batch):", rounds * bsz, dt, dials, reuses)
    http_async_pool_close(pool)
    http_factory_close(fac)
    return 0
}

// Mode 5: http Http2Conn h2c (1 TCP socket, 16 concurrent multiplexed streams)
fn hb_h2_read_exact(fd: int, mut b: u8_buf, off: int, n: int) -> int {
    mut got = 0
    while got < n {
        let nr = io_net_read(fd, b, off + got, n - got, 4000)
        if nr <= 0 { return nr }
        got += nr
    }
    return got
}

fn hb_h2_srv_conn(fd: int) -> int {
    mut rx = u8_buf(4096)
    if hb_h2_read_exact(fd, rx, 0, 24) != 24 { io_close(fd); return -1 }

    // Prebuild server empty SETTINGS (9B) + SETTINGS ACK (9B)
    mut sframe = u8_buf(16)
    h2_write_u24_be(sframe, 0, 0); sframe[3] = 4; sframe[4] = 0; h2_write_u32_be(sframe, 5, 0)
    if hb_send_all(fd, sframe, 9) < 0 { io_close(fd); return -2 }

    mut ack = u8_buf(16)
    h2_write_u24_be(ack, 0, 0); ack[3] = 4; ack[4] = 1; h2_write_u32_be(ack, 5, 0)

    // Prebuild template reply: HEADERS(1B: 0x88, END_HEADERS=4) + DATA(16B JSON, END_STREAM=1) = 35B
    mut tpl = u8_buf(64)
    h2_write_u24_be(tpl, 0, 1); tpl[3] = 1; tpl[4] = 4
    tpl[9] = 136
    h2_write_u24_be(tpl, 10, 16); tpl[13] = 0; tpl[14] = 1
    mut bp = 19
    tpl[bp] = 123; bp += 1 // '{'
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, "ok")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, ":true,")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, "v")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, ":12}")

    while 1 {
        let nr = hb_h2_read_exact(fd, rx, 0, 9)
        if nr <= 0 { break }
        let flen = h2_read_u24_be(rx, 0)
        let ftype = rx[3] & 255
        let fflags = rx[4] & 255
        let sid = h2_read_u32_be(rx, 5) & 2147483647
        if flen > 0 {
            if flen > len(rx) { break }
            if hb_h2_read_exact(fd, rx, 0, flen) != flen { break }
        }
        if ftype == 4 && (fflags & 1) == 0 {
            if hb_send_all(fd, ack, 9) < 0 { break }
        } else if ftype == 1 {
            h2_write_u32_be(tpl, 5, sid)
            h2_write_u32_be(tpl, 15, sid)
            if hb_send_all(fd, tpl, 35) < 0 { break }
        } else if ftype == 6 && (fflags & 1) == 0 && flen == 8 {
            mut png = u8_buf(24)
            h2_write_u24_be(png, 0, 8); png[3] = 6; png[4] = 1; h2_write_u32_be(png, 5, 0)
            buf_copy(png, 9, rx, 0, 8)
            if hb_send_all(fd, png, 17) < 0 { break }
        } else if ftype == 7 {
            break
        }
    }
    io_close(fd)
    return 0
}

fn hb_h2_accept_loop(srv: int, m_stop: Mutex<i64_buf>) -> int {
    while 1 {
        let done = m_stop.lock(s => s[0])
        if done != 0 { break }
        let c = io_net_accept(srv, 50)
        if c >= 0 {
            spawn hb_h2_srv_conn(c)
        }
    }
    return 0
}

fn bench_http2_multiplex(port: int, n: int, mut out: u8_buf) -> int {
    let conn = http2_connect("127.0.0.1", port, 0, 0, 16, 1024)
    if http2_is_open(conn) == 0 { return -41 }

    // Warmup 64 multiplexed streams
    mut w_done = 0
    mut w_sent = 0
    mut w_inflight = 0
    while w_done < 64 {
        while w_sent < 64 && w_inflight < 16 {
            let sl = http2_submit_get(conn, "/ping")
            if sl < 0 { http2_close(conn); return -42 }
            w_sent += 1
            w_inflight += 1
        }
        let d = http2_await_any(conn, 5000)
        if d < 0 || http2_slot_err(conn, d) != 0 || http2_slot_status(conn, d) != 200 {
            http2_close(conn); return -43
        }
        http2_slot_release(conn, d)
        w_inflight -= 1
        w_done += 1
    }

    let t0 = clock_ns()
    mut done = 0
    mut sent = 0
    mut inflight = 0
    while done < n {
        while sent < n && inflight < 16 {
            let sl = http2_submit_get(conn, "/ping")
            if sl < 0 { http2_close(conn); return -44 }
            sent += 1
            inflight += 1
        }
        let d = http2_await_any(conn, 5000)
        if d < 0 || http2_slot_err(conn, d) != 0 || http2_slot_status(conn, d) != 200 || http2_slot_body_len(conn, d) != 16 {
            http2_close(conn); return -45
        }
        http2_slot_release(conn, d)
        inflight -= 1
        done += 1
    }
    let dt = clock_ns() - t0

    hb_print_row(out, "http (h2c, 16x):", n, dt, 1, n - 1)
    http2_close(conn)
    return 0
}

// Mode 7: http Http3Conn QUIC (1 OpenSSL 3.5 QUIC connection, 4 concurrent stream workers)
fn hb_h3_srv_worker(strm: int) -> int {
    mut rx = u8_buf(2048)
    let n0 = io_quic_read(strm, rx, 0, 2048, 3000)
    if n0 <= 0 { io_quic_close(strm); return 0 }
    if rx[0] == 0 { io_quic_close(strm); return 0 }
    mut tot = n0
    while tot < 2048 {
        let m = io_quic_read(strm, rx, tot, 2048 - tot, 3000)
        if m <= 0 { break }
        tot += m
    }
    // HEADERS(1, len=3: [0, 0, 217]) + DATA(0, len=16: {"ok":1,"v":123}) = 23B
    mut tpl = u8_buf(32)
    tpl[0] = 1; tpl[1] = 3; tpl[2] = 0; tpl[3] = 0; tpl[4] = 217
    tpl[5] = 0; tpl[6] = 16
    mut bp = 7
    tpl[bp] = 123; bp += 1 // '{'
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, "ok")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, ":1,")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, "v")
    tpl[bp] = 34; bp += 1  // '"'
    bp += u8_write_str(tpl, bp, ":123}")
    let _w = io_quic_write(strm, tpl, 0, bp, 1, 3000)
    io_quic_close(strm)
    return 0
}

fn hb_h3_accept_loop(lis: int, m_stop: Mutex<i64_buf>) -> int {
    let qconn = io_quic_accept(lis, 5000)
    if qconn < 0 { return -1 }
    while 1 {
        if m_stop.lock(s => s[0]) != 0 { break }
        let s = io_quic_accept_stream(qconn, 50)
        if s >= 0 {
            spawn hb_h3_srv_worker(s)
        } else if s != -60 {
            break
        }
    }
    io_quic_close(qconn)
    return 0
}

fn hb_h3_worker(conn: Http3Conn, iters: int) -> int {
    mut ex = http_exchange_new(512, 1024, 16)
    mut i = 0
    while i < iters {
        if http3_get(conn, "/ping", ex) != 0 { return -51 }
        if http_resp_status(ex) != 200 || http_resp_body_len(ex) != 16 { return -52 }
        i += 1
    }
    return 0
}

fn bench_http3_quic_multiplex(cert: str, key: str, per_worker: int, mut out: u8_buf) -> int {
    let sctx = http3_ctx_new(0, cert, key)
    let cctx = http3_ctx_new(2, "", "")
    if sctx <= 0 || cctx <= 0 { return -53 }
    let lis = io_quic_listen(sctx, "127.0.0.1", 0)
    if lis < 0 { http3_ctx_close(cctx); http3_ctx_close(sctx); return -54 }
    let port = io_quic_port(lis)
    let m_stop = mutex(i64_buf(2))
    let ac = spawn hb_h3_accept_loop(lis, m_stop)

    let conn = http3_connect("127.0.0.1", port, cctx, 5000)
    if http3_is_open(conn) == 0 {
        m_stop.lock(s => { s[0] = 1; 0 }); let _aw = await ac
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx)
        return -55
    }

    // Warmup
    let w1 = spawn hb_h3_worker(conn, 8)
    let w2 = spawn hb_h3_worker(conn, 8)
    let w3 = spawn hb_h3_worker(conn, 8)
    let w4 = spawn hb_h3_worker(conn, 8)
    if (await w1) != 0 || (await w2) != 0 || (await w3) != 0 || (await w4) != 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _aw = await ac
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx)
        return -56
    }

    let t0 = clock_ns()
    let t1 = spawn hb_h3_worker(conn, per_worker)
    let t2 = spawn hb_h3_worker(conn, per_worker)
    let t3 = spawn hb_h3_worker(conn, per_worker)
    let t4 = spawn hb_h3_worker(conn, per_worker)
    if (await t1) != 0 || (await t2) != 0 || (await t3) != 0 || (await t4) != 0 {
        http3_close(conn); m_stop.lock(s => { s[0] = 1; 0 }); let _aw = await ac
        http3_ctx_close(cctx); io_quic_close(lis); http3_ctx_close(sctx)
        return -57
    }
    let dt = clock_ns() - t0
    let total = per_worker * 4
    hb_print_row(out, "http (h3/quic, 4x):", total, dt, 1, total - 1)

    http3_close(conn)
    m_stop.lock(s => { s[0] = 1; 0 })
    let _aw = await ac
    http3_ctx_close(cctx)
    io_quic_close(lis)
    http3_ctx_close(sctx)
    return 0
}

fn run_bench() -> int {
    mut out = u8_buf(256)
    mut hdr = u8_write_str(out, 0, "=== http loopback benchmark ===")
    out[hdr] = 10; hdr += 1
    io_write(1, out, 0, hdr)

    // Baseline server (Connection: close)
    let srv_close = io_listen("127.0.0.1", 0, 128)
    if srv_close < 0 { return 1 }
    let port_close = io_socket(srv_close, 1)
    let m_stop_c = mutex(i64_buf(2))
    let ac_close = spawn hb_accept_loop(srv_close, 1, m_stop_c)

    mut rc = bench_baseline_close(port_close, 1000, out)
    m_stop_c.lock(s => { s[0] = 1; 0 })
    if (await ac_close) != 0 { io_close(srv_close); return 2 }
    io_close(srv_close)
    if rc != 0 { return rc }

    // Keep-alive server
    let srv_ka = io_listen("127.0.0.1", 0, 128)
    if srv_ka < 0 { return 3 }
    let port_ka = io_socket(srv_ka, 1)
    let m_stop_k = mutex(i64_buf(2))
    let ac_ka = spawn hb_accept_loop(srv_ka, 0, m_stop_k)

    rc = bench_pooled_single(port_ka, 5000, out)
    if rc == 0 {
        rc = bench_pooled_concurrent(port_ka, 2500, out)
    }
    if rc == 0 {
        rc = bench_async_pool(port_ka, 5000, out)
    }
    if rc == 0 {
        rc = bench_async_batch_get(port_ka, 5000, out)
    }
    m_stop_k.lock(s => { s[0] = 1; 0 })
    if (await ac_ka) != 0 { io_close(srv_ka); return 4 }
    io_close(srv_ka)
    if rc != 0 { return rc }

    // HTTP/2 (h2c) server
    let srv_h2 = io_listen("127.0.0.1", 0, 128)
    if srv_h2 < 0 { return 5 }
    let port_h2 = io_socket(srv_h2, 1)
    let m_stop_h2 = mutex(i64_buf(2))
    let ac_h2 = spawn hb_h2_accept_loop(srv_h2, m_stop_h2)

    rc = bench_http2_multiplex(port_h2, 5000, out)
    m_stop_h2.lock(s => { s[0] = 1; 0 })
    if (await ac_h2) != 0 { io_close(srv_h2); return 6 }
    io_close(srv_h2)
    if rc != 0 { return rc }

    // HTTP/3 (QUIC) server when cert/key args provided
    if io_argc() >= 2 {
        rc = bench_http3_quic_multiplex(io_arg(0), io_arg(1), 500, out)
    }
    return rc
}

run_bench()
