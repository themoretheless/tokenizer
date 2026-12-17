// Native Apple Silicon throughput benchmark for uuid (JIT + AOT)
// Concatenate `../../src/lib.r` before this file when running with `rush --io --threads 4`.

fn ub_print_row(mut out: u8_buf, label: str, ops: int, ns: int) -> int {
    mut p = 0
    p += u8_write_str(out, p, label)
    while p < 30 {
        out[p] = 32
        p += 1
    }
    let mops_x100 = (ops * 1000 * 100) / ns
    let m_w = mops_x100 / 100
    let m_f = mops_x100 % 100
    let ns_x10 = (ns * 10) / ops
    let ns_w = ns_x10 / 10
    let ns_f = ns_x10 % 10
    let ms = ns / 1000000

    p += u8_write_int(out, p, m_w)
    out[p] = 46; p += 1
    if m_f < 10 { out[p] = 48; p += 1 }
    p += u8_write_int(out, p, m_f)
    p += u8_write_str(out, p, " M ops/s | ")
    p += u8_write_int(out, p, ns_w)
    out[p] = 46; p += 1
    p += u8_write_int(out, p, ns_f)
    p += u8_write_str(out, p, " ns/op | ")
    p += u8_write_int(out, p, ms)
    p += u8_write_str(out, p, " ms")
    out[p] = 10; p += 1
    io_write(1, out, 0, p)
    return 0
}

fn run_bench() -> int {
    mut out = u8_buf(256)
    mut h = u8_write_str(out, 0, "=== uuid benchmark (2M ops/kernel) ===")
    out[h] = 10; h += 1
    io_write(1, out, 0, h)

    mut g = uuid_gen_new()
    let c = uuid_codec_new()
    let n = 2000000
    mut sink = 0

    // Warmup
    mut w = 0
    while w < 10000 {
        let u = uuid_v7(g)
        sink += u.lo & 1
        w += 1
    }

    // 1. uuid_v7 (includes live io_now_ms() clock + batched CSPRNG + monotonic seq)
    let t0 = clock_ns()
    mut i = 0
    while i < n {
        let u = uuid_v7(g)
        sink += u.hi & 1
        i += 1
    }
    ub_print_row(out, "1. uuid_v7 (live clock):", n, clock_ns() - t0)

    // 2. uuid_v7_batch (pure monotonic CSPRNG amortized clock)
    mut bhi = i64_buf(1024)
    mut blo = i64_buf(1024)
    let t1 = clock_ns()
    i = 0
    while i < n {
        let _cnt = uuid_v7_batch(g, bhi, blo, 1024)
        sink += blo[0] & 1
        i += 1024
    }
    ub_print_row(out, "2. uuid_v7_batch (1024):", n, clock_ns() - t1)

    // 3. uuid_v4 (batched CSPRNG)
    let t2 = clock_ns()
    i = 0
    while i < n {
        let u = uuid_v4(g)
        sink += u.lo & 1
        i += 1
    }
    ub_print_row(out, "3. uuid_v4 (CSPRNG):", n, clock_ns() - t2)

    // 4. uuid_v8_prefixed_at (prefix + 44-bit ts + rand + CRC-8)
    let t3 = clock_ns()
    i = 0
    while i < n {
        let u = uuid_v8_prefixed_at(g, 51966, 1700000000123)
        sink += u.lo & 1
        i += 1
    }
    ub_print_row(out, "4. uuid_v8_prefixed (CRC8):", n, clock_ns() - t3)

    // 5. uuid_fmt_hyphen (36B LUT)
    let sample = uuid_v7(g)
    mut fbuf = u8_buf(64)
    let t4 = clock_ns()
    i = 0
    while i < n {
        let k = uuid_fmt_hyphen(c, sample, fbuf, 0)
        sink += k
        i += 1
    }
    ub_print_row(out, "5. uuid_fmt_hyphen (36B):", n, clock_ns() - t4)

    // 6. uuid_fmt_base32 (26B ULID)
    mut bbuf = u8_buf(64)
    let t5 = clock_ns()
    i = 0
    while i < n {
        let k = uuid_fmt_base32(c, sample, bbuf, 0)
        sink += k
        i += 1
    }
    ub_print_row(out, "6. uuid_fmt_base32 (26B):", n, clock_ns() - t5)

    // 7. uuid_parse_buf (36B hex)
    mut pair = i64_buf(2)
    let _k1 = uuid_fmt_hyphen(c, sample, fbuf, 0)
    let t6 = clock_ns()
    i = 0
    while i < n {
        let rc = uuid_parse_buf(c, fbuf, 0, 36, pair)
        sink += rc
        i += 1
    }
    ub_print_row(out, "7. uuid_parse_buf (36B hex):", n, clock_ns() - t6)

    // 8. uuid_parse_buf (26B Base32)
    let _k2 = uuid_fmt_base32(c, sample, bbuf, 0)
    let t7 = clock_ns()
    i = 0
    while i < n {
        let rc = uuid_parse_buf(c, bbuf, 0, 26, pair)
        sink += rc
        i += 1
    }
    ub_print_row(out, "8. uuid_parse_buf (26B B32):", n, clock_ns() - t7)

    if sink == 1234567890123 { return 1 }
    return 0
}

run_bench()
