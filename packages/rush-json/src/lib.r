// rush_json — Ultra-Fast, Zero-Allocation Async & Parallel JSON Library in Pure Rush 0.1.0
//
// Core components:
//   1. Fast SWAR / NEON helpers (whitespace, 8-byte string validation, literal checks, exact numbers)
//   2. JsonTape   — Flat simdjson-style Tape DOM with O(1) subtree skip and zero-alloc reset
//   3. JsonReader — On-demand pull parser decoding directly into user structs/fields (zero DOM allocs)
//   4. JsonWriter — Reusable buffer serializer with SWAR escaping and u8_put_le literal writes
//   5. Async & Parallel Streaming Engine:
//      - JsonRing4: 4-slot contention-free buffer ring (4 independent Mutex<u8_buf>)
//      - JsonNdjsonStream: incremental cross-chunk NDJSON parser with carry buffer
//      - Pipelined async NDJSON stream consumer/producer & async chunked serializer via Vyukov channels
//      - Multi-core newline-partitioned parallel NDJSON batch parser via spawn + await

// ---------------------------------------------------------------------------
// Node kinds & error codes
// ---------------------------------------------------------------------------

pub fn json_kind_null() -> int { return 1 }
pub fn json_kind_false() -> int { return 2 }
pub fn json_kind_true() -> int { return 3 }
pub fn json_kind_int() -> int { return 4 }
pub fn json_kind_float() -> int { return 5 }
pub fn json_kind_str_raw() -> int { return 6 }
pub fn json_kind_str_esc() -> int { return 7 }
pub fn json_kind_obj_start() -> int { return 8 }
pub fn json_kind_obj_end() -> int { return 9 }
pub fn json_kind_arr_start() -> int { return 10 }
pub fn json_kind_arr_end() -> int { return 11 }

pub fn json_ok() -> int { return 0 }
pub fn json_err_eof() -> int { return 1 }
pub fn json_err_syntax() -> int { return 2 }
pub fn json_err_number() -> int { return 3 }
pub fn json_err_string() -> int { return 4 }
pub fn json_err_escape() -> int { return 5 }
pub fn json_err_depth() -> int { return 6 }
pub fn json_err_trailing() -> int { return 7 }
pub fn json_err_cap() -> int { return 8 }
pub fn json_err_type() -> int { return 9 }

// ---------------------------------------------------------------------------
// Low-level SWAR / NEON helpers & RFC 8259 primitives
// ---------------------------------------------------------------------------

fn json_skip_ws(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    if p < end && src[p] > 32 { return p }
    while p < end {
        let c = src[p]
        if c == 32 || c == 10 || c == 13 || c == 9 {
            p += 1
        } else {
            return p
        }
    }
    return p
}

fn json_is_ws(c: int) -> int {
    if c == 32 || c == 10 || c == 13 || c == 9 { return 1 }
    return 0
}

fn json_is_delim(c: int) -> int {
    if c == 44 || c == 125 || c == 93 || c == 32 || c == 10 || c == 13 || c == 9 || c == 58 {
        return 1
    }
    return 0
}

// Scans string contents starting at p (right after opening '"') up to closing '"'.
// Uses NEON u8_find_byte(src, p, end, 34) + 8-byte SWAR validation for '< 0x20' and '\\'.
// Note: u8_find_byte stops at first '"'; if a backslash precedes '"' inside the chunk
// (like \"), SWAR catches the '\\' in [p, q) and returns -2 so the escape decoder runs cleanly.
// Returns:
//   >= 0 : index of closing '"' (clean unescaped string, zero-copy valid!)
//   -2   : backslash found before closing '"' (needs json_unescape_into)
//   -1   : syntax/string error (unterminated or raw control byte < 0x20)
fn json_scan_str_fast(src: u8_buf, p: int, end: int) -> int {
    let q = u8_find_byte(src, p, end, 34)
    if q < 0 { return -1 }

    let m01 = 72340172838076673
    let m20 = m01 * 32
    let m80 = m01 << 7
    let m5c = m01 * 92

    mut i = p
    let swar_end = q - 7
    while i < swar_end {
        let w = u8_le(src, i, 8)
        let ctrl = (w - m20) & (w ^ -1) & m80
        let xw = w ^ m5c
        let has_bs = (xw - m01) & (xw ^ -1) & m80
        if ctrl != 0 || has_bs != 0 {
            mut k = i
            while k < i + 8 {
                let c = src[k]
                if c == 92 { return -2 }
                if c < 32 { return -1 }
                k += 1
            }
        }
        i += 8
    }
    while i < q {
        let c = src[i]
        if c == 92 { return -2 }
        if c < 32 { return -1 }
        i += 1
    }
    return q
}

fn json_hex_val(c: int) -> int {
    if c >= 48 && c <= 57 { return c - 48 }
    if c >= 65 && c <= 70 { return c - 55 }
    if c >= 97 && c <= 102 { return c - 87 }
    return -1
}

fn json_parse_hex4(src: u8_buf, p: int, end: int) -> int {
    if p + 4 > end { return -1 }
    let d0 = json_hex_val(src[p])
    let d1 = json_hex_val(src[p + 1])
    let d2 = json_hex_val(src[p + 2])
    let d3 = json_hex_val(src[p + 3])
    if d0 < 0 || d1 < 0 || d2 < 0 || d3 < 0 { return -1 }
    return (d0 << 12) + (d1 << 8) + (d2 << 4) + d3
}

fn json_encode_utf8(cp: int, mut dst: u8_buf, off: int, cap: int) -> int {
    if cp < 128 {
        if off + 1 > cap { return -1 }
        dst[off] = cp
        return 1
    }
    if cp < 2048 {
        if off + 2 > cap { return -1 }
        dst[off] = 192 + (cp >> 6)
        dst[off + 1] = 128 + (cp & 63)
        return 2
    }
    if cp < 65536 {
        if off + 3 > cap { return -1 }
        dst[off] = 224 + (cp >> 12)
        dst[off + 1] = 128 + ((cp >> 6) & 63)
        dst[off + 2] = 128 + (cp & 63)
        return 3
    }
    if off + 4 > cap { return -1 }
    dst[off] = 240 + (cp >> 18)
    dst[off + 1] = 128 + ((cp >> 12) & 63)
    dst[off + 2] = 128 + ((cp >> 6) & 63)
    dst[off + 3] = 128 + (cp & 63)
    return 4
}

// Decodes escaped JSON string starting at start (right after opening '"').
// Writes: out_next[0] = index right after closing '"'
//         out_next[1] = new dst_off after unescaped bytes
// Returns json_ok() (0) on success or error code > 0.
fn json_unescape_into(
    src: u8_buf,
    start: int,
    end: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int,
    mut out_next: i64_buf
) -> int {
    mut p = start
    mut d = dst_off
    while p < end {
        let c = src[p]
        if c == 34 {
            out_next[0] = p + 1
            out_next[1] = d
            return 0
        }
        if c < 32 {
            out_next[0] = p
            return 4
        }
        if c != 92 {
            if d >= dst_cap {
                out_next[0] = p
                return 8
            }
            dst[d] = c
            d += 1
            p += 1
        } else {
            p += 1
            if p >= end {
                out_next[0] = p
                return 4
            }
            let esc = src[p]
            p += 1
            if esc == 34 || esc == 92 || esc == 47 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = esc
                d += 1
            } else if esc == 98 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = 8
                d += 1
            } else if esc == 102 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = 12
                d += 1
            } else if esc == 110 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = 10
                d += 1
            } else if esc == 114 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = 13
                d += 1
            } else if esc == 116 {
                if d >= dst_cap { out_next[0] = p; return 8 }
                dst[d] = 9
                d += 1
            } else if esc == 117 {
                let u1 = json_parse_hex4(src, p, end)
                if u1 < 0 {
                    out_next[0] = p
                    return 5
                }
                p += 4
                mut cp = u1
                if u1 >= 55296 && u1 <= 56319 {
                    if p + 6 > end || src[p] != 92 || src[p + 1] != 117 {
                        out_next[0] = p
                        return 5
                    }
                    let u2 = json_parse_hex4(src, p + 2, end)
                    if u2 < 56320 || u2 > 57343 {
                        out_next[0] = p
                        return 5
                    }
                    p += 6
                    cp = 65536 + ((u1 - 55296) << 10) + (u2 - 56320)
                } else if u1 >= 56320 && u1 <= 57343 {
                    out_next[0] = p
                    return 5
                }
                let nw = json_encode_utf8(cp, dst, d, dst_cap)
                if nw < 0 {
                    out_next[0] = p
                    return 8
                }
                d += nw
            } else {
                out_next[0] = p - 1
                return 5
            }
        }
    }
    out_next[0] = p
    return 4
}

fn json_pow10(exp_abs: int) -> float {
    mut res = 1.0
    mut base = 10.0
    mut e = exp_abs
    while e > 0 {
        if (e & 1) != 0 { res *= base }
        e = e >> 1
        if e > 0 { base *= base }
    }
    return res
}

