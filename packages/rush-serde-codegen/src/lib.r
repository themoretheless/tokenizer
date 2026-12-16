// rush_serde_codegen — Pure-Rush AOT Code Generator for Zero-Allocation JSON & YAML Codecs
//
// Parses Rush `struct Name { field: Type, ... }` schemas (no 32-struct comptime limit!)
// and emits specialized, length-dispatched Rush 0.1.0 source code targeting `rush_json` & `rush_yaml`:
//   - `${T}_default() -> ${T}`
//   - JSON:  `${T}_to_json`, `${T}_to_ndjson`, `${T}_from_json_mask`, `${T}_from_json_into`, `${T}_from_json_tape`
//   - YAML:  `${T}_to_yaml`, `${T}_to_yaml_doc`, `${T}_from_yaml_mask`, `${T}_from_yaml_into`, `${T}_from_yaml_tape`
//   - Cross: `${T}_json_to_yaml`, `${T}_yaml_to_json`

pub fn cg_ok() -> int { return 0 }
pub fn cg_err_syntax() -> int { return 2 }
pub fn cg_err_type() -> int { return 3 }
pub fn cg_err_cap() -> int { return 8 }

pub fn cg_flag_json() -> int { return 1 }
pub fn cg_flag_yaml() -> int { return 2 }
pub fn cg_flag_cross() -> int { return 4 }
pub fn cg_flag_all() -> int { return 7 }

pub fn cg_ty_int() -> int { return 1 }
pub fn cg_ty_float() -> int { return 2 }
pub fn cg_ty_f64() -> int { return 3 }
pub fn cg_ty_bool() -> int { return 4 }
pub fn cg_ty_str() -> int { return 5 }
pub fn cg_ty_i64_buf() -> int { return 6 }
pub fn cg_ty_f64_buf() -> int { return 7 }
pub fn cg_ty_struct() -> int { return 8 }

struct CodegenSchema {
    s_name_off: i64_buf,
    s_name_len: i64_buf,
    s_fstart: i64_buf,
    s_fcount: i64_buf,
    f_name_off: i64_buf,
    f_name_len: i64_buf,
    f_type_off: i64_buf,
    f_type_len: i64_buf,
    f_kind: i64_buf,
    f_nested_s: i64_buf,
    // meta[0]=n_structs, meta[1]=n_fields, meta[2]=err, meta[3]=err_pos
    meta: i64_buf,
    max_structs: int,
    max_fields: int
}

pub fn cg_schema_new(max_structs: int, max_fields: int) -> CodegenSchema {
    return CodegenSchema {
        s_name_off: i64_buf(max_structs),
        s_name_len: i64_buf(max_structs),
        s_fstart: i64_buf(max_structs),
        s_fcount: i64_buf(max_structs),
        f_name_off: i64_buf(max_fields),
        f_name_len: i64_buf(max_fields),
        f_type_off: i64_buf(max_fields),
        f_type_len: i64_buf(max_fields),
        f_kind: i64_buf(max_fields),
        f_nested_s: i64_buf(max_fields),
        meta: i64_buf(8),
        max_structs: max_structs,
        max_fields: max_fields
    }
}

pub fn cg_schema_reset(mut sc: CodegenSchema) -> int {
    sc.meta[0] = 0
    sc.meta[1] = 0
    sc.meta[2] = 0
    sc.meta[3] = 0
    return 0
}

pub fn cg_schema_structs(sc: CodegenSchema) -> int { return sc.meta[0] }
pub fn cg_schema_fields(sc: CodegenSchema) -> int { return sc.meta[1] }
pub fn cg_schema_err(sc: CodegenSchema) -> int { return sc.meta[2] }
pub fn cg_schema_err_pos(sc: CodegenSchema) -> int { return sc.meta[3] }

fn cg_is_ident_ch(c: int) -> int {
    if c == 95 { return 1 }
    if c >= 48 && c <= 57 { return 1 }
    if c >= 65 && c <= 90 { return 1 }
    if c >= 97 && c <= 122 { return 1 }
    return 0
}

fn cg_skip_ws_and_comments(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end {
        let c = src[p]
        if c == 32 || c == 9 || c == 10 || c == 13 {
            p += 1
        } else if c == 47 && p + 1 < end && src[p + 1] == 47 {
            let nl = u8_find_byte(src, p + 2, end, 10)
            if nl < 0 { return end }
            p = nl + 1
        } else {
            return p
        }
    }
    return p
}

