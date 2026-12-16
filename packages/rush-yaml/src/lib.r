// rush_yaml — Ultra-Fast, Zero-Allocation Async & Parallel YAML 1.2 Library in Pure Rush 0.1.0
//
// Core components:
//   1. YAML 1.2 Core Schema + SWAR/NEON helpers (line scanner, plain/quoted/block scalars, flow)
//   2. YamlTape      — Flat Tape DOM with O(1) subtree skip, anchors/aliases, multi-doc zero-alloc reset
//   3. YamlReader    — On-demand pull parser decoding directly into fields (zero DOM allocs)
//   4. YamlWriter    — Reusable block & flow serializer with smart YAML quoting + block scalar support
//   5. Async & Parallel Multi-Document Streaming Engine:
//      - YamlRing4: 4-slot contention-free buffer ring (4 independent Mutex<u8_buf>)
//      - YamlDocStream: incremental zero-copy / carry-stitched multi-document YAML stream decoder
//      - Pipelined async multi-doc consumer/producer & async chunked serializer over Vyukov channels
//      - Multi-core `---`-partitioned parallel batch parser via spawn + await

// ---------------------------------------------------------------------------
// Node kinds & error codes
// ---------------------------------------------------------------------------

pub fn yaml_kind_null() -> int { return 1 }
pub fn yaml_kind_false() -> int { return 2 }
pub fn yaml_kind_true() -> int { return 3 }
pub fn yaml_kind_int() -> int { return 4 }
pub fn yaml_kind_float() -> int { return 5 }
pub fn yaml_kind_str_raw() -> int { return 6 }
pub fn yaml_kind_str_esc() -> int { return 7 }
pub fn yaml_kind_map_start() -> int { return 8 }
pub fn yaml_kind_map_end() -> int { return 9 }
pub fn yaml_kind_seq_start() -> int { return 10 }
pub fn yaml_kind_seq_end() -> int { return 11 }
pub fn yaml_kind_alias() -> int { return 12 }

pub fn yaml_ok() -> int { return 0 }
pub fn yaml_err_eof() -> int { return 1 }
pub fn yaml_err_syntax() -> int { return 2 }
pub fn yaml_err_indent() -> int { return 3 }
pub fn yaml_err_string() -> int { return 4 }
pub fn yaml_err_escape() -> int { return 5 }
pub fn yaml_err_depth() -> int { return 6 }
pub fn yaml_err_trailing() -> int { return 7 }
pub fn yaml_err_cap() -> int { return 8 }
pub fn yaml_err_type() -> int { return 9 }
pub fn yaml_err_alias() -> int { return 10 }

// ---------------------------------------------------------------------------
// Low-level NEON / SWAR & YAML 1.2 lexical helpers
// ---------------------------------------------------------------------------

fn yaml_skip_spaces(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end && src[p] == 32 {
        p += 1
    }
    return p
}

fn yaml_skip_hs(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end && (src[p] == 32 || src[p] == 9) {
        p += 1
    }
    return p
}

fn yaml_is_eol_byte(c: int) -> int {
    if c == 10 || c == 13 { return 1 }
    return 0
}

fn yaml_is_hs_or_eol(c: int) -> int {
    if c == 32 || c == 9 || c == 10 || c == 13 { return 1 }
    return 0
}

fn yaml_find_eol(src: u8_buf, p: int, end: int) -> int {
    let nl = u8_find_byte(src, p, end, 10)
    if nl < 0 { return end }
    return nl
}

// Skips from p past current line's '\n' (or to end).
fn yaml_after_eol(src: u8_buf, p: int, end: int) -> int {
    let nl = u8_find_byte(src, p, end, 10)
    if nl < 0 { return end }
    return nl + 1
}

fn yaml_is_doc_start_at(src: u8_buf, p: int, end: int) -> int {
    if p + 3 > end { return 0 }
    if src[p] != 45 || src[p + 1] != 45 || src[p + 2] != 45 { return 0 }
    if p + 3 == end { return 1 }
    return yaml_is_hs_or_eol(src[p + 3])
}

fn yaml_is_doc_end_at(src: u8_buf, p: int, end: int) -> int {
    if p + 3 > end { return 0 }
    if src[p] != 46 || src[p + 1] != 46 || src[p + 2] != 46 { return 0 }
    if p + 3 == end { return 1 }
    return yaml_is_hs_or_eol(src[p + 3])
}

fn yaml_is_seq_dash(src: u8_buf, p: int, end: int) -> int {
    if p >= end || src[p] != 45 { return 0 }
    if p + 1 == end { return 1 }
    return yaml_is_hs_or_eol(src[p + 1])
}

// NEON SIMD search for next line-start `---` marker at or after `start`.
// Returns index of '-' or -1 if not found.
pub fn yaml_find_doc_sep(src: u8_buf, start: int, end: int) -> int {
    mut p = start
    while p + 3 <= end {
        let hit = u8_find(src, p, end, "---")
        if hit < 0 { return -1 }
        let at_line_start = hit == 0 || src[hit - 1] == 10
        if at_line_start != 0 && yaml_is_doc_start_at(src, hit, end) != 0 {
            return hit
        }
        p = hit + 1
    }
    return -1
}

// Advances to next non-blank, non-comment content line (starting from line-start p0).
// Outputs in out_info:
//   out_info[0] = line_start
//   out_info[1] = content_pos (first non-space byte on line)
//   out_info[2] = indent column (content_pos - line_start)
//   out_info[3] = marker (0=normal, 1='---', 2='...', 3=EOF)
// Returns 0 on success or 3 (yaml_err_indent) if a tab leads indentation.
fn yaml_next_content_line(src: u8_buf, p0: int, end: int, mut out_info: i64_buf) -> int {
    mut ls = p0
    while ls < end {
        let p = yaml_skip_spaces(src, ls, end)
        if p >= end {
            out_info[0] = end
            out_info[1] = end
            out_info[2] = 0
            out_info[3] = 3
            return 0
        }
        let c = src[p]
        if c == 10 {
            ls = p + 1
        } else if c == 13 {
            if p + 1 < end && src[p + 1] == 10 { ls = p + 2 } else { ls = p + 1 }
        } else if c == 35 {
            ls = yaml_after_eol(src, p, end)
        } else if c == 9 {
            // Leading tab in indentation: only tolerated if rest of line is blank or comment
            let q = yaml_skip_hs(src, p, end)
            if q >= end || src[q] == 10 || src[q] == 13 || src[q] == 35 {
                ls = yaml_after_eol(src, q, end)
            } else {
                out_info[0] = ls
                out_info[1] = p
                return 3
            }
        } else {
            let ind = p - ls
            out_info[0] = ls
            out_info[1] = p
            out_info[2] = ind
            if ind == 0 && yaml_is_doc_start_at(src, p, end) != 0 {
                out_info[3] = 1
            } else if ind == 0 && yaml_is_doc_end_at(src, p, end) != 0 {
                out_info[3] = 2
            } else {
                out_info[3] = 0
            }
            return 0
        }
    }
    out_info[0] = end
    out_info[1] = end
    out_info[2] = 0
    out_info[3] = 3
    return 0
}

fn yaml_skip_inline_comment(src: u8_buf, p0: int, end: int) -> int {
    let p = yaml_skip_hs(src, p0, end)
    if p >= end || yaml_is_eol_byte(src[p]) != 0 || src[p] == 35 {
        return yaml_after_eol(src, p, end)
    }
    return -1
}

// Finds end of plain scalar/key before '#' comment (preceded by whitespace) or EOL, trimmed on right.
fn yaml_scan_plain_end(src: u8_buf, p0: int, end: int, stop_on_colon: int, in_flow: int) -> int {
    mut p = p0
    mut last_non_ws = p0
    while p < end {
        let c = src[p]
        if c == 10 || c == 13 { break }
        if c == 35 && p > p0 && (src[p - 1] == 32 || src[p - 1] == 9) { break }
        if in_flow != 0 && (c == 44 || c == 93 || c == 125 || c == 91 || c == 123) { break }
        if stop_on_colon != 0 && c == 58 {
            if p + 1 >= end || yaml_is_hs_or_eol(src[p + 1]) != 0 { break }
            if in_flow != 0 && (src[p + 1] == 44 || src[p + 1] == 93 || src[p + 1] == 125) { break }
        }
        if c != 32 && c != 9 {
            last_non_ws = p + 1
        }
        p += 1
    }
    return last_non_ws
}

// Checks whether the current line starting at p0 (after spaces) contains an unquoted/quoted mapping key `key: `.
// Returns byte index of ':' if found on this line, or -1 if this line is NOT a key: value entry.
fn yaml_find_line_colon(src: u8_buf, p0: int, end: int) -> int {
    if p0 >= end { return -1 }
    let c0 = src[p0]
    if c0 == 123 || c0 == 91 || c0 == 124 || c0 == 62 || c0 == 42 || c0 == 38 {
        return -1
    }
    if c0 == 34 {
        mut p = p0 + 1
        while p < end {
            let ch = src[p]
            if ch == 92 { p += 2 }
            else if ch == 34 {
                let q = yaml_skip_hs(src, p + 1, end)
                if q < end && src[q] == 58 && (q + 1 >= end || yaml_is_hs_or_eol(src[q + 1]) != 0) {
                    return q
                }
                return -1
            } else if yaml_is_eol_byte(ch) != 0 {
                return -1
            } else {
                p += 1
            }
        }
        return -1
    }
    if c0 == 39 {
        mut p = p0 + 1
        while p < end {
            let ch = src[p]
            if ch == 39 {
                if p + 1 < end && src[p + 1] == 39 {
                    p += 2
                } else {
                    let q = yaml_skip_hs(src, p + 1, end)
                    if q < end && src[q] == 58 && (q + 1 >= end || yaml_is_hs_or_eol(src[q + 1]) != 0) {
                        return q
                    }
                    return -1
                }
            } else if yaml_is_eol_byte(ch) != 0 {
                return -1
            } else {
                p += 1
            }
        }
        return -1
    }
    // Plain key scan up to end of line
    mut p = p0
    while p < end {
        let c = src[p]
        if c == 10 || c == 13 { return -1 }
        if c == 35 && p > p0 && (src[p - 1] == 32 || src[p - 1] == 9) { return -1 }
        if c == 58 && (p + 1 >= end || yaml_is_hs_or_eol(src[p + 1]) != 0) {
            return p
        }
        p += 1
    }
    return -1
}

fn yaml_hex_val(c: int) -> int {
    if c >= 48 && c <= 57 { return c - 48 }
    if c >= 65 && c <= 70 { return c - 55 }
    if c >= 97 && c <= 102 { return c - 87 }
    return -1
}

fn yaml_parse_hex_n(src: u8_buf, p: int, end: int, digits: int) -> int {
    if p + digits > end { return -1 }
    mut acc = 0
    mut i = 0
    while i < digits {
        let d = yaml_hex_val(src[p + i])
        if d < 0 { return -1 }
        acc = (acc << 4) + d
        i += 1
    }
    return acc
}

fn yaml_encode_utf8(cp: int, mut dst: u8_buf, off: int, cap: int) -> int {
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

// NEON + 8-byte SWAR scan for double-quoted string starting at p (right after '"').
// Returns closing '"' index if clean (zero-copy valid!), -2 if backslash present, -1 on error.
fn yaml_scan_dquote_fast(src: u8_buf, p: int, end: int) -> int {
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

// YAML 1.2 double-quoted string unescape into dst[dst_off..dst_cap].
// Writes out_pair[0] = index right after closing '"', out_pair[1] = new dst_off.
fn yaml_unescape_dquote(
    src: u8_buf,
    start: int,
    end: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int,
    mut out_pair: i64_buf
) -> int {
    mut p = start
    mut d = dst_off
    while p < end {
        let c = src[p]
        if c == 34 {
            out_pair[0] = p + 1
            out_pair[1] = d
            return 0
        }
        if c == 10 || c == 13 {
            // Line folding inside multiline double-quoted string
            mut q = yaml_skip_spaces(src, p + 1, end)
            if c == 13 && p + 1 < end && src[p + 1] == 10 {
                q = yaml_skip_spaces(src, p + 2, end)
            }
            if d >= dst_cap { out_pair[0] = p; return 8 }
            dst[d] = 32
            d += 1
            p = q
        } else if c < 32 && c != 9 {
            out_pair[0] = p
            return 4
        } else if c != 92 {
            if d >= dst_cap { out_pair[0] = p; return 8 }
            dst[d] = c
            d += 1
            p += 1
        } else {
            p += 1
            if p >= end { out_pair[0] = p; return 4 }
            let esc = src[p]
            p += 1
            if esc == 34 || esc == 92 || esc == 47 || esc == 32 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = esc
                d += 1
            } else if esc == 48 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 0; d += 1
            } else if esc == 97 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 7; d += 1
            } else if esc == 98 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 8; d += 1
            } else if esc == 116 || esc == 9 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 9; d += 1
            } else if esc == 110 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 10; d += 1
            } else if esc == 118 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 11; d += 1
            } else if esc == 102 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 12; d += 1
            } else if esc == 114 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 13; d += 1
            } else if esc == 101 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 27; d += 1
            } else if esc == 120 {
                let cp = yaml_parse_hex_n(src, p, end, 2)
                if cp < 0 { out_pair[0] = p; return 5 }
                p += 2
                let nw = yaml_encode_utf8(cp, dst, d, dst_cap)
                if nw < 0 { out_pair[0] = p; return 8 }
                d += nw
            } else if esc == 117 {
                let u1 = yaml_parse_hex_n(src, p, end, 4)
                if u1 < 0 { out_pair[0] = p; return 5 }
                p += 4
                mut cp = u1
                if u1 >= 55296 && u1 <= 56319 {
                    if p + 6 > end || src[p] != 92 || src[p + 1] != 117 {
                        out_pair[0] = p; return 5
                    }
                    let u2 = yaml_parse_hex_n(src, p + 2, end, 4)
                    if u2 < 56320 || u2 > 57343 {
                        out_pair[0] = p; return 5
                    }
                    p += 6
                    cp = 65536 + ((u1 - 55296) << 10) + (u2 - 56320)
                } else if u1 >= 56320 && u1 <= 57343 {
                    out_pair[0] = p; return 5
                }
                let nw = yaml_encode_utf8(cp, dst, d, dst_cap)
                if nw < 0 { out_pair[0] = p; return 8 }
                d += nw
            } else if esc == 85 {
                let cp = yaml_parse_hex_n(src, p, end, 8)
                if cp < 0 || cp > 1114111 || (cp >= 55296 && cp <= 57343) {
                    out_pair[0] = p; return 5
                }
                p += 8
                let nw = yaml_encode_utf8(cp, dst, d, dst_cap)
                if nw < 0 { out_pair[0] = p; return 8 }
                d += nw
            } else {
                out_pair[0] = p - 1
                return 5
            }
        }
    }
    out_pair[0] = p
    return 4
}

// Single-quoted string parser starting at start (right after opening '\'').
// Fast path checks if no doubled "''" exists -> zero-copy!
// Writes out_pair: [0]=next_pos after closing '\'', [1]=off (in src or dst), [2]=len, [3]=in_scratch (0 or 1).
fn yaml_parse_squote(
    src: u8_buf,
    start: int,
    end: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int,
    mut out_pair: i64_buf
) -> int {
    let q0 = u8_find_byte(src, start, end, 39)
    if q0 < 0 {
        out_pair[0] = start
        return 4
    }
    // Check if closing quote is NOT doubled "''" and contains no newlines
    let nl = u8_find_byte(src, start, q0, 10)
    if nl < 0 && (q0 + 1 >= end || src[q0 + 1] != 39) {
        out_pair[0] = q0 + 1
        out_pair[1] = start
        out_pair[2] = q0 - start
        out_pair[3] = 0
        return 0
    }
    mut p = start
    mut d = dst_off
    while p < end {
        let c = src[p]
        if c == 39 {
            if p + 1 < end && src[p + 1] == 39 {
                if d >= dst_cap { out_pair[0] = p; return 8 }
                dst[d] = 39
                d += 1
                p += 2
            } else {
                out_pair[0] = p + 1
                out_pair[1] = dst_off
                out_pair[2] = d - dst_off
                out_pair[3] = 1
                return 0
            }
        } else if c == 10 || c == 13 {
            mut q = yaml_skip_spaces(src, p + 1, end)
            if c == 13 && p + 1 < end && src[p + 1] == 10 {
                q = yaml_skip_spaces(src, p + 2, end)
            }
            if d >= dst_cap { out_pair[0] = p; return 8 }
            dst[d] = 32
            d += 1
            p = q
        } else {
            if d >= dst_cap { out_pair[0] = p; return 8 }
            dst[d] = c
            d += 1
            p += 1
        }
    }
    out_pair[0] = p
    return 4
}