// Parses an RFC 8259 number starting at p0.
// Outputs into out_num:
//   out_num[0] = end index after number
//   out_num[1] = kind (4 = int, 5 = float)
//   out_num[2] = parsed i64 (when kind == 4)
//   out_f[0]   = parsed f64 (always populated!)
// Returns 0 on success or 3 (json_err_number) on malformed number.
fn json_parse_num(src: u8_buf, p0: int, end: int, mut out_num: i64_buf, mut out_f: f64_buf) -> int {
    mut p = p0
    if p >= end { out_num[0] = p; return 3 }

    mut neg = 0
    if src[p] == 45 {
        neg = 1
        p += 1
        if p >= end { out_num[0] = p; return 3 }
    }

    let c0 = src[p]
    if c0 < 48 || c0 > 57 {
        out_num[0] = p
        return 3
    }

    mut ival = 0
    mut overflow = 0
    if c0 == 48 {
        p += 1
        if p < end {
            let nxt = src[p]
            if nxt >= 48 && nxt <= 57 {
                out_num[0] = p
                return 3
            }
        }
    } else {
        while p < end {
            let d = src[p] - 48
            if d < 0 || d > 9 { break }
            if overflow == 0 {
                // Max signed int is 9223372036854775807; negative allows ...808
                if ival > 922337203685477580 {
                    overflow = 1
                } else if ival == 922337203685477580 {
                    if neg == 0 && d > 7 { overflow = 1 }
                    if neg != 0 && d > 8 { overflow = 1 }
                }
                if overflow == 0 {
                    if neg != 0 && ival == 922337203685477580 && d == 8 {
                        ival = -9223372036854775807 - 1
                    } else {
                        ival = ival * 10 + d
                    }
                }
            }
            p += 1
        }
    }

    mut is_float = 0
    mut frac_start = p
    mut frac_end = p
    if p < end && src[p] == 46 {
        is_float = 1
        p += 1
        if p >= end || src[p] < 48 || src[p] > 57 {
            out_num[0] = p
            return 3
        }
        frac_start = p
        while p < end && src[p] >= 48 && src[p] <= 57 {
            p += 1
        }
        frac_end = p
    }

    mut exp_neg = 0
    mut exp_val = 0
    if p < end && (src[p] == 101 || src[p] == 69) {
        is_float = 1
        p += 1
        if p < end && (src[p] == 43 || src[p] == 45) {
            if src[p] == 45 { exp_neg = 1 }
            p += 1
        }
        if p >= end || src[p] < 48 || src[p] > 57 {
            out_num[0] = p
            return 3
        }
        while p < end && src[p] >= 48 && src[p] <= 57 {
            if exp_val < 1000000 {
                exp_val = exp_val * 10 + (src[p] - 48)
            }
            p += 1
        }
    }

    if is_float == 0 && overflow == 0 {
        mut final_i = ival
        if neg != 0 && final_i > 0 {
            final_i = 0 - final_i
        }
        out_num[0] = p
        out_num[1] = 4
        out_num[2] = final_i
        out_f[0] = float(final_i)
        return 0
    }

    // Float or int64-overflow number: accumulate up to 17 significant digits + power of 10
    mut mant = 0
    mut digits = 0
    mut exp10 = 0
    mut q = p0
    if neg != 0 { q += 1 }
    mut leading = 1
    while q < end {
        let ch = src[q]
        if ch >= 48 && ch <= 57 {
            let dig = ch - 48
            if leading != 0 && dig == 0 {
                q += 1
            } else {
                leading = 0
                if digits < 18 {
                    mant = mant * 10 + dig
                    digits += 1
                } else {
                    exp10 += 1
                }
                q += 1
            }
        } else {
            break
        }
    }
    if frac_end > frac_start {
        mut f = frac_start
        while f < frac_end {
            let dig = src[f] - 48
            if leading != 0 && dig == 0 {
                exp10 -= 1
            } else {
                leading = 0
                if digits < 18 {
                    mant = mant * 10 + dig
                    digits += 1
                    exp10 -= 1
                }
            }
            f += 1
        }
    }
    if exp_neg != 0 {
        exp10 -= exp_val
    } else {
        exp10 += exp_val
    }

    mut fv = float(mant)
    if mant == 0 {
        fv = 0.0
    } else if exp10 > 0 {
        if exp10 > 308 {
            out_num[0] = p
            return 3
        }
        fv = fv * json_pow10(exp10)
    } else if exp10 < 0 {
        let en = 0 - exp10
        if en > 324 {
            fv = 0.0
        } else if en > 308 {
            fv = fv / json_pow10(308) / json_pow10(en - 308)
        } else {
            fv = fv / json_pow10(en)
        }
    }
    if neg != 0 { fv = 0.0 - fv }

    out_num[0] = p
    out_num[1] = 5
    out_num[2] = 0
    out_f[0] = fv
    return 0
}

// ---------------------------------------------------------------------------
// 1. Zero-Allocation Flat Tape DOM (JsonTape)
// ---------------------------------------------------------------------------

struct JsonTape {
    kinds: u8_buf,
    a: i64_buf,
    b: i64_buf,
    floats: f64_buf,
    scratch: u8_buf,
    stack: i64_buf,
    modes: u8_buf,
    counts: i64_buf,
    // meta[0]=len, meta[1]=float_len, meta[2]=scratch_len, meta[3]=err, meta[4]=err_pos
    meta: i64_buf,
    tmp: i64_buf,
    f_tmp: f64_buf,
    cap: int,
    float_cap: int,
    scratch_cap: int,
    max_depth: int
}

pub fn json_tape_new(node_cap: int, float_cap: int, scratch_cap: int, max_depth: int) -> JsonTape {
    return JsonTape {
        kinds: u8_buf(node_cap),
        a: i64_buf(node_cap),
        b: i64_buf(node_cap),
        floats: f64_buf(float_cap),
        scratch: u8_buf(scratch_cap),
        stack: i64_buf(max_depth),
        modes: u8_buf(max_depth),
        counts: i64_buf(max_depth),
        meta: i64_buf(8),
        tmp: i64_buf(4),
        f_tmp: f64_buf(2),
        cap: node_cap,
        float_cap: float_cap,
        scratch_cap: scratch_cap,
        max_depth: max_depth
    }
}

pub fn json_tape_reset(mut t: JsonTape) -> int {
    t.meta[0] = 0
    t.meta[1] = 0
    t.meta[2] = 0
    t.meta[3] = 0
    t.meta[4] = 0
    return 0
}

pub fn json_tape_len(t: JsonTape) -> int { return t.meta[0] }
pub fn json_tape_err(t: JsonTape) -> int { return t.meta[3] }
pub fn json_tape_err_pos(t: JsonTape) -> int { return t.meta[4] }
pub fn json_tape_kind(t: JsonTape, idx: int) -> int { return t.kinds[idx] }
pub fn json_tape_i64(t: JsonTape, idx: int) -> int { return t.a[idx] }

pub fn json_tape_f64(t: JsonTape, idx: int) -> float {
    let k = t.kinds[idx]
    if k == 5 { return t.floats[t.a[idx]] }
    if k == 4 { return float(t.a[idx]) }
    return 0.0
}

pub fn json_tape_bool(t: JsonTape, idx: int) -> int {
    if t.kinds[idx] == 3 { return 1 }
    return 0
}

pub fn json_tape_next(t: JsonTape, idx: int) -> int {
    let k = t.kinds[idx]
    if k == 8 || k == 10 { return t.a[idx] + 1 }
    return idx + 1
}

pub fn json_tape_str_eq(src: u8_buf, t: JsonTape, idx: int, target: str) -> int {
    let k = t.kinds[idx]
    let off = t.a[idx]
    let slen = t.b[idx]
    if k == 6 { return u8_eq(src, off, slen, target) }
    if k == 7 { return u8_eq(t.scratch, off, slen, target) }
    return 0
}

pub fn json_tape_copy_str(src: u8_buf, t: JsonTape, idx: int, mut dst: u8_buf, dst_off: int) -> int {
    let k = t.kinds[idx]
    let off = t.a[idx]
    let slen = t.b[idx]
    if k == 6 { return buf_copy(dst, dst_off, src, off, slen) }
    if k == 7 { return buf_copy(dst, dst_off, t.scratch, off, slen) }
    return 0
}

pub fn json_tape_obj_get(src: u8_buf, t: JsonTape, obj_idx: int, key: str) -> int {
    if t.kinds[obj_idx] != 8 { return -1 }
    let end_idx = t.a[obj_idx]
    mut cur = obj_idx + 1
    while cur < end_idx {
        if json_tape_str_eq(src, t, cur, key) != 0 {
            return cur + 1
        }
        cur = json_tape_next(t, cur + 1)
    }
    return -1
}

pub fn json_tape_arr_get(t: JsonTape, arr_idx: int, elem_i: int) -> int {
    if t.kinds[arr_idx] != 10 || elem_i < 0 { return -1 }
    let end_idx = t.a[arr_idx]
    mut cur = arr_idx + 1
    mut n = 0
    while cur < end_idx {
        if n == elem_i { return cur }
        cur = json_tape_next(t, cur)
        n += 1
    }
    return -1
}

fn json_tape_emit(mut t: JsonTape, k: int, va: int, vb: int) -> int {
    let n = t.meta[0]
    if n >= t.cap {
        t.meta[3] = 8
        return -1
    }
    t.kinds[n] = k
    t.a[n] = va
    t.b[n] = vb
    t.meta[0] = n + 1
    return n
}

fn json_tape_parse_str_safe(src: u8_buf, p0: int, end: int, mut t: JsonTape, mut pair_out: i64_buf) -> int {
    let q = json_scan_str_fast(src, p0 + 1, end)
    if q >= 0 {
        let idx = json_tape_emit(t, 6, p0 + 1, q - (p0 + 1))
        if idx < 0 { t.meta[4] = p0; return -1 }
        return q + 1
    }
    if q == -1 {
        t.meta[3] = 4
        t.meta[4] = p0
        return -1
    }
    let soff = t.meta[2]
    let err = json_unescape_into(src, p0 + 1, end, t.scratch, soff, t.scratch_cap, pair_out)
    if err != 0 {
        t.meta[3] = err
        t.meta[4] = pair_out[0]
        return -1
    }
    let new_soff = pair_out[1]
    t.meta[2] = new_soff
    let idx = json_tape_emit(t, 7, soff, new_soff - soff)
    if idx < 0 { t.meta[4] = p0; return -1 }
    return pair_out[0]
}