fn cg_scan_ident(src: u8_buf, p0: int, end: int) -> int {
    mut p = p0
    while p < end && cg_is_ident_ch(src[p]) != 0 {
        p += 1
    }
    return p
}

fn cg_slice_eq(a: u8_buf, aoff: int, alen: int, b: u8_buf, boff: int, blen: int) -> int {
    if alen != blen { return 0 }
    mut i = 0
    while i < alen {
        if a[aoff + i] != b[boff + i] { return 0 }
        i += 1
    }
    return 1
}

fn cg_lookup_struct(sc: CodegenSchema, src: u8_buf, off: int, slen: int) -> int {
    let n = sc.meta[0]
    mut i = 0
    while i < n {
        if cg_slice_eq(src, sc.s_name_off[i], sc.s_name_len[i], src, off, slen) != 0 {
            return i
        }
        i += 1
    }
    return -1
}

fn cg_classify_type(src: u8_buf, off: int, tlen: int, sc: CodegenSchema, mut out_nested: i64_buf) -> int {
    out_nested[0] = -1
    if u8_eq(src, off, tlen, "int") != 0 { return 1 }
    if u8_eq(src, off, tlen, "float") != 0 { return 2 }
    if u8_eq(src, off, tlen, "f64") != 0 { return 3 }
    if u8_eq(src, off, tlen, "bool") != 0 { return 4 }
    if u8_eq(src, off, tlen, "str") != 0 { return 5 }
    if u8_eq(src, off, tlen, "i64_buf") != 0 { return 6 }
    if u8_eq(src, off, tlen, "f64_buf") != 0 { return 7 }
    let si = cg_lookup_struct(sc, src, off, tlen)
    if si >= 0 {
        out_nested[0] = si
        return 8
    }
    return -1
}

// Parses all `struct Name { ... }` declarations from src[start..end] into `sc`.
// Ignores non-struct lines/functions before/after structs. Returns 0 or error code > 0.
pub fn cg_parse_structs(src: u8_buf, start: int, end: int, mut sc: CodegenSchema) -> int {
    cg_schema_reset(sc)
    mut nested_out = i64_buf(2)
    mut p = start

    while p < end {
        p = cg_skip_ws_and_comments(src, p, end)
        if p >= end { break }
        if p + 6 <= end && u8_eq(src, p, 6, "struct") != 0 && (p + 6 == end || cg_is_ident_ch(src[p + 6]) == 0) {
            p = cg_skip_ws_and_comments(src, p + 6, end)
            let name_start = p
            let name_end = cg_scan_ident(src, p, end)
            if name_end <= name_start { sc.meta[2] = 2; sc.meta[3] = p; return 2 }
            p = cg_skip_ws_and_comments(src, name_end, end)
            // Skip generic `<...>` declarations if user put non-struct or unsupported generic template
            if p < end && src[p] == 60 {
                let close_gt = u8_find_byte(src, p, end, 125)
                if close_gt < 0 { p = end } else { p = close_gt + 1 }
            } else if p < end && src[p] == 123 {
                let si = sc.meta[0]
                if si >= sc.max_structs { sc.meta[2] = 8; sc.meta[3] = p; return 8 }
                sc.s_name_off[si] = name_start
                sc.s_name_len[si] = name_end - name_start
                sc.s_fstart[si] = sc.meta[1]
                sc.s_fcount[si] = 0
                sc.meta[0] = si + 1
                p += 1

                while 1 {
                    p = cg_skip_ws_and_comments(src, p, end)
                    if p >= end { sc.meta[2] = 2; sc.meta[3] = p; return 2 }
                    if src[p] == 125 { p += 1; break }

                    let fn_start = p
                    let fn_end = cg_scan_ident(src, p, end)
                    if fn_end <= fn_start { sc.meta[2] = 2; sc.meta[3] = p; return 2 }
                    p = cg_skip_ws_and_comments(src, fn_end, end)
                    if p >= end || src[p] != 58 { sc.meta[2] = 2; sc.meta[3] = p; return 2 }
                    p = cg_skip_ws_and_comments(src, p + 1, end)

                    let ty_start = p
                    let ty_end = cg_scan_ident(src, p, end)
                    if ty_end <= ty_start { sc.meta[2] = 3; sc.meta[3] = p; return 3 }
                    let tk = cg_classify_type(src, ty_start, ty_end - ty_start, sc, nested_out)
                    if tk < 0 { sc.meta[2] = 3; sc.meta[3] = ty_start; return 3 }

                    let fi = sc.meta[1]
                    if fi >= sc.max_fields { sc.meta[2] = 8; sc.meta[3] = fn_start; return 8 }
                    sc.f_name_off[fi] = fn_start
                    sc.f_name_len[fi] = fn_end - fn_start
                    sc.f_type_off[fi] = ty_start
                    sc.f_type_len[fi] = ty_end - ty_start
                    sc.f_kind[fi] = tk
                    sc.f_nested_s[fi] = nested_out[0]
                    sc.meta[1] = fi + 1
                    sc.s_fcount[si] = sc.s_fcount[si] + 1

                    p = cg_skip_ws_and_comments(src, ty_end, end)
                    if p < end && src[p] == 44 { p += 1 }
                }
            } else {
                p += 1
            }
        } else {
            // Advance past current token/brace so keywords inside expressions aren't confused
            if cg_is_ident_ch(src[p]) != 0 {
                p = cg_scan_ident(src, p, end)
            } else if src[p] == 34 {
                let q = u8_find_byte(src, p + 1, end, 34)
                if q < 0 { p = end } else { p = q + 1 }
            } else {
                p += 1
            }
        }
    }
    return 0
}

