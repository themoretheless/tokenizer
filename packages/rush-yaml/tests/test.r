// Comprehensive test suite for rush_yaml (returns 0 on success, non-zero error code on failure).
// Test helper `tyaml(s)` translates:
//   '^' (94) -> '\n' (10)
//   '$' (36) -> '\\' (92)
//   '@' (64) -> '"'  (34)

fn tyaml(s: str) -> u8_buf {
    let n = len(s)
    mut b = u8_buf(n + 8)
    u8_write_str(b, 0, s)
    mut i = 0
    while i < n {
        let c = b[i]
        if c == 94 { b[i] = 10 }
        else if c == 36 { b[i] = 92 }
        else if c == 64 { b[i] = 34 }
        i += 1
    }
    return b
}

fn tbuf(s: str) -> u8_buf {
    let n = len(s)
    mut b = u8_buf(n + 8)
    u8_write_str(b, 0, s)
    return b
}

fn near(a: float, b: float) -> int {
    let d = a - b
    if d < 0.0 {
        if d > -0.0001 { return 1 }
        return 0
    }
    if d < 0.0001 { return 1 }
    return 0
}

fn test_core_schema_scalars() -> int {
    mut t = yaml_tape_new(256, 64, 512, 64)

    // Null variants + booleans (YAML 1.2: yes/no/on/off are plain strings!)
    let s1 = "n1: null^n2: Null^n3: NULL^n4: ~^n5:^b1: true^b2: True^b3: TRUE^b4: false^b5: False^b6: FALSE^y12_a: yes^y12_b: no^y12_c: on^y12_d: off^"
    let b1 = tyaml(s1)
    if yaml_parse_tape(b1, 0, len(s1), t) != 0 { return 101 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "n1")) != yaml_kind_null() { return 102 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "n2")) != yaml_kind_null() { return 103 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "n3")) != yaml_kind_null() { return 104 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "n4")) != yaml_kind_null() { return 105 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "n5")) != yaml_kind_null() { return 106 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b1")) != 1 { return 107 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b2")) != 1 { return 108 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b3")) != 1 { return 109 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b4")) != 0 || yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "b4")) != yaml_kind_false() { return 110 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b5")) != 0 { return 111 }
    if yaml_tape_bool(t, yaml_tape_map_get(b1, t, 0, "b6")) != 0 { return 112 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "y12_a")) != yaml_kind_str_raw() { return 113 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "y12_a"), "yes") == 0 { return 114 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "y12_d"), "off") == 0 { return 115 }

    // Integers: decimal, +42, hex 0x..., octal 0o..., i64 min/max
    let s2 = "pos: +42^neg: -17^hex: 0x1A^oct: 0o755^max: 9223372036854775807^min: -9223372036854775808^"
    let b2 = tyaml(s2)
    if yaml_parse_tape(b2, 0, len(s2), t) != 0 { return 116 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "pos")) != 42 { return 117 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "neg")) != -17 { return 118 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "hex")) != 26 { return 119 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "oct")) != 493 { return 120 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "max")) != 9223372036854775807 { return 121 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "min")) != -9223372036854775807 - 1 { return 122 }

    // Floats, scientific, .inf, -.inf, .nan
    let s3 = "pi: 3.14159^half: .5^sci: 2.5e-3^inf: .inf^ninf: -.inf^nan: .NaN^"
    let b3 = tyaml(s3)
    if yaml_parse_tape(b3, 0, len(s3), t) != 0 { return 123 }
    if near(yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "pi")), 3.14159) == 0 { return 124 }
    if near(yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "half")), 0.5) == 0 { return 125 }
    if near(yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "sci")), 0.0025) == 0 { return 126 }
    let fv_inf = yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "inf"))
    let fv_ninf = yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "ninf"))
    let fv_nan = yaml_tape_f64(t, yaml_tape_map_get(b3, t, 0, "nan"))
    if fv_inf <= 1000000000.0 || fv_inf * 0.5 != fv_inf { return 127 }
    if fv_ninf >= -1000000000.0 || fv_ninf * 0.5 != fv_ninf { return 128 }
    if fv_nan == fv_nan { return 129 }
    return 0
}