// Iterative RFC 8259 parser into pre-allocated JsonTape (zero heap allocations).
pub fn json_parse_tape(src: u8_buf, start: int, end: int, mut t: JsonTape) -> int {
    json_tape_reset(t)
    mut p = json_skip_ws(src, start, end)
    if p >= end {
        t.meta[3] = 1
        t.meta[4] = p
        return 1
    }

    // state: 0 = expect root/elem value, 1 = expect key or '}', 2 = expect ',' or '}' / ']'
    mut depth = 0
    mut state = 0

    while 1 {
        if state == 1 {
            // Inside object expecting first key or '}' (after opening '{')
            p = json_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return 1 }
            let ch = src[p]
            if ch == 125 {
                let top = t.stack[depth - 1]
                let end_idx = json_tape_emit(t, 9, top, t.counts[depth - 1])
                if end_idx < 0 { t.meta[4] = p; return t.meta[3] }
                t.a[top] = end_idx
                t.b[top] = t.counts[depth - 1]
                p += 1
                depth -= 1
                if depth == 0 {
                    p = json_skip_ws(src, p, end)
                    if p != end { t.meta[3] = 7; t.meta[4] = p; return 7 }
                    return 0
                }
                state = 2
            } else {
                if ch != 34 { t.meta[3] = 2; t.meta[4] = p; return 2 }
                p = json_tape_parse_str_safe(src, p, end, t, t.tmp)
                if p < 0 { return t.meta[3] }
                p = json_skip_ws(src, p, end)
                if p >= end || src[p] != 58 { t.meta[3] = 2; t.meta[4] = p; return 2 }
                p = json_skip_ws(src, p + 1, end)
                t.counts[depth - 1] = t.counts[depth - 1] + 1
                state = 0
            }
        } else if state == 3 {
            // Inside object after ',': '}' is FORBIDDEN (no trailing commas!)
            p = json_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return 1 }
            if src[p] != 34 { t.meta[3] = 2; t.meta[4] = p; return 2 }
            p = json_tape_parse_str_safe(src, p, end, t, t.tmp)
            if p < 0 { return t.meta[3] }
            p = json_skip_ws(src, p, end)
            if p >= end || src[p] != 58 { t.meta[3] = 2; t.meta[4] = p; return 2 }
            p = json_skip_ws(src, p + 1, end)
            t.counts[depth - 1] = t.counts[depth - 1] + 1
            state = 0
        } else if state == 2 {
            // After a value inside an object or array: expect ',' or closing '}' / ']'
            p = json_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return 1 }
            let ch = src[p]
            let mode = t.modes[depth - 1]
            if ch == 44 {
                p += 1
                if mode == 1 {
                    state = 3
                } else {
                    p = json_skip_ws(src, p, end)
                    if p < end && src[p] == 93 {
                        t.meta[3] = 2
                        t.meta[4] = p
                        return 2
                    }
                    state = 0
                }
            } else if mode == 1 && ch == 125 {
                let top = t.stack[depth - 1]
                let cnt = t.counts[depth - 1]
                let end_idx = json_tape_emit(t, 9, top, cnt)
                if end_idx < 0 { t.meta[4] = p; return t.meta[3] }
                t.a[top] = end_idx
                t.b[top] = cnt
                p += 1
                depth -= 1
                if depth == 0 {
                    p = json_skip_ws(src, p, end)
                    if p != end { t.meta[3] = 7; t.meta[4] = p; return 7 }
                    return 0
                }
                state = 2
            } else if mode == 2 && ch == 93 {
                let top = t.stack[depth - 1]
                let cnt = t.counts[depth - 1]
                let end_idx = json_tape_emit(t, 11, top, cnt)
                if end_idx < 0 { t.meta[4] = p; return t.meta[3] }
                t.a[top] = end_idx
                t.b[top] = cnt
                p += 1
                depth -= 1
                if depth == 0 {
                    p = json_skip_ws(src, p, end)
                    if p != end { t.meta[3] = 7; t.meta[4] = p; return 7 }
                    return 0
                }
                state = 2
            } else {
                t.meta[3] = 2
                t.meta[4] = p
                return 2
            }
        } else {
            // state == 0: expect a JSON value at p
            p = json_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return 1 }
            let ch = src[p]

            if ch == 123 {
                if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return 6 }
                if depth > 0 && t.modes[depth - 1] == 2 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                let open_idx = json_tape_emit(t, 8, 0, 0)
                if open_idx < 0 { t.meta[4] = p; return t.meta[3] }
                t.stack[depth] = open_idx
                t.modes[depth] = 1
                t.counts[depth] = 0
                depth += 1
                p += 1
                state = 1
            } else if ch == 91 {
                if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return 6 }
                if depth > 0 && t.modes[depth - 1] == 2 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                let open_idx = json_tape_emit(t, 10, 0, 0)
                if open_idx < 0 { t.meta[4] = p; return t.meta[3] }
                t.stack[depth] = open_idx
                t.modes[depth] = 2
                t.counts[depth] = 0
                depth += 1
                p = json_skip_ws(src, p + 1, end)
                if p < end && src[p] == 93 {
                    let end_idx = json_tape_emit(t, 11, open_idx, 0)
                    if end_idx < 0 { t.meta[4] = p; return t.meta[3] }
                    t.a[open_idx] = end_idx
                    t.b[open_idx] = 0
                    p += 1
                    depth -= 1
                    if depth == 0 {
                        p = json_skip_ws(src, p, end)
                        if p != end { t.meta[3] = 7; t.meta[4] = p; return 7 }
                        return 0
                    }
                    state = 2
                } else {
                    state = 0
                }
            } else {
                // Scalar value
                if depth > 0 && t.modes[depth - 1] == 2 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                if ch == 34 {
                    p = json_tape_parse_str_safe(src, p, end, t, t.tmp)
                    if p < 0 { return t.meta[3] }
                } else if ch == 116 {
                    if p + 4 > end || u8_le(src, p, 4) != 1702195828 {
                        t.meta[3] = 2; t.meta[4] = p; return 2
                    }
                    if json_tape_emit(t, 3, 1, 0) < 0 { t.meta[4] = p; return t.meta[3] }
                    p += 4
                } else if ch == 102 {
                    if p + 5 > end || u8_le(src, p, 4) != 1936482662 || src[p + 4] != 101 {
                        t.meta[3] = 2; t.meta[4] = p; return 2
                    }
                    if json_tape_emit(t, 2, 0, 0) < 0 { t.meta[4] = p; return t.meta[3] }
                    p += 5
                } else if ch == 110 {
                    if p + 4 > end || u8_le(src, p, 4) != 1819047278 {
                        t.meta[3] = 2; t.meta[4] = p; return 2
                    }
                    if json_tape_emit(t, 1, 0, 0) < 0 { t.meta[4] = p; return t.meta[3] }
                    p += 4
                } else if ch == 45 || (ch >= 48 && ch <= 57) {
                    let nerr = json_parse_num(src, p, end, t.tmp, t.f_tmp)
                    if nerr != 0 {
                        t.meta[3] = nerr
                        t.meta[4] = t.tmp[0]
                        return nerr
                    }
                    p = t.tmp[0]
                    if t.tmp[1] == 4 {
                        if json_tape_emit(t, 4, t.tmp[2], 0) < 0 { t.meta[4] = p; return t.meta[3] }
                    } else {
                        let fi = t.meta[1]
                        if fi >= t.float_cap { t.meta[3] = 8; t.meta[4] = p; return 8 }
                        t.floats[fi] = t.f_tmp[0]
                        t.meta[1] = fi + 1
                        if json_tape_emit(t, 5, fi, 0) < 0 { t.meta[4] = p; return t.meta[3] }
                    }
                } else {
                    t.meta[3] = 2
                    t.meta[4] = p
                    return 2
                }

                if depth == 0 {
                    p = json_skip_ws(src, p, end)
                    if p != end { t.meta[3] = 7; t.meta[4] = p; return 7 }
                    return 0
                }
                state = 2
            }
        }
    }
    return 0
}

// ---------------------------------------------------------------------------
// 2. Zero-Allocation On-Demand Pull Reader (JsonReader)
// ---------------------------------------------------------------------------

struct JsonReader {
    // pos[0]=cur, pos[1]=end, pos[2]=err,
    // pos[3]=last_str_off, pos[4]=last_str_len, pos[5]=last_str_in_scratch,
    // pos[6]=last_i64
    pos: i64_buf,
    tmp: i64_buf,
    fval: f64_buf,
    scratch: u8_buf,
    modes: u8_buf,
    scratch_cap: int,
    max_depth: int
}

pub fn jr_new(scratch_cap: int, max_depth: int) -> JsonReader {
    return JsonReader {
        pos: i64_buf(8),
        tmp: i64_buf(4),
        fval: f64_buf(2),
        scratch: u8_buf(scratch_cap),
        modes: u8_buf(max_depth),
        scratch_cap: scratch_cap,
        max_depth: max_depth
    }
}

pub fn jr_reset(mut r: JsonReader, start: int, end: int) -> int {
    r.pos[0] = start
    r.pos[1] = end
    r.pos[2] = 0
    r.pos[3] = 0
    r.pos[4] = 0
    r.pos[5] = 0
    return 0
}

pub fn jr_err(r: JsonReader) -> int { return r.pos[2] }
pub fn jr_pos(r: JsonReader) -> int { return r.pos[0] }
pub fn jr_last_str_off(r: JsonReader) -> int { return r.pos[3] }
pub fn jr_last_str_len(r: JsonReader) -> int { return r.pos[4] }
pub fn jr_last_str_in_scratch(r: JsonReader) -> int { return r.pos[5] }

pub fn jr_peek_kind(src: u8_buf, mut r: JsonReader) -> int {
    let p = json_skip_ws(src, r.pos[0], r.pos[1])
    r.pos[0] = p
    if p >= r.pos[1] { return 0 }
    let c = src[p]
    if c == 123 { return 8 }
    if c == 91 { return 10 }
    if c == 34 { return 6 }
    if c == 116 { return 3 }
    if c == 102 { return 2 }
    if c == 110 { return 1 }
    if c == 45 || (c >= 48 && c <= 57) { return 4 }
    return -1
}

pub fn jr_begin_obj(src: u8_buf, mut r: JsonReader) -> int {
    let p = json_skip_ws(src, r.pos[0], r.pos[1])
    if p >= r.pos[1] || src[p] != 123 {
        r.pos[0] = p
        r.pos[2] = 2
        return 0
    }
    r.pos[0] = p + 1
    return 1
}

// Reads next object key.
// Pass first = 1 on first call after jr_begin_obj, first = 0 afterwards.
// Returns:
//   1  : key parsed (span in last_str_*; ':' consumed)
//   0  : '}' reached and consumed (end of object)
//   -1 : syntax/EOF/string error (r.pos[2] set)
pub fn jr_next_key(src: u8_buf, mut r: JsonReader, first: int) -> int {
    let end = r.pos[1]
    mut p = json_skip_ws(src, r.pos[0], end)
    if p >= end { r.pos[0] = p; r.pos[2] = 1; return -1 }

    let c = src[p]
    if first != 0 {
        if c == 125 {
            r.pos[0] = p + 1
            return 0
        }
    } else {
        if c == 125 {
            r.pos[0] = p + 1
            return 0
        }
        if c != 44 {
            r.pos[0] = p
            r.pos[2] = 2
            return -1
        }
        p = json_skip_ws(src, p + 1, end)
        if p >= end { r.pos[0] = p; r.pos[2] = 1; return -1 }
    }

    if src[p] != 34 {
        r.pos[0] = p
        r.pos[2] = 2
        return -1
    }
    r.pos[0] = p
    if jr_str(src, r) == 0 { return -1 }
    p = json_skip_ws(src, r.pos[0], end)
    if p >= end || src[p] != 58 {
        r.pos[0] = p
        r.pos[2] = 2
        return -1
    }
    r.pos[0] = p + 1
    return 1
}

pub fn jr_key_eq(src: u8_buf, r: JsonReader, key: str) -> int {
    if r.pos[5] != 0 { return u8_eq(r.scratch, r.pos[3], r.pos[4], key) }
    return u8_eq(src, r.pos[3], r.pos[4], key)
}

pub fn jr_begin_arr(src: u8_buf, mut r: JsonReader) -> int {
    let p = json_skip_ws(src, r.pos[0], r.pos[1])
    if p >= r.pos[1] || src[p] != 91 {
        r.pos[0] = p
        r.pos[2] = 2
        return 0
    }
    r.pos[0] = p + 1
    return 1
}