// ---------------------------------------------------------------------------
// Emitter Buffer Writer
// ---------------------------------------------------------------------------

struct CgOut {
    buf: u8_buf,
    // meta[0]=len, meta[1]=err
    meta: i64_buf,
    cap: int
}

fn cg_out_new(mut b: u8_buf, cap: int) -> CgOut {
    return CgOut { buf: b, meta: i64_buf(4), cap: cap }
}

fn cg_emit_str(mut o: CgOut, s: str) -> int {
    if o.meta[1] != 0 { return o.meta[1] }
    let n = len(s)
    let p = o.meta[0]
    if p + n > o.cap { o.meta[1] = 8; return 8 }
    let nw = u8_write_str(o.buf, p, s)
    o.meta[0] = p + nw
    return 0
}

fn cg_emit_slice(mut o: CgOut, src: u8_buf, off: int, n: int) -> int {
    if o.meta[1] != 0 { return o.meta[1] }
    let p = o.meta[0]
    if p + n > o.cap { o.meta[1] = 8; return 8 }
    if n > 0 { buf_copy(o.buf, p, src, off, n) }
    o.meta[0] = p + n
    return 0
}

fn cg_emit_int(mut o: CgOut, v: int) -> int {
    if o.meta[1] != 0 { return o.meta[1] }
    let p = o.meta[0]
    if p + 24 > o.cap { o.meta[1] = 8; return 8 }
    let nw = u8_write_int(o.buf, p, v)
    o.meta[0] = p + nw
    return 0
}

fn cg_emit_byte(mut o: CgOut, b: int) -> int {
    if o.meta[1] != 0 { return o.meta[1] }
    let p = o.meta[0]
    if p >= o.cap { o.meta[1] = 8; return 8 }
    o.buf[p] = b
    o.meta[0] = p + 1
    return 0
}

fn cg_emit_nl(mut o: CgOut) -> int {
    return cg_emit_byte(o, 10)
}

fn cg_emit_qstr_slice(mut o: CgOut, src: u8_buf, off: int, n: int) -> int {
    cg_emit_byte(o, 34)
    cg_emit_slice(o, src, off, n)
    return cg_emit_byte(o, 34)
}

fn cg_emit_struct_name(mut o: CgOut, src: u8_buf, sc: CodegenSchema, si: int) -> int {
    return cg_emit_slice(o, src, sc.s_name_off[si], sc.s_name_len[si])
}

fn cg_emit_field_name(mut o: CgOut, src: u8_buf, sc: CodegenSchema, fi: int) -> int {
    return cg_emit_slice(o, src, sc.f_name_off[fi], sc.f_name_len[fi])
}

fn cg_emit_field_type(mut o: CgOut, src: u8_buf, sc: CodegenSchema, fi: int) -> int {
    return cg_emit_slice(o, src, sc.f_type_off[fi], sc.f_type_len[fi])
}