fn test_strings_quoted_and_blocks() -> int {
    mut t = yaml_tape_new(256, 32, 2048, 64)

    // Plain URLs, '#' inside word (not comment), trailing # comment, single/double quotes, escapes, surrogates
    let s1 = "url: https://rush.dev/v1#top # trailing comment^sq_raw: 'plain single'^sq_esc: 'it''s ok'^dq_raw: @hello rush@^dq_esc: @line1$nline2$t$u041F$uD83D$uDE00@^"
    let b1 = tyaml(s1)
    if yaml_parse_tape(b1, 0, len(s1), t) != 0 { return 201 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "url"), "https://rush.dev/v1#top") == 0 { return 202 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "sq_raw")) != yaml_kind_str_raw() { return 203 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "sq_raw"), "plain single") == 0 { return 204 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "sq_esc"), "it's ok") == 0 { return 205 }
    if yaml_tape_kind(t, yaml_tape_map_get(b1, t, 0, "dq_raw")) != yaml_kind_str_raw() { return 206 }
    if yaml_tape_str_eq(b1, t, yaml_tape_map_get(b1, t, 0, "dq_raw"), "hello rush") == 0 { return 207 }

    // Check double-quoted unescaped bytes: line1\nline2\tП😀
    let dq_i = yaml_tape_map_get(b1, t, 0, "dq_esc")
    mut got = u8_buf(32)
    let glen = yaml_tape_copy_str(b1, t, dq_i, got, 0)
    // "line1" (5) + 10 (1) + "line2" (5) + 9 (1) + "П" (2: D0 9F) + "😀" (4: F0 9F 98 80) = 18
    if glen != 18 { return 208 }
    if got[5] != 10 || got[11] != 9 || got[12] != 208 || got[13] != 159 { return 209 }
    if got[14] != 240 || got[15] != 159 || got[16] != 152 || got[17] != 128 { return 210 }

    // Block scalars: literal (|, |-) and folded (>, >-)
    let s2 = "lit: |^  first^  second^^lit_strip: |-^  one^  two^fld: >-^  alpha^  beta^^  gamma^last: 99^"
    let b2 = tyaml(s2)
    if yaml_parse_tape(b2, 0, len(s2), t) != 0 { return 211 }
    if yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "last")) != 99 { return 212 }

    let lit_i = yaml_tape_map_get(b2, t, 0, "lit")
    let lslen = yaml_tape_copy_str(b2, t, lit_i, got, 0)
    // "first\nsecond\n" = 13 bytes (clip leaves single trailing \n)
    if lslen != 13 || got[5] != 10 || got[12] != 10 { return 213 }

    let ls_i = yaml_tape_map_get(b2, t, 0, "lit_strip")
    let lss_len = yaml_tape_copy_str(b2, t, ls_i, got, 0)
    // "one\ntwo" = 7 bytes
    if lss_len != 7 || got[3] != 10 || got[6] != 111 { return 214 }

    let fld_i = yaml_tape_map_get(b2, t, 0, "fld")
    let f_len = yaml_tape_copy_str(b2, t, fld_i, got, 0)
    if u8_eq(got, 0, f_len, "alpha beta") != 0 { return 215 } // should have \ngamma!
    // Expect "alpha beta\ngamma" = 16 bytes
    if f_len != 16 || got[5] != 32 || got[10] != 10 { return 216 }
    return 0
}

fn test_block_and_flow_nesting() -> int {
    mut t = yaml_tape_new(256, 32, 1024, 64)
    let s = "# Config sample^server:^  host: 127.0.0.1^  port: 8080^  tls: false^  routes:^  - path: /api^    methods: [GET, POST]^  - path: /health^    methods:^      - HEAD^  meta: {env: prod, retries: 3,}^empty_map: {}^empty_seq: []^"
    let b = tyaml(s)
    if yaml_parse_tape(b, 0, len(s), t) != 0 { return 301 }

    let srv = yaml_tape_map_get(b, t, 0, "server")
    if srv < 0 { return 302 }
    if yaml_tape_str_eq(b, t, yaml_tape_map_get(b, t, srv, "host"), "127.0.0.1") == 0 { return 303 }
    if yaml_tape_i64(t, yaml_tape_map_get(b, t, srv, "port")) != 8080 { return 304 }
    if yaml_tape_bool(t, yaml_tape_map_get(b, t, srv, "tls")) != 0 { return 305 }

    let routes = yaml_tape_map_get(b, t, srv, "routes")
    let r0 = yaml_tape_seq_get(t, routes, 0)
    let r1 = yaml_tape_seq_get(t, routes, 1)
    if yaml_tape_str_eq(b, t, yaml_tape_map_get(b, t, r0, "path"), "/api") == 0 { return 306 }
    let m0 = yaml_tape_map_get(b, t, r0, "methods")
    if yaml_tape_str_eq(b, t, yaml_tape_seq_get(t, m0, 1), "POST") == 0 { return 307 }
    let m1 = yaml_tape_map_get(b, t, r1, "methods")
    if yaml_tape_str_eq(b, t, yaml_tape_seq_get(t, m1, 0), "HEAD") == 0 { return 308 }

    let meta = yaml_tape_map_get(b, t, srv, "meta")
    if yaml_tape_str_eq(b, t, yaml_tape_map_get(b, t, meta, "env"), "prod") == 0 { return 309 }
    if yaml_tape_i64(t, yaml_tape_map_get(b, t, meta, "retries")) != 3 { return 310 }

    let em = yaml_tape_map_get(b, t, 0, "empty_map")
    let es = yaml_tape_map_get(b, t, 0, "empty_seq")
    if yaml_tape_kind(t, em) != yaml_kind_map_start() || yaml_tape_map_get(b, t, em, "x") != -1 { return 311 }
    if yaml_tape_kind(t, es) != yaml_kind_seq_start() || yaml_tape_seq_get(t, es, 0) != -1 { return 312 }
    return 0
}