fn yaml_pow10(exp_abs: int) -> float {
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

// YAML 1.2 Core Schema plain scalar classifier on src[start..end].
// Outputs:
//   out_num[0] = kind (1=null, 2=false, 3=true, 4=int, 5=float, 6=str_raw)
//   out_num[1] = i64 val (when kind == 4)
//   out_f[0]   = f64 val (when kind == 4 or 5)
fn yaml_classify_plain(src: u8_buf, start: int, end: int, mut out_num: i64_buf, mut out_f: f64_buf) -> int {
    let n = end - start
    if n <= 0 {
        out_num[0] = 1
        return 1
    }
    if n == 1 && src[start] == 126 {
        // "~"
        out_num[0] = 1
        return 1
    }
    if n == 4 {
        if u8_eq(src, start, 4, "null") != 0 || u8_eq(src, start, 4, "Null") != 0 || u8_eq(src, start, 4, "NULL") != 0 {
            out_num[0] = 1; return 1
        }
        if u8_eq(src, start, 4, "true") != 0 || u8_eq(src, start, 4, "True") != 0 || u8_eq(src, start, 4, "TRUE") != 0 {
            out_num[0] = 3; return 3
        }
        if u8_eq(src, start, 4, ".nan") != 0 || u8_eq(src, start, 4, ".NaN") != 0 || u8_eq(src, start, 4, ".NAN") != 0 {
            out_num[0] = 5; out_f[0] = 0.0 / 0.0; return 5
        }
        if u8_eq(src, start, 4, ".inf") != 0 || u8_eq(src, start, 4, ".Inf") != 0 || u8_eq(src, start, 4, ".INF") != 0 {
            out_num[0] = 5; out_f[0] = 1.0 / 0.0; return 5
        }
    }
    if n == 5 {
        if u8_eq(src, start, 5, "false") != 0 || u8_eq(src, start, 5, "False") != 0 || u8_eq(src, start, 5, "FALSE") != 0 {
            out_num[0] = 2; return 2
        }
        if u8_eq(src, start, 5, "+.inf") != 0 || u8_eq(src, start, 5, "+.Inf") != 0 || u8_eq(src, start, 5, "+.INF") != 0 {
            out_num[0] = 5; out_f[0] = 1.0 / 0.0; return 5
        }
        if u8_eq(src, start, 5, "-.inf") != 0 || u8_eq(src, start, 5, "-.Inf") != 0 || u8_eq(src, start, 5, "-.INF") != 0 {
            out_num[0] = 5; out_f[0] = -1.0 / 0.0; return 5
        }
    }

    // Hex 0x... / Octal 0o... (YAML 1.2 Core Schema: unsigned prefix)
    if n >= 3 && src[start] == 48 && src[start + 1] == 120 {
        mut hv = 0
        mut ok = 1
        mut idx = start + 2
        while idx < end {
            let d = yaml_hex_val(src[idx])
            if d < 0 { ok = 0; break }
            hv = (hv << 4) + d
            idx += 1
        }
        if ok != 0 {
            out_num[0] = 4; out_num[1] = hv; out_f[0] = float(hv)
            return 4
        }
        out_num[0] = 6
        return 6
    }
    if n >= 3 && src[start] == 48 && src[start + 1] == 111 {
        mut ov = 0
        mut ok = 1
        mut idx = start + 2
        while idx < end {
            let d = src[idx] - 48
            if d < 0 || d > 7 { ok = 0; break }
            ov = (ov << 3) + d
            idx += 1
        }
        if ok != 0 {
            out_num[0] = 4; out_num[1] = ov; out_f[0] = float(ov)
            return 4
        }
        out_num[0] = 6
        return 6
    }

    // Signed/unsigned decimal integer or float
    mut p = start
    mut neg = 0
    if src[p] == 45 { neg = 1; p += 1 }
    else if src[p] == 43 { p += 1 }
    if p >= end { out_num[0] = 6; return 6 }

    let c0 = src[p]
    if (c0 < 48 || c0 > 57) && c0 != 46 {
        out_num[0] = 6
        return 6
    }

    mut ival = 0
    mut overflow = 0
    mut has_int_digits = 0
    while p < end {
        let d = src[p] - 48
        if d < 0 || d > 9 { break }
        has_int_digits = 1
        if overflow == 0 {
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

    if p == end && has_int_digits != 0 && overflow == 0 {
        mut fi = ival
        if neg != 0 && fi > 0 { fi = 0 - fi }
        out_num[0] = 4
        out_num[1] = fi
        out_f[0] = float(fi)
        return 4
    }

    mut is_float = 0
    mut frac_start = p
    mut frac_end = p
    if p < end && src[p] == 46 {
        is_float = 1
        p += 1
        frac_start = p
        while p < end && src[p] >= 48 && src[p] <= 57 {
            p += 1
        }
        frac_end = p
        if has_int_digits == 0 && frac_end == frac_start {
            out_num[0] = 6
            return 6
        }
    }

    if has_int_digits == 0 && is_float == 0 {
        out_num[0] = 6
        return 6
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
            out_num[0] = 6
            return 6
        }
        while p < end && src[p] >= 48 && src[p] <= 57 {
            if exp_val < 1000000 { exp_val = exp_val * 10 + (src[p] - 48) }
            p += 1
        }
    }

    if p != end {
        out_num[0] = 6
        return 6
    }

    // Valid YAML 1.2 float (or int64 overflow)
    mut mant = 0
    mut digits = 0
    mut exp10 = 0
    mut q = start
    if src[q] == 45 || src[q] == 43 { q += 1 }
    mut leading = 1
    while q < end {
        let ch = src[q]
        if ch >= 48 && ch <= 57 {
            let dig = ch - 48
            if leading != 0 && dig == 0 {
                q += 1
            } else {
                leading = 0
                if digits < 18 { mant = mant * 10 + dig; digits += 1 }
                else { exp10 += 1 }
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
                if digits < 18 { mant = mant * 10 + dig; digits += 1; exp10 -= 1 }
            }
            f += 1
        }
    }
    if exp_neg != 0 { exp10 -= exp_val } else { exp10 += exp_val }

    mut fv = float(mant)
    if mant == 0 {
        fv = 0.0
    } else if exp10 > 0 {
        if exp10 > 308 { out_num[0] = 5; out_f[0] = 1.0 / 0.0; if neg != 0 { out_f[0] = -1.0 / 0.0 }; return 5 }
        fv = fv * yaml_pow10(exp10)
    } else if exp10 < 0 {
        let en = 0 - exp10
        if en > 324 { fv = 0.0 }
        else if en > 308 { fv = fv / yaml_pow10(308) / yaml_pow10(en - 308) }
        else { fv = fv / yaml_pow10(en) }
    }
    if neg != 0 { fv = 0.0 - fv }
    out_num[0] = 5
    out_f[0] = fv
    return 5
}

// Parses a YAML block scalar ('|' literal or '>' folded) starting at p0 (on '|' or '>').
// Writes:
//   out_pair[0] = line_start after block scalar ends
//   out_pair[1] = scratch end offset
// Returns 0 on success or error code > 0.
fn yaml_parse_block_scalar(
    src: u8_buf,
    p0: int,
    end: int,
    parent_indent: int,
    mut dst: u8_buf,
    dst_off: int,
    dst_cap: int,
    mut out_pair: i64_buf
) -> int {
    let style = src[p0]
    let folded = style == 62
    mut p = p0 + 1
    // Chomping: 0 = clip, 1 = strip ('-'), 2 = keep ('+')
    mut chomp = 0
    mut explicit_indent = 0

    while p < end && yaml_is_eol_byte(src[p]) == 0 {
        let c = src[p]
        if c == 45 {
            if chomp != 0 { out_pair[0] = p; return 2 }
            chomp = 1; p += 1
        } else if c == 43 {
            if chomp != 0 { out_pair[0] = p; return 2 }
            chomp = 2; p += 1
        } else if c >= 49 && c <= 57 {
            if explicit_indent != 0 { out_pair[0] = p; return 2 }
            explicit_indent = c - 48; p += 1
        } else if c == 32 || c == 9 {
            let nx = yaml_skip_inline_comment(src, p, end)
            if nx < 0 { out_pair[0] = p; return 2 }
            p = nx - 1
            if src[p] == 10 { p += 1 }
            break
        } else {
            out_pair[0] = p
            return 2
        }
    }
    if p < end && src[p] == 13 { p += 1 }
    if p < end && src[p] == 10 { p += 1 }

    mut block_indent = -1
    if explicit_indent > 0 {
        block_indent = parent_indent + explicit_indent
    }

    mut d = dst_off
    mut pending_nls = 0
    mut prev_was_normal = 0
    mut ls = p

    while ls < end {
        mut cpos = yaml_skip_spaces(src, ls, end)
        let sp_count = cpos - ls
        if cpos < end && src[cpos] == 9 && block_indent < 0 {
            out_pair[0] = cpos
            return 3
        }
        let is_blank = cpos >= end || yaml_is_eol_byte(src[cpos]) != 0
        if is_blank != 0 {
            if block_indent >= 0 && sp_count > block_indent {
                // Spaces beyond block_indent are preserved as blank line content
                mut k = 0
                while k < pending_nls {
                    if d >= dst_cap { out_pair[0] = ls; return 8 }
                    dst[d] = 10; d += 1
                    k += 1
                }
                pending_nls = 0
                let extra = sp_count - block_indent
                if d + extra > dst_cap { out_pair[0] = ls; return 8 }
                mut s = 0
                while s < extra { dst[d + s] = 32; s += 1 }
                d += extra
                pending_nls = 1
                prev_was_normal = 0
            } else {
                pending_nls += 1
            }
            ls = yaml_after_eol(src, cpos, end)
        } else {
            if block_indent < 0 {
                if sp_count <= parent_indent {
                    // Empty block scalar, dedented immediately
                    break
                }
                block_indent = sp_count
            } else {
                if sp_count < block_indent {
                    break
                }
            }
            if sp_count == 0 && (yaml_is_doc_start_at(src, cpos, end) != 0 || yaml_is_doc_end_at(src, cpos, end) != 0) {
                break
            }
            let eol = yaml_find_eol(src, ls, end)
            let line_start_content = ls + block_indent
            mut content_end = eol
            if content_end > line_start_content && src[content_end - 1] == 13 {
                content_end -= 1
            }
            let extra_indent = sp_count - block_indent
            let is_more_indented = extra_indent > 0 || src[cpos] == 9

            if folded != 0 && prev_was_normal != 0 && is_more_indented == 0 && pending_nls == 1 {
                if d >= dst_cap { out_pair[0] = ls; return 8 }
                dst[d] = 32
                d += 1
            } else if d > dst_off || pending_nls > 0 {
                mut n_emit = pending_nls
                if folded != 0 && prev_was_normal != 0 && n_emit > 1 && is_more_indented == 0 {
                    n_emit -= 1
                }
                mut k = 0
                while k < n_emit {
                    if d >= dst_cap { out_pair[0] = ls; return 8 }
                    dst[d] = 10; d += 1
                    k += 1
                }
            }
            pending_nls = 0

            let clen = content_end - line_start_content
            if clen > 0 {
                if d + clen > dst_cap { out_pair[0] = ls; return 8 }
                buf_copy(dst, d, src, line_start_content, clen)
                d += clen
            }
            pending_nls = 1
            prev_was_normal = is_more_indented == 0
            ls = eol
            if ls < end && src[ls] == 10 { ls += 1 }
        }
    }

    // Apply chomping to trailing newlines
    if chomp == 1 {
        // strip ('-'): keep nothing
    } else if chomp == 2 {
        // keep ('+'): emit all pending_nls
        mut k = 0
        while k < pending_nls {
            if d >= dst_cap { out_pair[0] = ls; return 8 }
            dst[d] = 10; d += 1
            k += 1
        }
    } else {
        // clip (default): single trailing '\n' only if scalar had any content lines
        if d > dst_off && pending_nls > 0 {
            if d >= dst_cap { out_pair[0] = ls; return 8 }
            dst[d] = 10; d += 1
        }
    }

    out_pair[0] = ls
    out_pair[1] = d
    return 0
}

// ---------------------------------------------------------------------------
// 1. Zero-Allocation Flat Tape DOM (YamlTape)
// ---------------------------------------------------------------------------

struct YamlTape {
    kinds: u8_buf,
    a: i64_buf,
    b: i64_buf,
    floats: f64_buf,
    scratch: u8_buf,
    stack: i64_buf,
    modes: u8_buf,
    indents: i64_buf,
    counts: i64_buf,
    anchor_off: i64_buf,
    anchor_len: i64_buf,
    anchor_idx: i64_buf,
    // meta[0]=len, meta[1]=float_len, meta[2]=scratch_len, meta[3]=err,
    // meta[4]=err_pos, meta[5]=anchor_count, meta[6]=next_doc_pos
    meta: i64_buf,
    tmp: i64_buf,
    f_tmp: f64_buf,
    cap: int,
    float_cap: int,
    scratch_cap: int,
    max_depth: int,
    max_anchors: int
}

pub fn yaml_tape_new(node_cap: int, float_cap: int, scratch_cap: int, max_depth: int) -> YamlTape {
    let max_anc = 128
    return YamlTape {
        kinds: u8_buf(node_cap),
        a: i64_buf(node_cap),
        b: i64_buf(node_cap),
        floats: f64_buf(float_cap),
        scratch: u8_buf(scratch_cap),
        stack: i64_buf(max_depth),
        modes: u8_buf(max_depth),
        indents: i64_buf(max_depth),
        counts: i64_buf(max_depth),
        anchor_off: i64_buf(max_anc),
        anchor_len: i64_buf(max_anc),
        anchor_idx: i64_buf(max_anc),
        meta: i64_buf(8),
        tmp: i64_buf(8),
        f_tmp: f64_buf(2),
        cap: node_cap,
        float_cap: float_cap,
        scratch_cap: scratch_cap,
        max_depth: max_depth,
        max_anchors: max_anc
    }
}

pub fn yaml_tape_reset(mut t: YamlTape) -> int {
    t.meta[0] = 0
    t.meta[1] = 0
    t.meta[2] = 0
    t.meta[3] = 0
    t.meta[4] = 0
    t.meta[5] = 0
    t.meta[6] = 0
    return 0
}

pub fn yaml_tape_len(t: YamlTape) -> int { return t.meta[0] }
pub fn yaml_tape_err(t: YamlTape) -> int { return t.meta[3] }
pub fn yaml_tape_err_pos(t: YamlTape) -> int { return t.meta[4] }
pub fn yaml_tape_next_pos(t: YamlTape) -> int { return t.meta[6] }
pub fn yaml_tape_kind(t: YamlTape, idx: int) -> int { return t.kinds[idx] }
pub fn yaml_tape_i64(t: YamlTape, idx: int) -> int { return t.a[idx] }

pub fn yaml_tape_resolve(t: YamlTape, idx0: int) -> int {
    mut idx = idx0
    mut hops = 0
    while idx >= 0 && t.kinds[idx] == 12 && hops < 16 {
        idx = t.a[idx]
        hops += 1
    }
    return idx
}

pub fn yaml_tape_f64(t: YamlTape, idx0: int) -> float {
    let idx = yaml_tape_resolve(t, idx0)
    let k = t.kinds[idx]
    if k == 5 { return t.floats[t.a[idx]] }
    if k == 4 { return float(t.a[idx]) }
    return 0.0
}

pub fn yaml_tape_bool(t: YamlTape, idx0: int) -> int {
    let idx = yaml_tape_resolve(t, idx0)
    if t.kinds[idx] == 3 { return 1 }
    return 0
}

pub fn yaml_tape_next(t: YamlTape, idx: int) -> int {
    let k = t.kinds[idx]
    if k == 8 || k == 10 { return t.a[idx] + 1 }
    return idx + 1
}

pub fn yaml_tape_str_eq(src: u8_buf, t: YamlTape, idx0: int, target: str) -> int {
    let idx = yaml_tape_resolve(t, idx0)
    let k = t.kinds[idx]
    let off = t.a[idx]
    let slen = t.b[idx]
    if k == 6 { return u8_eq(src, off, slen, target) }
    if k == 7 { return u8_eq(t.scratch, off, slen, target) }
    return 0
}

pub fn yaml_tape_copy_str(src: u8_buf, t: YamlTape, idx0: int, mut dst: u8_buf, dst_off: int) -> int {
    let idx = yaml_tape_resolve(t, idx0)
    let k = t.kinds[idx]
    let off = t.a[idx]
    let slen = t.b[idx]
    if k == 6 { return buf_copy(dst, dst_off, src, off, slen) }
    if k == 7 { return buf_copy(dst, dst_off, t.scratch, off, slen) }
    return 0
}

pub fn yaml_tape_map_get(src: u8_buf, t: YamlTape, map_idx0: int, key: str) -> int {
    let map_idx = yaml_tape_resolve(t, map_idx0)
    if t.kinds[map_idx] != 8 { return -1 }
    let end_idx = t.a[map_idx]
    mut cur = map_idx + 1
    while cur < end_idx {
        if yaml_tape_str_eq(src, t, cur, key) != 0 {
            return yaml_tape_resolve(t, cur + 1)
        }
        cur = yaml_tape_next(t, cur + 1)
    }
    return -1
}

pub fn yaml_tape_seq_get(t: YamlTape, seq_idx0: int, elem_i: int) -> int {
    let seq_idx = yaml_tape_resolve(t, seq_idx0)
    if t.kinds[seq_idx] != 10 || elem_i < 0 { return -1 }
    let end_idx = t.a[seq_idx]
    mut cur = seq_idx + 1
    mut n = 0
    while cur < end_idx {
        if n == elem_i { return yaml_tape_resolve(t, cur) }
        cur = yaml_tape_next(t, cur)
        n += 1
    }
    return -1
}

fn yaml_tape_emit(mut t: YamlTape, k: int, va: int, vb: int) -> int {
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

fn yaml_buf_slice_eq(a: u8_buf, aoff: int, alen: int, b: u8_buf, boff: int, blen: int) -> int {
    if alen != blen { return 0 }
    mut i = 0
    while i < alen {
        if a[aoff + i] != b[boff + i] { return 0 }
        i += 1
    }
    return 1
}

fn yaml_tape_reg_anchor(mut t: YamlTape, src: u8_buf, aoff: int, alen: int, node_idx: int) -> int {
    if alen <= 0 { return 0 }
    let cnt = t.meta[5]
    mut i = 0
    while i < cnt {
        if yaml_buf_slice_eq(src, t.anchor_off[i], t.anchor_len[i], src, aoff, alen) != 0 {
            t.anchor_idx[i] = node_idx
            return 0
        }
        i += 1
    }
    if cnt >= t.max_anchors {
        t.meta[3] = 8
        return 8
    }
    t.anchor_off[cnt] = aoff
    t.anchor_len[cnt] = alen
    t.anchor_idx[cnt] = node_idx
    t.meta[5] = cnt + 1
    return 0
}

fn yaml_tape_lookup_anchor(t: YamlTape, src: u8_buf, aoff: int, alen: int) -> int {
    mut i = t.meta[5] - 1
    while i >= 0 {
        if yaml_buf_slice_eq(src, t.anchor_off[i], t.anchor_len[i], src, aoff, alen) != 0 {
            return t.anchor_idx[i]
        }
        i -= 1
    }
    return -1
}

fn yaml_scan_name_end(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end {
        let c = src[p]
        if c <= 32 || c == 44 || c == 91 || c == 93 || c == 123 || c == 125 { break }
        p += 1
    }
    return p
}

// Emits a single- or double-quoted YAML string starting at p0 (at '\'' or '"') into Tape `t`.
// Returns byte index after closing quote, or -1 on error (sets t.meta[3..4]).
fn yaml_tape_parse_quoted(src: u8_buf, p0: int, end: int, mut t: YamlTape, anc_off: int, anc_len: int) -> int {
    let qchar = src[p0]
    if qchar == 39 {
        let err = yaml_parse_squote(src, p0 + 1, end, t.scratch, t.meta[2], t.scratch_cap, t.tmp)
        if err != 0 { t.meta[3] = err; t.meta[4] = t.tmp[0]; return -1 }
        mut kind = 6
        if t.tmp[3] != 0 {
            kind = 7
            t.meta[2] = t.meta[2] + t.tmp[2]
        }
        let idx = yaml_tape_emit(t, kind, t.tmp[1], t.tmp[2])
        if idx < 0 { t.meta[4] = p0; return -1 }
        if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, idx) }
        return t.tmp[0]
    }

    let q = yaml_scan_dquote_fast(src, p0 + 1, end)
    if q >= 0 {
        let idx = yaml_tape_emit(t, 6, p0 + 1, q - (p0 + 1))
        if idx < 0 { t.meta[4] = p0; return -1 }
        if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, idx) }
        return q + 1
    }
    let soff = t.meta[2]
    let err = yaml_unescape_dquote(src, p0 + 1, end, t.scratch, soff, t.scratch_cap, t.tmp)
    if err != 0 { t.meta[3] = err; t.meta[4] = t.tmp[0]; return -1 }
    let new_soff = t.tmp[1]
    t.meta[2] = new_soff
    let idx = yaml_tape_emit(t, 7, soff, new_soff - soff)
    if idx < 0 { t.meta[4] = p0; return -1 }
    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, idx) }
    return t.tmp[0]
}

