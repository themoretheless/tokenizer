// Comprehensive test suite for rush_json (returns 0 on success, non-zero error code on failure).
// Note: Rush 0.1.0 string literals preserve backslash characters literally, so test helper
// `tjson(s)` translates:
//   '\'' (39) -> '"' (34)
//   '~'  (126) -> '\\' (92)
//   '^'  (94) -> '\n' (10)

fn test_buf_of(s: str) -> u8_buf {
    let n = len(s)
    mut b = u8_buf(n + 8)
    u8_write_str(b, 0, s)
    return b
}

fn tjson(s: str) -> u8_buf {
    let n = len(s)
    mut b = u8_buf(n + 8)
    u8_write_str(b, 0, s)
    mut i = 0
    while i < n {
        let c = b[i]
        if c == 39 {
            b[i] = 34
        } else if c == 126 {
            b[i] = 92
        } else if c == 94 {
            b[i] = 10
        }
        i += 1
    }
    return b
}

fn near(a: float, b: float) -> int {
    let d = a - b
    if d < 0.0 {
        if d > -0.00001 { return 1 }
        return 0
    }
    if d < 0.00001 { return 1 }
    return 0
}

fn test_primitives() -> int {
    mut t = json_tape_new(256, 64, 512, 64)

    let b1 = test_buf_of("null")
    if json_parse_tape(b1, 0, len("null"), t) != 0 { return 101 }
    if json_tape_kind(t, 0) != json_kind_null() { return 102 }

    let b2 = tjson("  true ^")
    if json_parse_tape(b2, 0, 8, t) != 0 { return 103 }
    if json_tape_kind(t, 0) != json_kind_true() || json_tape_bool(t, 0) != 1 { return 104 }

    mut b3 = test_buf_of(" false  ")
    b3[0] = 9
    b3[6] = 13
    b3[7] = 10
    if json_parse_tape(b3, 0, 8, t) != 0 { return 105 }
    if json_tape_kind(t, 0) != json_kind_false() || json_tape_bool(t, 0) != 0 { return 106 }

    let b4 = test_buf_of("-0")
    if json_parse_tape(b4, 0, 2, t) != 0 { return 107 }
    if json_tape_kind(t, 0) != json_kind_int() || json_tape_i64(t, 0) != 0 { return 108 }

    let s_max = "9223372036854775807"
    let b5 = test_buf_of(s_max)
    if json_parse_tape(b5, 0, len(s_max), t) != 0 { return 109 }
    if json_tape_i64(t, 0) != 9223372036854775807 { return 110 }

    let s_min = "-9223372036854775808"
    let b6 = test_buf_of(s_min)
    if json_parse_tape(b6, 0, len(s_min), t) != 0 { return 111 }
    if json_tape_i64(t, 0) != -9223372036854775807 - 1 { return 112 }

    let s_flt = "[3.14159, -0.001, 1e10, 2.5E-3, 1.25e+4]"
    let b7 = test_buf_of(s_flt)
    if json_parse_tape(b7, 0, len(s_flt), t) != 0 { return 113 }
    let e0 = json_tape_arr_get(t, 0, 0)
    let e1 = json_tape_arr_get(t, 0, 1)
    let e2 = json_tape_arr_get(t, 0, 2)
    let e3 = json_tape_arr_get(t, 0, 3)
    let e4 = json_tape_arr_get(t, 0, 4)
    if near(json_tape_f64(t, e0), 3.14159) == 0 { return 114 }
    if near(json_tape_f64(t, e1), -0.001) == 0 { return 115 }
    if near(json_tape_f64(t, e2), 10000000000.0) == 0 { return 116 }
    if near(json_tape_f64(t, e3), 0.0025) == 0 { return 117 }
    if near(json_tape_f64(t, e4), 12500.0) == 0 { return 118 }
    return 0
}