fn test_anchors_aliases_and_multidoc() -> int {
    mut t = yaml_tape_new(256, 32, 1024, 64)

    // Anchors on scalar, seq, and map + aliases
    let s1 = "base: &def^  timeout: 500^  retries: 2^svc: *def^port_anchor: &p 9090^alt_port: *p^list: &l [10, 20]^copy: *l^"
    let b1 = tyaml(s1)
    if yaml_parse_tape(b1, 0, len(s1), t) != 0 { return 401 }
    let svc = yaml_tape_map_get(b1, t, 0, "svc")
    if yaml_tape_i64(t, yaml_tape_map_get(b1, t, svc, "timeout")) != 500 { return 402 }
    if yaml_tape_i64(t, yaml_tape_map_get(b1, t, svc, "retries")) != 2 { return 403 }
    if yaml_tape_i64(t, yaml_tape_map_get(b1, t, 0, "alt_port")) != 9090 { return 404 }
    let cp = yaml_tape_map_get(b1, t, 0, "copy")
    if yaml_tape_i64(t, yaml_tape_seq_get(t, cp, 1)) != 20 { return 405 }

    // Multi-document YAML stream iteration reusing 1 YamlTape
    let s2 = "---^id: 1^name: doc1^...^---^id: 2^name: doc2^---^id: 3^name: doc3^"
    let b2 = tyaml(s2)
    let n2 = len(s2)
    mut pos = 0
    mut docs = 0
    mut id_sum = 0
    while pos < n2 {
        let rc = yaml_parse_next_doc(b2, pos, n2, t)
        if rc == -1 { break }
        if rc != 0 { return 406 }
        docs += 1
        id_sum += yaml_tape_i64(t, yaml_tape_map_get(b2, t, 0, "id"))
        pos = yaml_tape_next_pos(t)
    }
    if docs != 3 || id_sum != 6 { return 407 }
    return 0
}

fn reject_yaml(s: str, max_depth: int, expected_err: int) -> int {
    mut t = yaml_tape_new(128, 16, 256, max_depth)
    let b = tyaml(s)
    let err = yaml_parse_tape(b, 0, len(s), t)
    if err == 0 { return 1 }
    if expected_err > 0 && err != expected_err { return 2 }
    return 0
}

fn test_rejections() -> int {
    if reject_yaml("", 32, 0) != 0 { return 501 }
    if reject_yaml("# only comment^   ^", 32, 0) != 0 { return 502 }
    // Tab indentation rejected
    mut tab_yaml = tbuf("a: 1\nb: 2")
    tab_yaml[4] = 10
    tab_yaml[5] = 9 // '\t' leading indent!
    tab_yaml[6] = 58
    mut t = yaml_tape_new(64, 16, 128, 32)
    if yaml_parse_tape(tab_yaml, 0, 8, t) != yaml_err_indent() { return 503 }

    if reject_yaml("a: @unterminated", 32, 0) != 0 { return 504 }
    if reject_yaml("a: 'unterminated", 32, 0) != 0 { return 505 }
    if reject_yaml("a: @bad$q@", 32, yaml_err_escape()) != 0 { return 506 }
    if reject_yaml("a: @$uD800@", 32, yaml_err_escape()) != 0 { return 507 }
    if reject_yaml("a: *unknown_alias", 32, yaml_err_alias()) != 0 { return 508 }
    if reject_yaml("a: [1, 2", 32, 0) != 0 { return 509 }
    if reject_yaml("a:^  b:^    c: 1", 2, yaml_err_depth()) != 0 { return 510 }
    return 0
}

