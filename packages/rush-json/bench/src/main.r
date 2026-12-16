// Native Apple Silicon benchmark for rush_json (JIT + AOT, --io --threads 4)
// When invoked via package manager (`rush run --io`), uncomment `use rush_json`.
// For direct `rush-asm --io --threads 4` execution, concatenate `../src/lib.r` before this file.

fn bench_print_line(mut out: u8_buf, label: str, total_bytes: int, records: int, ns: int) -> int {
    mut p = 0
    p += u8_write_str(out, p, label)
    while p < 28 {
        out[p] = 32
        p += 1
    }
    let mib_s_x10 = (total_bytes * 1000000000 * 10) / (1048576 * ns)
    let mib_whole = mib_s_x10 / 10
    let mib_frac = mib_s_x10 % 10
    let ns_per_rec = ns / records
    let ms = ns / 1000000

    p += u8_write_int(out, p, mib_whole)
    out[p] = 46; p += 1
    p += u8_write_int(out, p, mib_frac)
    p += u8_write_str(out, p, " MiB/s | ")
    p += u8_write_int(out, p, ns_per_rec)
    p += u8_write_str(out, p, " ns/rec | ")
    p += u8_write_int(out, p, ms)
    p += u8_write_str(out, p, " ms")
    out[p] = 10; p += 1
    io_write(1, out, 0, p)
    return 0
}

fn bench_build_ndjson(n_records: int, mut w: JsonWriter) -> int {
    jw_reset(w)
    mut i = 0
    while i < n_records {
        jw_begin_obj(w)
        jw_key_raw(w, "id"); jw_i64(w, i)
        jw_key_raw(w, "ok"); jw_bool(w, i & 1)
        jw_key_raw(w, "score"); jw_f64(w, float(i % 1000) * 0.25)
        jw_key_raw(w, "region"); jw_str(w, "eu-central-1")
        jw_key_raw(w, "msg"); jw_str(w, "telemetry-packet-fast-path")
        jw_end_obj(w)
        jw_newline(w)
        i += 1
    }
    return jw_len(w)
}

fn bench_tape_ndjson(src: u8_buf, total_len: int, mut t: JsonTape) -> int {
    mut p = 0
    mut recs = 0
    while p < total_len {
        mut nl = u8_find_byte(src, p, total_len, 10)
        if nl < 0 { nl = total_len }
        if nl > p {
            if json_parse_tape(src, p, nl, t) != 0 { return -1 }
            recs += 1
        }
        p = nl + 1
    }
    return recs
}

fn bench_pull_reader_ndjson(src: u8_buf, total_len: int, mut r: JsonReader) -> int {
    mut p = 0
    mut acc = 0
    while p < total_len {
        mut nl = u8_find_byte(src, p, total_len, 10)
        if nl < 0 { nl = total_len }
        if nl > p {
            jr_reset(r, p, nl)
            if jr_begin_obj(src, r) == 0 { return -1 }
            mut id = 0
            mut ok = 0
            mut first = 1
            while 1 {
                let kst = jr_next_key(src, r, first)
                if kst <= 0 { break }
                first = 0
                if jr_key_eq(src, r, "id") != 0 {
                    id = jr_i64(src, r)
                } else if jr_key_eq(src, r, "ok") != 0 {
                    ok = jr_bool(src, r)
                } else {
                    jr_skip_value(src, r)
                }
            }
            acc += id + ok
        }
        p = nl + 1
    }
    return acc
}

