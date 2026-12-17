// Comprehensive test suite for uuid (JIT + AOT, --io --threads 4)
// Returns 0 on success, unique non-zero code on failure.

fn tst_cmp_lex(a: u8_buf, boff: int, b: u8_buf, coff: int, n: int) -> int {
    mut i = 0
    while i < n {
        let x = a[boff + i]
        let y = b[coff + i]
        if x < y { return -1 }
        if x > y { return 1 }
        i += 1
    }
    return 0
}

// ---------- Suite 1: RFC 9562 Appendix A.6 Vector, Formats & Unsigned 128-bit Compare ----------
fn test_rfc9562_vectors_and_cmp() -> int {
    let c = uuid_codec_new()
    mut pair = i64_buf(4)
    let rfc_s = "017f22e2-79b0-7cc3-98c4-dc0c0c07398f"
    if uuid_parse_str(c, rfc_s, pair) != 0 { return 101 }
    let u = uuid_from_pair(pair)

    if uuid_version(u) != 7 || uuid_variant(u) != 2 { return 102 }
    if uuid_v7_timestamp_ms(u) != 1645557742000 { return 103 }
    if uuid_v7_seq(u) != 3267 { return 104 } // 0xCC3 == 3267

    mut b = u8_buf(64)
    if uuid_fmt_hyphen(c, u, b, 0) != 36 { return 105 }
    if u8_eq(b, 0, 36, rfc_s) == 0 { return 106 }

    if uuid_fmt_hyphen_upper(c, u, b, 0) != 36 { return 107 }
    if u8_eq(b, 0, 36, "017F22E2-79B0-7CC3-98C4-DC0C0C07398F") == 0 { return 108 }

    if uuid_fmt_simple(c, u, b, 0) != 32 { return 109 }
    if u8_eq(b, 0, 32, "017f22e279b07cc398c4dc0c0c07398f") == 0 { return 110 }

    if uuid_fmt_base32(c, u, b, 0) != 26 { return 111 }
    if u8_eq(b, 0, 26, "01FWHE4YDGFK1SHH6W1G60EECF") == 0 { return 112 }

    // 16-byte wire round-trip
    if uuid_to_bytes(u, b, 0) != 16 { return 113 }
    let u_wire = uuid_from_bytes(b, 0)
    if uuid_eq(u, u_wire) == 0 { return 114 }

    // Nil / Max / Unsigned 128-bit sign-bit comparison (0x7fff... < 0x8000...)
    let nil = uuid_nil()
    let maxu = uuid_max()
    if uuid_is_nil(nil) == 0 || uuid_is_max(maxu) == 0 { return 115 }
    if uuid_cmp(nil, u) != -1 || uuid_cmp(u, maxu) != -1 || uuid_cmp(u, u) != 0 { return 116 }

    let pos_max = uuid_from_parts((1 << 63) - 1, -1)
    let neg_min = uuid_from_parts(1 << 63, 0)
    if uuid_cmp(pos_max, neg_min) != -1 || uuid_cmp(neg_min, pos_max) != 1 { return 117 }

    // Base32 max (0xFF..FF -> 7ZZZZZZZZZZZZZZZZZZZZZZZZZ)
    if uuid_fmt_base32(c, maxu, b, 0) != 26 { return 118 }
    if u8_eq(b, 0, 26, "7ZZZZZZZZZZZZZZZZZZZZZZZZZ") == 0 { return 119 }
    return 0
}

// ---------- Suite 2: Strict UUIDv7 Monotonicity, Clock Rollback & Sub-ms Carry ----------
fn test_uuid_v7_monotonicity_and_rollback() -> int {
    mut g = uuid_gen_new()
    let c = uuid_codec_new()

    let prev0 = uuid_v7(g)
    if uuid_version(prev0) != 7 || uuid_variant(prev0) != 2 { return 201 }
    mut prev_hi = prev0.hi
    mut prev_lo = prev0.lo
    mut hb0 = u8_buf(40)
    mut hb1 = u8_buf(40)
    mut bb0 = u8_buf(32)
    mut bb1 = u8_buf(32)
    let _f0 = uuid_fmt_hyphen(c, prev0, hb0, 0)
    let _b0 = uuid_fmt_base32(c, prev0, bb0, 0)

    mut i = 0
    while i < 20000 {
        let cur = uuid_v7(g)
        if uuid_version(cur) != 7 || uuid_variant(cur) != 2 { return 202 }
        if uuid_cmp(uuid_from_parts(prev_hi, prev_lo), cur) != -1 { return 203 }

        if (i & 15) == 0 {
            let _f1 = uuid_fmt_hyphen(c, cur, hb1, 0)
            let _b1 = uuid_fmt_base32(c, cur, bb1, 0)
            if tst_cmp_lex(hb0, 0, hb1, 0, 36) != -1 { return 204 }
            if tst_cmp_lex(bb0, 0, bb1, 0, 26) != -1 { return 205 }
            buf_copy(hb0, 0, hb1, 0, 36)
            buf_copy(bb0, 0, bb1, 0, 26)
        }
        prev_hi = cur.hi
        prev_lo = cur.lo
        i += 1
    }

    // Clock rollback protection (4 seconds backwards!)
    mut gr = uuid_gen_new()
    let u_fwd = uuid_v7_at(gr, 1700000005000)
    let u_back = uuid_v7_at(gr, 1700000001000)
    if uuid_cmp(u_fwd, u_back) != -1 { return 206 }
    if uuid_v7_timestamp_ms(u_back) < 1700000005000 { return 207 }

    // Sub-millisecond burst carry (> 4096 UUIDs at identical timestamp)
    mut gb = uuid_gen_new()
    let bp0 = uuid_v7_at(gb, 1700000010000)
    mut bp_hi = bp0.hi
    mut bp_lo = bp0.lo
    mut k = 1
    while k < 5000 {
        let bc = uuid_v7_at(gb, 1700000010000)
        if uuid_cmp(uuid_from_parts(bp_hi, bp_lo), bc) != -1 { return 208 }
        bp_hi = bc.hi
        bp_lo = bc.lo
        k += 1
    }
    if uuid_v7_timestamp_ms(uuid_from_parts(bp_hi, bp_lo)) <= 1700000010000 { return 209 }
    return 0
}