fn yaml_tape_emit_plain(
    src: u8_buf,
    start: int,
    end: int,
    mut t: YamlTape,
    anc_off: int,
    anc_len: int
) -> int {
    let kind = yaml_classify_plain(src, start, end, t.tmp, t.f_tmp)
    mut idx = -1
    if kind == 1 || kind == 2 || kind == 3 {
        mut bv = 0
        if kind == 3 { bv = 1 }
        idx = yaml_tape_emit(t, kind, bv, 0)
    } else if kind == 4 {
        idx = yaml_tape_emit(t, 4, t.tmp[1], 0)
    } else if kind == 5 {
        let fi = t.meta[1]
        if fi >= t.float_cap { t.meta[3] = 8; t.meta[4] = start; return -1 }
        t.floats[fi] = t.f_tmp[0]
        t.meta[1] = fi + 1
        idx = yaml_tape_emit(t, 5, fi, 0)
    } else {
        idx = yaml_tape_emit(t, 6, start, end - start)
    }
    if idx < 0 { t.meta[4] = start; return -1 }
    if anc_len > 0 {
        if yaml_tape_reg_anchor(t, src, anc_off, anc_len, idx) != 0 {
            t.meta[4] = start; return -1
        }
    }
    return idx
}

fn yaml_flow_skip_ws(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end {
        let c = src[p]
        if c == 32 || c == 9 || c == 10 || c == 13 {
            p += 1
        } else if c == 35 {
            p = yaml_after_eol(src, p, end)
        } else {
            return p
        }
    }
    return p
}

// Parses a YAML flow value ('{' / '[') completely into `t` starting at `p0`.
// Returns index right after closing '}' / ']', or -1 on error.
fn yaml_tape_parse_flow(
    src: u8_buf,
    p0: int,
    end: int,
    mut t: YamlTape,
    base_depth: int,
    anc_off0: int,
    anc_len0: int
) -> int {
    mut p = p0
    mut depth = base_depth
    mut anc_off = anc_off0
    mut anc_len = anc_len0
    // state: 0=expect value, 1=expect key or '}', 3=expect mandatory key, 2=expect ',' or '}' / ']'
    mut state = 0

    while 1 {
        if state == 1 || state == 3 {
            p = yaml_flow_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return -1 }
            if state == 1 && src[p] == 125 {
                let top = t.stack[depth - 1]
                let cnt = t.counts[depth - 1]
                let end_idx = yaml_tape_emit(t, 9, top, cnt)
                if end_idx < 0 { t.meta[4] = p; return -1 }
                t.a[top] = end_idx
                t.b[top] = cnt
                p += 1
                depth -= 1
                if depth == base_depth { return p }
                state = 2
            } else {
                // Parse flow map key
                let ck = src[p]
                if ck == 34 || ck == 39 {
                    p = yaml_tape_parse_quoted(src, p, end, t, 0, 0)
                    if p < 0 { return -1 }
                } else {
                    let ke = yaml_scan_plain_end(src, p, end, 1, 1)
                    if ke <= p { t.meta[3] = 2; t.meta[4] = p; return -1 }
                    if yaml_tape_emit(t, 6, p, ke - p) < 0 { t.meta[4] = p; return -1 }
                    p = ke
                }
                p = yaml_flow_skip_ws(src, p, end)
                if p >= end || src[p] != 58 { t.meta[3] = 2; t.meta[4] = p; return -1 }
                p += 1
                t.counts[depth - 1] = t.counts[depth - 1] + 1
                state = 0
            }
        } else if state == 2 {
            p = yaml_flow_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return -1 }
            let ch = src[p]
            let mode = t.modes[depth - 1]
            if ch == 44 {
                p += 1
                if mode == 3 {
                    p = yaml_flow_skip_ws(src, p, end)
                    if p < end && src[p] == 125 {
                        // Trailing comma allowed in YAML flow collections!
                        let top = t.stack[depth - 1]
                        let cnt = t.counts[depth - 1]
                        let end_idx = yaml_tape_emit(t, 9, top, cnt)
                        if end_idx < 0 { t.meta[4] = p; return -1 }
                        t.a[top] = end_idx
                        t.b[top] = cnt
                        p += 1
                        depth -= 1
                        if depth == base_depth { return p }
                        state = 2
                    } else {
                        state = 3
                    }
                } else {
                    p = yaml_flow_skip_ws(src, p, end)
                    if p < end && src[p] == 93 {
                        let top = t.stack[depth - 1]
                        let cnt = t.counts[depth - 1]
                        let end_idx = yaml_tape_emit(t, 11, top, cnt)
                        if end_idx < 0 { t.meta[4] = p; return -1 }
                        t.a[top] = end_idx
                        t.b[top] = cnt
                        p += 1
                        depth -= 1
                        if depth == base_depth { return p }
                        state = 2
                    } else {
                        state = 0
                    }
                }
            } else if mode == 3 && ch == 125 {
                let top = t.stack[depth - 1]
                let cnt = t.counts[depth - 1]
                let end_idx = yaml_tape_emit(t, 9, top, cnt)
                if end_idx < 0 { t.meta[4] = p; return -1 }
                t.a[top] = end_idx
                t.b[top] = cnt
                p += 1
                depth -= 1
                if depth == base_depth { return p }
                state = 2
            } else if mode == 4 && ch == 93 {
                let top = t.stack[depth - 1]
                let cnt = t.counts[depth - 1]
                let end_idx = yaml_tape_emit(t, 11, top, cnt)
                if end_idx < 0 { t.meta[4] = p; return -1 }
                t.a[top] = end_idx
                t.b[top] = cnt
                p += 1
                depth -= 1
                if depth == base_depth { return p }
                state = 2
            } else {
                t.meta[3] = 2; t.meta[4] = p; return -1
            }
        } else {
            // state == 0: value inside flow collection
            p = yaml_flow_skip_ws(src, p, end)
            if p >= end { t.meta[3] = 1; t.meta[4] = p; return -1 }
            mut ch = src[p]
            if ch == 38 {
                let ae = yaml_scan_name_end(src, p + 1, end)
                if ae <= p + 1 { t.meta[3] = 2; t.meta[4] = p; return -1 }
                anc_off = p + 1
                anc_len = ae - (p + 1)
                p = yaml_flow_skip_ws(src, ae, end)
                if p >= end { t.meta[3] = 1; t.meta[4] = p; return -1 }
                ch = src[p]
            }
            if ch == 123 {
                if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return -1 }
                if depth > base_depth && t.modes[depth - 1] == 4 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                let open_idx = yaml_tape_emit(t, 8, 0, 0)
                if open_idx < 0 { t.meta[4] = p; return -1 }
                if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, open_idx); anc_len = 0 }
                t.stack[depth] = open_idx
                t.modes[depth] = 3
                t.counts[depth] = 0
                depth += 1
                p += 1
                state = 1
            } else if ch == 91 {
                if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return -1 }
                if depth > base_depth && t.modes[depth - 1] == 4 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                let open_idx = yaml_tape_emit(t, 10, 0, 0)
                if open_idx < 0 { t.meta[4] = p; return -1 }
                if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, open_idx); anc_len = 0 }
                t.stack[depth] = open_idx
                t.modes[depth] = 4
                t.counts[depth] = 0
                depth += 1
                p = yaml_flow_skip_ws(src, p + 1, end)
                if p < end && src[p] == 93 {
                    let end_idx = yaml_tape_emit(t, 11, open_idx, 0)
                    if end_idx < 0 { t.meta[4] = p; return -1 }
                    t.a[open_idx] = end_idx
                    t.b[open_idx] = 0
                    p += 1
                    depth -= 1
                    if depth == base_depth { return p }
                    state = 2
                } else {
                    state = 0
                }
            } else {
                if depth > base_depth && t.modes[depth - 1] == 4 {
                    t.counts[depth - 1] = t.counts[depth - 1] + 1
                }
                if ch == 42 {
                    let ae = yaml_scan_name_end(src, p + 1, end)
                    let target = yaml_tape_lookup_anchor(t, src, p + 1, ae - (p + 1))
                    if target < 0 { t.meta[3] = 10; t.meta[4] = p; return -1 }
                    let idx = yaml_tape_emit(t, 12, target, 0)
                    if idx < 0 { t.meta[4] = p; return -1 }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, idx); anc_len = 0 }
                    p = ae
                } else if ch == 34 || ch == 39 {
                    p = yaml_tape_parse_quoted(src, p, end, t, anc_off, anc_len)
                    anc_len = 0
                    if p < 0 { return -1 }
                } else {
                    let pe = yaml_scan_plain_end(src, p, end, 0, 1)
                    if yaml_tape_emit_plain(src, p, pe, t, anc_off, anc_len) < 0 { return -1 }
                    anc_len = 0
                    p = pe
                }
                if depth == base_depth { return p }
                state = 2
            }
        }
    }
    return p
}

fn yaml_pop_containers_down_to(mut t: YamlTape, mut depth: int, target_depth: int) -> int {
    while depth > target_depth {
        depth -= 1
        let top = t.stack[depth]
        let cnt = t.counts[depth]
        let mode = t.modes[depth]
        mut end_kind = 9
        if mode == 2 || mode == 4 { end_kind = 11 }
        let end_idx = yaml_tape_emit(t, end_kind, top, cnt)
        if end_idx < 0 { return -1 }
        t.a[top] = end_idx
        t.b[top] = cnt
    }
    return depth
}