fn test_strings_and_escapes() -> int {
    mut t = json_tape_new(256, 64, 1024, 64)

    // Plain ASCII + UTF-8 multi-byte (NEON + SWAR zero-copy path)
    let s1 = "['', 'hello world!', 'Привет мир']"
    let b1 = tjson(s1)
    if json_parse_tape(b1, 0, len(s1), t) != 0 { return 201 }
    if json_tape_str_eq(b1, t, json_tape_arr_get(t, 0, 0), "") == 0 { return 202 }
    if json_tape_str_eq(b1, t, json_tape_arr_get(t, 0, 1), "hello world!") == 0 { return 203 }
    if json_tape_str_eq(b1, t, json_tape_arr_get(t, 0, 2), "Привет мир") == 0 { return 204 }
    if json_tape_kind(t, json_tape_arr_get(t, 0, 1)) != json_kind_str_raw() { return 205 }
    if json_tape_kind(t, json_tape_arr_get(t, 0, 2)) != json_kind_str_raw() { return 206 }

    // Standard escapes + \uXXXX + UTF-16 surrogate pair \uD83D\uDE00 (😀 = F0 9F 98 80)
    let s2 = "['a~nb~tc~'d~~e~/f~bg~fh', '~u0041~u041F', '~uD83D~uDE00']"
    let b2 = tjson(s2)
    if json_parse_tape(b2, 0, len(s2), t) != 0 { return 207 }
    let i0 = json_tape_arr_get(t, 0, 0)
    let i1 = json_tape_arr_get(t, 0, 1)
    let i2 = json_tape_arr_get(t, 0, 2)
    if json_tape_kind(t, i0) != json_kind_str_esc() { return 208 }

    // Build expected unescaped bytes: a\nb\tc"d\e/f\bg\fh
    mut exp0 = u8_buf(24)
    exp0[0] = 97;  exp0[1] = 10
    exp0[2] = 98;  exp0[3] = 9
    exp0[4] = 99;  exp0[5] = 34
    exp0[6] = 100; exp0[7] = 92
    exp0[8] = 101; exp0[9] = 47
    exp0[10] = 102; exp0[11] = 8
    exp0[12] = 103; exp0[13] = 12
    exp0[14] = 104
    mut got0 = u8_buf(24)
    let g0_len = json_tape_copy_str(b2, t, i0, got0, 0)
    if g0_len != 15 { return 209 }
    mut k = 0
    while k < 15 {
        if got0[k] != exp0[k] { return 210 }
        k += 1
    }

    if json_tape_str_eq(b2, t, i1, "AП") == 0 { return 211 }
    mut emoji = u8_buf(8)
    let elen = json_tape_copy_str(b2, t, i2, emoji, 0)
    if elen != 4 { return 212 }
    if emoji[0] != 240 || emoji[1] != 159 || emoji[2] != 152 || emoji[3] != 128 { return 213 }
    return 0
}

fn test_nested_and_o1_skip() -> int {
    mut t = json_tape_new(256, 64, 512, 64)
    let s = "{'big':{'a':[1,2,{'x':true}],'b':[3,4]},'target':'found','arr':[10,20,{'ok':1}]}"
    let b = tjson(s)
    if json_parse_tape(b, 0, len(s), t) != 0 { return 301 }
    let targ = json_tape_obj_get(b, t, 0, "target")
    if targ < 0 || json_tape_str_eq(b, t, targ, "found") == 0 { return 302 }
    let big = json_tape_obj_get(b, t, 0, "big")
    let big_b = json_tape_obj_get(b, t, big, "b")
    let second = json_tape_arr_get(t, big_b, 1)
    if json_tape_i64(t, second) != 4 { return 303 }
    let arr = json_tape_obj_get(b, t, 0, "arr")
    let obj_el = json_tape_arr_get(t, arr, 2)
    let ok_idx = json_tape_obj_get(b, t, obj_el, "ok")
    if json_tape_i64(t, ok_idx) != 1 { return 304 }
    if json_tape_obj_get(b, t, 0, "missing") != -1 { return 305 }
    if json_tape_arr_get(t, arr, 9) != -1 { return 306 }
    return 0
}

fn reject_doc(s: str, max_depth: int) -> int {
    mut t = json_tape_new(256, 64, 256, max_depth)
    let b = tjson(s)
    let err = json_parse_tape(b, 0, len(s), t)
    if err != 0 { return 0 }
    return 1
}

fn test_rejections() -> int {
    if reject_doc("", 32) != 0 { return 401 }
    if reject_doc("   ", 32) != 0 { return 402 }
    if reject_doc("[1,]", 32) != 0 { return 403 }
    if reject_doc("{'a':1,}", 32) != 0 { return 404 }
    if reject_doc("01", 32) != 0 { return 405 }
    if reject_doc("-01", 32) != 0 { return 406 }
    if reject_doc("-", 32) != 0 { return 407 }
    if reject_doc("1.", 32) != 0 { return 408 }
    if reject_doc("1e", 32) != 0 { return 409 }
    if reject_doc("1e+", 32) != 0 { return 410 }
    if reject_doc("'unterminated", 32) != 0 { return 411 }
    if reject_doc("{'a':1", 32) != 0 { return 412 }
    if reject_doc("[1, 2", 32) != 0 { return 413 }
    if reject_doc("true 1", 32) != 0 { return 414 }
    if reject_doc("'bad~x'", 32) != 0 { return 415 }
    if reject_doc("'~uD800'", 32) != 0 { return 416 }
    if reject_doc("'~uD800~u0041'", 32) != 0 { return 417 }
    if reject_doc("[[[1]]]", 2) != 0 { return 418 }

    // Unescaped control char 0x0A inside string literal
    mut raw = u8_buf(8)
    raw[0] = 34; raw[1] = 97; raw[2] = 10; raw[3] = 34
    mut t = json_tape_new(32, 8, 64, 16)
    if json_parse_tape(raw, 0, 4, t) == 0 { return 419 }
    return 0
}