fn test_zero_alloc_tape_reuse() -> int {
    mut t = yaml_tape_new(64, 16, 256, 32)
    let s = "id: 42^active: true^name: rush-worker^"
    let b = tyaml(s)
    let n = len(s)
    mut i = 0
    while i < 500 {
        if yaml_parse_tape(b, 0, n, t) != 0 { return 601 }
        if yaml_tape_i64(t, yaml_tape_map_get(b, t, 0, "id")) != 42 { return 602 }
        if yaml_tape_str_eq(b, t, yaml_tape_map_get(b, t, 0, "name"), "rush-worker") == 0 { return 603 }
        i += 1
    }
    return 0
}

fn test_pull_reader() -> int {
    let s = "---^extra:^  deep:^    arr: [1, 2, {k: v}]^id: 777^score: 98.5^active: true^tags:^  - fast^  - yaml^name: rush^"
    let src = tyaml(s)
    mut r = yr_new(512, 64)
    yr_reset(r, 0, len(s))
    if yr_skip_doc_start(src, r) == 0 { return 701 }

    mut id = 0
    mut score = 0.0
    mut active = 0
    mut tag_count = 0
    mut name_ok = 0

    while 1 {
        let kst = yr_next_map_key(src, r, 0)
        if kst < 0 { return 702 }
        if kst == 0 { break }
        if yr_key_eq(src, r, "id") != 0 {
            id = yr_i64(src, r)
        } else if yr_key_eq(src, r, "score") != 0 {
            score = yr_f64(src, r)
        } else if yr_key_eq(src, r, "active") != 0 {
            active = yr_bool(src, r)
        } else if yr_key_eq(src, r, "name") != 0 {
            if yr_str(src, r) == 0 { return 703 }
            name_ok = yr_str_eq(src, r, "rush")
        } else if yr_key_eq(src, r, "tags") != 0 {
            // Advance past rest of "tags:" line first
            yr_skip_value(src, r, 999)
            while 1 {
                let st = yr_next_seq_item(src, r, 2)
                if st < 0 { return 704 }
                if st == 0 { break }
                if yr_str(src, r) == 0 { return 705 }
                tag_count += 1
            }
        } else {
            if yr_skip_value(src, r, 0) == 0 { return 706 }
        }
        if yr_err(r) != 0 { return 707 }
    }
    if id != 777 || near(score, 98.5) == 0 || active != 1 || tag_count != 2 || name_ok != 1 {
        return 708
    }
    return 0
}