// Iterative YAML 1.2 document parser into pre-allocated YamlTape (zero heap allocations).
// If `stop_at_doc_end != 0`, stops cleanly at `...` or next `---` for multi-doc streams.
fn yaml_parse_doc_internal(
    src: u8_buf,
    start: int,
    end: int,
    mut t: YamlTape,
    stop_at_doc_end: int
) -> int {
    yaml_tape_reset(t)
    mut linfo = t.tmp
    mut depth = 0
    mut ls = start
    mut saw_explicit_start = 0

    // Skip leading blank lines, comments, and optional opening `---`
    mut lead_done = 0
    while lead_done == 0 {
        let lerr = yaml_next_content_line(src, ls, end, linfo)
        if lerr != 0 { t.meta[3] = lerr; t.meta[4] = linfo[1]; return lerr }
        let mk = linfo[3]
        if mk == 1 {
            saw_explicit_start = 1
            // Handle content after `---` on same line (e.g. `--- true` or `--- {}`)
            let after_dashes = yaml_skip_spaces(src, linfo[1] + 3, end)
            if after_dashes < end && yaml_is_eol_byte(src[after_dashes]) == 0 && src[after_dashes] != 35 {
                // Single-line scalar/flow value right after `---`
                let ch0 = src[after_dashes]
                if ch0 == 123 || ch0 == 91 {
                    let fp = yaml_tape_parse_flow(src, after_dashes, end, t, 0, 0, 0)
                    if fp < 0 { return t.meta[3] }
                    let nx = yaml_skip_inline_comment(src, fp, end)
                    if nx < 0 { t.meta[3] = 2; t.meta[4] = fp; return 2 }
                    ls = nx
                } else if ch0 == 34 || ch0 == 39 {
                    let qp = yaml_tape_parse_quoted(src, after_dashes, end, t, 0, 0)
                    if qp < 0 { return t.meta[3] }
                    let nx = yaml_skip_inline_comment(src, qp, end)
                    if nx < 0 { t.meta[3] = 2; t.meta[4] = qp; return 2 }
                    ls = nx
                } else if ch0 == 124 || ch0 == 62 {
                    let berr = yaml_parse_block_scalar(src, after_dashes, end, -1, t.scratch, t.meta[2], t.scratch_cap, t.tmp)
                    if berr != 0 { t.meta[3] = berr; t.meta[4] = t.tmp[0]; return berr }
                    let soff = t.meta[2]
                    t.meta[2] = t.tmp[1]
                    if yaml_tape_emit(t, 7, soff, t.tmp[1] - soff) < 0 { return t.meta[3] }
                    ls = t.tmp[0]
                } else {
                    let pe = yaml_scan_plain_end(src, after_dashes, end, 0, 0)
                    if yaml_tape_emit_plain(src, after_dashes, pe, t, 0, 0) < 0 { return t.meta[3] }
                    ls = yaml_after_eol(src, pe, end)
                }
                let lerr2 = yaml_next_content_line(src, ls, end, linfo)
                if lerr2 != 0 { t.meta[3] = lerr2; t.meta[4] = linfo[1]; return lerr2 }
                if linfo[3] == 2 {
                    t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end)
                } else {
                    t.meta[6] = linfo[0]
                }
                if stop_at_doc_end == 0 && linfo[3] != 3 && linfo[3] != 2 {
                    t.meta[3] = 7; t.meta[4] = linfo[1]; return 7
                }
                return 0
            }
            ls = yaml_after_eol(src, linfo[1] + 3, end)
            lead_done = 1
        } else if mk == 2 {
            // `...` before content: skip if inside multi-doc stream, else empty doc
            ls = yaml_after_eol(src, linfo[1] + 3, end)
            if stop_at_doc_end != 0 {
                // Keep skipping stray `...` lines until real doc or EOF
            } else {
                yaml_tape_emit(t, 1, 0, 0)
                t.meta[6] = ls
                return 0
            }
        } else if mk == 3 {
            // EOF
            t.meta[6] = end
            if stop_at_doc_end != 0 {
                if saw_explicit_start == 0 { return -1 }
                yaml_tape_emit(t, 1, 0, 0)
                return 0
            }
            t.meta[3] = 1; t.meta[4] = end
            return 1
        } else {
            lead_done = 1
        }
    }

    // Check first real content line of document
    let ferr = yaml_next_content_line(src, ls, end, linfo)
    if ferr != 0 { t.meta[3] = ferr; t.meta[4] = linfo[1]; return ferr }
    if linfo[3] != 0 {
        // Explicit `---` followed by `---`, `...`, or EOF -> empty null document
        yaml_tape_emit(t, 1, 0, 0)
        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
        else { t.meta[6] = linfo[0] }
        return 0
    }

    ls = linfo[0]
    mut p = linfo[1]
    mut ind = linfo[2]
    mut anc_off = 0
    mut anc_len = 0
    // expecting_value = 0 means expecting container item at `(p, ind)` on current line
    // expecting_value = 1 means we are right after `key:` or `- ` on the same line at `p`
    mut expecting_value = 1
    mut parent_col = -1

    while 1 {
        if expecting_value != 0 {
            p = yaml_skip_spaces(src, p, end)
            // Optional `&anchor` before value (can be followed by inline value OR child container on next line)
            if p < end && src[p] == 38 {
                let ae = yaml_scan_name_end(src, p + 1, end)
                if ae <= p + 1 { t.meta[3] = 2; t.meta[4] = p; return 2 }
                anc_off = p + 1
                anc_len = ae - (p + 1)
                p = yaml_skip_spaces(src, ae, end)
            }

            if p >= end || yaml_is_eol_byte(src[p]) != 0 || (src[p] == 35 && p > ls && src[p - 1] == 32) {
                // Value is NOT on this line -> inspect next content line!
                ls = yaml_after_eol(src, p, end)
                let nerr = yaml_next_content_line(src, ls, end, linfo)
                if nerr != 0 { t.meta[3] = nerr; t.meta[4] = linfo[1]; return nerr }
                let mk = linfo[3]
                let nind = linfo[2]
                let np = linfo[1]
                let can_same_seq = depth > 0 && t.modes[depth - 1] == 1 && nind == parent_col && mk == 0 && yaml_is_seq_dash(src, np, end) != 0

                if mk != 0 || nind < parent_col || (nind == parent_col && can_same_seq == 0) {
                    // Empty scalar -> NULL
                    let ni = yaml_tape_emit(t, 1, 0, 0)
                    if ni < 0 { t.meta[4] = p; return t.meta[3] }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, ni); anc_len = 0 }
                    if depth == 0 {
                        t.meta[6] = linfo[0]
                        return 0
                    }
                    expecting_value = 0
                    ls = linfo[0]
                    p = np
                    ind = nind
                    if mk != 0 || nind < t.indents[depth - 1] {
                        // Dedent / end of doc will be processed at top of loop when expecting_value == 0
                    }
                } else {
                    // Child starts on this next line at (np, nind)!
                    ls = linfo[0]
                    p = np
                    ind = nind
                    parent_col = nind - 1
                    expecting_value = 1
                }
            } else {
                // Value or container starts inline at `p`!
                let ch = src[p]
                let colon_pos = yaml_find_line_colon(src, p, end)
                if yaml_is_seq_dash(src, p, end) != 0 {
                    if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return 6 }
                    let sidx = yaml_tape_emit(t, 10, 0, 0)
                    if sidx < 0 { t.meta[4] = p; return t.meta[3] }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, sidx); anc_len = 0 }
                    let col = p - ls
                    t.stack[depth] = sidx
                    t.modes[depth] = 2
                    t.indents[depth] = col
                    t.counts[depth] = 0
                    depth += 1
                    ind = col
                    linfo[3] = 0
                    expecting_value = 0
                } else if colon_pos >= 0 {
                    if depth >= t.max_depth { t.meta[3] = 6; t.meta[4] = p; return 6 }
                    let midx = yaml_tape_emit(t, 8, 0, 0)
                    if midx < 0 { t.meta[4] = p; return t.meta[3] }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, midx); anc_len = 0 }
                    let col = p - ls
                    t.stack[depth] = midx
                    t.modes[depth] = 1
                    t.indents[depth] = col
                    t.counts[depth] = 0
                    depth += 1
                    ind = col
                    linfo[3] = 0
                    expecting_value = 0
                } else if ch == 123 || ch == 91 {
                    let fp = yaml_tape_parse_flow(src, p, end, t, depth, anc_off, anc_len)
                    anc_len = 0
                    if fp < 0 { return t.meta[3] }
                    let nx = yaml_skip_inline_comment(src, fp, end)
                    if nx < 0 { t.meta[3] = 2; t.meta[4] = fp; return 2 }
                    if depth == 0 {
                        let derr = yaml_next_content_line(src, nx, end, linfo)
                        if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
                        else { t.meta[6] = linfo[0] }
                        if stop_at_doc_end == 0 && linfo[3] != 3 && linfo[3] != 2 {
                            t.meta[3] = 7; t.meta[4] = linfo[1]; return 7
                        }
                        return 0
                    }
                    let derr = yaml_next_content_line(src, nx, end, linfo)
                    if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                    ls = linfo[0]; p = linfo[1]; ind = linfo[2]
                    expecting_value = 0
                } else if ch == 124 || ch == 62 {
                    mut bpar = parent_col
                    if depth > 0 { bpar = t.indents[depth - 1] }
                    let berr = yaml_parse_block_scalar(src, p, end, bpar, t.scratch, t.meta[2], t.scratch_cap, t.tmp)
                    if berr != 0 { t.meta[3] = berr; t.meta[4] = t.tmp[0]; return berr }
                    let soff = t.meta[2]
                    t.meta[2] = t.tmp[1]
                    let sidx = yaml_tape_emit(t, 7, soff, t.tmp[1] - soff)
                    if sidx < 0 { t.meta[4] = p; return t.meta[3] }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, sidx); anc_len = 0 }
                    if depth == 0 {
                        let derr = yaml_next_content_line(src, t.tmp[0], end, linfo)
                        if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
                        else { t.meta[6] = linfo[0] }
                        return 0
                    }
                    let derr = yaml_next_content_line(src, t.tmp[0], end, linfo)
                    if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                    ls = linfo[0]; p = linfo[1]; ind = linfo[2]
                    expecting_value = 0
                } else if ch == 42 {
                    let ae = yaml_scan_name_end(src, p + 1, end)
                    let target = yaml_tape_lookup_anchor(t, src, p + 1, ae - (p + 1))
                    if target < 0 { t.meta[3] = 10; t.meta[4] = p; return 10 }
                    let aidx = yaml_tape_emit(t, 12, target, 0)
                    if aidx < 0 { t.meta[4] = p; return t.meta[3] }
                    if anc_len > 0 { yaml_tape_reg_anchor(t, src, anc_off, anc_len, aidx); anc_len = 0 }
                    let nx = yaml_skip_inline_comment(src, ae, end)
                    if nx < 0 { t.meta[3] = 2; t.meta[4] = ae; return 2 }
                    if depth == 0 {
                        let derr = yaml_next_content_line(src, nx, end, linfo)
                        if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
                        else { t.meta[6] = linfo[0] }
                        return 0
                    }
                    let derr = yaml_next_content_line(src, nx, end, linfo)
                    if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                    ls = linfo[0]; p = linfo[1]; ind = linfo[2]
                    expecting_value = 0
                } else if ch == 34 || ch == 39 {
                    let qp = yaml_tape_parse_quoted(src, p, end, t, anc_off, anc_len)
                    anc_len = 0
                    if qp < 0 { return t.meta[3] }
                    let nx = yaml_skip_inline_comment(src, qp, end)
                    if nx < 0 { t.meta[3] = 2; t.meta[4] = qp; return 2 }
                    if depth == 0 {
                        let derr = yaml_next_content_line(src, nx, end, linfo)
                        if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
                        else { t.meta[6] = linfo[0] }
                        if stop_at_doc_end == 0 && linfo[3] != 3 && linfo[3] != 2 {
                            t.meta[3] = 7; t.meta[4] = linfo[1]; return 7
                        }
                        return 0
                    }
                    let derr = yaml_next_content_line(src, nx, end, linfo)
                    if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                    ls = linfo[0]; p = linfo[1]; ind = linfo[2]
                    expecting_value = 0
                } else {
                    // Plain inline scalar
                    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
                    if yaml_tape_emit_plain(src, p, pe, t, anc_off, anc_len) < 0 { return t.meta[3] }
                    anc_len = 0
                    let nx = yaml_after_eol(src, pe, end)
                    if depth == 0 {
                        let derr = yaml_next_content_line(src, nx, end, linfo)
                        if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                        if linfo[3] == 2 { t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end) }
                        else { t.meta[6] = linfo[0] }
                        if stop_at_doc_end == 0 && linfo[3] != 3 && linfo[3] != 2 {
                            t.meta[3] = 7; t.meta[4] = linfo[1]; return 7
                        }
                        return 0
                    }
                    let derr = yaml_next_content_line(src, nx, end, linfo)
                    if derr != 0 { t.meta[3] = derr; t.meta[4] = linfo[1]; return derr }
                    ls = linfo[0]; p = linfo[1]; ind = linfo[2]
                    expecting_value = 0
                }
            }
        } else {
            // expecting_value == 0: close containers above `ind`, or stop on document boundary `---`/`...`/EOF.
            let mk = linfo[3]
            if mk != 0 {
                depth = yaml_pop_containers_down_to(t, depth, 0)
                if depth < 0 { t.meta[4] = p; return t.meta[3] }
                if mk == 2 {
                    t.meta[6] = yaml_after_eol(src, linfo[1] + 3, end)
                } else {
                    t.meta[6] = linfo[0]
                }
                return 0
            }

            while depth > 0 && ind < t.indents[depth - 1] {
                depth -= 1
                let top = t.stack[depth]
                let cnt = t.counts[depth]
                let mode = t.modes[depth]
                mut ek = 9
                if mode == 2 { ek = 11 }
                let eidx = yaml_tape_emit(t, ek, top, cnt)
                if eidx < 0 { t.meta[4] = p; return t.meta[3] }
                t.a[top] = eidx
                t.b[top] = cnt
            }

            if depth == 0 {
                if stop_at_doc_end != 0 {
                    t.meta[6] = ls
                    return 0
                }
                t.meta[3] = 7
                t.meta[4] = p
                return 7
            }

            if depth >= 2 && ind == t.indents[depth - 1] && t.modes[depth - 1] == 2 && t.modes[depth - 2] == 1 && t.indents[depth - 2] == ind && yaml_is_seq_dash(src, p, end) == 0 {
                depth = yaml_pop_containers_down_to(t, depth, depth - 1)
                if depth < 0 { t.meta[4] = p; return t.meta[3] }
            }

            let cur_ind = t.indents[depth - 1]
            let cur_mode = t.modes[depth - 1]
            if ind != cur_ind {
                t.meta[3] = 3
                t.meta[4] = p
                return 3
            }

            if cur_mode == 1 {
                // Block mapping entry at `cur_ind`
                if yaml_is_seq_dash(src, p, end) != 0 {
                    // Misaligned '-' inside map at same indent
                    t.meta[3] = 3; t.meta[4] = p; return 3
                }
                let colon = yaml_find_line_colon(src, p, end)
                if colon < 0 {
                    t.meta[3] = 2; t.meta[4] = p; return 2
                }
                let ck = src[p]
                if ck == 34 || ck == 39 {
                    let kp = yaml_tape_parse_quoted(src, p, colon, t, 0, 0)
                    if kp < 0 { return t.meta[3] }
                } else {
                    mut ke = colon
                    while ke > p && (src[ke - 1] == 32 || src[ke - 1] == 9) { ke -= 1 }
                    if yaml_tape_emit(t, 6, p, ke - p) < 0 { t.meta[4] = p; return t.meta[3] }
                }
                t.counts[depth - 1] = t.counts[depth - 1] + 1
                parent_col = cur_ind
                p = colon + 1
                expecting_value = 1
            } else {
                // Block sequence entry at `cur_ind`
                if yaml_is_seq_dash(src, p, end) == 0 {
                    t.meta[3] = 2; t.meta[4] = p; return 2
                }
                t.counts[depth - 1] = t.counts[depth - 1] + 1
                parent_col = cur_ind
                p += 1
                expecting_value = 1
            }
        }
    }
    return 0
}

pub fn yaml_parse_tape(src: u8_buf, start: int, end: int, mut t: YamlTape) -> int {
    return yaml_parse_doc_internal(src, start, end, t, 0)
}

// Multi-document YAML iterator using the same YamlTape (zero allocs across documents).
// Returns 0 on parsed document (next pos saved in yaml_tape_next_pos(t)),
//         -1 on clean EOF (no more documents),
//         or positive error code on syntax/indent error.
pub fn yaml_parse_next_doc(src: u8_buf, start: int, end: int, mut t: YamlTape) -> int {
    return yaml_parse_doc_internal(src, start, end, t, 1)
}

// ---------------------------------------------------------------------------
// 2. Zero-Allocation On-Demand Pull Reader (YamlReader)
// ---------------------------------------------------------------------------

struct YamlReader {
    // pos[0]=cur, pos[1]=end, pos[2]=err,
    // pos[3]=last_str_off, pos[4]=last_str_len, pos[5]=last_str_in_scratch,
    // pos[6]=last_i64, pos[7]=val_ls (line start of active line)
    pos: i64_buf,
    tmp: i64_buf,
    fval: f64_buf,
    scratch: u8_buf,
    scratch_cap: int,
    max_depth: int
}

pub fn yr_new(scratch_cap: int, max_depth: int) -> YamlReader {
    return YamlReader {
        pos: i64_buf(8),
        tmp: i64_buf(8),
        fval: f64_buf(2),
        scratch: u8_buf(scratch_cap),
        scratch_cap: scratch_cap,
        max_depth: max_depth
    }
}

pub fn yr_reset(mut r: YamlReader, start: int, end: int) -> int {
    r.pos[0] = start
    r.pos[1] = end
    r.pos[2] = 0
    r.pos[3] = 0
    r.pos[4] = 0
    r.pos[5] = 0
    r.pos[6] = 0
    r.pos[7] = start
    return 0
}