// ---------- Suite 3: RFC 9562 UUIDv4 CSPRNG & Bits ----------
fn test_uuid_v4_entropy_and_bits() -> int {
    mut g = uuid_gen_new()
    let p0 = uuid_v4(g)
    mut prev_hi = p0.hi
    mut prev_lo = p0.lo
    mut i = 0
    while i < 1000 {
        let u = uuid_v4(g)
        if uuid_version(u) != 4 || uuid_variant(u) != 2 { return 301 }
        if uuid_is_nil(u) != 0 || uuid_eq(uuid_from_parts(prev_hi, prev_lo), u) != 0 { return 302 }
        prev_hi = u.hi
        prev_lo = u.lo
        i += 1
    }
    return 0
}

// ---------- Suite 4: RFC 9562 UUIDv8 Custom & Prefixed+TS+CRC-8 ("Best of v9") ----------
fn test_uuid_v8_custom_and_prefixed_crc8() -> int {
    let uc = uuid_v8_custom(123456, 789, 987654321)
    if uuid_version(uc) != 8 || uuid_variant(uc) != 2 { return 401 }

    mut g = uuid_gen_new()
    let u1 = uuid_v8_prefixed_at(g, 51966, 1700000000123) // 0xCAFE = 51966
    if uuid_version(u1) != 8 || uuid_variant(u1) != 2 { return 402 }
    if uuid_v8_prefix(u1) != 51966 { return 403 }
    if uuid_v8_timestamp_ms(u1) != 1700000000123 { return 404 }
    if uuid_v8_verify_crc8(u1) != 1 { return 405 }

    // 1-bit flip detection in hi or lo
    let bad_hi = uuid_from_parts(u1.hi ^ (1 << 50), u1.lo)
    let bad_lo = uuid_from_parts(u1.hi, u1.lo ^ (1 << 20))
    let bad_crc = uuid_from_parts(u1.hi, u1.lo ^ 1)
    if uuid_v8_verify_crc8(bad_hi) != 0 || uuid_v8_verify_crc8(bad_lo) != 0 || uuid_v8_verify_crc8(bad_crc) != 0 {
        return 406
    }

    // Sortable by prefix first, then timestamp within same prefix
    let u_p1 = uuid_v8_prefixed_at(g, 1, 1700000099000)
    let u_p2_early = uuid_v8_prefixed_at(g, 2, 1700000001000)
    let u_p2_late = uuid_v8_prefixed_at(g, 2, 1700000002000)
    if uuid_cmp(u_p1, u_p2_early) != -1 { return 407 }
    if uuid_cmp(u_p2_early, u_p2_late) != -1 { return 408 }
    return 0
}