fn test_writer_and_roundtrip() -> int {
    mut raw_notes = u8_buf(32)
    u8_write_str(raw_notes, 0, "lineA")
    raw_notes[5] = 10
    u8_write_str(raw_notes, 6, "lineB")

    mut raw_tricky = u8_buf(16)
    u8_write_str(raw_tricky, 0, "a: b")
    raw_tricky[4] = 32; raw_tricky[5] = 35; raw_tricky[6] = 32; raw_tricky[7] = 99 // "a: b # c"

    mut w = yw_new(2048, 32)
    yw_doc_start(w)
    yw_begin_map(w)
    yw_key_raw(w, "id"); yw_i64(w, -98765)
    yw_key_raw(w, "ok"); yw_bool(w, 1)
    yw_key_raw(w, "flag"); yw_bool(w, 0)
    yw_key_raw(w, "none"); yw_null(w)
    yw_key_raw(w, "pi"); yw_f64(w, -3.1415)
    yw_key_raw(w, "plain"); yw_str(w, "eu-central-1")
    yw_key_raw(w, "kw_str"); yw_str(w, "true") // must auto-quote so it parses back as STR, not bool!
    yw_key_raw(w, "num_str"); yw_str(w, "12345") // must auto-quote!
    yw_key_raw(w, "tricky"); yw_str_bytes(w, raw_tricky, 0, 8)
    yw_key_raw(w, "notes"); yw_block_str(w, raw_notes, 0, 11)
    yw_key_raw(w, "arr")
    yw_begin_seq(w); yw_i64(w, 10); yw_i64(w, 20); yw_end_seq(w)
    yw_key_raw(w, "empty_m"); yw_begin_map(w); yw_end_map(w)
    yw_key_raw(w, "empty_s"); yw_begin_seq(w); yw_end_seq(w)
    yw_key_raw(w, "flow"); yw_begin_flow_seq(w); yw_i64(w, 1); yw_str(w, "ok"); yw_end_flow_seq(w)
    yw_end_map(w)
    yw_doc_end(w)
    if yw_err(w) != 0 { return 801 }

    let out_len = yw_len(w)
    mut t = yaml_tape_new(256, 32, 1024, 32)
    if yaml_parse_tape(w.buf, 0, out_len, t) != 0 { return 802 }
    if yaml_tape_i64(t, yaml_tape_map_get(w.buf, t, 0, "id")) != -98765 { return 803 }
    if yaml_tape_bool(t, yaml_tape_map_get(w.buf, t, 0, "ok")) != 1 { return 804 }
    if yaml_tape_bool(t, yaml_tape_map_get(w.buf, t, 0, "flag")) != 0 { return 805 }
    if yaml_tape_kind(t, yaml_tape_map_get(w.buf, t, 0, "none")) != yaml_kind_null() { return 806 }
    if near(yaml_tape_f64(t, yaml_tape_map_get(w.buf, t, 0, "pi")), -3.1415) == 0 { return 807 }
    if yaml_tape_str_eq(w.buf, t, yaml_tape_map_get(w.buf, t, 0, "plain"), "eu-central-1") == 0 { return 808 }
    let kw_i = yaml_tape_map_get(w.buf, t, 0, "kw_str")
    if yaml_tape_kind(t, kw_i) != yaml_kind_str_raw() || yaml_tape_str_eq(w.buf, t, kw_i, "true") == 0 { return 809 }
    let num_i = yaml_tape_map_get(w.buf, t, 0, "num_str")
    if yaml_tape_kind(t, num_i) != yaml_kind_str_raw() || yaml_tape_str_eq(w.buf, t, num_i, "12345") == 0 { return 810 }

    let arr = yaml_tape_map_get(w.buf, t, 0, "arr")
    if yaml_tape_i64(t, yaml_tape_seq_get(t, arr, 1)) != 20 { return 811 }
    let flow = yaml_tape_map_get(w.buf, t, 0, "flow")
    if yaml_tape_str_eq(w.buf, t, yaml_tape_seq_get(t, flow, 1), "ok") == 0 { return 812 }

    // Roundtrip YamlTape -> YamlWriter -> YamlTape
    mut w2 = yw_new(2048, 32)
    if yw_write_tape(w2, w.buf, t, 0) != 0 { return 813 }
    mut t2 = yaml_tape_new(256, 32, 1024, 32)
    if yaml_parse_tape(w2.buf, 0, yw_len(w2), t2) != 0 { return 814 }
    if yaml_tape_i64(t2, yaml_tape_map_get(w2.buf, t2, 0, "id")) != -98765 { return 815 }

    // Overflow check
    mut tiny = yw_new(8, 8)
    yw_begin_map(tiny)
    yw_key_raw(tiny, "toolongkey"); yw_i64(tiny, 1)
    yw_end_map(tiny)
    if yw_err(tiny) != yaml_err_cap() { return 816 }
    return 0
}

fn test_async_and_parallel() -> int {
    // Build 120 multi-doc YAML documents
    mut w = yw_new(32768, 16)
    mut i = 0
    while i < 120 {
        yw_doc_start(w)
        yw_begin_map(w)
        yw_key_raw(w, "id"); yw_i64(w, i)
        yw_key_raw(w, "region"); yw_str(w, "eu-central-1")
        yw_key_raw(w, "val"); yw_f64(w, float(i) * 0.5)
        yw_key_raw(w, "ok"); yw_bool(w, i & 1)
        yw_end_map(w)
        i += 1
    }
    if yw_err(w) != 0 { return 901 }
    let total = yw_len(w)
    let ro_buf = w.buf

    // Test tiny awkward chunk sizes (7, 13, 19, 64, 4096) deliberately splitting `---` markers mid-token!
    if yaml_async_stream_docs(ro_buf, total, 7, 1024) != 120 { return 902 }
    if yaml_async_stream_docs(ro_buf, total, 13, 1024) != 120 { return 903 }
    if yaml_async_stream_docs(ro_buf, total, 19, 1024) != 120 { return 904 }
    if yaml_async_stream_docs(ro_buf, total, 64, 1024) != 120 { return 905 }
    if yaml_async_stream_docs(ro_buf, total, 4096, 1024) != 120 { return 906 }

    // Async pipelined YAML writer + CRC32C sink
    let ser_bytes = yaml_async_serialize_docs(500, 64, 16384)
    if ser_bytes <= 0 { return 907 }

    // 4-core parallel multi-doc YAML parser
    if yaml_par_parse_docs(ro_buf, total, 512) != 120 { return 908 }

    // Concurrent single-doc parse tasks via spawn + await
    let doc = "a: 10^b: 20^"
    let db = tyaml(doc)
    let spec = yaml_tape_spec(32, 8, 64, 64)
    let span = yaml_span_pack(0, len(doc))
    let t1 = spawn yaml_parse_tape_range(db, span, spec)
    let t2 = spawn yaml_parse_tape_range(db, span, spec)
    let p1 = await t1
    let p2 = await t2
    if yaml_tape_i64(p1, yaml_tape_map_get(db, p1, 0, "a")) != 10 { return 909 }
    if yaml_tape_i64(p2, yaml_tape_map_get(db, p2, 0, "b")) != 20 { return 910 }

    // Corrupted doc in async stream returns negative error code
    let bad = "---^a: 1^---^b: @bad^---^c: 2^"
    let bad_b = tyaml(bad)
    if yaml_async_stream_docs(bad_b, len(bad), 5, 512) >= 0 { return 911 }
    return 0
}