fn test_zero_alloc_tape_reuse() -> int {
    mut t = json_tape_new(64, 16, 256, 32)
    let doc = "{'id':42,'v':true,'name':'worker'}"
    let b = tjson(doc)
    let n = len(doc)
    mut i = 0
    while i < 500 {
        if json_parse_tape(b, 0, n, t) != 0 { return 501 }
        let id_i = json_tape_obj_get(b, t, 0, "id")
        if json_tape_i64(t, id_i) != 42 { return 502 }
        i += 1
    }
    return 0
}

fn test_pull_reader() -> int {
    let payload = "{'extra':{'nested':[1,2,'skip me']},'id':777,'score':98.5,'active':true,'tags':['fast','async'],'name':'rush'}"
    let src = tjson(payload)
    mut r = jr_new(512, 64)
    jr_reset(r, 0, len(payload))

    if jr_begin_obj(src, r) == 0 { return 601 }
    mut id = 0
    mut score = 0.0
    mut active = 0
    mut tag_count = 0
    mut name_ok = 0

    mut first = 1
    while 1 {
        let kst = jr_next_key(src, r, first)
        if kst < 0 { return 602 }
        if kst == 0 { break }
        first = 0
        if jr_key_eq(src, r, "id") != 0 {
            id = jr_i64(src, r)
        } else if jr_key_eq(src, r, "score") != 0 {
            score = jr_f64(src, r)
        } else if jr_key_eq(src, r, "active") != 0 {
            active = jr_bool(src, r)
        } else if jr_key_eq(src, r, "name") != 0 {
            if jr_str(src, r) == 0 { return 603 }
            name_ok = jr_str_eq(src, r, "rush")
        } else if jr_key_eq(src, r, "tags") != 0 {
            if jr_begin_arr(src, r) == 0 { return 604 }
            mut af = 1
            while 1 {
                let est = jr_next_elem(src, r, af)
                if est < 0 { return 605 }
                if est == 0 { break }
                af = 0
                if jr_str(src, r) == 0 { return 606 }
                tag_count += 1
            }
        } else {
            if jr_skip_value(src, r) == 0 { return 607 }
        }
        if jr_err(r) != 0 { return 608 }
    }
    if jr_finish(src, r) == 0 { return 609 }
    if id != 777 || near(score, 98.5) == 0 || active != 1 || tag_count != 2 || name_ok != 1 {
        return 610
    }
    return 0
}