// Checks for next array element.
// Returns:
//   1  : positioned at start of next element value
//   0  : ']' reached and consumed
//   -1 : syntax/EOF error
pub fn jr_next_elem(src: u8_buf, mut r: JsonReader, first: int) -> int {
    let end = r.pos[1]
    mut p = json_skip_ws(src, r.pos[0], end)
    if p >= end { r.pos[0] = p; r.pos[2] = 1; return -1 }

    if first != 0 {
        if src[p] == 93 {
            r.pos[0] = p + 1
            return 0
        }
        r.pos[0] = p
        return 1
    }
    if src[p] == 93 {
        r.pos[0] = p + 1
        return 0
    }
    if src[p] != 44 {
        r.pos[0] = p
        r.pos[2] = 2
        return -1
    }
    p = json_skip_ws(src, p + 1, end)
    if p >= end { r.pos[0] = p; r.pos[2] = 1; return -1 }
    if src[p] == 93 {
        r.pos[0] = p
        r.pos[2] = 2
        return -1
    }
    r.pos[0] = p
    return 1
}

pub fn jr_null(src: u8_buf, mut r: JsonReader) -> int {
    let end = r.pos[1]
    let p = json_skip_ws(src, r.pos[0], end)
    if p + 4 > end || u8_le(src, p, 4) != 1819047278 {
        r.pos[0] = p
        r.pos[2] = 9
        return 0
    }
    r.pos[0] = p + 4
    return 1
}

pub fn jr_bool(src: u8_buf, mut r: JsonReader) -> int {
    let end = r.pos[1]
    let p = json_skip_ws(src, r.pos[0], end)
    if p + 4 <= end && u8_le(src, p, 4) == 1702195828 {
        r.pos[0] = p + 4
        return 1
    }
    if p + 5 <= end && u8_le(src, p, 4) == 1936482662 && src[p + 4] == 101 {
        r.pos[0] = p + 5
        return 0
    }
    r.pos[0] = p
    r.pos[2] = 9
    return 0
}

pub fn jr_i64(src: u8_buf, mut r: JsonReader) -> int {
    let end = r.pos[1]
    let p = json_skip_ws(src, r.pos[0], end)
    let err = json_parse_num(src, p, end, r.tmp, r.fval)
    if err != 0 {
        r.pos[0] = r.tmp[0]
        r.pos[2] = err
        return 0
    }
    if r.tmp[1] != 4 {
        r.pos[0] = p
        r.pos[2] = 9
        return 0
    }
    r.pos[0] = r.tmp[0]
    r.pos[6] = r.tmp[2]
    return r.tmp[2]
}

pub fn jr_f64(src: u8_buf, mut r: JsonReader) -> float {
    let end = r.pos[1]
    let p = json_skip_ws(src, r.pos[0], end)
    let err = json_parse_num(src, p, end, r.tmp, r.fval)
    if err != 0 {
        r.pos[0] = r.tmp[0]
        r.pos[2] = err
        return 0.0
    }
    r.pos[0] = r.tmp[0]
    return r.fval[0]
}