struct CgYamlAddr { host: str, port: int }
derive_yaml!(CgYamlAddr)

struct CgYamlService {
    id: int,
    active: bool,
    rate: float,
    name: str,
    ports: i64_buf,
    addr: CgYamlAddr
}
derive_yaml!(CgYamlService)

fn test_comptime_derive_yaml() -> int {
    mut ps = i64_buf(3)
    ps[0] = 80; ps[1] = 443; ps[2] = 8080
    let svc = CgYamlService {
        id: 555,
        active: true,
        rate: 12.5,
        name: "gateway",
        ports: ps,
        addr: CgYamlAddr { host: "127.0.0.1", port: 9000 }
    }

    mut w = yw_new(1024, 32)
    mut r = yr_new(512, 32)
    mut dec = yaml_default_CgYamlService()

    mut iter = 0
    while iter < 200 {
        yw_reset(w)
        if CgYamlService_to_yaml_doc(w, svc) != 0 { return 1001 }
        yr_reset(r, 0, yw_len(w))
        if yr_skip_doc_start(w.buf, r) == 0 { return 1002 }
        if CgYamlService_from_yaml_into(w.buf, r, 0, dec) != 0 { return 1003 }
        iter += 1
    }

    if dec.id != 555 || !dec.active || near(dec.rate, 12.5) == 0 { return 1004 }
    if len(dec.name) != 7 || dec.addr.port != 9000 || len(dec.addr.host) != 9 { return 1005 }
    if len(dec.ports) != 3 || dec.ports[0] != 80 || dec.ports[2] != 8080 { return 1006 }

    // Flow array + unknown nested block skipping + anchor/alias Tape decode
    let custom = "extra:^  ignored: [1, 2, {k: v}]^def_addr: &a^  host: prod^  port: 443^id: 99^active: false^ports: [7, 8]^addr: *a^name: edge^"
    let cb = tyaml(custom)
    mut t = yaml_tape_new(128, 16, 256, 32)
    if yaml_parse_tape(cb, 0, len(custom), t) != 0 { return 1007 }
    mut tdec = yaml_default_CgYamlService()
    if CgYamlService_from_yaml_tape(cb, t, 0, tdec) != 0 { return 1008 }
    if tdec.id != 99 || tdec.active || tdec.addr.port != 443 || len(tdec.addr.host) != 4 { return 1009 }
    if len(tdec.ports) != 2 || tdec.ports[0] != 7 || tdec.ports[1] != 8 { return 1010 }

    // Pull decode on flow `ports: [7, 8]` + skipped unknown `extra:`
    yr_reset(r, 0, len(custom))
    mut pdec = yaml_default_CgYamlService()
    if CgYamlService_from_yaml_into(cb, r, 0, pdec) != 0 { return 1011 }
    if pdec.id != 99 || pdec.active || len(pdec.ports) != 2 || pdec.ports[1] != 8 { return 1012 }
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_core_schema_scalars()
    if rc != 0 { return rc }
    rc = test_strings_quoted_and_blocks()
    if rc != 0 { return rc }
    rc = test_block_and_flow_nesting()
    if rc != 0 { return rc }
    rc = test_anchors_aliases_and_multidoc()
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
    rc = test_comptime_derive_yaml()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