fn run_bench() -> int {
    let n_records = 20000
    let rounds = 10
    mut out = u8_buf(256)

    mut w = jw_new(3 * 1024 * 1024, 32)
    let payload_len = bench_build_ndjson(n_records, w)
    if jw_err(w) != 0 || payload_len <= 0 { return 1 }
    let ro_src = w.buf

    // Print header
    mut hdr_p = 0
    hdr_p += u8_write_str(out, hdr_p, "rush_json bench: ")
    hdr_p += u8_write_int(out, hdr_p, n_records)
    hdr_p += u8_write_str(out, hdr_p, " records, ")
    hdr_p += u8_write_int(out, hdr_p, payload_len)
    hdr_p += u8_write_str(out, hdr_p, " bytes/round x ")
    hdr_p += u8_write_int(out, hdr_p, rounds)
    hdr_p += u8_write_str(out, hdr_p, " rounds")
    out[hdr_p] = 10; hdr_p += 1
    io_write(1, out, 0, hdr_p)

    // 1. JsonTape parse (single reusable tape across all records & rounds -> 0 allocs)
    mut t = json_tape_new(64, 16, 512, 32)
    let _w1 = bench_tape_ndjson(ro_src, payload_len, t)
    let t0 = clock_ns()
    mut r1 = 0
    while r1 < rounds {
        if bench_tape_ndjson(ro_src, payload_len, t) != n_records { return 2 }
        r1 += 1
    }
    let dt1 = clock_ns() - t0
    bench_print_line(out, "1. JsonTape (zero-alloc)", payload_len * rounds, n_records * rounds, dt1)

    // 2. JsonReader pull deserialization (zero DOM allocs)
    mut r = jr_new(512, 32)
    let _w2 = bench_pull_reader_ndjson(ro_src, payload_len, r)
    let t1 = clock_ns()
    mut r2 = 0
    mut sink = 0
    while r2 < rounds {
        sink += bench_pull_reader_ndjson(ro_src, payload_len, r)
        r2 += 1
    }
    let dt2 = clock_ns() - t1
    if sink == 0 { return 3 }
    bench_print_line(out, "2. JsonReader (pull)", payload_len * rounds, n_records * rounds, dt2)

    // 3. JsonWriter serialize (single reusable writer -> 0 allocs)
    let t2 = clock_ns()
    mut r3 = 0
    while r3 < rounds {
        if bench_build_ndjson(n_records, w) != payload_len { return 4 }
        r3 += 1
    }
    let dt3 = clock_ns() - t2
    bench_print_line(out, "3. JsonWriter (zero-alloc)", payload_len * rounds, n_records * rounds, dt3)

    // 4. Async chunked NDJSON streaming (16 KiB chunks, 4-slot ring + Vyukov channels)
    let _w4 = json_async_stream_ndjson(ro_src, payload_len, 16384, 512)
    let t3 = clock_ns()
    mut r4 = 0
    while r4 < rounds {
        if json_async_stream_ndjson(ro_src, payload_len, 16384, 512) != n_records { return 5 }
        r4 += 1
    }
    let dt4 = clock_ns() - t3
    bench_print_line(out, "4. Async stream (Ring4)", payload_len * rounds, n_records * rounds, dt4)

    // 5. Async pipelined NDJSON serializer + CRC32 sink (512-rec batches, 64 KiB slots)
    let ser_b = json_async_serialize_ndjson(n_records, 512, 65536)
    if ser_b <= 0 { return 6 }
    let t4 = clock_ns()
    mut r5 = 0
    while r5 < rounds {
        if json_async_serialize_ndjson(n_records, 512, 65536) != ser_b { return 7 }
        r5 += 1
    }
    let dt5 = clock_ns() - t4
    bench_print_line(out, "5. Async write (Ring4+CRC)", ser_b * rounds, n_records * rounds, dt5)

    // 6. Parallel 4-core NDJSON parse (spawn + await on newline-aligned slices)
    let _w6 = json_par_parse_ndjson(ro_src, payload_len, 512)
    let t5 = clock_ns()
    mut r6 = 0
    while r6 < rounds {
        if json_par_parse_ndjson(ro_src, payload_len, 512) != n_records { return 8 }
        r6 += 1
    }
    let dt6 = clock_ns() - t5
    bench_print_line(out, "6. Parallel parse (4x)", payload_len * rounds, n_records * rounds, dt6)

    return 0
}

run_bench()