pub fn yr_err(r: YamlReader) -> int { return r.pos[2] }
pub fn yr_pos(r: YamlReader) -> int { return r.pos[0] }
pub fn yr_last_str_off(r: YamlReader) -> int { return r.pos[3] }
pub fn yr_last_str_len(r: YamlReader) -> int { return r.pos[4] }
pub fn yr_last_str_in_scratch(r: YamlReader) -> int { return r.pos[5] }

pub fn yr_skip_doc_start(src: u8_buf, mut r: YamlReader) -> int {
    let end = r.pos[1]
    mut ls = r.pos[0]
    while ls < end {
        let lerr = yaml_next_content_line(src, ls, end, r.tmp)
        if lerr != 0 { r.pos[2] = lerr; return 0 }
        let mk = r.tmp[3]
        if mk == 1 || mk == 2 {
            ls = yaml_after_eol(src, r.tmp[1] + 3, end)
        } else if mk == 3 {
            r.pos[0] = end
            r.pos[7] = end
            return 0
        } else {
            r.pos[0] = r.tmp[0]
            r.pos[7] = r.tmp[0]
            return 1
        }
    }
    r.pos[0] = end
    return 0
}

// Reads next block mapping key at `base_indent`.
// Returns 1 on key found (last_str_* populated, r.pos[0] right after ':'),
//         0 on dedent / document end / EOF (cursor stays at next line start),
//        -1 on syntax or tab error.
pub fn yr_next_map_key(src: u8_buf, mut r: YamlReader, base_indent: int) -> int {
    let end = r.pos[1]
    let lerr = yaml_next_content_line(src, r.pos[0], end, r.tmp)
    if lerr != 0 { r.pos[2] = lerr; return -1 }
    let mk = r.tmp[3]
    let ind = r.tmp[2]
    let p = r.tmp[1]
    if mk != 0 || ind < base_indent {
        r.pos[0] = r.tmp[0]
        return 0
    }
    if ind > base_indent {
        r.pos[2] = 3
        r.pos[0] = p
        return -1
    }
    if yaml_is_seq_dash(src, p, end) != 0 {
        r.pos[0] = r.tmp[0]
        return 0
    }
    let colon = yaml_find_line_colon(src, p, end)
    if colon < 0 {
        r.pos[2] = 2
        r.pos[0] = p
        return -1
    }
    let ck = src[p]
    if ck == 34 {
        let q = yaml_scan_dquote_fast(src, p + 1, colon)
        if q >= 0 {
            r.pos[3] = p + 1; r.pos[4] = q - (p + 1); r.pos[5] = 0
        } else {
            let err = yaml_unescape_dquote(src, p + 1, colon, r.scratch, 0, r.scratch_cap, r.tmp)
            if err != 0 { r.pos[2] = err; return -1 }
            r.pos[3] = 0; r.pos[4] = r.tmp[1]; r.pos[5] = 1
        }
    } else if ck == 39 {
        let err = yaml_parse_squote(src, p + 1, colon, r.scratch, 0, r.scratch_cap, r.tmp)
        if err != 0 { r.pos[2] = err; return -1 }
        r.pos[3] = r.tmp[1]; r.pos[4] = r.tmp[2]; r.pos[5] = r.tmp[3]
    } else {
        mut ke = colon
        while ke > p && (src[ke - 1] == 32 || src[ke - 1] == 9) { ke -= 1 }
        r.pos[3] = p
        r.pos[4] = ke - p
        r.pos[5] = 0
    }
    r.pos[7] = r.tmp[0]
    r.pos[0] = colon + 1
    return 1
}

pub fn yr_key_eq(src: u8_buf, r: YamlReader, key: str) -> int {
    if r.pos[5] != 0 { return u8_eq(r.scratch, r.pos[3], r.pos[4], key) }
    return u8_eq(src, r.pos[3], r.pos[4], key)
}

pub fn yr_next_seq_item(src: u8_buf, mut r: YamlReader, base_indent: int) -> int {
    let end = r.pos[1]
    let lerr = yaml_next_content_line(src, r.pos[0], end, r.tmp)
    if lerr != 0 { r.pos[2] = lerr; return -1 }
    let mk = r.tmp[3]
    let ind = r.tmp[2]
    let p = r.tmp[1]
    if mk != 0 || ind < base_indent {
        r.pos[0] = r.tmp[0]
        return 0
    }
    if ind > base_indent {
        r.pos[2] = 3
        return -1
    }
    if yaml_is_seq_dash(src, p, end) == 0 {
        r.pos[0] = r.tmp[0]
        return 0
    }
    r.pos[7] = r.tmp[0]
    r.pos[0] = p + 1
    return 1
}

pub fn yr_i64(src: u8_buf, mut r: YamlReader) -> int {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
    let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
    r.pos[0] = yaml_after_eol(src, pe, end)
    if k != 4 { r.pos[2] = 9; return 0 }
    r.pos[6] = r.tmp[1]
    return r.tmp[1]
}

pub fn yr_f64(src: u8_buf, mut r: YamlReader) -> float {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
    let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
    r.pos[0] = yaml_after_eol(src, pe, end)
    if k != 4 && k != 5 { r.pos[2] = 9; return 0.0 }
    return r.fval[0]
}

pub fn yr_bool(src: u8_buf, mut r: YamlReader) -> int {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
    let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
    r.pos[0] = yaml_after_eol(src, pe, end)
    if k == 3 { return 1 }
    if k == 2 { return 0 }
    r.pos[2] = 9
    return 0
}

pub fn yr_null(src: u8_buf, mut r: YamlReader) -> int {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
    let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
    r.pos[0] = yaml_after_eol(src, pe, end)
    if k == 1 { return 1 }
    r.pos[2] = 9
    return 0
}