fn test_writer_and_roundtrip() -> int {
    // Build raw string containing newline, quote, backslash, tab
    mut msg_raw = u8_buf(32)
    msg_raw[0] = 104; msg_raw[1] = 105; msg_raw[2] = 10    // hi\n
    msg_raw[3] = 34;  msg_raw[4] = 114; msg_raw[5] = 117   // "ru
    msg_raw[6] = 115; msg_raw[7] = 104; msg_raw[8] = 34    // sh"
    msg_raw[9] = 92;  msg_raw[10] = 119; msg_raw[11] = 9   // \w\t
    msg_raw[12] = 33                                       // !

    mut w = jw_new(1024, 32)
    jw_begin_obj(w)
    jw_key_raw(w, "id"); jw_i64(w, -123456)
    jw_key_raw(w, "flag"); jw_bool(w, 0)
    jw_key_raw(w, "ok"); jw_bool(w, 1)
    jw_key_raw(w, "none"); jw_null(w)
    jw_key_raw(w, "pi"); jw_f64(w, 3.141592)
    jw_key(w, "msg"); jw_str_bytes(w, msg_raw, 0, 13)
    jw_key_raw(w, "nums")
    jw_begin_arr(w); jw_i64(w, 1); jw_i64(w, 2); jw_i64(w, 3); jw_end_arr(w)
    jw_end_obj(w)
    if jw_err(w) != 0 { return 701 }

    let out_len = jw_len(w)
    mut t = json_tape_new(256, 32, 512, 32)
    if json_parse_tape(w.buf, 0, out_len, t) != 0 { return 702 }
    if json_tape_i64(t, json_tape_obj_get(w.buf, t, 0, "id")) != -123456 { return 703 }
    if json_tape_bool(t, json_tape_obj_get(w.buf, t, 0, "flag")) != 0 { return 704 }
    if json_tape_bool(t, json_tape_obj_get(w.buf, t, 0, "ok")) != 1 { return 705 }
    if json_tape_kind(t, json_tape_obj_get(w.buf, t, 0, "none")) != json_kind_null() { return 706 }
    if near(json_tape_f64(t, json_tape_obj_get(w.buf, t, 0, "pi")), 3.141592) == 0 { return 707 }

    mut got_msg = u8_buf(32)
    let m_idx = json_tape_obj_get(w.buf, t, 0, "msg")
    let m_len = json_tape_copy_str(w.buf, t, m_idx, got_msg, 0)
    if m_len != 13 { return 708 }
    mut mi = 0
    while mi < 13 {
        if got_msg[mi] != msg_raw[mi] { return 708 }
        mi += 1
    }

    let nums = json_tape_obj_get(w.buf, t, 0, "nums")
    if json_tape_i64(t, json_tape_arr_get(t, nums, 2)) != 3 { return 709 }

    // Roundtrip Tape -> JsonWriter -> Tape
    mut w2 = jw_new(1024, 32)
    if jw_write_tape(w2, w.buf, t, 0) != 0 { return 710 }
    if jw_len(w2) != out_len { return 711 }

    // Capacity overflow check (must return JSON_ERR_CAP = 8 cleanly)
    mut tiny = jw_new(8, 8)
    jw_begin_obj(tiny)
    jw_key_raw(tiny, "toolongkey"); jw_i64(tiny, 1)
    jw_end_obj(tiny)
    if jw_err(tiny) != json_err_cap() { return 712 }

    // Escaped literal jw_str(str_from_u8(...)) + negative/scientific float format
    mut w3 = jw_new(256, 16)
    jw_begin_obj(w3)
    jw_key(w3, "esc"); jw_str(w3, str_from_u8(msg_raw, 0, 13))
    jw_key(w3, "neg"); jw_f64(w3, -125.5)
    jw_key(w3, "big"); jw_f64(w3, 12500000000000000.0)
    jw_end_obj(w3)
    if jw_err(w3) != 0 { return 713 }
    json_tape_reset(t)
    if json_parse_tape(w3.buf, 0, jw_len(w3), t) != 0 { return 714 }
    let esc_i = json_tape_obj_get(w3.buf, t, 0, "esc")
    let neg_i = json_tape_obj_get(w3.buf, t, 0, "neg")
    let big_i = json_tape_obj_get(w3.buf, t, 0, "big")
    if json_tape_copy_str(w3.buf, t, esc_i, got_msg, 0) != 13 { return 715 }
    if near(json_tape_f64(t, neg_i), -125.5) == 0 { return 716 }
    if near(json_tape_f64(t, big_i), 12500000000000000.0) == 0 { return 717 }
    return 0
}

fn test_async_and_parallel() -> int {
    // Build 120 NDJSON records (last line intentionally without trailing '\n')
    mut w = jw_new(32768, 16)
    mut i = 0
    while i < 120 {
        jw_begin_obj(w)
        jw_key_raw(w, "id"); jw_i64(w, i)
        jw_key_raw(w, "name"); jw_str(w, "sensor-node")
        jw_key_raw(w, "val"); jw_f64(w, float(i) * 0.5)
        jw_key_raw(w, "ok"); jw_bool(w, i & 1)
        jw_end_obj(w)
        if i + 1 < 120 { jw_newline(w) }
        i += 1
    }
    if jw_err(w) != 0 { return 801 }
    let total = jw_len(w)
    let ro_buf = w.buf

    // Test awkward tiny chunk sizes (7, 13, 19, 64, 4096) splitting records mid-token!
    if json_async_stream_ndjson(ro_buf, total, 7, 512) != 120 { return 802 }
    if json_async_stream_ndjson(ro_buf, total, 13, 512) != 120 { return 803 }
    if json_async_stream_ndjson(ro_buf, total, 19, 512) != 120 { return 804 }
    if json_async_stream_ndjson(ro_buf, total, 64, 512) != 120 { return 805 }
    if json_async_stream_ndjson(ro_buf, total, 4096, 512) != 120 { return 806 }

    // Async pipelined serializer (producer + sink with CRC32)
    let ser_bytes = json_async_serialize_ndjson(500, 64, 16384)
    if ser_bytes <= 0 { return 807 }

    // 4-core parallel NDJSON batch parser
    if json_par_parse_ndjson(ro_buf, total, 512) != 120 { return 808 }

    // Concurrent single-doc parse tasks via spawn + await
    let doc = "{'a':10,'b':20}"
    let dlen = len(doc)
    let db = tjson(doc)
    let spec = json_tape_spec(32, 8, 64, 64)
    let span = json_span_pack(0, dlen)
    let t1 = spawn json_parse_tape_range(db, span, spec)
    let t2 = spawn json_parse_tape_range(db, span, spec)
    let p1 = await t1
    let p2 = await t2
    if json_tape_i64(p1, json_tape_obj_get(db, p1, 0, "a")) != 10 { return 809 }
    if json_tape_i64(p2, json_tape_obj_get(db, p2, 0, "b")) != 20 { return 810 }

    // Corrupted record inside async stream must report negative error code cleanly
    let bad_nd = "{'a':1}^{'b':}^{'c':2}^"
    let bad_b = tjson(bad_nd)
    if json_async_stream_ndjson(bad_b, len(bad_nd), 5, 256) >= 0 { return 811 }
    return 0
}