// ---------- Suite 5: Multi-Format Parser & Error Handling ----------
fn test_parse_formats_and_errors() -> int {
    let c = uuid_codec_new()
    mut p0 = i64_buf(2)
    mut p1 = i64_buf(2)

    if uuid_parse_str(c, "017f22e2-79b0-7cc3-98c4-dc0c0c07398f", p0) != 0 { return 501 }
    let u0 = uuid_from_pair(p0)

    // Uppercase, mixed case, braced, compact, Crockford Base32 (with o->0, i/l->1 normalization)
    if uuid_parse_str(c, "017F22E2-79B0-7CC3-98C4-DC0C0C07398F", p1) != 0 || uuid_eq(u0, uuid_from_pair(p1)) == 0 { return 502 }
    if uuid_parse_str(c, "{017f22E2-79b0-7Cc3-98c4-Dc0c0c07398f}", p1) != 0 || uuid_eq(u0, uuid_from_pair(p1)) == 0 { return 503 }
    if uuid_parse_str(c, "017f22e279b07cc398c4dc0c0c07398f", p1) != 0 || uuid_eq(u0, uuid_from_pair(p1)) == 0 { return 504 }
    if uuid_parse_str(c, "01FWHE4YDGFK1SHH6W1G60EECF", p1) != 0 || uuid_eq(u0, uuid_from_pair(p1)) == 0 { return 505 }
    if uuid_parse_str(c, "o1fwhe4ydgfk1shh6w1g6oeecf", p1) != 0 || uuid_eq(u0, uuid_from_pair(p1)) == 0 { return 506 }

    // Error rejections
    if uuid_parse_str(c, "017f22e2-79b0-7cc3", p1) >= 0 { return 507 }
    if uuid_parse_str(c, "017f22e2X79b0-7cc3-98c4-dc0c0c07398f", p1) >= 0 { return 508 }
    if uuid_parse_str(c, "017g22e2-79b0-7cc3-98c4-dc0c0c07398f", p1) >= 0 { return 509 }
    if uuid_parse_str(c, "8ZZZZZZZZZZZZZZZZZZZZZZZZZ", p1) >= 0 { return 510 } // 130-bit overflow
    if uuid_parse_str(c, "{017f22e2-79b0-7cc3-98c4-dc0c0c07398f]", p1) >= 0 { return 511 }

    // String helpers
    let s36 = uuid_to_str(c, u0)
    let s26 = uuid_to_base32_str(c, u0)
    if len(s36) != 36 || len(s26) != 26 { return 512 }
    return 0
}

// ---------- Suite 6: Batch Generation & Multi-Threaded UuidSharedGen ----------
fn shared_uuid_push(m_out: Mutex<i64_buf>, hi: int, lo: int) -> int {
    return m_out.lock(b => {
        let idx = b[0]
        b[0] = idx + 1
        b[1 + idx * 2] = hi
        b[2 + idx * 2] = lo
        0
    })
}

fn shared_uuid_worker(s: UuidSharedGen, count: int, m_out: Mutex<i64_buf>) -> int {
    let p0 = uuid_shared_v7(s)
    if uuid_version(p0) != 7 || uuid_variant(p0) != 2 { return -1 }
    mut prev_hi = p0.hi
    mut prev_lo = p0.lo
    shared_uuid_push(m_out, prev_hi, prev_lo)

    mut i = 1
    while i < count {
        let cur = uuid_shared_v7(s)
        if uuid_version(cur) != 7 || uuid_variant(cur) != 2 { return -2 }
        if uuid_cmp(uuid_from_parts(prev_hi, prev_lo), cur) != -1 { return -3 }
        shared_uuid_push(m_out, cur.hi, cur.lo)
        prev_hi = cur.hi
        prev_lo = cur.lo
        i += 1
    }
    return 0
}

fn test_batch_and_concurrent_shared_gen() -> int {
    mut g = uuid_gen_new()
    mut bhi = i64_buf(2048)
    mut blo = i64_buf(2048)
    if uuid_v7_batch(g, bhi, blo, 2048) != 2048 { return 601 }

    mut i = 1
    let p0 = uuid_from_parts(bhi[0], blo[0])
    if uuid_version(p0) != 7 || uuid_variant(p0) != 2 { return 602 }
    mut prev_hi = p0.hi
    mut prev_lo = p0.lo
    while i < 2048 {
        let cur = uuid_from_parts(bhi[i], blo[i])
        if uuid_version(cur) != 7 || uuid_variant(cur) != 2 { return 603 }
        if uuid_cmp(uuid_from_parts(prev_hi, prev_lo), cur) != -1 { return 604 }
        prev_hi = cur.hi
        prev_lo = cur.lo
        i += 1
    }

    let sg = uuid_shared_new()
    let m_out = mutex(i64_buf(4096))
    let t1 = spawn shared_uuid_worker(sg, 400, m_out)
    let t2 = spawn shared_uuid_worker(sg, 400, m_out)
    let t3 = spawn shared_uuid_worker(sg, 400, m_out)
    let t4 = spawn shared_uuid_worker(sg, 400, m_out)
    if (await t1) != 0 || (await t2) != 0 || (await t3) != 0 || (await t4) != 0 { return 605 }

    let total = m_out.lock(b => b[0])
    if total != 1600 { return 606 }

    mut flat = i64_buf(3202)
    m_out.lock(b => buf_copy(flat, 0, b, 1, 3200))

    mut x = 0
    while x < 1600 {
        let hx = flat[x * 2]
        let lx = flat[x * 2 + 1]
        mut y = x + 1
        while y < 1600 {
            if flat[y * 2] == hx && flat[y * 2 + 1] == lx { return 607 }
            y += 1
        }
        x += 1
    }
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_rfc9562_vectors_and_cmp()
    if rc != 0 { return rc }
    rc = test_uuid_v7_monotonicity_and_rollback()
    if rc != 0 { return rc }
    rc = test_uuid_v4_entropy_and_bits()
    if rc != 0 { return rc }
    rc = test_uuid_v8_custom_and_prefixed_crc8()
    if rc != 0 { return rc }
    rc = test_parse_formats_and_errors()
    if rc != 0 { return rc }
    rc = test_batch_and_concurrent_shared_gen()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