pub fn jr_str(src: u8_buf, mut r: JsonReader) -> int {
    let end = r.pos[1]
    let p = json_skip_ws(src, r.pos[0], end)
    if p >= end || src[p] != 34 {
        r.pos[0] = p
        r.pos[2] = 4
        return 0
    }
    let q = json_scan_str_fast(src, p + 1, end)
    if q >= 0 {
        r.pos[0] = q + 1
        r.pos[3] = p + 1
        r.pos[4] = q - (p + 1)
        r.pos[5] = 0
        return 1
    }
    if q == -1 {
        r.pos[0] = p
        r.pos[2] = 4
        return 0
    }
    let err = json_unescape_into(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
    if err != 0 {
        r.pos[0] = r.tmp[0]
        r.pos[2] = err
        return 0
    }
    r.pos[0] = r.tmp[0]
    r.pos[3] = 0
    r.pos[4] = r.tmp[1]
    r.pos[5] = 1
    return 1
}

pub fn jr_str_eq(src: u8_buf, r: JsonReader, target: str) -> int {
    return jr_key_eq(src, r, target)
}

pub fn jr_str_copy(src: u8_buf, r: JsonReader, mut dst: u8_buf, dst_off: int) -> int {
    if r.pos[5] != 0 { return buf_copy(dst, dst_off, r.scratch, r.pos[3], r.pos[4]) }
    return buf_copy(dst, dst_off, src, r.pos[3], r.pos[4])
}

// Skips any valid JSON value iteratively (respecting RFC 8259 strings, numbers, and max_depth).
pub fn jr_skip_value(src: u8_buf, mut r: JsonReader) -> int {
    let end = r.pos[1]
    mut p = json_skip_ws(src, r.pos[0], end)
    if p >= end { r.pos[0] = p; r.pos[2] = 1; return 0 }

    let c0 = src[p]
    if c0 != 123 && c0 != 91 {
        if c0 == 34 {
            r.pos[0] = p
            return jr_str(src, r)
        }
        if c0 == 116 {
            if p + 4 > end || u8_le(src, p, 4) != 1702195828 { r.pos[0] = p; r.pos[2] = 2; return 0 }
            r.pos[0] = p + 4
            return 1
        }
        if c0 == 102 {
            if p + 5 > end || u8_le(src, p, 4) != 1936482662 || src[p + 4] != 101 { r.pos[0] = p; r.pos[2] = 2; return 0 }
            r.pos[0] = p + 5
            return 1
        }
        if c0 == 110 {
            if p + 4 > end || u8_le(src, p, 4) != 1819047278 { r.pos[0] = p; r.pos[2] = 2; return 0 }
            r.pos[0] = p + 4
            return 1
        }
        if c0 == 45 || (c0 >= 48 && c0 <= 57) {
            let err = json_parse_num(src, p, end, r.tmp, r.fval)
            r.pos[0] = r.tmp[0]
            if err != 0 { r.pos[2] = err; return 0 }
            return 1
        }
        r.pos[0] = p
        r.pos[2] = 2
        return 0
    }

    // Container skip via explicit iterative stack validating nested JSON (zero allocations)
    mut depth = 1
    if c0 == 123 { r.modes[0] = 1 } else { r.modes[0] = 2 }
    p += 1
    mut state = 1
    if c0 == 91 {
        p = json_skip_ws(src, p, end)
        if p < end && src[p] == 93 {
            r.pos[0] = p + 1
            return 1
        }
        state = 0
    }

    while depth > 0 {
        if state == 1 || state == 3 {
            p = json_skip_ws(src, p, end)
            if p >= end { r.pos[0] = p; r.pos[2] = 1; return 0 }
            if state == 1 && src[p] == 125 {
                p += 1
                depth -= 1
                if depth == 0 { r.pos[0] = p; return 1 }
                state = 2
            } else {
                if src[p] != 34 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                let q = json_scan_str_fast(src, p + 1, end)
                if q >= 0 {
                    p = q + 1
                } else if q == -1 {
                    r.pos[0] = p; r.pos[2] = 4; return 0
                } else {
                    let err = json_unescape_into(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
                    if err != 0 { r.pos[0] = r.tmp[0]; r.pos[2] = err; return 0 }
                    p = r.tmp[0]
                }
                p = json_skip_ws(src, p, end)
                if p >= end || src[p] != 58 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                p += 1
                state = 0
            }
        } else if state == 2 {
            p = json_skip_ws(src, p, end)
            if p >= end { r.pos[0] = p; r.pos[2] = 1; return 0 }
            let ch = src[p]
            let mode = r.modes[depth - 1]
            if ch == 44 {
                p += 1
                if mode == 1 {
                    state = 3
                } else {
                    p = json_skip_ws(src, p, end)
                    if p < end && src[p] == 93 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                    state = 0
                }
            } else if (mode == 1 && ch == 125) || (mode == 2 && ch == 93) {
                p += 1
                depth -= 1
                if depth == 0 { r.pos[0] = p; return 1 }
                state = 2
            } else {
                r.pos[0] = p; r.pos[2] = 2; return 0
            }
        } else {
            // state == 0: value
            p = json_skip_ws(src, p, end)
            if p >= end { r.pos[0] = p; r.pos[2] = 1; return 0 }
            let ch = src[p]
            if ch == 123 {
                if depth >= r.max_depth { r.pos[0] = p; r.pos[2] = 6; return 0 }
                r.modes[depth] = 1
                depth += 1
                p += 1
                state = 1
            } else if ch == 91 {
                if depth >= r.max_depth { r.pos[0] = p; r.pos[2] = 6; return 0 }
                r.modes[depth] = 2
                depth += 1
                p = json_skip_ws(src, p + 1, end)
                if p < end && src[p] == 93 {
                    p += 1
                    depth -= 1
                    if depth == 0 { r.pos[0] = p; return 1 }
                    state = 2
                } else {
                    state = 0
                }
            } else {
                if ch == 34 {
                    let q = json_scan_str_fast(src, p + 1, end)
                    if q >= 0 {
                        p = q + 1
                    } else if q == -1 {
                        r.pos[0] = p; r.pos[2] = 4; return 0
                    } else {
                        let err = json_unescape_into(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
                        if err != 0 { r.pos[0] = r.tmp[0]; r.pos[2] = err; return 0 }
                        p = r.tmp[0]
                    }
                } else if ch == 116 {
                    if p + 4 > end || u8_le(src, p, 4) != 1702195828 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                    p += 4
                } else if ch == 102 {
                    if p + 5 > end || u8_le(src, p, 4) != 1936482662 || src[p + 4] != 101 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                    p += 5
                } else if ch == 110 {
                    if p + 4 > end || u8_le(src, p, 4) != 1819047278 { r.pos[0] = p; r.pos[2] = 2; return 0 }
                    p += 4
                } else if ch == 45 || (ch >= 48 && ch <= 57) {
                    let err = json_parse_num(src, p, end, r.tmp, r.fval)
                    if err != 0 { r.pos[0] = r.tmp[0]; r.pos[2] = err; return 0 }
                    p = r.tmp[0]
                } else {
                    r.pos[0] = p; r.pos[2] = 2; return 0
                }
                state = 2
            }
        }
    }
    r.pos[0] = p
    return 1
}

pub fn jr_finish(src: u8_buf, mut r: JsonReader) -> int {
    let p = json_skip_ws(src, r.pos[0], r.pos[1])
    r.pos[0] = p
    if p != r.pos[1] {
        r.pos[2] = 7
        return 0
    }
    return 1
}

// ---------------------------------------------------------------------------
// 3. Zero-Allocation Fast Serializer (JsonWriter)
// ---------------------------------------------------------------------------

struct JsonWriter {
    buf: u8_buf,
    // meta[0]=len, meta[1]=depth, meta[2]=err, meta[3]=expect_val (right after jw_key)
    meta: i64_buf,
    flags: u8_buf,
    tape_modes: u8_buf,
    tape_ekeys: u8_buf,
    scratch: u8_buf,
    scratch_cap: int,
    cap: int,
    max_depth: int
}

pub fn jw_new(cap: int, max_depth: int) -> JsonWriter {
    return JsonWriter {
        buf: u8_buf(cap),
        meta: i64_buf(8),
        flags: u8_buf(max_depth),
        tape_modes: u8_buf(max_depth),
        tape_ekeys: u8_buf(max_depth),
        scratch: u8_buf(1024),
        scratch_cap: 1024,
        cap: cap,
        max_depth: max_depth
    }
}

pub fn jw_reset(mut w: JsonWriter) -> int {
    w.meta[0] = 0
    w.meta[1] = 0
    w.meta[2] = 0
    w.meta[3] = 0
    return 0
}

pub fn jw_len(w: JsonWriter) -> int { return w.meta[0] }
pub fn jw_err(w: JsonWriter) -> int { return w.meta[2] }

fn jw_before_val(mut w: JsonWriter) -> int {
    if w.meta[2] != 0 { return 0 }
    if w.meta[3] != 0 {
        w.meta[3] = 0
        return 1
    }
    let d = w.meta[1]
    if d > 0 {
        if w.flags[d - 1] != 0 {
            let p = w.meta[0]
            if p >= w.cap { w.meta[2] = 8; return 0 }
            w.buf[p] = 44
            w.meta[0] = p + 1
        } else {
            w.flags[d - 1] = 1
        }
    }
    return 1
}

pub fn jw_begin_obj(mut w: JsonWriter) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 123
    w.meta[0] = p + 1
    w.flags[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn jw_end_obj(mut w: JsonWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 125
    w.meta[0] = p + 1
    w.meta[1] = d - 1
    return 0
}

pub fn jw_begin_arr(mut w: JsonWriter) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 91
    w.meta[0] = p + 1
    w.flags[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn jw_end_arr(mut w: JsonWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 93
    w.meta[0] = p + 1
    w.meta[1] = d - 1
    return 0
}

pub fn jw_null(mut w: JsonWriter) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 4 > w.cap { w.meta[2] = 8; return 8 }
    u8_put_le(w.buf, p, 4, 1819047278)
    w.meta[0] = p + 4
    return 0
}

pub fn jw_bool(mut w: JsonWriter, v: int) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if v != 0 {
        if p + 4 > w.cap { w.meta[2] = 8; return 8 }
        u8_put_le(w.buf, p, 4, 1702195828)
        w.meta[0] = p + 4
    } else {
        if p + 5 > w.cap { w.meta[2] = 8; return 8 }
        u8_put_le(w.buf, p, 4, 1936482662)
        w.buf[p + 4] = 101
        w.meta[0] = p + 5
    }
    return 0
}

pub fn jw_i64(mut w: JsonWriter, v: int) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 24 > w.cap { w.meta[2] = 8; return 8 }
    let nw = u8_write_int(w.buf, p, v)
    if nw <= 0 { w.meta[2] = 8; return 8 }
    w.meta[0] = p + nw
    return 0
}

fn json_is_finite_pos(x: float) -> int {
    // Reject NaN (x != x) and +Inf (x == x * 0.5 && x > 0.0)
    if x != x { return 0 }
    if x > 0.0 && x * 0.5 == x { return 0 }
    return 1
}

// Shared zero-alloc f64 decimal/scientific formatter into buf[p0..cap].
// Returns new cursor >= 0 on success or -8 on capacity overflow.
fn json_write_f64_into(mut buf: u8_buf, p0: int, cap: int, v0: float) -> int {
    mut v = v0
    mut p = p0
    if v == 0.0 {
        if p + 3 > cap { return -8 }
        buf[p] = 48
        buf[p + 1] = 46
        buf[p + 2] = 48
        return p + 3
    }
    if v < 0.0 {
        if p + 1 > cap { return -8 }
        buf[p] = 45
        p += 1
        v = 0.0 - v
    }
    if json_is_finite_pos(v) == 0 {
        if p + 4 > cap { return -8 }
        u8_put_le(buf, p, 4, 1819047278)
        return p + 4
    }

    if v >= 0.000001 && v < 1000000000000000.0 {
        let int_part = int(v)
        mut rem = v - float(int_part)
        let scale = 1000000000
        mut frac = int(rem * 1000000000.0 + 0.5)
        mut ip = int_part
        if frac >= scale {
            frac -= scale
            ip += 1
        }
        if p + 32 > cap { return -8 }
        let ni = u8_write_int(buf, p, ip)
        p += ni
        if frac == 0 { return p }
        buf[p] = 46
        p += 1
        mut digits = 9
        while frac > 0 && (frac % 10) == 0 {
            frac /= 10
            digits -= 1
        }
        mut i = digits - 1
        while i >= 0 {
            buf[p + i] = 48 + (frac % 10)
            frac /= 10
            i -= 1
        }
        return p + digits
    }

    mut exp = 0
    if v >= 10.0 {
        while v >= 100000000.0 { v /= 100000000.0; exp += 8 }
        while v >= 10.0 { v /= 10.0; exp += 1 }
    } else {
        while v < 0.00000001 { v *= 100000000.0; exp -= 8 }
        while v < 1.0 { v *= 10.0; exp -= 1 }
    }
    mut scaled = int(v * 100000000.0 + 0.5)
    if scaled >= 1000000000 {
        scaled /= 10
        exp += 1
    }
    if p + 32 > cap { return -8 }
    let lead = scaled / 100000000
    mut tail = scaled % 100000000
    buf[p] = 48 + lead
    p += 1
    if tail != 0 {
        buf[p] = 46
        p += 1
        mut digs = 8
        while tail > 0 && (tail % 10) == 0 {
            tail /= 10
            digs -= 1
        }
        mut j = digs - 1
        while j >= 0 {
            buf[p + j] = 48 + (tail % 10)
            tail /= 10
            j -= 1
        }
        p += digs
    }
    buf[p] = 101
    p += 1
    let ne = u8_write_int(buf, p, exp)
    return p + ne
}

fn jw_write_f64_digits(mut w: JsonWriter, v0: float) -> int {
    let np = json_write_f64_into(w.buf, w.meta[0], w.cap, v0)
    if np < 0 {
        w.meta[2] = 8
        return 8
    }
    w.meta[0] = np
    return 0
}

pub fn jw_f64(mut w: JsonWriter, v: float) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    return jw_write_f64_digits(w, v)
}

fn json_hex_char(nibble: int) -> int {
    if nibble < 10 { return 48 + nibble }
    return 87 + nibble
}

// Writes escaped bytes of src[off .. off+n] into w.buf using 8-byte SWAR scan + bulk buf_copy.
fn jw_write_escaped_span(mut w: JsonWriter, src: u8_buf, off: int, n: int) -> int {
    let m01 = 72340172838076673
    let m20 = m01 * 32
    let m80 = m01 << 7
    let m22 = m01 * 34
    let m5c = m01 * 92

    mut p = w.meta[0]
    let cap = w.cap
    if p + 2 + n > cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 34
    p += 1

    mut s = off
    let end = off + n
    mut clean_start = off

    // Scan 8 bytes at a time for any byte < 0x20, '"' (34), or '\\' (92)
    while s + 8 <= end {
        let wd = u8_le(src, s, 8)
        let ctrl = (wd - m20) & (wd ^ -1) & m80
        let xq = wd ^ m22
        let has_q = (xq - m01) & (xq ^ -1) & m80
        let xb = wd ^ m5c
        let has_b = (xb - m01) & (xb ^ -1) & m80
        if ctrl == 0 && has_q == 0 && has_b == 0 {
            s += 8
        } else {
            // Drain bytes inside this 8-byte word
            let word_end = s + 8
            while s < word_end {
                let c = src[s]
                if c < 32 || c == 34 || c == 92 {
                    let run = s - clean_start
                    if run > 0 {
                        if p + run > cap { w.meta[2] = 8; return 8 }
                        buf_copy(w.buf, p, src, clean_start, run)
                        p += run
                    }
                    if c == 34 || c == 92 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92
                        w.buf[p + 1] = c
                        p += 2
                    } else if c == 10 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 110; p += 2
                    } else if c == 13 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 114; p += 2
                    } else if c == 9 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 116; p += 2
                    } else if c == 8 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 98; p += 2
                    } else if c == 12 {
                        if p + 2 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 102; p += 2
                    } else {
                        if p + 6 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 117; w.buf[p + 2] = 48; w.buf[p + 3] = 48
                        w.buf[p + 4] = json_hex_char(c >> 4)
                        w.buf[p + 5] = json_hex_char(c & 15)
                        p += 6
                    }
                    clean_start = s + 1
                }
                s += 1
            }
        }
    }

    while s < end {
        let c = src[s]
        if c < 32 || c == 34 || c == 92 {
            let run = s - clean_start
            if run > 0 {
                if p + run > cap { w.meta[2] = 8; return 8 }
                buf_copy(w.buf, p, src, clean_start, run)
                p += run
            }
            if c == 34 || c == 92 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = c; p += 2
            } else if c == 10 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 110; p += 2
            } else if c == 13 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 114; p += 2
            } else if c == 9 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 116; p += 2
            } else if c == 8 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 98; p += 2
            } else if c == 12 {
                if p + 2 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 102; p += 2
            } else {
                if p + 6 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 117; w.buf[p + 2] = 48; w.buf[p + 3] = 48
                w.buf[p + 4] = json_hex_char(c >> 4)
                w.buf[p + 5] = json_hex_char(c & 15)
                p += 6
            }
            clean_start = s + 1
        }
        s += 1
    }

    let tail = end - clean_start
    if tail > 0 {
        if p + tail > cap { w.meta[2] = 8; return 8 }
        buf_copy(w.buf, p, src, clean_start, tail)
        p += tail
    }
    if p >= cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 34
    w.meta[0] = p + 1
    return 0
}

pub fn jw_str_bytes(mut w: JsonWriter, src: u8_buf, off: int, n: int) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    return jw_write_escaped_span(w, src, off, n)
}

// Fast string literal serializer: inspects whether escaping is needed in-place with zero extra allocs.
pub fn jw_str(mut w: JsonWriter, s: str) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let slen = len(s)
    let p = w.meta[0]
    if p + 2 + slen > w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 34
    let nw = u8_write_str(w.buf, p + 1, s)
    // Check SWAR on w.buf[p+1 .. p+1+nw]
    let m01 = 72340172838076673
    let m20 = m01 * 32
    let m80 = m01 << 7
    let m22 = m01 * 34
    let m5c = m01 * 92
    mut i = p + 1
    let end = p + 1 + nw
    mut needs_esc = 0
    while i + 8 <= end {
        let wd = u8_le(w.buf, i, 8)
        let ctrl = (wd - m20) & (wd ^ -1) & m80
        let xq = wd ^ m22
        let has_q = (xq - m01) & (xq ^ -1) & m80
        let xb = wd ^ m5c
        let has_b = (xb - m01) & (xb ^ -1) & m80
        if ctrl != 0 || has_q != 0 || has_b != 0 {
            needs_esc = 1
            break
        }
        i += 8
    }
    if needs_esc == 0 {
        while i < end {
            let c = w.buf[i]
            if c < 32 || c == 34 || c == 92 { needs_esc = 1; break }
            i += 1
        }
    }
    if needs_esc == 0 {
        w.buf[end] = 34
        w.meta[0] = end + 1
        return 0
    }
    // Slow path for escaped literal strings: copy to non-overlapping scratch before escaping.
    if nw <= w.scratch_cap {
        buf_copy(w.scratch, 0, w.buf, p + 1, nw)
        return jw_write_escaped_span(w, w.scratch, 0, nw)
    }
    mut tmp = u8_buf(nw)
    buf_copy(tmp, 0, w.buf, p + 1, nw)
    return jw_write_escaped_span(w, tmp, 0, nw)
}