pub fn yr_str(src: u8_buf, mut r: YamlReader) -> int {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    if p < end && (src[p] == 124 || src[p] == 62) {
        let par_ind = p - r.pos[7]
        let berr = yaml_parse_block_scalar(src, p, end, 0, r.scratch, 0, r.scratch_cap, r.tmp)
        if berr != 0 { r.pos[2] = berr; return 0 }
        r.pos[0] = r.tmp[0]
        r.pos[3] = 0
        r.pos[4] = r.tmp[1]
        r.pos[5] = 1
        return 1
    }
    if p < end && src[p] == 34 {
        let q = yaml_scan_dquote_fast(src, p + 1, end)
        if q >= 0 {
            let nx = yaml_skip_inline_comment(src, q + 1, end)
            if nx < 0 { r.pos[2] = 2; return 0 }
            r.pos[0] = nx
            r.pos[3] = p + 1; r.pos[4] = q - (p + 1); r.pos[5] = 0
            return 1
        }
        let err = yaml_unescape_dquote(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
        if err != 0 { r.pos[2] = err; return 0 }
        let nx = yaml_skip_inline_comment(src, r.tmp[0], end)
        if nx < 0 { r.pos[2] = 2; return 0 }
        r.pos[0] = nx
        r.pos[3] = 0; r.pos[4] = r.tmp[1]; r.pos[5] = 1
        return 1
    }
    if p < end && src[p] == 39 {
        let err = yaml_parse_squote(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
        if err != 0 { r.pos[2] = err; return 0 }
        let nx = yaml_skip_inline_comment(src, r.tmp[0], end)
        if nx < 0 { r.pos[2] = 2; return 0 }
        r.pos[0] = nx
        r.pos[3] = r.tmp[1]; r.pos[4] = r.tmp[2]; r.pos[5] = r.tmp[3]
        return 1
    }
    let pe = yaml_scan_plain_end(src, p, end, 0, 0)
    r.pos[0] = yaml_after_eol(src, pe, end)
    r.pos[3] = p
    r.pos[4] = pe - p
    r.pos[5] = 0
    return 1
}

pub fn yr_str_eq(src: u8_buf, r: YamlReader, target: str) -> int {
    return yr_key_eq(src, r, target)
}

pub fn yr_str_copy(src: u8_buf, r: YamlReader, mut dst: u8_buf, dst_off: int) -> int {
    if r.pos[5] != 0 { return buf_copy(dst, dst_off, r.scratch, r.pos[3], r.pos[4]) }
    return buf_copy(dst, dst_off, src, r.pos[3], r.pos[4])
}

// Skips any YAML value (inline scalar, flow {...}/[...], block scalar, or nested block subtree).
pub fn yr_skip_value(src: u8_buf, mut r: YamlReader, parent_indent: int) -> int {
    let end = r.pos[1]
    mut p = yaml_skip_spaces(src, r.pos[0], end)
    if p < end && src[p] == 38 {
        let ae = yaml_scan_name_end(src, p + 1, end)
        p = yaml_skip_spaces(src, ae, end)
    }
    if p < end && yaml_is_eol_byte(src[p]) == 0 && (src[p] != 35 || p == r.pos[0]) {
        let ch = src[p]
        if ch == 124 || ch == 62 {
            let berr = yaml_parse_block_scalar(src, p, end, parent_indent, r.scratch, 0, r.scratch_cap, r.tmp)
            if berr != 0 { r.pos[2] = berr; return 0 }
            r.pos[0] = r.tmp[0]
            return 1
        }
        if ch == 123 || ch == 91 {
            mut fdepth = 1
            mut q = p + 1
            mut in_dq = 0
            mut in_sq = 0
            while q < end && fdepth > 0 {
                let c = src[q]
                if in_dq != 0 {
                    if c == 92 { q += 2 }
                    else { if c == 34 { in_dq = 0 }; q += 1 }
                } else if in_sq != 0 {
                    if c == 39 {
                        if q + 1 < end && src[q + 1] == 39 { q += 2 }
                        else { in_sq = 0; q += 1 }
                    } else { q += 1 }
                } else {
                    if c == 34 { in_dq = 1 }
                    else if c == 39 { in_sq = 1 }
                    else if c == 123 || c == 91 { fdepth += 1 }
                    else if c == 125 || c == 93 { fdepth -= 1 }
                    else if c == 35 { q = yaml_find_eol(src, q, end) - 1 }
                    q += 1
                }
            }
            if fdepth != 0 { r.pos[2] = 1; return 0 }
            r.pos[0] = yaml_after_eol(src, q, end)
            return 1
        }
        if ch == 34 {
            let q = yaml_scan_dquote_fast(src, p + 1, end)
            if q >= 0 {
                r.pos[0] = yaml_after_eol(src, q + 1, end)
                return 1
            }
            let err = yaml_unescape_dquote(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
            if err != 0 { r.pos[2] = err; return 0 }
            r.pos[0] = yaml_after_eol(src, r.tmp[0], end)
            return 1
        }
        if ch == 39 {
            let err = yaml_parse_squote(src, p + 1, end, r.scratch, 0, r.scratch_cap, r.tmp)
            if err != 0 { r.pos[2] = err; return 0 }
            r.pos[0] = yaml_after_eol(src, r.tmp[0], end)
            return 1
        }
        r.pos[0] = yaml_after_eol(src, p, end)
        return 1
    }

    // Nested block lines indented > parent_indent (or same-indent '-' seq)
    mut ls = yaml_after_eol(src, p, end)
    while ls < end {
        let lerr = yaml_next_content_line(src, ls, end, r.tmp)
        if lerr != 0 { r.pos[2] = lerr; return 0 }
        let mk = r.tmp[3]
        let nind = r.tmp[2]
        let np = r.tmp[1]
        if mk != 0 || nind < parent_indent {
            r.pos[0] = r.tmp[0]
            return 1
        }
        if nind == parent_indent && yaml_is_seq_dash(src, np, end) == 0 {
            r.pos[0] = r.tmp[0]
            return 1
        }
        ls = yaml_after_eol(src, np, end)
    }
    r.pos[0] = end
    return 1
}

// ---------------------------------------------------------------------------
// 3. Zero-Allocation Fast Block & Flow Serializer (YamlWriter)
// ---------------------------------------------------------------------------

struct YamlWriter {
    buf: u8_buf,
    // meta[0]=len, meta[1]=depth, meta[2]=err, meta[3]=after_key, meta[4]=after_dash
    meta: i64_buf,
    modes: u8_buf,
    indents: i64_buf,
    counts: i64_buf,
    tape_modes: u8_buf,
    tape_ekeys: u8_buf,
    scratch: u8_buf,
    scratch_cap: int,
    cap: int,
    max_depth: int
}

pub fn yw_new(cap: int, max_depth: int) -> YamlWriter {
    return YamlWriter {
        buf: u8_buf(cap),
        meta: i64_buf(8),
        modes: u8_buf(max_depth),
        indents: i64_buf(max_depth),
        counts: i64_buf(max_depth),
        tape_modes: u8_buf(max_depth),
        tape_ekeys: u8_buf(max_depth),
        scratch: u8_buf(1024),
        scratch_cap: 1024,
        cap: cap,
        max_depth: max_depth
    }
}

pub fn yw_reset(mut w: YamlWriter) -> int {
    w.meta[0] = 0
    w.meta[1] = 0
    w.meta[2] = 0
    w.meta[3] = 0
    w.meta[4] = 0
    return 0
}

pub fn yw_len(w: YamlWriter) -> int { return w.meta[0] }
pub fn yw_err(w: YamlWriter) -> int { return w.meta[2] }

pub fn yw_doc_start(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 4 > w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 45; w.buf[p + 1] = 45; w.buf[p + 2] = 45; w.buf[p + 3] = 10
    w.meta[0] = p + 4
    w.meta[1] = 0
    w.meta[3] = 0
    w.meta[4] = 0
    return 0
}

pub fn yw_doc_end(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 4 > w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 46; w.buf[p + 1] = 46; w.buf[p + 2] = 46; w.buf[p + 3] = 10
    w.meta[0] = p + 4
    return 0
}

fn yw_write_indent(mut w: YamlWriter, n: int) -> int {
    if n <= 0 { return 0 }
    let p = w.meta[0]
    if p + n > w.cap { w.meta[2] = 8; return 8 }
    mut i = 0
    while i < n { w.buf[p + i] = 32; i += 1 }
    w.meta[0] = p + n
    return 0
}

// Prepares prefix before writing a value (scalar or nested container).
fn yw_before_val(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return 0 }
    let d = w.meta[1]
    if w.meta[3] != 0 {
        w.meta[3] = 0
        let p = w.meta[0]
        if p >= w.cap { w.meta[2] = 8; return 0 }
        w.buf[p] = 32
        w.meta[0] = p + 1
        return 1
    }
    if d <= 0 { return 1 }
    let mode = w.modes[d - 1]
    if mode == 2 {
        // Block sequence item: indent + "- "
        w.counts[d - 1] = w.counts[d - 1] + 1
        if yw_write_indent(w, w.indents[d - 1]) != 0 { return 0 }
        let p = w.meta[0]
        if p + 2 > w.cap { w.meta[2] = 8; return 0 }
        w.buf[p] = 45; w.buf[p + 1] = 32
        w.meta[0] = p + 2
        w.meta[4] = 1
        return 1
    }
    if mode == 4 {
        // Flow sequence item: ", " if not first
        if w.counts[d - 1] > 0 {
            let p = w.meta[0]
            if p + 2 > w.cap { w.meta[2] = 8; return 0 }
            w.buf[p] = 44; w.buf[p + 1] = 32
            w.meta[0] = p + 2
        }
        w.counts[d - 1] = w.counts[d - 1] + 1
        return 1
    }
    return 1
}

// Terminates line if inside block context, clears after_dash.
fn yw_after_scalar(mut w: YamlWriter) -> int {
    w.meta[4] = 0
    let d = w.meta[1]
    if d == 0 || w.modes[d - 1] <= 2 {
        let p = w.meta[0]
        if p >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 10
        w.meta[0] = p + 1
    }
    return 0
}

pub fn yw_begin_map(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    if d > 0 && w.modes[d - 1] >= 3 {
        return yw_begin_flow_map(w)
    }
    mut ind = 0
    if w.meta[3] != 0 {
        w.meta[3] = 0
        let p = w.meta[0]
        if p >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 10
        w.meta[0] = p + 1
        ind = w.indents[d - 1] + 2
    } else if d > 0 && w.modes[d - 1] == 2 {
        // Nested map directly as sequence item: compact `- ` on first key
        w.counts[d - 1] = w.counts[d - 1] + 1
        if yw_write_indent(w, w.indents[d - 1]) != 0 { return w.meta[2] }
        let p = w.meta[0]
        if p + 2 > w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 45; w.buf[p + 1] = 32
        w.meta[0] = p + 2
        w.meta[4] = 1
        ind = w.indents[d - 1] + 2
    }
    w.modes[d] = 1
    w.indents[d] = ind
    w.counts[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn yw_end_map(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    if w.modes[d - 1] == 3 { return yw_end_flow_map(w) }
    if w.counts[d - 1] == 0 {
        // Empty block map -> emit explicit `{}\n` at value position
        if w.meta[4] != 0 {
            w.meta[4] = 0
        } else if d > 1 {
            if yw_write_indent(w, w.indents[d - 1]) != 0 { return w.meta[2] }
        }
        let p = w.meta[0]
        if p + 3 > w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 123; w.buf[p + 1] = 125; w.buf[p + 2] = 10
        w.meta[0] = p + 3
    }
    w.meta[1] = d - 1
    return 0
}

pub fn yw_begin_seq(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    if d > 0 && w.modes[d - 1] >= 3 {
        return yw_begin_flow_seq(w)
    }
    mut ind = 0
    if w.meta[3] != 0 {
        w.meta[3] = 0
        let p = w.meta[0]
        if p >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 10
        w.meta[0] = p + 1
        ind = w.indents[d - 1] + 2
    } else if d > 0 && w.modes[d - 1] == 2 {
        w.counts[d - 1] = w.counts[d - 1] + 1
        if yw_write_indent(w, w.indents[d - 1]) != 0 { return w.meta[2] }
        let p = w.meta[0]
        if p + 2 > w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 45; w.buf[p + 1] = 32
        w.meta[0] = p + 2
        w.meta[4] = 1
        ind = w.indents[d - 1] + 2
    }
    w.modes[d] = 2
    w.indents[d] = ind
    w.counts[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn yw_end_seq(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    if w.modes[d - 1] == 4 { return yw_end_flow_seq(w) }
    if w.counts[d - 1] == 0 {
        if w.meta[4] != 0 {
            w.meta[4] = 0
        } else if d > 1 {
            if yw_write_indent(w, w.indents[d - 1]) != 0 { return w.meta[2] }
        }
        let p = w.meta[0]
        if p + 3 > w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 91; w.buf[p + 1] = 93; w.buf[p + 2] = 10
        w.meta[0] = p + 3
    }
    w.meta[1] = d - 1
    return 0
}

pub fn yw_begin_flow_map(mut w: YamlWriter) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 123
    w.meta[0] = p + 1
    w.meta[4] = 0
    w.modes[d] = 3
    w.counts[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn yw_end_flow_map(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 125
    w.meta[0] = p + 1
    w.meta[1] = d - 1
    return yw_after_scalar(w)
}

pub fn yw_begin_flow_seq(mut w: YamlWriter) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let d = w.meta[1]
    if d >= w.max_depth { w.meta[2] = 6; return 6 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 91
    w.meta[0] = p + 1
    w.meta[4] = 0
    w.modes[d] = 4
    w.counts[d] = 0
    w.meta[1] = d + 1
    return 0
}

pub fn yw_end_flow_seq(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    let p = w.meta[0]
    if p >= w.cap { w.meta[2] = 8; return 8 }
    w.buf[p] = 93
    w.meta[0] = p + 1
    w.meta[1] = d - 1
    return yw_after_scalar(w)
}

pub fn yw_null(mut w: YamlWriter) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 4 > w.cap { w.meta[2] = 8; return 8 }
    u8_put_le(w.buf, p, 4, 1819047278)
    w.meta[0] = p + 4
    return yw_after_scalar(w)
}

pub fn yw_bool(mut w: YamlWriter, v: int) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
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
    return yw_after_scalar(w)
}

pub fn yw_i64(mut w: YamlWriter, v: int) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let p = w.meta[0]
    if p + 24 > w.cap { w.meta[2] = 8; return 8 }
    let nw = u8_write_int(w.buf, p, v)
    if nw <= 0 { w.meta[2] = 8; return 8 }
    w.meta[0] = p + nw
    return yw_after_scalar(w)
}

fn yaml_is_finite_pos(x: float) -> int {
    if x != x { return 0 }
    if x > 0.0 && x * 0.5 == x { return 0 }
    return 1
}

fn yaml_write_f64_into(mut buf: u8_buf, p0: int, cap: int, v0: float) -> int {
    mut v = v0
    mut p = p0
    if v != v {
        if p + 4 > cap { return -8 }
        u8_put_le(buf, p, 4, 1851878958) // ".nan"
        return p + 4
    }
    if v == 0.0 {
        if p + 3 > cap { return -8 }
        buf[p] = 48; buf[p + 1] = 46; buf[p + 2] = 48
        return p + 3
    }
    mut neg = 0
    if v < 0.0 {
        neg = 1
        v = 0.0 - v
    }
    if yaml_is_finite_pos(v) == 0 {
        if neg != 0 {
            if p + 5 > cap { return -8 }
            buf[p] = 45; p += 1
        } else {
            if p + 4 > cap { return -8 }
        }
        u8_put_le(buf, p, 4, 1718511918) // ".inf"
        return p + 4
    }
    if neg != 0 {
        if p + 1 > cap { return -8 }
        buf[p] = 45; p += 1
    }

    if v >= 0.000001 && v < 1000000000000000.0 {
        let int_part = int(v)
        mut rem = v - float(int_part)
        let scale = 1000000000
        mut frac = int(rem * 1000000000.0 + 0.5)
        mut ip = int_part
        if frac >= scale { frac -= scale; ip += 1 }
        if p + 32 > cap { return -8 }
        let ni = u8_write_int(buf, p, ip)
        p += ni
        buf[p] = 46; p += 1
        if frac == 0 {
            buf[p] = 48
            return p + 1
        }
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
    if scaled >= 1000000000 { scaled /= 10; exp += 1 }
    if p + 32 > cap { return -8 }
    let lead = scaled / 100000000
    mut tail = scaled % 100000000
    buf[p] = 48 + lead; p += 1
    buf[p] = 46; p += 1
    if tail == 0 {
        buf[p] = 48; p += 1
    } else {
        mut digs = 8
        while tail > 0 && (tail % 10) == 0 { tail /= 10; digs -= 1 }
        mut j = digs - 1
        while j >= 0 {
            buf[p + j] = 48 + (tail % 10)
            tail /= 10
            j -= 1
        }
        p += digs
    }
    buf[p] = 101; p += 1
    let ne = u8_write_int(buf, p, exp)
    return p + ne
}

pub fn yw_f64(mut w: YamlWriter, v: float) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let np = yaml_write_f64_into(w.buf, w.meta[0], w.cap, v)
    if np < 0 { w.meta[2] = 8; return 8 }
    w.meta[0] = np
    return yw_after_scalar(w)
}

fn yaml_hex_char(nibble: int) -> int {
    if nibble < 10 { return 48 + nibble }
    return 87 + nibble
}

// Checks whether src[off..off+n] can be emitted as an unquoted YAML plain scalar/key.
// Returns 1 if safe as plain YAML, 0 if double-quoting is required.
fn yaml_needs_quotes(src: u8_buf, off: int, n: int, is_flow: int, is_key: int) -> int {
    if n <= 0 { return 1 }
    let c0 = src[off]
    // Leading indicators or whitespace
    if c0 <= 32 || c0 == 34 || c0 == 39 || c0 == 35 || c0 == 38 || c0 == 42 ||
       c0 == 33 || c0 == 124 || c0 == 62 || c0 == 64 || c0 == 96 || c0 == 37 ||
       c0 == 123 || c0 == 125 || c0 == 91 || c0 == 93 || c0 == 44 || c0 == 63 ||
       c0 == 45 || c0 == 58 {
        return 1
    }
    if src[off + n - 1] <= 32 { return 1 }
    if src[off + n - 1] == 58 && is_key == 0 { return 1 }

    // Keywords that YAML 1.2 Core Schema parses as non-strings (~, null, true, false, .inf, .nan)
    if n == 1 && c0 == 126 { return 1 }
    if n == 4 {
        if u8_eq(src, off, 4, "null") != 0 || u8_eq(src, off, 4, "Null") != 0 || u8_eq(src, off, 4, "NULL") != 0 ||
           u8_eq(src, off, 4, "true") != 0 || u8_eq(src, off, 4, "True") != 0 || u8_eq(src, off, 4, "TRUE") != 0 ||
           u8_eq(src, off, 4, ".nan") != 0 || u8_eq(src, off, 4, ".inf") != 0 {
            return 1
        }
    }
    if n == 5 {
        if u8_eq(src, off, 5, "false") != 0 || u8_eq(src, off, 5, "False") != 0 || u8_eq(src, off, 5, "FALSE") != 0 {
            return 1
        }
    }
    // Numbers starting with digit or '+': quote if Core Schema would parse as number
    if (c0 >= 48 && c0 <= 57) || c0 == 43 || c0 == 46 {
        return 1
    }

    mut i = 0
    while i < n {
        let c = src[off + i]
        if c < 32 { return 1 }
        if c == 35 && i > 0 && src[off + i - 1] == 32 { return 1 }
        if c == 58 && i + 1 < n && src[off + i + 1] <= 32 { return 1 }
        if is_flow != 0 && (c == 44 || c == 91 || c == 93 || c == 123 || c == 125) { return 1 }
        i += 1
    }
    return 0
}

fn yw_write_dquoted_span(mut w: YamlWriter, src: u8_buf, off: int, n: int) -> int {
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
            let wend = s + 8
            while s < wend {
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
                    } else {
                        if p + 6 > cap { w.meta[2] = 8; return 8 }
                        w.buf[p] = 92; w.buf[p + 1] = 117; w.buf[p + 2] = 48; w.buf[p + 3] = 48
                        w.buf[p + 4] = yaml_hex_char(c >> 4)
                        w.buf[p + 5] = yaml_hex_char(c & 15)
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
            } else {
                if p + 6 > cap { w.meta[2] = 8; return 8 }
                w.buf[p] = 92; w.buf[p + 1] = 117; w.buf[p + 2] = 48; w.buf[p + 3] = 48
                w.buf[p + 4] = yaml_hex_char(c >> 4)
                w.buf[p + 5] = yaml_hex_char(c & 15)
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

pub fn yw_str_bytes(mut w: YamlWriter, src: u8_buf, off: int, n: int) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let d = w.meta[1]
    let is_flow = d > 0 && w.modes[d - 1] >= 3
    if yaml_needs_quotes(src, off, n, is_flow, 0) == 0 {
        let p = w.meta[0]
        if p + n > w.cap { w.meta[2] = 8; return 8 }
        buf_copy(w.buf, p, src, off, n)
        w.meta[0] = p + n
        return yw_after_scalar(w)
    }
    let err = yw_write_dquoted_span(w, src, off, n)
    if err != 0 { return err }
    return yw_after_scalar(w)
}

pub fn yw_str(mut w: YamlWriter, s: str) -> int {
    if yw_before_val(w) == 0 { return w.meta[2] }
    let slen = len(s)
    if slen <= w.scratch_cap {
        let nw = u8_write_str(w.scratch, 0, s)
        let d = w.meta[1]
        let is_flow = d > 0 && w.modes[d - 1] >= 3
        if yaml_needs_quotes(w.scratch, 0, nw, is_flow, 0) == 0 {
            let p = w.meta[0]
            if p + nw > w.cap { w.meta[2] = 8; return 8 }
            buf_copy(w.buf, p, w.scratch, 0, nw)
            w.meta[0] = p + nw
            return yw_after_scalar(w)
        }
        let err = yw_write_dquoted_span(w, w.scratch, 0, nw)
        if err != 0 { return err }
        return yw_after_scalar(w)
    }
    mut tmp = u8_buf(slen)
    let nw = u8_write_str(tmp, 0, s)
    let err = yw_write_dquoted_span(w, tmp, 0, nw)
    if err != 0 { return err }
    return yw_after_scalar(w)
}

// Emits a literal block scalar (`|` or `|-`) for multiline string src[off..off+n].
pub fn yw_block_str(mut w: YamlWriter, src: u8_buf, off: int, n: int) -> int {
    let d = w.meta[1]
    if d > 0 && w.modes[d - 1] >= 3 {
        return yw_str_bytes(w, src, off, n)
    }
    if yw_before_val(w) == 0 { return w.meta[2] }
    mut child_ind = 2
    if d > 0 { child_ind = w.indents[d - 1] + 2 }

    let has_trail_nl = n > 0 && src[off + n - 1] == 10
    let p0 = w.meta[0]
    if p0 + 3 > w.cap { w.meta[2] = 8; return 8 }
    w.buf[p0] = 124 // '|'
    mut p = p0 + 1
    if has_trail_nl == 0 {
        w.buf[p] = 45 // '-' (strip)
        p += 1
    }
    w.buf[p] = 10
    w.meta[0] = p + 1

    mut i = 0
    mut end_n = n
    if has_trail_nl != 0 { end_n = n - 1 }
    while i <= end_n {
        mut nl = u8_find_byte(src, off + i, off + end_n, 10)
        if nl < 0 { nl = off + end_n }
        let line_len = nl - (off + i)
        if line_len > 0 {
            if yw_write_indent(w, child_ind) != 0 { return w.meta[2] }
            let pw = w.meta[0]
            if pw + line_len > w.cap { w.meta[2] = 8; return 8 }
            buf_copy(w.buf, pw, src, off + i, line_len)
            w.meta[0] = pw + line_len
        }
        let pn = w.meta[0]
        if pn >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[pn] = 10
        w.meta[0] = pn + 1
        i = (nl - off) + 1
        if line_len == 0 && i > end_n { break }
    }
    w.meta[4] = 0
    return 0
}

fn yw_before_key(mut w: YamlWriter) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let d = w.meta[1]
    if d <= 0 { w.meta[2] = 2; return 2 }
    let mode = w.modes[d - 1]
    if mode == 3 {
        // Flow map key
        if w.counts[d - 1] > 0 {
            let p = w.meta[0]
            if p + 2 > w.cap { w.meta[2] = 8; return 8 }
            w.buf[p] = 44; w.buf[p + 1] = 32
            w.meta[0] = p + 2
        }
        w.counts[d - 1] = w.counts[d - 1] + 1
        return 0
    }
    // Block map key
    if w.meta[4] != 0 {
        w.meta[4] = 0
    } else {
        if yw_write_indent(w, w.indents[d - 1]) != 0 { return w.meta[2] }
    }
    w.counts[d - 1] = w.counts[d - 1] + 1
    return 0
}

pub fn yw_key_raw(mut w: YamlWriter, key: str) -> int {
    let berr = yw_before_key(w)
    if berr != 0 { return berr }
    let klen = len(key)
    let p = w.meta[0]
    if p + klen + 2 > w.cap { w.meta[2] = 8; return 8 }
    let nw = u8_write_str(w.buf, p, key)
    w.buf[p + nw] = 58
    w.meta[0] = p + nw + 1
    w.meta[3] = 1
    return 0
}

pub fn yw_key_bytes(mut w: YamlWriter, src: u8_buf, off: int, n: int) -> int {
    let berr = yw_before_key(w)
    if berr != 0 { return berr }
    let d = w.meta[1]
    let is_flow = d > 0 && w.modes[d - 1] >= 3
    if yaml_needs_quotes(src, off, n, is_flow, 1) == 0 {
        let p = w.meta[0]
        if p + n + 1 > w.cap { w.meta[2] = 8; return 8 }
        buf_copy(w.buf, p, src, off, n)
        w.buf[p + n] = 58
        w.meta[0] = p + n + 1
    } else {
        let err = yw_write_dquoted_span(w, src, off, n)
        if err != 0 { return err }
        let p = w.meta[0]
        if p >= w.cap { w.meta[2] = 8; return 8 }
        w.buf[p] = 58
        w.meta[0] = p + 1
    }
    w.meta[3] = 1
    return 0
}

pub fn yw_key(mut w: YamlWriter, key: str) -> int {
    let klen = len(key)
    if klen <= w.scratch_cap {
        let nw = u8_write_str(w.scratch, 0, key)
        return yw_key_bytes(w, w.scratch, 0, nw)
    }
    mut tmp = u8_buf(klen)
    let nw = u8_write_str(tmp, 0, key)
    return yw_key_bytes(w, tmp, 0, nw)
}

// Serializes any YamlTape subtree iteratively into `w` (zero allocations).
pub fn yw_write_tape(mut w: YamlWriter, src: u8_buf, t: YamlTape, root_idx: int) -> int {
    if w.meta[2] != 0 { return w.meta[2] }
    let rk = t.kinds[root_idx]
    mut stop = root_idx + 1
    if rk == 8 || rk == 10 { stop = t.a[root_idx] + 1 }
    mut sdepth = 0
    mut i = root_idx

    while i < stop {
        let k = t.kinds[i]
        if k == 9 {
            let err = yw_end_map(w)
            if err != 0 { return err }
            sdepth -= 1
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 11 {
            let err = yw_end_seq(w)
            if err != 0 { return err }
            sdepth -= 1
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 && w.tape_ekeys[sdepth - 1] != 0 {
            if k == 6 {
                let err = yw_key_bytes(w, src, t.a[i], t.b[i])
                if err != 0 { return err }
            } else {
                let err = yw_key_bytes(w, t.scratch, t.a[i], t.b[i])
                if err != 0 { return err }
            }
            w.tape_ekeys[sdepth - 1] = 0
        } else if k == 8 {
            let err = yw_begin_map(w)
            if err != 0 { return err }
            w.tape_modes[sdepth] = 1
            w.tape_ekeys[sdepth] = 1
            sdepth += 1
        } else if k == 10 {
            let err = yw_begin_seq(w)
            if err != 0 { return err }
            w.tape_modes[sdepth] = 2
            w.tape_ekeys[sdepth] = 0
            sdepth += 1
        } else if k == 1 {
            let err = yw_null(w)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 2 {
            let err = yw_bool(w, 0)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 3 {
            let err = yw_bool(w, 1)
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 4 {
            let err = yw_i64(w, t.a[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 5 {
            let err = yw_f64(w, t.floats[t.a[i]])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 6 {
            let err = yw_str_bytes(w, src, t.a[i], t.b[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 7 {
            let err = yw_str_bytes(w, t.scratch, t.a[i], t.b[i])
            if err != 0 { return err }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        } else if k == 12 {
            // Alias node: recursively serialize resolved target scalar/subtree cleanly
            let targ = yaml_tape_resolve(t, i)
            let tk = t.kinds[targ]
            if tk == 8 || tk == 10 {
                let err = yw_write_tape(w, src, t, targ)
                if err != 0 { return err }
            } else if tk == 1 { yw_null(w) }
            else if tk == 2 { yw_bool(w, 0) }
            else if tk == 3 { yw_bool(w, 1) }
            else if tk == 4 { yw_i64(w, t.a[targ]) }
            else if tk == 5 { yw_f64(w, t.floats[t.a[targ]]) }
            else if tk == 6 { yw_str_bytes(w, src, t.a[targ], t.b[targ]) }
            else if tk == 7 { yw_str_bytes(w, t.scratch, t.a[targ], t.b[targ]) }
            if w.meta[2] != 0 { return w.meta[2] }
            if sdepth > 0 && w.tape_modes[sdepth - 1] == 1 { w.tape_ekeys[sdepth - 1] = 1 }
        }
        i += 1
    }
    return w.meta[2]
}

// ---------------------------------------------------------------------------
// 4. Async & Parallel Zero-Allocation Multi-Document YAML Streaming Engine
// ---------------------------------------------------------------------------

struct YamlRing4 {
    s0: Mutex<u8_buf>,
    s1: Mutex<u8_buf>,
    s2: Mutex<u8_buf>,
    s3: Mutex<u8_buf>,
    slot_cap: int,
    total_len: int,
    chunk_size: int
}

pub fn yaml_ring4_new(slot_cap: int) -> YamlRing4 {
    mut b0 = u8_buf(slot_cap)
    mut b1 = u8_buf(slot_cap)
    mut b2 = u8_buf(slot_cap)
    mut b3 = u8_buf(slot_cap)
    return YamlRing4 {
        s0: mutex(b0), s1: mutex(b1), s2: mutex(b2), s3: mutex(b3),
        slot_cap: slot_cap, total_len: 0, chunk_size: slot_cap
    }
}

pub fn yaml_ring4_new_stream(slot_cap: int, total_len: int, chunk_size: int) -> YamlRing4 {
    mut b0 = u8_buf(slot_cap)
    mut b1 = u8_buf(slot_cap)
    mut b2 = u8_buf(slot_cap)
    mut b3 = u8_buf(slot_cap)
    return YamlRing4 {
        s0: mutex(b0), s1: mutex(b1), s2: mutex(b2), s3: mutex(b3),
        slot_cap: slot_cap, total_len: total_len, chunk_size: chunk_size
    }
}

pub fn yaml_ring4_init_free(free_ch) -> int {
    free_ch.send(0)
    free_ch.send(1)
    free_ch.send(2)
    free_ch.send(3)
    return 0
}

pub fn yaml_ring4_pack(slot: int, n: int) -> int {
    return (slot << 32) + (n & 4294967295)
}

pub fn yaml_ring4_slot(msg: int) -> int { return msg >> 32 }
pub fn yaml_ring4_len(msg: int) -> int { return msg & 4294967295 }

pub fn yaml_ring4_write_chunk(ring: YamlRing4, slot: int, src: u8_buf, src_off: int, n: int) -> int {
    if n > ring.slot_cap { return -8 }
    if slot == 0 { return ring.s0.lock(b => buf_copy(b, 0, src, src_off, n)) }
    if slot == 1 { return ring.s1.lock(b => buf_copy(b, 0, src, src_off, n)) }
    if slot == 2 { return ring.s2.lock(b => buf_copy(b, 0, src, src_off, n)) }
    return ring.s3.lock(b => buf_copy(b, 0, src, src_off, n))
}

// Incremental cross-chunk multi-document YAML stream parser with carry stitching
// and zero-copy parsing on complete in-chunk documents.
struct YamlDocStream {
    carry: u8_buf,
    // meta[0]=carry_len, meta[1]=docs_ok, meta[2]=bytes_ok, meta[3]=err, meta[4]=cur_line_start
    meta: i64_buf,
    tape: YamlTape,
    max_doc: int
}

pub fn yaml_doc_stream_new(max_doc_bytes: int, node_cap: int, scratch_cap: int) -> YamlDocStream {
    return YamlDocStream {
        carry: u8_buf(max_doc_bytes),
        meta: i64_buf(8),
        tape: yaml_tape_new(node_cap, 32, scratch_cap, 64),
        max_doc: max_doc_bytes
    }
}

fn yaml_parse_all_docs_in(src: u8_buf, start: int, end: int, mut tape: YamlTape, mut meta: i64_buf) -> int {
    mut p = start
    while p < end {
        let rc = yaml_parse_next_doc(src, p, end, tape)
        if rc == -1 { break }
        if rc != 0 { meta[3] = rc; return rc }
        meta[1] = meta[1] + 1
        meta[2] = meta[2] + (yaml_tape_next_pos(tape) - p)
        p = yaml_tape_next_pos(tape)
    }
    return 0
}

// Appends/stitches lines from chunk[0..n] cleanly, handling arbitrary split points (even inside `---`!),
// and immediately parses completed documents without per-doc or per-chunk allocations.
pub fn yaml_doc_stream_feed_chunk(mut st: YamlDocStream, chunk: u8_buf, n: int) -> int {
    if st.meta[3] != 0 { return st.meta[3] }
    mut p = 0

    // Fast path when carry is empty: find last line-start `---` inside chunk, parse preceding docs zero-copy!
    if st.meta[0] == 0 && n >= 128 {
        mut cut = -1
        mut s = 0
        while s + 3 <= n {
            let hit = yaml_find_doc_sep(chunk, s, n)
            if hit < 0 { break }
            cut = hit
            s = hit + 3
        }
        if cut > 0 {
            let err = yaml_parse_all_docs_in(chunk, 0, cut, st.tape, st.meta)
            if err != 0 { return err }
            let rem = n - cut
            if rem > st.max_doc { st.meta[3] = 8; return 8 }
            buf_copy(st.carry, 0, chunk, cut, rem)
            st.meta[0] = rem
            // Point cur_line_start to last incomplete line in carry
            mut r = rem - 1
            while r >= 0 && st.carry[r] != 10 { r -= 1 }
            st.meta[4] = r + 1
            return 0
        }
    }

    // Line-by-line carry stitching (handles tiny chunks & split `---` / `...` seamlessly)
    while p < n {
        let nl = u8_find_byte(chunk, p, n, 10)
        if nl < 0 {
            let rem = n - p
            let cl = st.meta[0]
            if cl + rem > st.max_doc { st.meta[3] = 8; return 8 }
            buf_copy(st.carry, cl, chunk, p, rem)
            st.meta[0] = cl + rem
            return 0
        }
        let line_piece = (nl - p) + 1
        let cl = st.meta[0]
        if cl + line_piece > st.max_doc { st.meta[3] = 8; return 8 }
        buf_copy(st.carry, cl, chunk, p, line_piece)
        let new_cl = cl + line_piece
        st.meta[0] = new_cl

        let ls = st.meta[4]
        let is_sep = yaml_is_doc_start_at(st.carry, ls, new_cl)
        if is_sep != 0 && ls > 0 {
            // Document boundary reached at `ls`: parse st.carry[0..ls]!
            let err = yaml_parse_all_docs_in(st.carry, 0, ls, st.tape, st.meta)
            if err != 0 { return err }
            // Shift remaining `---...\n` line (length new_cl - ls) to carry[0..]
            let tail_len = new_cl - ls
            buf_copy(st.carry, 0, st.carry, ls, tail_len)
            st.meta[0] = tail_len
            st.meta[4] = tail_len
        } else {
            st.meta[4] = new_cl
        }
        p = nl + 1
    }
    return 0
}

pub fn yaml_doc_stream_finish(mut st: YamlDocStream) -> int {
    if st.meta[3] != 0 { return st.meta[3] }
    let cl = st.meta[0]
    if cl > 0 {
        st.meta[0] = 0
        st.meta[4] = 0
        return yaml_parse_all_docs_in(st.carry, 0, cl, st.tape, st.meta)
    }
    return 0
}

pub fn yaml_doc_stream_docs(st: YamlDocStream) -> int { return st.meta[1] }
pub fn yaml_doc_stream_bytes(st: YamlDocStream) -> int { return st.meta[2] }
pub fn yaml_doc_stream_err(st: YamlDocStream) -> int { return st.meta[3] }

// Async producer (4 args max)
pub fn yaml_async_doc_producer(work_ch, free_ch, ring: YamlRing4, src: u8_buf) -> int {
    mut off = 0
    mut chunks = 0
    let total_len = ring.total_len
    let chunk_size = ring.chunk_size
    while off < total_len {
        mut n = chunk_size
        if off + n > total_len { n = total_len - off }
        if n > ring.slot_cap { n = ring.slot_cap }
        let slot = free_ch.recv()
        yaml_ring4_write_chunk(ring, slot, src, off, n)
        work_ch.send(yaml_ring4_pack(slot, n))
        off += n
        chunks += 1
    }
    work_ch.send(-1)
    return chunks
}

fn yaml_consume_slot(mut st: YamlDocStream, ring: YamlRing4, slot: int, n: int) -> int {
    if slot == 0 { return ring.s0.lock(b => yaml_doc_stream_feed_chunk(st, b, n)) }
    if slot == 1 { return ring.s1.lock(b => yaml_doc_stream_feed_chunk(st, b, n)) }
    if slot == 2 { return ring.s2.lock(b => yaml_doc_stream_feed_chunk(st, b, n)) }
    return ring.s3.lock(b => yaml_doc_stream_feed_chunk(st, b, n))
}

// Async consumer (4 args max)
pub fn yaml_async_doc_consumer(work_ch, free_ch, ring: YamlRing4, sizes_packed: int) -> int {
    let max_doc = sizes_packed >> 32
    let scratch_cap = sizes_packed & 4294967295
    mut st = yaml_doc_stream_new(max_doc, 256, scratch_cap)
    mut failed = 0
    while 1 {
        let msg = work_ch.recv()
        if msg < 0 { break }
        let slot = yaml_ring4_slot(msg)
        let n = yaml_ring4_len(msg)
        if failed == 0 {
            let err = yaml_consume_slot(st, ring, slot, n)
            if err != 0 { failed = err }
        }
        free_ch.send(slot)
    }
    if failed != 0 { return 0 - failed }
    let ferr = yaml_doc_stream_finish(st)
    if ferr != 0 { return 0 - ferr }
    return yaml_doc_stream_docs(st)
}

pub fn yaml_async_stream_docs(
    src: u8_buf,
    total_len: int,
    chunk_size: int,
    max_doc_bytes: int
) -> int {
    let ring = yaml_ring4_new_stream(chunk_size, total_len, chunk_size)
    let work_ch = chan(8)
    let free_ch = chan(8)
    yaml_ring4_init_free(free_ch)

    let sizes = (max_doc_bytes << 32) + (max_doc_bytes & 4294967295)
    let prod = spawn yaml_async_doc_producer(work_ch, free_ch, ring, src)
    let cons = spawn yaml_async_doc_consumer(work_ch, free_ch, ring, sizes)

    let _c = await prod
    let docs = await cons
    work_ch.close()
    free_ch.close()
    return docs
}

// Zero-alloc batch multi-doc YAML writer directly into locked slot buffer.
fn yaml_serialize_batch_into(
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
        // "---\nid: "
        b[p] = 45; b[p + 1] = 45; b[p + 2] = 45; b[p + 3] = 10
        u8_write_str(b, p + 4, "id: ")
        p += 8
        p += u8_write_int(b, p, id)
        // "\nok: "
        b[p] = 10; u8_write_str(b, p + 1, "ok: "); p += 5
        if (id & 1) != 0 {
            u8_put_le(b, p, 4, 1702195828)
            p += 4
        } else {
            u8_put_le(b, p, 4, 1936482662)
            b[p + 4] = 101
            p += 5
        }
        // "\nscore: "
        b[p] = 10; u8_write_str(b, p + 1, "score: "); p += 8
        p = yaml_write_f64_into(b, p, slot_cap, float(id % 1000) * 0.25)
        if p < 0 { return p }
        if p + 32 > slot_cap { return -8 }
        // "\nregion: eu-central-1\n"
        b[p] = 10
        let rlen = u8_write_str(b, p + 1, "region: eu-central-1")
        p += 1 + rlen
        b[p] = 10
        p += 1
        i += 1
    }
    return p
}

fn yaml_fill_writer_slot(ring: YamlRing4, slot: int, start_id: int, batch_count: int) -> int {
    let scap = ring.slot_cap
    if slot == 0 { return ring.s0.lock(b => yaml_serialize_batch_into(b, scap, start_id, batch_count)) }
    if slot == 1 { return ring.s1.lock(b => yaml_serialize_batch_into(b, scap, start_id, batch_count)) }
    if slot == 2 { return ring.s2.lock(b => yaml_serialize_batch_into(b, scap, start_id, batch_count)) }
    return ring.s3.lock(b => yaml_serialize_batch_into(b, scap, start_id, batch_count))
}

pub fn yaml_async_writer_producer(work_ch, free_ch, ring: YamlRing4, counts_packed: int) -> int {
    let total_docs = counts_packed >> 32
    let batch_size = counts_packed & 4294967295
    mut id = 0
    mut total_bytes = 0
    while id < total_docs {
        mut n = batch_size
        if id + n > total_docs { n = total_docs - id }
        let slot = free_ch.recv()
        let written = yaml_fill_writer_slot(ring, slot, id, n)
        if written < 0 { work_ch.send(-1); return written }
        total_bytes += written
        work_ch.send(yaml_ring4_pack(slot, written))
        id += n
    }
    work_ch.send(-1)
    return total_bytes
}

fn yaml_sink_read_slot(ring: YamlRing4, slot: int, n: int) -> int {
    if slot == 0 { return ring.s0.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    if slot == 1 { return ring.s1.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    if slot == 2 { return ring.s2.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n }) }
    return ring.s3.lock(b => { let _c = u8_crc32c(b, 0, n, 0); n })
}

pub fn yaml_async_sink_consumer(work_ch, free_ch, ring: YamlRing4) -> int {
    mut tot = 0
    while 1 {
        let msg = work_ch.recv()
        if msg < 0 { break }
        let slot = yaml_ring4_slot(msg)
        let n = yaml_ring4_len(msg)
        tot += yaml_sink_read_slot(ring, slot, n)
        free_ch.send(slot)
    }
    return tot
}

pub fn yaml_async_serialize_docs(total_docs: int, batch_size: int, slot_cap: int) -> int {
    let ring = yaml_ring4_new(slot_cap)
    let work_ch = chan(8)
    let free_ch = chan(8)
    yaml_ring4_init_free(free_ch)

    let counts = (total_docs << 32) + (batch_size & 4294967295)
    let prod = spawn yaml_async_writer_producer(work_ch, free_ch, ring, counts)
    let cons = spawn yaml_async_sink_consumer(work_ch, free_ch, ring)

    let pw = await prod
    let cb = await cons
    work_ch.close()
    free_ch.close()
    if pw < 0 { return pw }
    if pw != cb { return -9 }
    return cb
}

pub fn yaml_doc_range_worker(src: u8_buf, start: int, end: int, scratch_cap: int) -> int {
    mut t = yaml_tape_new(256, 32, scratch_cap, 64)
    mut p = start
    mut count = 0
    while p < end {
        let rc = yaml_parse_next_doc(src, p, end, t)
        if rc == -1 { break }
        if rc != 0 { return 0 - rc }
        count += 1
        p = yaml_tape_next_pos(t)
    }
    return count
}

pub fn yaml_par_parse_docs(src: u8_buf, total_len: int, scratch_cap: int) -> int {
    if total_len <= 0 { return 0 }
    if total_len < 1024 {
        return yaml_doc_range_worker(src, 0, total_len, scratch_cap)
    }
    let q1 = total_len / 4
    let q2 = total_len / 2
    let q3 = (total_len * 3) / 4

    mut c1 = yaml_find_doc_sep(src, q1, total_len)
    if c1 < 0 { c1 = total_len }
    mut c2 = yaml_find_doc_sep(src, q2, total_len)
    if c2 < 0 { c2 = total_len }
    if c2 < c1 { c2 = c1 }
    mut c3 = yaml_find_doc_sep(src, q3, total_len)
    if c3 < 0 { c3 = total_len }
    if c3 < c2 { c3 = c2 }

    let t0 = spawn yaml_doc_range_worker(src, 0, c1, scratch_cap)
    let t1 = spawn yaml_doc_range_worker(src, c1, c2, scratch_cap)
    let t2 = spawn yaml_doc_range_worker(src, c2, c3, scratch_cap)
    let t3 = spawn yaml_doc_range_worker(src, c3, total_len, scratch_cap)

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

struct YamlTapeSpec {
    node_cap: int,
    float_cap: int,
    scratch_cap: int,
    max_depth: int
}

pub fn yaml_tape_spec(node_cap: int, float_cap: int, scratch_cap: int, max_depth: int) -> YamlTapeSpec {
    return YamlTapeSpec {
        node_cap: node_cap,
        float_cap: float_cap,
        scratch_cap: scratch_cap,
        max_depth: max_depth
    }
}

pub fn yaml_span_pack(start: int, end: int) -> int {
    return (start << 32) + (end & 4294967295)
}

pub fn yaml_parse_tape_range(src: u8_buf, span_packed: int, spec: YamlTapeSpec) -> YamlTape {
    let start = span_packed >> 32
    let end = span_packed & 4294967295
    mut t = yaml_tape_new(spec.node_cap, spec.float_cap, spec.scratch_cap, spec.max_depth)
    yaml_parse_tape(src, start, end, t)
    return t
}

// ---------------------------------------------------------------------------
// 5. Compile-Time Codegen (`derive_yaml!`) via Rush `comptime` Reflection
// ---------------------------------------------------------------------------

pub fn yr_enter_block_child(src: u8_buf, mut r: YamlReader, parent_indent: int) -> int {
    let end = r.pos[1]
    let p = yaml_skip_spaces(src, r.pos[0], end)
    // Inline empty flow map `{}` or seq `[]`
    if p + 1 < end && ((src[p] == 123 && src[p + 1] == 125) || (src[p] == 91 && src[p + 1] == 93)) {
        r.pos[0] = yaml_after_eol(src, p + 2, end)
        return -1
    }
    let ls = yaml_after_eol(src, p, end)
    let lerr = yaml_next_content_line(src, ls, end, r.tmp)
    if lerr != 0 { r.pos[2] = lerr; return -1 }
    r.pos[0] = r.tmp[0]
    let mk = r.tmp[3]
    let ind = r.tmp[2]
    let np = r.tmp[1]
    if mk == 0 && (ind > parent_indent || (ind == parent_indent && yaml_is_seq_dash(src, np, end) != 0)) {
        return ind
    }
    return -1
}

pub fn yaml_default_int() -> int { return 0 }
pub fn yaml_default_float() -> float { return 0.0 }
pub fn yaml_default_f64() -> float { return 0.0 }
pub fn yaml_default_bool() -> bool { return false }
pub fn yaml_default_str() -> str { return "" }
pub fn yaml_default_i64_buf() -> i64_buf { return i64_buf(0) }
pub fn yaml_default_f64_buf() -> f64_buf { return f64_buf(0) }

pub fn yaml_write_field_int(mut w: YamlWriter, v: int) -> int { return yw_i64(w, v) }
pub fn yaml_write_field_float(mut w: YamlWriter, v: float) -> int { return yw_f64(w, v) }
pub fn yaml_write_field_f64(mut w: YamlWriter, v: float) -> int { return yw_f64(w, v) }

pub fn yaml_write_field_bool(mut w: YamlWriter, v: bool) -> int {
    if v { return yw_bool(w, 1) }
    return yw_bool(w, 0)
}

pub fn yaml_write_field_str(mut w: YamlWriter, v: str) -> int { return yw_str(w, v) }

pub fn yaml_write_field_i64_buf(mut w: YamlWriter, v: i64_buf) -> int {
    let n = len(v)
    let err = yw_begin_seq(w)
    if err != 0 { return err }
    mut i = 0
    while i < n {
        let e = yw_i64(w, v[i])
        if e != 0 { return e }
        i += 1
    }
    return yw_end_seq(w)
}

pub fn yaml_write_field_f64_buf(mut w: YamlWriter, v: f64_buf) -> int {
    let n = len(v)
    let err = yw_begin_seq(w)
    if err != 0 { return err }
    mut i = 0
    while i < n {
        let e = yw_f64(w, v[i])
        if e != 0 { return e }
        i += 1
    }
    return yw_end_seq(w)
}

pub fn yaml_read_field_int(src: u8_buf, mut r: YamlReader, _base_ind: int) -> int {
    return yr_i64(src, r)
}

pub fn yaml_read_field_float(src: u8_buf, mut r: YamlReader, _base_ind: int) -> float {
    return yr_f64(src, r)
}

pub fn yaml_read_field_f64(src: u8_buf, mut r: YamlReader, _base_ind: int) -> float {
    return yr_f64(src, r)
}

pub fn yaml_read_field_bool(src: u8_buf, mut r: YamlReader, _base_ind: int) -> bool {
    if yr_bool(src, r) != 0 { return true }
    return false
}

pub fn yaml_read_field_str(src: u8_buf, mut r: YamlReader, _base_ind: int) -> str {
    if yr_str(src, r) == 0 { return "" }
    if r.pos[5] != 0 { return str_from_u8(r.scratch, r.pos[3], r.pos[4]) }
    return str_from_u8(src, r.pos[3], r.pos[4])
}

pub fn yaml_read_field_i64_buf(src: u8_buf, mut r: YamlReader, base_ind: int) -> i64_buf {
    let end = r.pos[1]
    let p0 = yaml_skip_spaces(src, r.pos[0], end)
    mut cap = 32
    mut tmp = i64_buf(cap)
    mut count = 0

    if p0 < end && src[p0] == 91 {
        // Inline flow sequence `[1, 2, 3]`
        mut p = yaml_flow_skip_ws(src, p0 + 1, end)
        while p < end && src[p] != 93 {
            let pe = yaml_scan_plain_end(src, p, end, 0, 1)
            let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
            if k != 4 { r.pos[2] = 9; return i64_buf(0) }
            if count >= cap {
                let nc = cap * 2
                mut grown = i64_buf(nc)
                buf_copy(grown, 0, tmp, 0, count)
                tmp = grown; cap = nc
            }
            tmp[count] = r.tmp[1]
            count += 1
            p = yaml_flow_skip_ws(src, pe, end)
            if p < end && src[p] == 44 { p = yaml_flow_skip_ws(src, p + 1, end) }
            else { break }
        }
        if p >= end || src[p] != 93 { r.pos[2] = 2; return i64_buf(0) }
        r.pos[0] = yaml_after_eol(src, p + 1, end)
    } else {
        let seq_ind = yr_enter_block_child(src, r, base_ind)
        if seq_ind >= 0 {
            while 1 {
                let st = yr_next_seq_item(src, r, seq_ind)
                if st <= 0 { break }
                let val = yr_i64(src, r)
                if yr_err(r) != 0 { return i64_buf(0) }
                if count >= cap {
                    let nc = cap * 2
                    mut grown = i64_buf(nc)
                    buf_copy(grown, 0, tmp, 0, count)
                    tmp = grown; cap = nc
                }
                tmp[count] = val
                count += 1
            }
        }
    }
    mut exact = i64_buf(count)
    if count > 0 { buf_copy(exact, 0, tmp, 0, count) }
    return exact
}

pub fn yaml_read_field_f64_buf(src: u8_buf, mut r: YamlReader, base_ind: int) -> f64_buf {
    let end = r.pos[1]
    let p0 = yaml_skip_spaces(src, r.pos[0], end)
    mut cap = 32
    mut tmp = f64_buf(cap)
    mut count = 0

    if p0 < end && src[p0] == 91 {
        mut p = yaml_flow_skip_ws(src, p0 + 1, end)
        while p < end && src[p] != 93 {
            let pe = yaml_scan_plain_end(src, p, end, 0, 1)
            let k = yaml_classify_plain(src, p, pe, r.tmp, r.fval)
            if k != 4 && k != 5 { r.pos[2] = 9; return f64_buf(0) }
            if count >= cap {
                let nc = cap * 2
                mut grown = f64_buf(nc)
                buf_copy(grown, 0, tmp, 0, count)
                tmp = grown; cap = nc
            }
            tmp[count] = r.fval[0]
            count += 1
            p = yaml_flow_skip_ws(src, pe, end)
            if p < end && src[p] == 44 { p = yaml_flow_skip_ws(src, p + 1, end) }
            else { break }
        }
        if p >= end || src[p] != 93 { r.pos[2] = 2; return f64_buf(0) }
        r.pos[0] = yaml_after_eol(src, p + 1, end)
    } else {
        let seq_ind = yr_enter_block_child(src, r, base_ind)
        if seq_ind >= 0 {
            while 1 {
                let st = yr_next_seq_item(src, r, seq_ind)
                if st <= 0 { break }
                let val = yr_f64(src, r)
                if yr_err(r) != 0 { return f64_buf(0) }
                if count >= cap {
                    let nc = cap * 2
                    mut grown = f64_buf(nc)
                    buf_copy(grown, 0, tmp, 0, count)
                    tmp = grown; cap = nc
                }
                tmp[count] = val
                count += 1
            }
        }
    }
    mut exact = f64_buf(count)
    if count > 0 { buf_copy(exact, 0, tmp, 0, count) }
    return exact
}

pub fn yaml_tape_field_int(src: u8_buf, t: YamlTape, idx0: int) -> int {
    let idx = yaml_tape_resolve(t, idx0)
    if idx < 0 { return 0 }
    return yaml_tape_i64(t, idx)
}

pub fn yaml_tape_field_float(src: u8_buf, t: YamlTape, idx0: int) -> float {
    if idx0 < 0 { return 0.0 }
    return yaml_tape_f64(t, idx0)
}

pub fn yaml_tape_field_f64(src: u8_buf, t: YamlTape, idx0: int) -> float {
    if idx0 < 0 { return 0.0 }
    return yaml_tape_f64(t, idx0)
}

pub fn yaml_tape_field_bool(src: u8_buf, t: YamlTape, idx0: int) -> bool {
    if idx0 >= 0 && yaml_tape_bool(t, idx0) != 0 { return true }
    return false
}

pub fn yaml_tape_field_str(src: u8_buf, t: YamlTape, idx0: int) -> str {
    let idx = yaml_tape_resolve(t, idx0)
    if idx < 0 { return "" }
    let k = t.kinds[idx]
    if k == 6 { return str_from_u8(src, t.a[idx], t.b[idx]) }
    if k == 7 { return str_from_u8(t.scratch, t.a[idx], t.b[idx]) }
    return ""
}

pub fn yaml_tape_field_i64_buf(src: u8_buf, t: YamlTape, seq_idx0: int) -> i64_buf {
    let seq_idx = yaml_tape_resolve(t, seq_idx0)
    if seq_idx < 0 || t.kinds[seq_idx] != 10 { return i64_buf(0) }
    let cnt = t.b[seq_idx]
    mut out = i64_buf(cnt)
    let end_idx = t.a[seq_idx]
    mut cur = seq_idx + 1
    mut n = 0
    while cur < end_idx && n < cnt {
        out[n] = yaml_tape_i64(t, yaml_tape_resolve(t, cur))
        cur = yaml_tape_next(t, cur)
        n += 1
    }
    return out
}

pub fn yaml_tape_field_f64_buf(src: u8_buf, t: YamlTape, seq_idx0: int) -> f64_buf {
    let seq_idx = yaml_tape_resolve(t, seq_idx0)
    if seq_idx < 0 || t.kinds[seq_idx] != 10 { return f64_buf(0) }
    let cnt = t.b[seq_idx]
    mut out = f64_buf(cnt)
    let end_idx = t.a[seq_idx]
    mut cur = seq_idx + 1
    mut n = 0
    while cur < end_idx && n < cnt {
        out[n] = yaml_tape_f64(t, cur)
        cur = yaml_tape_next(t, cur)
        n += 1
    }
    return out
}

comptime fn derive_yaml(T) {
    pub fn yaml_default_${T}() -> $T {
        return $T {
            comptime for f in @fields(T) {
                ${f.name}: yaml_default_${f.type}(),
            }
        }
    }

    pub fn ${T}_to_yaml(mut w: YamlWriter, v: $T) -> int {
        let e0 = yw_begin_map(w)
        if e0 != 0 { return e0 }
        comptime for f in @fields(T) {
            yw_key_raw(w, "${f.name}")
            yaml_write_field_${f.type}(w, v.${f.name})
        }
        return yw_end_map(w)
    }

    pub fn ${T}_to_yaml_doc(mut w: YamlWriter, v: $T) -> int {
        let ed = yw_doc_start(w)
        if ed != 0 { return ed }
        return ${T}_to_yaml(w, v)
    }

    pub fn ${T}_from_yaml_into(src: u8_buf, mut r: YamlReader, base_indent: int, mut out: $T) -> int {
        while 1 {
            let kst = yr_next_map_key(src, r, base_indent)
            if kst < 0 { return yr_err(r) }
            if kst == 0 { break }
            let klen = yr_last_str_len(r)
            mut matched = 0
            comptime for f in @fields(T) {
                if matched == 0 && klen == len("${f.name}") && yr_key_eq(src, r, "${f.name}") != 0 {
                    out.${f.name} = yaml_read_field_${f.type}(src, r, base_indent)
                    matched = 1
                }
            }
            if matched == 0 {
                if yr_skip_value(src, r, base_indent) == 0 { return yr_err(r) }
            }
            if yr_err(r) != 0 { return yr_err(r) }
        }
        return 0
    }

    pub fn ${T}_from_yaml_tape(src: u8_buf, t: YamlTape, map_idx0: int, mut out: $T) -> int {
        let map_idx = yaml_tape_resolve(t, map_idx0)
        if map_idx < 0 || yaml_tape_kind(t, map_idx) != 8 { return 9 }
        comptime for f in @fields(T) {
            let fi = yaml_tape_map_get(src, t, map_idx, "${f.name}")
            if fi >= 0 {
                out.${f.name} = yaml_tape_field_${f.type}(src, t, fi)
            }
        }
        return 0
    }

    pub fn yaml_write_field_${T}(mut w: YamlWriter, v: $T) -> int {
        return ${T}_to_yaml(w, v)
    }

    pub fn yaml_read_field_${T}(src: u8_buf, mut r: YamlReader, base_ind: int) -> $T {
        mut res = yaml_default_${T}()
        let child_ind = yr_enter_block_child(src, r, base_ind)
        if child_ind >= 0 {
            ${T}_from_yaml_into(src, r, child_ind, res)
        }
        return res
    }

    pub fn yaml_tape_field_${T}(src: u8_buf, t: YamlTape, idx0: int) -> $T {
        mut res = yaml_default_${T}()
        ${T}_from_yaml_tape(src, t, idx0, res)
        return res
    }
}
