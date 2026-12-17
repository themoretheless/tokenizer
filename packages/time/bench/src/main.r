// Native Apple Silicon throughput benchmark for time (JIT + AOT)
// Concatenate `../../src/lib.r` before this file when running with `rush --io --threads 4`.

fn tb_print_row(mut out: u8_buf, label: str, ops: int, ns: int) -> int {
    mut p = 0
    p += u8_write_str(out, p, label)
    while p < 32 {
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
    mut h = u8_write_str(out, 0, "=== time benchmark (2M ops/kernel) ===")
    out[h] = 10; h += 1
    io_write(1, out, 0, h)

    let c = time_codec_new()
    let n = 2000000
    mut sink = 0
    mut ymd = i64_buf(4)
    mut tri = i64_buf(4)
    mut b = u8_buf(64)

    let d_sample = date_from_ymd(2026, 12, 17)
    let dt_z3 = dt_from_parts(2026, 12, 17, 10, 24, 43, 123000000, 0)
    let dt_o9 = dt_from_parts(2026, 12, 17, 14, 24, 43, 123456789, 14400)

    // Warmup
    mut w = 0
    while w < 10000 {
        let _rc = date_ymd_into(d_sample, ymd)
        sink += ymd[2]
        w += 1
    }

    // 1. Hinnant days_from_civil (date_from_ymd)
    let t0 = clock_ns()
    mut i = 0
    while i < n {
        let d = date_from_ymd(2026, 12, 1 + (i & 15))
        sink += d.days & 1
        i += 1
    }
    tb_print_row(out, "1. date_from_ymd (Hinnant):", n, clock_ns() - t0)

    // 2. Hinnant civil_from_days (date_ymd_into)
    let t1 = clock_ns()
    i = 0
    while i < n {
        let _rc = date_ymd_into(date_from_epoch_days(d_sample.days + (i & 15)), ymd)
        sink += ymd[0] & 1
        i += 1
    }
    tb_print_row(out, "2. date_ymd_into (Hinnant):", n, clock_ns() - t1)

    // 3. dt_fmt_rfc3339 (Z, 3 frac digits -> 24B)
    let t2 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_rfc3339(c, dt_z3, 3, b, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "3. dt_fmt_rfc3339 (Z, 3d):", n, clock_ns() - t2)

    // 4. dt_fmt_rfc3339 (+04:00, 9 frac digits -> 35B)
    let t3 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_rfc3339(c, dt_o9, 9, b, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "4. dt_fmt_rfc3339 (+04, 9d):", n, clock_ns() - t3)

    // 5. dt_fmt_http_date (29B IMF-fixdate)
    let t4 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_http_date(c, dt_z3, b, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "5. dt_fmt_http_date (29B):", n, clock_ns() - t4)

    // 6. dt_parse_rfc3339 (29B +04:00 ms)
    let _k3 = dt_fmt_rfc3339(c, dt_o9, 3, b, 0)
    let t5 = clock_ns()
    i = 0
    while i < n {
        let rc = dt_parse_rfc3339(b, 0, 29, tri)
        sink += rc
        i += 1
    }
    tb_print_row(out, "6. dt_parse_rfc3339 (29B):", n, clock_ns() - t5)

    // 7. dt_parse_http_date (29B IMF-fixdate)
    mut hb = u8_buf(32)
    let _k4 = dt_fmt_http_date(c, dt_z3, hb, 0)
    let t6 = clock_ns()
    i = 0
    while i < n {
        let rc = dt_parse_http_date(hb, 0, 29, tri)
        sink += rc
        i += 1
    }
    tb_print_row(out, "7. dt_parse_http_date (29B):", n, clock_ns() - t6)

    // 8. tz_offset_at (America/New_York TZif binary search)
    let ny = tz_load("America/New_York")
    let base_ts = dt_z3.unix_secs
    let t7 = clock_ns()
    i = 0
    while i < n {
        let off = tz_offset_at(ny, base_ts + (i & 65535))
        sink += off & 1
        i += 1
    }
    tb_print_row(out, "8. tz_offset_at (NY TZif):", n, clock_ns() - t7)

    // 9. dt_fmt_rfc9557 (America/New_York IXDTF)
    mut zb = u8_buf(64)
    let t8 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_rfc9557(c, dt_z3, ny, 0, zb, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "9. dt_fmt_rfc9557 (NY):", n, clock_ns() - t8)

    // 10. dt_fmt_compiled (dd.MM.yyyy HH:mm)
    let pat_dmy = time_pattern_compile("dd.MM.yyyy HH:mm")
    mut pb = u8_buf(32)
    let t9 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_compiled(c, dt_o9, pat_dmy, pb, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "10. dt_fmt_compiled (dmy hm):", n, clock_ns() - t9)

    // 11. dt_parse_compiled (dd.MM.yyyy HH:mm)
    let _k_pat = dt_fmt_compiled(c, dt_o9, pat_dmy, pb, 0)
    let t10 = clock_ns()
    i = 0
    while i < n {
        let rc = dt_parse_compiled(pb, 0, 16, pat_dmy, tri)
        sink += rc
        i += 1
    }
    tb_print_row(out, "11. dt_parse_compiled (dmy hm):", n, clock_ns() - t10)

    // 12. dt_fmt_rfc2822 (31B)
    let t11 = clock_ns()
    i = 0
    while i < n {
        let k = dt_fmt_rfc2822(c, dt_o9, pb, 0)
        sink += k
        i += 1
    }
    tb_print_row(out, "12. dt_fmt_rfc2822 (31B):", n, clock_ns() - t11)

    if sink == 1234567890123 { return 1 }
    return 0
}

run_bench()
