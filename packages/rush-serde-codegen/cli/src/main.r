// CLI wrapper for rush_serde_codegen (--io)
// Usage: rush --io <script> -- <schema.r> [all|json|yaml]

fn cli_main() -> int {
    if io_argc() < 1 { return 2 }
    let path = io_arg(0)
    let fd = io_open(path, 0)
    if fd < 0 { return 3 }
    let fsize = io_seek(fd, 0, 2)
    if fsize <= 0 { io_close(fd); return 4 }
    let _sk = io_seek(fd, 0, 0)

    mut src = u8_buf(fsize + 16)
    mut got = 0
    while got < fsize {
        let nr = io_read(fd, src, got, fsize - got)
        if nr <= 0 { break }
        got += nr
    }
    io_close(fd)

    mut flags = cg_flag_all()
    if io_argc() >= 2 {
        let mode = io_arg(1)
        let mlen = len(mode)
        mut mb = u8_buf(mlen + 4)
        u8_write_str(mb, 0, mode)
        if u8_eq(mb, 0, mlen, "json") != 0 { flags = cg_flag_json() }
        else if u8_eq(mb, 0, mlen, "yaml") != 0 { flags = cg_flag_yaml() }
    }

    mut sc = cg_schema_new(256, 2048)
    let perr = cg_parse_structs(src, 0, got, sc)
    if perr != 0 { return 10 + perr }

    mut out = u8_buf(4 * 1024 * 1024)
    let out_len = cg_emit_rush_serde(src, sc, out, 4 * 1024 * 1024, flags)
    if out_len < 0 { return 20 - out_len }

    mut wrote = 0
    while wrote < out_len {
        let nw = io_write(1, out, wrote, out_len - wrote)
        if nw <= 0 { return 30 }
        wrote += nw
    }
    return 0
}

cli_main()