fn cg_emit_default_for(mut o: CgOut, src: u8_buf, sc: CodegenSchema, si: int) -> int {
    cg_emit_str(o, "pub fn ")
    cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_default() -> ")
    cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, " {"); cg_emit_nl(o)
    cg_emit_str(o, "    return ")
    cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, " {"); cg_emit_nl(o)

    let fs = sc.s_fstart[si]
    let fc = sc.s_fcount[si]
    mut k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        cg_emit_str(o, "        ")
        cg_emit_field_name(o, src, sc, fi)
        cg_emit_str(o, ": ")
        if fk == 1 { cg_emit_str(o, "0") }
        else if fk == 2 || fk == 3 { cg_emit_str(o, "0.0") }
        else if fk == 4 { cg_emit_str(o, "false") }
        else if fk == 5 { cg_emit_byte(o, 34); cg_emit_byte(o, 34) }
        else if fk == 6 { cg_emit_str(o, "i64_buf(0)") }
        else if fk == 7 { cg_emit_str(o, "f64_buf(0)") }
        else {
            cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_default()")
        }
        if k + 1 < fc { cg_emit_str(o, ",") }
        cg_emit_nl(o)
        k += 1
    }
    cg_emit_str(o, "    }"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)
    return o.meta[1]
}

fn cg_emit_json_for(mut o: CgOut, src: u8_buf, sc: CodegenSchema, si: int) -> int {
    let fs = sc.s_fstart[si]
    let fc = sc.s_fcount[si]

    // 1. ${T}_to_json(mut w: JsonWriter, v: ${T}) -> int
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_json(mut w: JsonWriter, v: "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let e0 = jw_begin_obj(w)"); cg_emit_nl(o)
    cg_emit_str(o, "    if e0 != 0 { return e0 }"); cg_emit_nl(o)
    mut k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        cg_emit_str(o, "    jw_key_raw(w, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], sc.f_name_len[fi])
        cg_emit_str(o, "); ")
        if fk == 8 {
            cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_to_json(w, v.")
        } else {
            cg_emit_str(o, "json_write_field_")
            cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(w, v.")
        }
        cg_emit_field_name(o, src, sc, fi)
        cg_emit_str(o, ")"); cg_emit_nl(o)
        k += 1
    }
    cg_emit_str(o, "    return jw_end_obj(w)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 2. ${T}_to_ndjson
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_ndjson(mut w: JsonWriter, v: "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let e = "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_json(w, v)"); cg_emit_nl(o)
    cg_emit_str(o, "    if e != 0 { return e }"); cg_emit_nl(o)
    cg_emit_str(o, "    return jw_newline(w)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 3. ${T}_from_json_mask (length-dispatched pull decoder returning field bitmask >= 0 or -err)
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_json_mask(src: u8_buf, mut r: JsonReader, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    if jr_begin_obj(src, r) == 0 { return 0 - jr_err(r) }"); cg_emit_nl(o)
    cg_emit_str(o, "    mut first = 1"); cg_emit_nl(o)
    cg_emit_str(o, "    mut mask = 0"); cg_emit_nl(o)
    cg_emit_str(o, "    while 1 {"); cg_emit_nl(o)
    cg_emit_str(o, "        let kst = jr_next_key(src, r, first)"); cg_emit_nl(o)
    cg_emit_str(o, "        if kst < 0 { return 0 - jr_err(r) }"); cg_emit_nl(o)
    cg_emit_str(o, "        if kst == 0 { break }"); cg_emit_nl(o)
    cg_emit_str(o, "        first = 0"); cg_emit_nl(o)
    cg_emit_str(o, "        let klen = jr_last_str_len(r)"); cg_emit_nl(o)
    k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        let flen = sc.f_name_len[fi]
        if k == 0 { cg_emit_str(o, "        if ") } else { cg_emit_str(o, "        else if ") }
        cg_emit_str(o, "klen == "); cg_emit_int(o, flen)
        cg_emit_str(o, " && jr_key_eq(src, r, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], flen)
        cg_emit_str(o, ") != 0 {"); cg_emit_nl(o)
        if fk == 8 {
            cg_emit_str(o, "            mut sub_v = "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_default()"); cg_emit_nl(o)
            cg_emit_str(o, "            let serr = "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_from_json_into(src, r, sub_v)"); cg_emit_nl(o)
            cg_emit_str(o, "            if serr != 0 { return 0 - serr }"); cg_emit_nl(o)
            cg_emit_str(o, "            out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = sub_v"); cg_emit_nl(o)
        } else {
            cg_emit_str(o, "            out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = json_read_field_"); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(src, r)"); cg_emit_nl(o)
        }
        if k < 62 {
            cg_emit_str(o, "            mask = mask + (1 << "); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
        }
        cg_emit_str(o, "        }"); cg_emit_nl(o)
        k += 1
    }
    if fc > 0 { cg_emit_str(o, "        else { if jr_skip_value(src, r) == 0 { return 0 - jr_err(r) } }"); cg_emit_nl(o) }
    else { cg_emit_str(o, "        if jr_skip_value(src, r) == 0 { return 0 - jr_err(r) }"); cg_emit_nl(o) }
    cg_emit_str(o, "        if jr_err(r) != 0 { return 0 - jr_err(r) }"); cg_emit_nl(o)
    cg_emit_str(o, "    }"); cg_emit_nl(o)
    cg_emit_str(o, "    return mask"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 4. ${T}_from_json_into
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_json_into(src: u8_buf, mut r: JsonReader, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let m = "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_json_mask(src, r, out)"); cg_emit_nl(o)
    cg_emit_str(o, "    if m < 0 { return 0 - m }"); cg_emit_nl(o)
    cg_emit_str(o, "    return 0"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 5. ${T}_from_json_tape
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_json_tape(src: u8_buf, t: JsonTape, obj_idx: int, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    if obj_idx < 0 || json_tape_kind(t, obj_idx) != 8 { return 9 }"); cg_emit_nl(o)
    k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        cg_emit_str(o, "    let jfi_"); cg_emit_int(o, k)
        cg_emit_str(o, " = json_tape_obj_get(src, t, obj_idx, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], sc.f_name_len[fi])
        cg_emit_str(o, ")"); cg_emit_nl(o)
        cg_emit_str(o, "    if jfi_"); cg_emit_int(o, k); cg_emit_str(o, " >= 0 {"); cg_emit_nl(o)
        if fk == 8 {
            cg_emit_str(o, "        mut jsub_"); cg_emit_int(o, k); cg_emit_str(o, " = ")
            cg_emit_field_type(o, src, sc, fi); cg_emit_str(o, "_default()"); cg_emit_nl(o)
            cg_emit_str(o, "        "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_from_json_tape(src, t, jfi_"); cg_emit_int(o, k)
            cg_emit_str(o, ", jsub_"); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
            cg_emit_str(o, "        out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = jsub_"); cg_emit_int(o, k); cg_emit_nl(o)
        } else {
            cg_emit_str(o, "        out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = json_tape_field_"); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(src, t, jfi_"); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
        }
        cg_emit_str(o, "    }"); cg_emit_nl(o)
        k += 1
    }
    cg_emit_str(o, "    return 0"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)
    return o.meta[1]
}

fn cg_emit_yaml_for(mut o: CgOut, src: u8_buf, sc: CodegenSchema, si: int) -> int {
    let fs = sc.s_fstart[si]
    let fc = sc.s_fcount[si]

    // 1. ${T}_to_yaml
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_yaml(mut w: YamlWriter, v: "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let e0 = yw_begin_map(w)"); cg_emit_nl(o)
    cg_emit_str(o, "    if e0 != 0 { return e0 }"); cg_emit_nl(o)
    mut k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        cg_emit_str(o, "    yw_key_raw(w, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], sc.f_name_len[fi])
        cg_emit_str(o, "); ")
        if fk == 8 {
            cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_to_yaml(w, v.")
        } else {
            cg_emit_str(o, "yaml_write_field_")
            cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(w, v.")
        }
        cg_emit_field_name(o, src, sc, fi)
        cg_emit_str(o, ")"); cg_emit_nl(o)
        k += 1
    }
    cg_emit_str(o, "    return yw_end_map(w)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 2. ${T}_to_yaml_doc
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_yaml_doc(mut w: YamlWriter, v: "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let ed = yw_doc_start(w)"); cg_emit_nl(o)
    cg_emit_str(o, "    if ed != 0 { return ed }"); cg_emit_nl(o)
    cg_emit_str(o, "    return "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_to_yaml(w, v)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 3. ${T}_from_yaml_mask (length-dispatched pull decoder returning field bitmask >= 0 or -err)
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_yaml_mask(src: u8_buf, mut r: YamlReader, base_indent: int, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    mut mask = 0"); cg_emit_nl(o)
    cg_emit_str(o, "    while 1 {"); cg_emit_nl(o)
    cg_emit_str(o, "        let kst = yr_next_map_key(src, r, base_indent)"); cg_emit_nl(o)
    cg_emit_str(o, "        if kst < 0 { return 0 - yr_err(r) }"); cg_emit_nl(o)
    cg_emit_str(o, "        if kst == 0 { break }"); cg_emit_nl(o)
    cg_emit_str(o, "        let klen = yr_last_str_len(r)"); cg_emit_nl(o)
    k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        let flen = sc.f_name_len[fi]
        if k == 0 { cg_emit_str(o, "        if ") } else { cg_emit_str(o, "        else if ") }
        cg_emit_str(o, "klen == "); cg_emit_int(o, flen)
        cg_emit_str(o, " && yr_key_eq(src, r, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], flen)
        cg_emit_str(o, ") != 0 {"); cg_emit_nl(o)
        if fk == 8 {
            cg_emit_str(o, "            let cind = yr_enter_block_child(src, r, base_indent)"); cg_emit_nl(o)
            cg_emit_str(o, "            if cind >= 0 {"); cg_emit_nl(o)
            cg_emit_str(o, "                mut ysub = "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_default()"); cg_emit_nl(o)
            cg_emit_str(o, "                let yerr = "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_from_yaml_into(src, r, cind, ysub)"); cg_emit_nl(o)
            cg_emit_str(o, "                if yerr != 0 { return 0 - yerr }"); cg_emit_nl(o)
            cg_emit_str(o, "                out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = ysub"); cg_emit_nl(o)
            cg_emit_str(o, "            }"); cg_emit_nl(o)
        } else {
            cg_emit_str(o, "            out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = yaml_read_field_"); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(src, r, base_indent)"); cg_emit_nl(o)
        }
        if k < 62 {
            cg_emit_str(o, "            mask = mask + (1 << "); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
        }
        cg_emit_str(o, "        }"); cg_emit_nl(o)
        k += 1
    }
    if fc > 0 { cg_emit_str(o, "        else { if yr_skip_value(src, r, base_indent) == 0 { return 0 - yr_err(r) } }"); cg_emit_nl(o) }
    else { cg_emit_str(o, "        if yr_skip_value(src, r, base_indent) == 0 { return 0 - yr_err(r) }"); cg_emit_nl(o) }
    cg_emit_str(o, "        if yr_err(r) != 0 { return 0 - yr_err(r) }"); cg_emit_nl(o)
    cg_emit_str(o, "    }"); cg_emit_nl(o)
    cg_emit_str(o, "    return mask"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 4. ${T}_from_yaml_into
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_yaml_into(src: u8_buf, mut r: YamlReader, base_indent: int, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let m = "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_yaml_mask(src, r, base_indent, out)"); cg_emit_nl(o)
    cg_emit_str(o, "    if m < 0 { return 0 - m }"); cg_emit_nl(o)
    cg_emit_str(o, "    return 0"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    // 5. ${T}_from_yaml_tape
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_from_yaml_tape(src: u8_buf, t: YamlTape, map_idx0: int, mut out: ")
    cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, ") -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    let map_idx = yaml_tape_resolve(t, map_idx0)"); cg_emit_nl(o)
    cg_emit_str(o, "    if map_idx < 0 || yaml_tape_kind(t, map_idx) != 8 { return 9 }"); cg_emit_nl(o)
    k = 0
    while k < fc {
        let fi = fs + k
        let fk = sc.f_kind[fi]
        cg_emit_str(o, "    let yfi_"); cg_emit_int(o, k)
        cg_emit_str(o, " = yaml_tape_map_get(src, t, map_idx, ")
        cg_emit_qstr_slice(o, src, sc.f_name_off[fi], sc.f_name_len[fi])
        cg_emit_str(o, ")"); cg_emit_nl(o)
        cg_emit_str(o, "    if yfi_"); cg_emit_int(o, k); cg_emit_str(o, " >= 0 {"); cg_emit_nl(o)
        if fk == 8 {
            cg_emit_str(o, "        mut ytsub_"); cg_emit_int(o, k); cg_emit_str(o, " = ")
            cg_emit_field_type(o, src, sc, fi); cg_emit_str(o, "_default()"); cg_emit_nl(o)
            cg_emit_str(o, "        "); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "_from_yaml_tape(src, t, yfi_"); cg_emit_int(o, k)
            cg_emit_str(o, ", ytsub_"); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
            cg_emit_str(o, "        out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = ytsub_"); cg_emit_int(o, k); cg_emit_nl(o)
        } else {
            cg_emit_str(o, "        out."); cg_emit_field_name(o, src, sc, fi)
            cg_emit_str(o, " = yaml_tape_field_"); cg_emit_field_type(o, src, sc, fi)
            cg_emit_str(o, "(src, t, yfi_"); cg_emit_int(o, k); cg_emit_str(o, ")"); cg_emit_nl(o)
        }
        cg_emit_str(o, "    }"); cg_emit_nl(o)
        k += 1
    }
    cg_emit_str(o, "    return 0"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)
    return o.meta[1]
}

fn cg_emit_cross_for(mut o: CgOut, src: u8_buf, sc: CodegenSchema, si: int) -> int {
    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_json_to_yaml(src: u8_buf, start: int, end: int, mut r: JsonReader, mut w: YamlWriter) -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    jr_reset(r, start, end)"); cg_emit_nl(o)
    cg_emit_str(o, "    mut tmp = "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_default()"); cg_emit_nl(o)
    cg_emit_str(o, "    let err = "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_from_json_into(src, r, tmp)"); cg_emit_nl(o)
    cg_emit_str(o, "    if err != 0 { return err }"); cg_emit_nl(o)
    cg_emit_str(o, "    return "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_to_yaml_doc(w, tmp)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)

    cg_emit_str(o, "pub fn "); cg_emit_struct_name(o, src, sc, si)
    cg_emit_str(o, "_yaml_to_json(src: u8_buf, start: int, end: int, mut r: YamlReader, mut w: JsonWriter) -> int {"); cg_emit_nl(o)
    cg_emit_str(o, "    yr_reset(r, start, end)"); cg_emit_nl(o)
    cg_emit_str(o, "    yr_skip_doc_start(src, r)"); cg_emit_nl(o)
    cg_emit_str(o, "    mut tmp = "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_default()"); cg_emit_nl(o)
    cg_emit_str(o, "    let err = "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_from_yaml_into(src, r, 0, tmp)"); cg_emit_nl(o)
    cg_emit_str(o, "    if err != 0 { return err }"); cg_emit_nl(o)
    cg_emit_str(o, "    return "); cg_emit_struct_name(o, src, sc, si); cg_emit_str(o, "_to_json(w, tmp)"); cg_emit_nl(o)
    cg_emit_str(o, "}"); cg_emit_nl(o); cg_emit_nl(o)
    return o.meta[1]
}

// Generates Rush serde source code for all structs in `sc` into `out[0..out_cap]`.
// Returns generated byte length >= 0 on success, or negative error code (-8 on capacity overflow).
pub fn cg_emit_rush_serde(
    src: u8_buf,
    sc: CodegenSchema,
    mut out: u8_buf,
    out_cap: int,
    flags: int
) -> int {
    mut o = cg_out_new(out, out_cap)
    cg_emit_str(o, "// Auto-generated by rush_serde_codegen — zero-allocation length-dispatched Rush JSON/YAML codecs")
    cg_emit_nl(o); cg_emit_nl(o)

    let ns = sc.meta[0]
    let do_json = (flags & 1) != 0
    let do_yaml = (flags & 2) != 0
    let do_cross = (flags & 4) != 0 && do_json && do_yaml

    mut si = 0
    while si < ns {
        if cg_emit_default_for(o, src, sc, si) != 0 { return 0 - o.meta[1] }
        if do_json {
            if cg_emit_json_for(o, src, sc, si) != 0 { return 0 - o.meta[1] }
        }
        if do_yaml {
            if cg_emit_yaml_for(o, src, sc, si) != 0 { return 0 - o.meta[1] }
        }
        if do_cross {
            if cg_emit_cross_for(o, src, sc, si) != 0 { return 0 - o.meta[1] }
        }
        si += 1
    }
    return o.meta[0]
}