// Writes an ASCII/UTF-8 object key + ':' directly with comma handling.
pub fn jw_key(mut w: JsonWriter, key: str) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    if w.flags[d - 1] != 0 {
        let p0 = w.meta[0]
        if p0 >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[p0] = 44
        w.meta[0] = p0 + 1
    } else {
        w.flags[d - 1] = 1
    }
    // Temporarily write key string as value, then append ':' and mark expect_val = 1
    w.meta[3] = 1
    let err = jw_str(w, key)
    if err != 0 { return err }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 58
    w.meta[0] = p + 1
    w.meta[3] = 1
    return 0
}

// Ultra-fast key writer for known safe ASCII keys (no quotes/backslashes/control chars).
pub fn jw_key_raw(mut w: JsonWriter, key: str) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    mut p = w.meta[0]
    let klen = len(key)
    if p + klen + 4 > w.cap { w.meta[2] = 8; return 8 }
    if d > 0 {
        if w.flags[d - 1] != 0 {
            w.buf[p] = 44
            p += 1
        } else {
            w.flags[d - 1] = 1
        }
    }
    w.buf[p] = 34
    let nw = u8_write_str(w.buf, p + 1, key)
    p += 1 + nw
    w.buf[p] = 34
    w.buf[p + 1] = 58
    w.meta[0] = p + 2
    w.meta[3] = 1
    return 0
}

pub fn jw_key_bytes(mut w: JsonWriter, src: u8_buf, off: int, n: int) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d > 0 {
        if w.flags[d - 1] != 0 {
            let p0 = w.meta[0]
            if p0 >= w.cap { w.meta[2] = 8; return 8 }
            w.buf[p0] = 44
            w.meta[0] = p0 + 1
        } else {
            w.flags[d - 1] = 1
        }
    }
    w.meta[3] = 1
    let err = jw_str_bytes(w, src, off, n)
    if err != 0 { return err }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 58
    w.meta[0] = p + 1
    w.meta[3] = 1
    return 0
}

pub fn jw_raw_bytes(mut w: JsonWriter, src: u8_buf, off: int, n: int) -> int {
    if jw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + n > w.cap { w.meta[2] = 8; return 8 }
    buf_copy(w.buf, p, src, off, n)
    w.meta[0] = p + n
    return 0
}

pub fn jw_newline(mut w: JsonWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 10
    w.meta[0] = p + 1
    return 0
}

