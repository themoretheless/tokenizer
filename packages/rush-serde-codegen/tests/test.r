// Unit tests for rush_serde_codegen (returns 0 on success, non-zero error code on failure).

fn test_buf_nl(s: str) -> u8_buf {
    let n = len(s)
    mut b = u8_buf(n + 8)
    u8_write_str(b, 0, s)
    mut i = 0
    while i < n {
        if b[i] == 94 { b[i] = 10 }
        i += 1
    }
    return b
}

fn test_parse_and_emit() -> int {
    let schema = "// Header comment^struct Addr { host: str, port: int }^struct Event {^  id: int,^  ok: bool,^  score: float,^  vals: i64_buf,^  addr: Addr^}^"
    let sb = test_buf_nl(schema)
    mut sc = cg_schema_new(64, 512)
    if cg_parse_structs(sb, 0, len(schema), sc) != 0 { return 101 }
    if cg_schema_structs(sc) != 2 || cg_schema_fields(sc) != 7 { return 102 }

    mut out = u8_buf(65536)
    let n = cg_emit_rush_serde(sb, sc, out, 65536, cg_flag_all())
    if n <= 0 { return 103 }

    if u8_find(out, 0, n, "pub fn Addr_default() -> Addr") < 0 { return 104 }
    if u8_find(out, 0, n, "pub fn Event_to_json(") < 0 { return 105 }
    if u8_find(out, 0, n, "pub fn Event_from_json_mask(") < 0 { return 106 }
    if u8_find(out, 0, n, "pub fn Event_from_json_into(") < 0 { return 107 }
    if u8_find(out, 0, n, "pub fn Event_from_json_tape(") < 0 { return 108 }
    if u8_find(out, 0, n, "pub fn Event_to_yaml(") < 0 { return 109 }
    if u8_find(out, 0, n, "pub fn Event_from_yaml_mask(") < 0 { return 110 }
    if u8_find(out, 0, n, "pub fn Event_from_yaml_tape(") < 0 { return 111 }
    if u8_find(out, 0, n, "pub fn Event_json_to_yaml(") < 0 { return 112 }
    if u8_find(out, 0, n, "pub fn Event_yaml_to_json(") < 0 { return 113 }
    if u8_find(out, 0, n, "klen == 5 && jr_key_eq(") < 0 { return 114 }
    return 0
}

fn test_flags_and_errors() -> int {
    let schema = "struct Tiny { x: int, y: bool }"
    let sb = test_buf_nl(schema)
    mut sc = cg_schema_new(16, 64)
    if cg_parse_structs(sb, 0, len(schema), sc) != 0 { return 201 }

    // JSON-only mode omits YAML & cross-format functions
    mut out = u8_buf(16384)
    let nj = cg_emit_rush_serde(sb, sc, out, 16384, cg_flag_json())
    if nj <= 0 { return 202 }
    if u8_find(out, 0, nj, "Tiny_to_json") < 0 { return 203 }
    if u8_find(out, 0, nj, "Tiny_to_yaml") >= 0 { return 204 }
    if u8_find(out, 0, nj, "Tiny_json_to_yaml") >= 0 { return 205 }

    // Capacity overflow returns -8 cleanly
    mut tiny = u8_buf(32)
    if cg_emit_rush_serde(sb, sc, tiny, 32, cg_flag_all()) != -8 { return 206 }

    // Unknown field type returns cg_err_type()
    let bad = "struct Bad { f: UnknownType }"
    let bb = test_buf_nl(bad)
    if cg_parse_structs(bb, 0, len(bad), sc) != cg_err_type() { return 207 }
    return 0
}

fn run_tests() -> int {
    mut rc = test_parse_and_emit()
    if rc != 0 { return rc }
    rc = test_flags_and_errors()
    if rc != 0 { return rc }
    return 0
}

run_tests()
