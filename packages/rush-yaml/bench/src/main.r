// Native Apple Silicon benchmark for rush_yaml (JIT + AOT, --io --threads 4)

fn bench_print_line(mut out: u8_buf, label: str, total_bytes: int, docs: int, ns: int) -> int {
    mut p = 0
    p += u8_write_str(out, p, label)
    while p < 28 {
        out[p] = 32
        p += 1
    }
    let mib_s_x10 = (total_bytes * 1000000000 * 10) / (1048576 * ns)
    let mib_whole = mib_s_x10 / 10
    let mib_frac = mib_s_x10 % 10
    let ns_per_doc = ns / docs
    let ms = ns / 1000000

    p += u8_write_int(out, p, mib_whole)
    out[p] = 46; p += 1
    p += u8_write_int(out, p, mib_frac)
    p += u8_write_str(out, p, " MiB/s | ")
    p += u8_write_int(out, p, ns_per_doc)
    p += u8_write_str(out, p, " ns/doc | ")
    p += u8_write_int(out, p, ms)
    p += u8_write_str(out, p, " ms")
    out[p] = 10; p += 1
    io_write(1, out, 0, p)
    return 0
}

fn bench_build_yaml_docs(n_docs: int, mut w: YamlWriter) -> int {
    yw_reset(w)
    mut i = 0
    while i < n_docs {
        yw_doc_start(w)
        yw_begin_map(w)
        yw_key_raw(w, "id"); yw_i64(w, i)
        yw_key_raw(w, "ok"); yw_bool(w, i & 1)
        yw_key_raw(w, "score"); yw_f64(w, float(i % 1000) * 0.25)
        yw_key_raw(w, "region"); yw_str(w, "eu-central-1")
        yw_key_raw(w, "msg"); yw_str(w, "telemetry-packet-fast-path")
        yw_end_map(w)
        i += 1
    }
    return yw_len(w)
}

fn bench_tape_yaml_docs(src: u8_buf, total_len: int, mut t: YamlTape) -> int {
    mut p = 0
    mut docs = 0
    while p < total_len {
        let rc = yaml_parse_next_doc(src, p, total_len, t)
        if rc == -1 { break }
        if rc != 0 { return -1 }
        docs += 1
        p = yaml_tape_next_pos(t)
    }
    return docs
}

fn bench_pull_reader_docs(src: u8_buf, total_len: int, mut r: YamlReader) -> int {
    yr_reset(r, 0, total_len)
    mut acc = 0
    while yr_skip_doc_start(src, r) != 0 {
        mut id = 0
        mut ok = 0
        while 1 {
            let kst = yr_next_map_key(src, r, 0)
            if kst <= 0 { break }
            if yr_key_eq(src, r, "id") != 0 {
                id = yr_i64(src, r)
            } else if yr_key_eq(src, r, "ok") != 0 {
                ok = yr_bool(src, r)
            } else {
                yr_skip_value(src, r, 0)
            }
        }
        acc += id + ok
    }
    return acc
}

fn run_bench() -> int {
    let n_docs = 20000
    let rounds = 10
    mut out = u8_buf(256)

    mut w = yw_new(3 * 1024 * 1024, 32)
    let payload_len = bench_build_yaml_docs(n_docs, w)
    if yw_err(w) != 0 || payload_len <= 0 { return 1 }
    let ro_src = w.buf

    mut hdr_p = 0
    hdr_p += u8_write_str(out, hdr_p, "rush_yaml bench: ")
    hdr_p += u8_write_int(out, hdr_p, n_docs)
    hdr_p += u8_write_str(out, hdr_p, " docs, ")
    hdr_p += u8_write_int(out, hdr_p, payload_len)
    hdr_p += u8_write_str(out, hdr_p, " bytes/round x ")
    hdr_p += u8_write_int(out, hdr_p, rounds)
    hdr_p += u8_write_str(out, hdr_p, " rounds")
    out[hdr_p] = 10; hdr_p += 1
    io_write(1, out, 0, hdr_p)

    // 1. YamlTape zero-alloc parse (single reusable tape across all docs & rounds)
    mut t = yaml_tape_new(64, 16, 512, 32)
    let _w1 = bench_tape_yaml_docs(ro_src, payload_len, t)
    let t0 = clock_ns()
    mut r1 = 0
    while r1 < rounds {
        if bench_tape_yaml_docs(ro_src, payload_len, t) != n_docs { return 2 }
        r1 += 1
    }
    let dt1 = clock_ns() - t0
    bench_print_line(out, "1. YamlTape (zero-alloc)", payload_len * rounds, n_docs * rounds, dt1)

    // 2. YamlReader pull deserialization (zero DOM allocs)
    mut r = yr_new(512, 32)
    let _w2 = bench_pull_reader_docs(ro_src, payload_len, r)
    let t1 = clock_ns()
    mut r2 = 0
    mut sink = 0
    while r2 < rounds {
        sink += bench_pull_reader_docs(ro_src, payload_len, r)
        r2 += 1
    }
    let dt2 = clock_ns() - t1
    if sink == 0 { return 3 }
    bench_print_line(out, "2. YamlReader (pull)", payload_len * rounds, n_docs * rounds, dt2)

    // 3. YamlWriter serialize (single reusable writer -> 0 allocs)
    let t2 = clock_ns()
    mut r3 = 0
    while r3 < rounds {
        if bench_build_yaml_docs(n_docs, w) != payload_len { return 4 }
        r3 += 1
    }
    let dt3 = clock_ns() - t2
    bench_print_line(out, "3. YamlWriter (zero-alloc)", payload_len * rounds, n_docs * rounds, dt3)

    // 4. Async chunked multi-doc YAML streaming (64 KiB chunks, YamlRing4 + Vyukov channels)
    let _w4 = yaml_async_stream_docs(ro_src, payload_len, 65536, 2048)
    let t3 = clock_ns()
    mut r4 = 0
    while r4 < rounds {
        if yaml_async_stream_docs(ro_src, payload_len, 65536, 2048) != n_docs { return 5 }
        r4 += 1
    }
    let dt4 = clock_ns() - t3
    bench_print_line(out, "4. Async stream (Ring4)", payload_len * rounds, n_docs * rounds, dt4)

    // 5. Async pipelined YAML serializer + CRC32C sink (512-doc batches, 64 KiB slots)
    let ser_b = yaml_async_serialize_docs(n_docs, 512, 65536)
    if ser_b <= 0 { return 6 }
    let t4 = clock_ns()
    mut r5 = 0
    while r5 < rounds {
        if yaml_async_serialize_docs(n_docs, 512, 65536) != ser_b { return 7 }
        r5 += 1
    }
    let dt5 = clock_ns() - t4
    bench_print_line(out, "5. Async write (Ring4+CRC)", ser_b * rounds, n_docs * rounds, dt5)

    // 6. Parallel 4-core multi-doc YAML parse (spawn + await on '---' aligned slices)
    let _w6 = yaml_par_parse_docs(ro_src, payload_len, 512)
    let t5 = clock_ns()
    mut r6 = 0
    while r6 < rounds {
        if yaml_par_parse_docs(ro_src, payload_len, 512) != n_docs { return 8 }
        r6 += 1
    }
    let dt6 = clock_ns() - t5
    bench_print_line(out, "6. Parallel parse (4x)", payload_len * rounds, n_docs * rounds, dt6)

    return 0
}

run_bench()