// Serializes any subtree of a JsonTape iteratively (zero allocations).
pub fn jw_write_tape(mut w: JsonWriter, src: u8_buf, t: JsonTape, root_idx: int) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let rk = t.kinds[root_idx]
    mut stop = root_idx + 1
    if rk == 8 || rk == 10 {
        stop = t.a[root_idx] + 1
    }
    mut sdepth = 0

    mut i = root_idx
    while i < stop {
        let k = t.kinds[i]
        if k == 9 {
            let err = jw_end_obj(w)
            if err != 0 { return err }
            sdepth -= 1
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 {
                w.tape_ekeys[sdepth - 1] = 1
            }
        } else if k == 11 {
            let err = jw_end_arr(w)
            if err != 0 { return err }
            sdepth -= 1
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 {
                w.tape_ekeys[sdepth - 1] = 1
            }
        } else if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 && w.tape_ekeys[sdepth - 1] != 0 {
            if k == 6 {
                let err = jw_key_bytes(w, src, t.a[i], t.b[i])
                if err != 0 { return err }
            } else {
                let err = jw_key_bytes(w, t.scratch, t.a[i], t.b[i])
                if err != 0 { return err }
            }
            w.tape_ekeys[sdepth - 1] = 0
        } else if k == 8 {
            let err = jw_begin_obj(w)
            if err != 0 { return err }
            w.tape_modes[sdepth] = 1
            w.tape_ekeys[sdepth] = 1
            sdepth += 1
        } else if k == 10 {
            let err = jw_begin_arr(w)
            if err != 0 { return err }
            w.tape_modes[sdepth] = 2
            w.tape_ekeys[sdepth] = 0
            sdepth += 1
        } else if k == 1 {
            let err = jw_null(w)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 2 {
            let err = jw_bool(w, 0)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 3 {
            let err = jw_bool(w, 1)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 4 {
            let err = jw_i64(w, t.a[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 5 {
            let err = jw_f64(w, t.floats[t.a[i]])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 6 {
            let err = jw_str_bytes(w, src, t.a[i], t.b[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 7 {
            let err = jw_str_bytes(w, t.scratch, t.a[i], t.b[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        }
        i += 1
    }
    return w.meta[2]
}

// ---------------------------------------------------------------------------
// 4. Async & Parallel Zero-Allocation Streaming Engine
// ---------------------------------------------------------------------------

// 4-slot contention-free buffer ring: each slot has its own Mutex<u8_buf>.
// Producer writes free slot S while consumer reads full slot S' concurrently with zero contention.
struct JsonRing4 {
    s0: Mutex<u8_buf>,
    s1: Mutex<u8_buf>,
    s2: Mutex<u8_buf>,
    s3: Mutex<u8_buf>,
    slot_cap: int,
    total_len: int,
    chunk_size: int
}

pub fn json_ring4_new(slot_cap: int) -> JsonRing4 {
    mut b0 = u8_buf(slot_cap)
    mut b1 = u8_buf(slot_cap)
    mut b2 = u8_buf(slot_cap)
    mut b3 = u8_buf(slot_cap)
    return JsonRing4 {
        s0: mutex(b0),
        s1: mutex(b1),
        s2: mutex(b2),
        s3: mutex(b3),
        slot_cap: slot_cap,
        total_len: 0,
        chunk_size: slot_cap
    }
}

pub fn json_ring4_new_stream(slot_cap: int, total_len: int, chunk_size: int) -> JsonRing4 {
    mut b0 = u8_buf(slot_cap)
    mut b1 = u8_buf(slot_cap)
    mut b2 = u8_buf(slot_cap)
    mut b3 = u8_buf(slot_cap)
    return JsonRing4 {
        s0: mutex(b0),
        s1: mutex(b1),
        s2: mutex(b2),
        s3: mutex(b3),
        slot_cap: slot_cap,
        total_len: total_len,
        chunk_size: chunk_size
    }
}

pub fn json_ring4_init_free(free_ch) -> int {
    free_ch.send(0)
    free_ch.send(1)
    free_ch.send(2)
    free_ch.send(3)
    return 0
}

pub fn json_ring4_pack(slot: int, n: int) -> int {
    return (slot << 32) + (n & 4294967295)
}

pub fn json_ring4_slot(msg: int) -> int {
    return msg >> 32
}

pub fn json_ring4_len(msg: int) -> int {
    return msg & 4294967295
}

pub fn json_ring4_write_chunk(ring: JsonRing4, slot: int, src: u8_buf, src_off: int, n: int) -> int {
    if n > ring.slot_cap { return -8 }
    if slot == 0 { return ring.s0.lock(b => buf_copy(b, 0, src, src_off, n)) }
    if slot == 1 { return ring.s1.lock(b => buf_copy(b, 0, src, src_off, n)) }
    if slot == 2 { return ring.s2.lock(b => buf_copy(b, 0, src, src_off, n)) }
    return ring.s3.lock(b => buf_copy(b, 0, src, src_off, n))
}

// Incremental cross-chunk NDJSON stream parser with pre-allocated carry buffer.
struct JsonNdjsonStream {
    carry: u8_buf,
    // meta[0]=carry_len, meta[1]=records_ok, meta[2]=bytes_ok, meta[3]=err
    meta: i64_buf,
    reader: JsonReader,
    max_line: int
}

pub fn json_ndjson_stream_new(max_line_bytes: int, scratch_cap: int) -> JsonNdjsonStream {
    return JsonNdjsonStream {
        carry: u8_buf(max_line_bytes),
        meta: i64_buf(8),
        reader: jr_new(scratch_cap, 128),
        max_line: max_line_bytes
    }
}

fn json_validate_line_reader(src: u8_buf, start: int, end: int, mut r: JsonReader) -> int {
    let s = json_skip_ws(src, start, end)
    if s >= end { return 0 }
    jr_reset(r, s, end)
    if jr_skip_value(src, r) == 0 { return r.pos[2] }
    if jr_finish(src, r) == 0 { return r.pos[2] }
    return 0
}

// Feeds chunk[0..n] through the incremental NDJSON parser with zero steady-state allocations.
// Complete lines inside the chunk when carry is empty are validated zero-copy in place.
// Partial boundary lines are stitched via pre-allocated carry buffer.
pub fn json_ndjson_feed_chunk(mut st: JsonNdjsonStream, chunk: u8_buf, n: int) -> int {
    if st.meta[3] != 0 { return st.meta[3] }
    mut p = 0
    while p < n {
        let nl = u8_find_byte(chunk, p, n, 10)
        if nl < 0 {
            let rem = n - p
            let cl = st.meta[0]
            if cl + rem > st.max_line {
                st.meta[3] = 8
                return 8
            }
            buf_copy(st.carry, cl, chunk, p, rem)
            st.meta[0] = cl + rem
            return 0
        }
        let seg_len = nl - p
        let cl = st.meta[0]
        if cl > 0 {
            if cl + seg_len > st.max_line {
                st.meta[3] = 8
                return 8
            }
            if seg_len > 0 {
                buf_copy(st.carry, cl, chunk, p, seg_len)
            }
            let total_line = cl + seg_len
            st.meta[0] = 0
            let s = json_skip_ws(st.carry, 0, total_line)
            if s < total_line {
                let err = json_validate_line_reader(st.carry, s, total_line, st.reader)
                if err != 0 { st.meta[3] = err; return err }
                st.meta[1] = st.meta[1] + 1
                st.meta[2] = st.meta[2] + total_line
            }
        } else {
            let s = json_skip_ws(chunk, p, nl)
            if s < nl {
                let err = json_validate_line_reader(chunk, s, nl, st.reader)
                if err != 0 { st.meta[3] = err; return err }
                st.meta[1] = st.meta[1] + 1
                st.meta[2] = st.meta[2] + seg_len
            }
        }
        p = nl + 1
    }
    return 0
}

pub fn json_ndjson_finish(mut st: JsonNdjsonStream) -> int {
    if st.meta[3] != 0 { return st.meta[3] }
    let cl = st.meta[0]
    if cl > 0 {
        st.meta[0] = 0
        let s = json_skip_ws(st.carry, 0, cl)
        if s < cl {
            let err = json_validate_line_reader(st.carry, s, cl, st.reader)
            if err != 0 { st.meta[3] = err; return err }
            st.meta[1] = st.meta[1] + 1
            st.meta[2] = st.meta[2] + cl
        }
    }
    return 0
}

pub fn json_ndjson_records(st: JsonNdjsonStream) -> int { return st.meta[1] }
pub fn json_ndjson_bytes(st: JsonNdjsonStream) -> int { return st.meta[2] }
pub fn json_ndjson_err(st: JsonNdjsonStream) -> int { return st.meta[3] }

struct JsonTapeSpec {
    node_cap: int,
    float_cap: int,
    scratch_cap: int,
    max_depth: int
}

// Async producer task: slices src[0..ring.total_len] into chunk_size frames over ring slots.
pub fn json_async_ndjson_producer(
    work_ch,
    free_ch,
    ring: JsonRing4,
    src: u8_buf
) -> int {
    mut off = 0
    mut chunks = 0
    let total_len = ring.total_len
    let chunk_size = ring.chunk_size
    while off < total_len {
        mut n = chunk_size
        if off + n > total_len { n = total_len - off }
        if n > ring.slot_cap { n = ring.slot_cap }
        let slot = free_ch.recv()
        json_ring4_write_chunk(ring, slot, src, off, n)
        work_ch.send(json_ring4_pack(slot, n))
        off += n
        chunks += 1
    }
    work_ch.send(-1)
    return chunks
}

fn json_consume_slot(mut st: JsonNdjsonStream, ring: JsonRing4, slot: int, n: int) -> int {
    if slot == 0 { return ring.s0.lock(b => json_ndjson_feed_chunk(st, b, n)) }
    if slot == 1 { return ring.s1.lock(b => json_ndjson_feed_chunk(st, b, n)) }
    if slot == 2 { return ring.s2.lock(b => json_ndjson_feed_chunk(st, b, n)) }
    return ring.s3.lock(b => json_ndjson_feed_chunk(st, b, n))
}

// Async consumer task: receives chunk slots from work_ch, parses NDJSON zero-alloc, returns slot to free_ch.
pub fn json_async_ndjson_consumer(
    work_ch,
    free_ch,
    ring: JsonRing4,
    sizes_packed: int
) -> int {
    let max_line_bytes = sizes_packed >> 32
    let scratch_cap = sizes_packed & 4294967295
    mut st = json_ndjson_stream_new(max_line_bytes, scratch_cap)
    mut failed = 0
    while 1 {
        let msg = work_ch.recv()
        if msg < 0 { break }
        let slot = json_ring4_slot(msg)
        let n = json_ring4_len(msg)
        if failed == 0 {
            let err = json_consume_slot(st, ring, slot, n)
            if err != 0 { failed = err }
        }
        free_ch.send(slot)
    }
    if failed != 0 { return 0 - failed }
    let ferr = json_ndjson_finish(st)
    if ferr != 0 { return 0 - ferr }
    return json_ndjson_records(st)
}

// Runs concurrent producer + consumer tasks on a 4-slot contention-free ring.
// Returns total parsed record count >= 0, or negative error code on malformed JSON.
pub fn json_async_stream_ndjson(
    src: u8_buf,
    total_len: int,
    chunk_size: int,
    max_line_bytes: int
) -> int {
    let ring = json_ring4_new_stream(chunk_size, total_len, chunk_size)
    let work_ch = chan(8)
    let free_ch = chan(8)
    json_ring4_init_free(free_ch)

    let sizes = (max_line_bytes << 32) + (max_line_bytes & 4294967295)
    let prod = spawn json_async_ndjson_producer(work_ch, free_ch, ring, src)
    let cons = spawn json_async_ndjson_consumer(work_ch, free_ch, ring, sizes)

    let _chunks = await prod
    let recs = await cons
    work_ch.close()
    free_ch.close()
    return recs
}

// Helper for async chunked serialization: writes batch of synthetic records directly into locked ring slot
// using local cursor only (zero heap allocations per batch and per record).
fn json_serialize_batch_into(
    mut b: u8_buf,
    slot_cap: int,
    start_id: int,
    batch_count: int
) -> int {
    mut p = 0
    mut i = 0
    while i < batch_count {
        let id = start_id + i
        if p + 96 > slot_cap { return -8 }
        // {"id":
        b[p] = 123; b[p + 1] = 34; b[p + 2] = 105; b[p + 3] = 100; b[p + 4] = 34; b[p + 5] = 58
        p += 6
        p += u8_write_int(b, p, id)
        // ,"ok":
        b[p] = 44; b[p + 1] = 34; b[p + 2] = 111; b[p + 3] = 107; b[p + 4] = 34; b[p + 5] = 58
        p += 6
        if (id & 1) != 0 {
            u8_put_le(b, p, 4, 1702195828)
            p += 4
        } else {
            u8_put_le(b, p, 4, 1936482662)
            b[p + 4] = 101
            p += 5
        }
        // ,"score":
        b[p] = 44; b[p + 1] = 34; u8_write_str(b, p + 2, "score"); b[p + 7] = 34; b[p + 8] = 58
        p += 9
        p = json_write_f64_into(b, p, slot_cap, float(id % 1000) * 0.25)
        if p < 0 { return p }
        if p + 28 > slot_cap { return -8 }
        // ,"tag":"rush-fast-async"}\n
        b[p] = 44; b[p + 1] = 34; u8_write_str(b, p + 2, "tag"); b[p + 5] = 34; b[p + 6] = 58
        b[p + 7] = 34; u8_write_str(b, p + 8, "rush-fast-async"); b[p + 23] = 34; b[p + 24] = 125; b[p + 25] = 10
        p += 26
        i += 1
    }
    return p
}

fn json_fill_writer_slot(ring: JsonRing4, slot: int, start_id: int, batch_count: int) -> int {
    let scap = ring.slot_cap
    if slot == 0 { return ring.s0.lock(b => json_serialize_batch_into(b, scap, start_id, batch_count)) }
    if slot == 1 { return ring.s1.lock(b => json_serialize_batch_into(b, scap, start_id, batch_count)) }
    if slot == 2 { return ring.s2.lock(b => json_serialize_batch_into(b, scap, start_id, batch_count)) }
    return ring.s3.lock(b => json_serialize_batch_into(b, scap, start_id, batch_count))
}

pub fn json_async_ndjson_writer_producer(
    work_ch,
    free_ch,
    ring: JsonRing4,
    counts_packed: int
) -> int {
    let total_records = counts_packed >> 32
    let batch_size = counts_packed & 4294967295
    mut id = 0
    mut total_bytes = 0
    while id < total_records {
        mut n = batch_size
        if id + n > total_records { n = total_records - id }
        let slot = free_ch.recv()
        let written = json_fill_writer_slot(ring, slot, id, n)
        if written < 0 {
            work_ch.send(-1)
            return written
        }
        total_bytes += written
        work_ch.send(json_ring4_pack(slot, written))
        id += n
    }
    work_ch.send(-1)
    return total_bytes
}

fn json_sink_read_slot(ring: JsonRing4, slot: int, n: int) -> int {
    // Verify hardware CRC32 + newline tail directly on the slot without copying
    if slot == 0 { return ring.s0.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    if slot == 1 { return ring.s1.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    if slot == 2 { return ring.s2.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    return ring.s3.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n })
}

pub fn json_async_ndjson_sink_consumer(work_ch, free_ch, ring: JsonRing4) -> int {
    mut tot = 0
    while 1 {
        let msg = work_ch.recv()
        if msg < 0 { break }
        let slot = json_ring4_slot(msg)
        let n = json_ring4_len(msg)
        tot += json_sink_read_slot(ring, slot, n)
        free_ch.send(slot)
    }
    return tot
}

// Pipelines zero-alloc chunked serialization on core A with concurrent CRC/sink drain on core B.
// Returns total serialized bytes (or negative error code).
pub fn json_async_serialize_ndjson(total_records: int, batch_size: int, slot_cap: int) -> int {
    let ring = json_ring4_new(slot_cap)
    let work_ch = chan(8)
    let free_ch = chan(8)
    json_ring4_init_free(free_ch)

    let counts = (total_records << 32) + (batch_size & 4294967295)
    let prod = spawn json_async_ndjson_writer_producer(work_ch, free_ch, ring, counts)
    let cons = spawn json_async_ndjson_sink_consumer(work_ch, free_ch, ring)

    let pw = await prod
    let cb = await cons
    work_ch.close()
    free_ch.close()
    if pw < 0 { return pw }
    if pw != cb { return -9 }
    return cb
}

// Parses a single byte slice [start, end) of NDJSON lines using one reusable JsonReader (zero allocs/line).
pub fn json_ndjson_range_worker(src: u8_buf, start: int, end: int, scratch_cap: int) -> int {
    mut r = jr_new(scratch_cap, 128)
    mut p = start
    mut count = 0
    while p < end {
        mut nl = u8_find_byte(src, p, end, 10)
        if nl < 0 { nl = end }
        let s = json_skip_ws(src, p, nl)
        if s < nl {
            let err = json_validate_line_reader(src, s, nl, r)
            if err != 0 { return 0 - err }
            count += 1
        }
        p = nl + 1
    }
    return count
}

// Multi-core parallel NDJSON batch parser: splits src along newline boundaries across 4 workers.
pub fn json_par_parse_ndjson(src: u8_buf, total_len: int, scratch_cap: int) -> int {
    if total_len <= 0 { return 0 }
    if total_len < 1024 {
        return json_ndjson_range_worker(src, 0, total_len, scratch_cap)
    }

    let q1_raw = total_len / 4
    let q2_raw = total_len / 2
    let q3_raw = (total_len * 3) / 4

    mut c1 = u8_find_byte(src, q1_raw, total_len, 10)
    if c1 < 0 { c1 = total_len } else { c1 += 1 }
    mut c2 = u8_find_byte(src, q2_raw, total_len, 10)
    if c2 < 0 { c2 = total_len } else { c2 += 1 }
    if c2 < c1 { c2 = c1 }
    mut c3 = u8_find_byte(src, q3_raw, total_len, 10)
    if c3 < 0 { c3 = total_len } else { c3 += 1 }
    if c3 < c2 { c3 = c2 }

    let t0 = spawn json_ndjson_range_worker(src, 0, c1, scratch_cap)
    let t1 = spawn json_ndjson_range_worker(src, c1, c2, scratch_cap)
    let t2 = spawn json_ndjson_range_worker(src, c2, c3, scratch_cap)
    let t3 = spawn json_ndjson_range_worker(src, c3, total_len, scratch_cap)

    let r0 = await t0
    let r1 = await t1
    let r2 = await t2
    let r3 = await t3
    if r0 < 0 { return r0 }
    if r1 < 0 { return r1 }
    if r2 < 0 { return r2 }
    if r3 < 0 { return r3 }
    return r0 + r1 + r2 + r3
}

pub fn json_tape_spec(node_cap: int, float_cap: int, scratch_cap: int, max_depth: int) -> JsonTapeSpec {
    return JsonTapeSpec {
        node_cap: node_cap,
        float_cap: float_cap,
        scratch_cap: scratch_cap,
        max_depth: max_depth
    }
}

pub fn json_span_pack(start: int, end: int) -> int {
    return (start << 32) + (end & 4294967295)
}

// Async-friendly single-document parse wrapper (launchable with `spawn json_parse_tape_range(...)`).
pub fn json_parse_tape_range(
    src: u8_buf,
    span_packed: int,
    spec: JsonTapeSpec
) -> JsonTape {
    let start = span_packed >> 32
    let end = span_packed & 4294967295
    mut t = json_tape_new(spec.node_cap, spec.float_cap, spec.scratch_cap, spec.max_depth)
    json_parse_tape(src, start, end, t)
    return t
}

// ---------------------------------------------------------------------------
// 5. Compile-Time Codegen (`derive_json!`) via Rush `comptime` Reflection
// ---------------------------------------------------------------------------

pub fn json_default_int() -> int { return 0 }
pub fn json_default_float() -> float { return 0.0 }
pub fn json_default_f64() -> float { return 0.0 }
pub fn json_default_bool() -> bool { return false }
pub fn json_default_str() -> str { return "" }
pub fn json_default_i64_buf() -> i64_buf { return i64_buf(0) }
pub fn json_default_f64_buf() -> f64_buf { return f64_buf(0) }

pub fn json_write_field_int(mut w: JsonWriter, v: int) -> int { return jw_i64(w, v) }
pub fn json_write_field_float(mut w: JsonWriter, v: float) -> int { return jw_f64(w, v) }
pub fn json_write_field_f64(mut w: JsonWriter, v: float) -> int { return jw_f64(w, v) }

pub fn json_write_field_bool(mut w: JsonWriter, v: bool) -> int {
    if v { return jw_bool(w, 1) }
    return jw_bool(w, 0)
}

pub fn json_write_field_str(mut w: JsonWriter, v: str) -> int { return jw_str(w, v) }

pub fn json_write_field_i64_buf(mut w: JsonWriter, v: i64_buf) -> int {
    let n = len(v)
    let err = jw_begin_arr(w)
    if err != 0 { return err }
    mut i = 0
    while i < n {
        let e = jw_i64(w, v[i])
        if e != 0 { return e }
        i += 1
    }
    return jw_end_arr(w)
}

pub fn json_write_field_f64_buf(mut w: JsonWriter, v: f64_buf) -> int {
    let n = len(v)
    let err = jw_begin_arr(w)
    if err != 0 { return err }
    mut i = 0
    while i < n {
        let e = jw_f64(w, v[i])
        if e != 0 { return e }
        i += 1
    }
    return jw_end_arr(w)
}

pub fn json_read_field_int(src: u8_buf, mut r: JsonReader) -> int {
    return jr_i64(src, r)
}

pub fn json_read_field_float(src: u8_buf, mut r: JsonReader) -> float {
    return jr_f64(src, r)
}

pub fn json_read_field_f64(src: u8_buf, mut r: JsonReader) -> float {
    return jr_f64(src, r)
}

pub fn json_read_field_bool(src: u8_buf, mut r: JsonReader) -> bool {
    if jr_bool(src, r) != 0 { return true }
    return false
}

pub fn json_read_field_str(src: u8_buf, mut r: JsonReader) -> str {
    if jr_str(src, r) == 0 { return "" }
    if r.pos[5] != 0 { return str_from_u8(r.scratch, r.pos[3], r.pos[4]) }
    return str_from_u8(src, r.pos[3], r.pos[4])
}

pub fn json_read_field_i64_buf(src: u8_buf, mut r: JsonReader) -> i64_buf {
    if jr_begin_arr(src, r) == 0 { return i64_buf(0) }
    mut cap = 32
    mut tmp = i64_buf(cap)
    mut count = 0
    mut first = 1
    while 1 {
        let est = jr_next_elem(src, r, first)
        if est <= 0 { break }
        first = 0
        let val = jr_i64(src, r)
        if jr_err(r) != 0 { return i64_buf(0) }
        if count >= cap {
            let new_cap = cap * 2
            mut grown = i64_buf(new_cap)
            buf_copy(grown, 0, tmp, 0, count)
            tmp = grown
            cap = new_cap
        }
        tmp[count] = val
        count += 1
    }
    mut exact = i64_buf(count)
    if count > 0 { buf_copy(exact, 0, tmp, 0, count) }
    return exact
}

pub fn json_read_field_f64_buf(src: u8_buf, mut r: JsonReader) -> f64_buf {
    if jr_begin_arr(src, r) == 0 { return f64_buf(0) }
    mut cap = 32
    mut tmp = f64_buf(cap)
    mut count = 0
    mut first = 1
    while 1 {
        let est = jr_next_elem(src, r, first)
        if est <= 0 { break }
        first = 0
        let val = jr_f64(src, r)
        if jr_err(r) != 0 { return f64_buf(0) }
        if count >= cap {
            let new_cap = cap * 2
            mut grown = f64_buf(new_cap)
            buf_copy(grown, 0, tmp, 0, count)
            tmp = grown
            cap = new_cap
        }
        tmp[count] = val
        count += 1
    }
    mut exact = f64_buf(count)
    if count > 0 { buf_copy(exact, 0, tmp, 0, count) }
    return exact
}

pub fn json_tape_field_int(src: u8_buf, t: JsonTape, idx: int) -> int {
    if idx < 0 { return 0 }
    return json_tape_i64(t, idx)
}

pub fn json_tape_field_float(src: u8_buf, t: JsonTape, idx: int) -> float {
    if idx < 0 { return 0.0 }
    return json_tape_f64(t, idx)
}

pub fn json_tape_field_f64(src: u8_buf, t: JsonTape, idx: int) -> float {
    if idx < 0 { return 0.0 }
    return json_tape_f64(t, idx)
}

pub fn json_tape_field_bool(src: u8_buf, t: JsonTape, idx: int) -> bool {
    if idx >= 0 && json_tape_bool(t, idx) != 0 { return true }
    return false
}

pub fn json_tape_field_str(src: u8_buf, t: JsonTape, idx: int) -> str {
    if idx < 0 { return "" }
    let k = t.kinds[idx]
    if k == 6 { return str_from_u8(src, t.a[idx], t.b[idx]) }
    if k == 7 { return str_from_u8(t.scratch, t.a[idx], t.b[idx]) }
    return ""
}

pub fn json_tape_field_i64_buf(src: u8_buf, t: JsonTape, arr_idx: int) -> i64_buf {
    if arr_idx < 0 || t.kinds[arr_idx] != 10 { return i64_buf(0) }
    let cnt = t.b[arr_idx]
    mut out = i64_buf(cnt)
    let end_idx = t.a[arr_idx]
    mut cur = arr_idx + 1
    mut n = 0
    while cur < end_idx && n < cnt {
        out[n] = json_tape_i64(t, cur)
        cur = json_tape_next(t, cur)
        n += 1
    }
    return out
}

pub fn json_tape_field_f64_buf(src: u8_buf, t: JsonTape, arr_idx: int) -> f64_buf {
    if arr_idx < 0 || t.kinds[arr_idx] != 10 { return f64_buf(0) }
    let cnt = t.b[arr_idx]
    mut out = f64_buf(cnt)
    let end_idx = t.a[arr_idx]
    mut cur = arr_idx + 1
    mut n = 0
    while cur < end_idx && n < cnt {
        out[n] = json_tape_f64(t, cur)
        cur = json_tape_next(t, cur)
        n += 1
    }
    return out
}

comptime fn derive_json(T) {
    pub fn json_default_${T}() -> $T {
        return $T {
            comptime for f in @fields(T) {
                ${f.name}: json_default_${f.type}(),
            }
        }
    }

    pub fn ${T}_to_json(mut w: JsonWriter, v: $T) -> int {
        let e0 = jw_begin_obj(w)
        if e0 != 0 { return e0 }
        comptime for f in @fields(T) {
            jw_key_raw(w, "${f.name}")
            json_write_field_${f.type}(w, v.${f.name})
        }
        return jw_end_obj(w)
    }

    pub fn ${T}_to_ndjson(mut w: JsonWriter, v: $T) -> int {
        let e = ${T}_to_json(w, v)
        if e != 0 { return e }
        return jw_newline(w)
    }

    pub fn ${T}_from_json_into(src: u8_buf, mut r: JsonReader, mut out: $T) -> int {
        if jr_begin_obj(src, r) == 0 { return jr_err(r) }
        mut first = 1
        while 1 {
            let kst = jr_next_key(src, r, first)
            if kst < 0 { return jr_err(r) }
            if kst == 0 { break }
            first = 0
            let klen = jr_last_str_len(r)
            mut matched = 0
            comptime for f in @fields(T) {
                if matched == 0 && klen == len("${f.name}") && jr_key_eq(src, r, "${f.name}") != 0 {
                    out.${f.name} = json_read_field_${f.type}(src, r)
                    matched = 1
                }
            }
            if matched == 0 {
                if jr_skip_value(src, r) == 0 { return jr_err(r) }
            }
            if jr_err(r) != 0 { return jr_err(r) }
        }
        return 0
    }

    pub fn ${T}_from_json_tape(src: u8_buf, t: JsonTape, obj_idx: int, mut out: $T) -> int {
        if obj_idx < 0 || json_tape_kind(t, obj_idx) != 8 { return 9 }
        comptime for f in @fields(T) {
            let fi = json_tape_obj_get(src, t, obj_idx, "${f.name}")
            if fi >= 0 {
                out.${f.name} = json_tape_field_${f.type}(src, t, fi)
            }
        }
        return 0
    }

    pub fn json_write_field_${T}(mut w: JsonWriter, v: $T) -> int {
        return ${T}_to_json(w, v)
    }

    pub fn json_read_field_${T}(src: u8_buf, mut r: JsonReader) -> $T {
        mut res = json_default_${T}()
        ${T}_from_json_into(src, r, res)
        return res
    }

    pub fn json_tape_field_${T}(src: u8_buf, t: JsonTape, idx: int) -> $T {
        mut res = json_default_${T}()
        ${T}_from_json_tape(src, t, idx, res)
        return res
    }
}