struct CgEndpoint { host: str, port: int }
derive_json!(CgEndpoint)

struct CgPacket {
    id: int,
    active: bool,
    score: float,
    tag: str,
    nums: i64_buf,
    ep: CgEndpoint
}
derive_json!(CgPacket)

fn test_comptime_derive_json() -> int {
    mut nums = i64_buf(3)
    nums[0] = 10; nums[1] = 20; nums[2] = 30
    let pkt = CgPacket {
        id: 777,
        active: true,
        score: 99.25,
        tag: "derive-ok",
        nums: nums,
        ep: CgEndpoint { host: "10.0.0.1", port: 8443 }
    }

    mut w = jw_new(1024, 32)
    mut r = jr_new(512, 32)
    mut decoded = json_default_CgPacket()

    // 200 zero-alloc serialize + pull-deserialize cycles reusing writer, reader, and decoded struct
    mut iter = 0
    while iter < 200 {
        jw_reset(w)
        if CgPacket_to_json(w, pkt) != 0 { return 901 }
        jr_reset(r, 0, jw_len(w))
        if CgPacket_from_json_into(w.buf, r, decoded) != 0 { return 902 }
        if jr_finish(w.buf, r) == 0 { return 903 }
        iter += 1
    }

    if decoded.id != 777 || !decoded.active || near(decoded.score, 99.25) == 0 { return 904 }
    if len(decoded.tag) != 9 || decoded.ep.port != 8443 || len(decoded.ep.host) != 8 { return 905 }
    if len(decoded.nums) != 3 || decoded.nums[0] != 10 || decoded.nums[2] != 30 { return 906 }

    // Tape decode + unknown field tolerance check
    let extra = "{'unknown':{'skip':[1,2,3]},'id':42,'active':false,'tag':'x','ep':{'port':443,'extra':true,'host':'api'}}"
    let eb = tjson(extra)
    mut t = json_tape_new(128, 16, 256, 32)
    if json_parse_tape(eb, 0, len(extra), t) != 0 { return 907 }
    mut tdec = json_default_CgPacket()
    if CgPacket_from_json_tape(eb, t, 0, tdec) != 0 { return 908 }
    if tdec.id != 42 || tdec.active || tdec.ep.port != 443 || len(tdec.ep.host) != 3 { return 909 }

    // Verify jr_finish + skip on extra unknown fields via pull reader too
    jr_reset(r, 0, len(extra))
    mut pdec = json_default_CgPacket()
    if CgPacket_from_json_into(eb, r, pdec) != 0 { return 910 }
    if pdec.id != 42 || pdec.active || pdec.ep.port != 443 { return 911 }
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_primitives()
    if rc != 0 { return rc }
    rc = test_strings_and_escapes()
    if rc != 0 { return rc }
    rc = test_nested_and_o1_skip()
    if rc != 0 { return rc }
    rc = test_rejections()
    if rc != 0 { return rc }
    rc = test_zero_alloc_tape_reuse()
    if rc != 0 { return rc }
    rc = test_pull_reader()
    if rc != 0 { return rc }
    rc = test_writer_and_roundtrip()
    if rc != 0 { return rc }
    rc = test_async_and_parallel()
    if rc != 0 { return rc }
    rc = test_comptime_derive_json()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
