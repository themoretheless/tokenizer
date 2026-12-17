// uuid — RFC 9562 Zero-Allocation UUIDv7 / UUIDv4 / UUIDv8 Library in Pure Rush 0.1.0
//
// Features:
//   - RFC 9562 Monotonic UUIDv7 (48-bit Unix epoch ms + 12-bit seeded monotonic seq + 62-bit CSPRNG)
//     with clock-rollback protection and sub-millisecond burst carry
//   - RFC 9562 UUIDv4 (122-bit CSPRNG via batched 4 KiB `_arc4random_buf` pool)
//   - RFC 9562 UUIDv8 custom + "Best of v9" prefixed layout (16-bit prefix + 44-bit ts_ms + 54-bit rand + CRC-8/SMBUS)
//   - Zero-alloc 16-bit LUT formatting/parsing: 36-char hyphen hex (lower/upper), 32-char compact hex,
//     38-char braced `{...}`, and 26-char lexicographically-sortable Crockford Base32 (ULID-aligned)
//   - Thread-safe `UuidSharedGen` (`Mutex<UuidGen>`) for multi-worker generation

// ---------------------------------------------------------------------------
// 1. 128-Bit `Uuid` Value Type & RFC 9562 Inspection / Comparison
// ---------------------------------------------------------------------------

struct Uuid {
    hi: int,
    lo: int
}

pub fn uuid_nil() -> Uuid {
    return Uuid { hi: 0, lo: 0 }
}

pub fn uuid_max() -> Uuid {
    return Uuid { hi: -1, lo: -1 }
}

pub fn uuid_from_parts(hi: int, lo: int) -> Uuid {
    return Uuid { hi: hi, lo: lo }
}

pub fn uuid_from_pair(pair: i64_buf) -> Uuid {
    return Uuid { hi: pair[0], lo: pair[1] }
}

pub fn uuid_is_nil(u: Uuid) -> int {
    if u.hi == 0 && u.lo == 0 { return 1 }
    return 0
}

pub fn uuid_is_max(u: Uuid) -> int {
    if u.hi == -1 && u.lo == -1 { return 1 }
    return 0
}

pub fn uuid_eq(a: Uuid, b: Uuid) -> int {
    if a.hi == b.hi && a.lo == b.lo { return 1 }
    return 0
}

// Unsigned 128-bit big-endian lexicographical comparison (-1, 0, +1).
pub fn uuid_cmp(a: Uuid, b: Uuid) -> int {
    let sign = 1 << 63
    let ahi = a.hi ^ sign
    let bhi = b.hi ^ sign
    if ahi < bhi { return -1 }
    if ahi > bhi { return 1 }
    let alo = a.lo ^ sign
    let blo = b.lo ^ sign
    if alo < blo { return -1 }
    if alo > blo { return 1 }
    return 0
}

pub fn uuid_version(u: Uuid) -> int {
    return (u.hi >> 12) & 15
}

// Returns RFC 9562 variant nibble class: 0=NCS, 2=RFC9562(10xx), 6=Microsoft, 7=Future
pub fn uuid_variant(u: Uuid) -> int {
    if ((u.lo >> 63) & 1) == 0 { return 0 }
    if ((u.lo >> 62) & 1) == 0 { return 2 }
    if ((u.lo >> 61) & 1) == 0 { return 6 }
    return 7
}

pub fn uuid_v7_timestamp_ms(u: Uuid) -> int {
    return (u.hi >> 16) & 281474976710655
}

pub fn uuid_v7_seq(u: Uuid) -> int {
    return u.hi & 4095
}

pub fn uuid_to_bytes(u: Uuid, mut dst: u8_buf, off: int) -> int {
    dst[off] = (u.hi >> 56) & 255
    dst[off + 1] = (u.hi >> 48) & 255
    dst[off + 2] = (u.hi >> 40) & 255
    dst[off + 3] = (u.hi >> 32) & 255
    dst[off + 4] = (u.hi >> 24) & 255
    dst[off + 5] = (u.hi >> 16) & 255
    dst[off + 6] = (u.hi >> 8) & 255
    dst[off + 7] = u.hi & 255
    dst[off + 8] = (u.lo >> 56) & 255
    dst[off + 9] = (u.lo >> 48) & 255
    dst[off + 10] = (u.lo >> 40) & 255
    dst[off + 11] = (u.lo >> 32) & 255
    dst[off + 12] = (u.lo >> 24) & 255
    dst[off + 13] = (u.lo >> 16) & 255
    dst[off + 14] = (u.lo >> 8) & 255
    dst[off + 15] = u.lo & 255
    return 16
}

pub fn uuid_from_bytes(src: u8_buf, off: int) -> Uuid {
    let hi = (src[off] << 56) + (src[off + 1] << 48) + (src[off + 2] << 40) + (src[off + 3] << 32) +
             (src[off + 4] << 24) + (src[off + 5] << 16) + (src[off + 6] << 8) + src[off + 7]
    let lo = (src[off + 8] << 56) + (src[off + 9] << 48) + (src[off + 10] << 40) + (src[off + 11] << 32) +
             (src[off + 12] << 24) + (src[off + 13] << 16) + (src[off + 14] << 8) + src[off + 15]
    return Uuid { hi: hi, lo: lo }
}

// ---------------------------------------------------------------------------
// 2. CRC-8/SMBUS & RFC 9562 UUIDv8 ("Prefixed + Timestamp + Random + CRC-8")
// ---------------------------------------------------------------------------

fn uuid_crc8_byte(crc_in: int, b: int) -> int {
    mut c = (crc_in ^ (b & 255)) & 255
    mut i = 0
    while i < 8 {
        if (c & 128) != 0 {
            c = ((c << 1) ^ 7) & 255
        } else {
            c = (c << 1) & 255
        }
        i += 1
    }
    return c
}

fn uuid_crc8_15(hi: int, lo: int) -> int {
    mut c = 0
    mut sh = 56
    while sh >= 0 {
        c = uuid_crc8_byte(c, (hi >> sh) & 255)
        sh -= 8
    }
    sh = 56
    while sh >= 8 {
        c = uuid_crc8_byte(c, (lo >> sh) & 255)
        sh -= 8
    }
    return c
}

pub fn uuid_v8_custom(custom_a48: int, custom_b12: int, custom_c62: int) -> Uuid {
    let hi = ((custom_a48 & 281474976710655) << 16) + (8 << 12) + (custom_b12 & 4095)
    let lo = (2 << 62) + (custom_c62 & 4611686018427387903)
    return Uuid { hi: hi, lo: lo }
}

// Prefixed RFC 9562 UUIDv8 layout:
//   hi: [prefix16 (63..48)] [unix_ms_hi32 (47..16)] [ver=8 (15..12)] [unix_ms_lo12 (11..0)]
//   lo: [var=10 (63..62)]   [rand54 (61..8)]         [crc8 (7..0)]
pub fn uuid_v8_prefixed_make(prefix16: int, unix_ms44: int, rand54: int) -> Uuid {
    let pfx = prefix16 & 65535
    let ts = unix_ms44 & 17592186044415
    let ts_hi = (ts >> 12) & 4294967295
    let ts_lo = ts & 4095
    let hi = (pfx << 48) + (ts_hi << 16) + (8 << 12) + ts_lo
    let lo_nocrc = (2 << 62) + ((rand54 & 18014398509481983) << 8)
    let crc = uuid_crc8_15(hi, lo_nocrc)
    return Uuid { hi: hi, lo: lo_nocrc + crc }
}

pub fn uuid_v8_prefix(u: Uuid) -> int {
    return (u.hi >> 48) & 65535
}

pub fn uuid_v8_timestamp_ms(u: Uuid) -> int {
    let hi32 = (u.hi >> 16) & 4294967295
    let lo12 = u.hi & 4095
    return (hi32 << 12) + lo12
}

pub fn uuid_v8_verify_crc8(u: Uuid) -> int {
    if uuid_version(u) != 8 || uuid_variant(u) != 2 { return 0 }
    let expect = uuid_crc8_15(u.hi, u.lo)
    if (u.lo & 255) == expect { return 1 }
    return 0
}

// ---------------------------------------------------------------------------
// 3. Batched CSPRNG & Strict Monotonic Generator (`UuidGen`, `UuidSharedGen`)
// ---------------------------------------------------------------------------

struct UuidGen {
    ent: u8_buf,
    // meta[0]=ent_pos (bytes), meta[1]=last_ms, meta[2]=last_seq (0..4095)
    meta: i64_buf
}

pub fn uuid_gen_new() -> UuidGen {
    mut m = i64_buf(4)
    m[0] = 4096
    m[1] = -1
    m[2] = 0
    return UuidGen {
        ent: u8_buf(4096),
        meta: m
    }
}

fn uuid_ent_next64(mut g: UuidGen) -> int {
    mut pos = g.meta[0]
    if pos + 8 > 4096 {
        let _rc = io_random(g.ent, 0, 4096)
        pos = 0
    }
    let v = u8_le(g.ent, pos, 8)
    g.meta[0] = pos + 8
    return v
}

pub fn uuid_v4(mut g: UuidGen) -> Uuid {
    let r0 = uuid_ent_next64(g)
    let r1 = uuid_ent_next64(g)
    let hi = (((r0 >> 16) & 281474976710655) << 16) + (4 << 12) + (r0 & 4095)
    let lo = (2 << 62) + (r1 & 4611686018427387903)
    return Uuid { hi: hi, lo: lo }
}

// Generates a strict-monotonic RFC 9562 §6.2 UUIDv7 for explicit `unix_ms`.
pub fn uuid_v7_at(mut g: UuidGen, unix_ms: int) -> Uuid {
    let r = uuid_ent_next64(g)
    mut ts = unix_ms
    if ts < 0 { ts = 0 }
    let last_ms = g.meta[1]
    if ts > last_ms {
        g.meta[1] = ts
        // Seed lower 11 bits randomly so >= 2048 calls/ms advance cleanly before ms carry
        g.meta[2] = (r >> 51) & 2047
    } else {
        mut seq = g.meta[2] + 1
        if seq >= 4096 {
            g.meta[1] = last_ms + 1
            seq = 0
        }
        g.meta[2] = seq
        ts = g.meta[1]
    }
    let hi = ((ts & 281474976710655) << 16) + (7 << 12) + (g.meta[2] & 4095)
    let lo = (2 << 62) + (r & 4611686018427387903)
    return Uuid { hi: hi, lo: lo }
}

pub fn uuid_v7(mut g: UuidGen) -> Uuid {
    return uuid_v7_at(g, io_now_ms())
}

pub fn uuid_v8_prefixed_at(mut g: UuidGen, prefix16: int, unix_ms: int) -> Uuid {
    let r = uuid_ent_next64(g)
    return uuid_v8_prefixed_make(prefix16, unix_ms, r)
}

pub fn uuid_v8_prefixed(mut g: UuidGen, prefix16: int) -> Uuid {
    return uuid_v8_prefixed_at(g, prefix16, io_now_ms())
}

pub fn uuid_v7_batch(mut g: UuidGen, mut out_hi: i64_buf, mut out_lo: i64_buf, count: int) -> int {
    mut i = 0
    mut now_ms = io_now_ms()
    while i < count {
        if i > 0 && (i & 1023) == 0 {
            now_ms = io_now_ms()
        }
        let u = uuid_v7_at(g, now_ms)
        out_hi[i] = u.hi
        out_lo[i] = u.lo
        i += 1
    }
    return count
}

struct UuidSharedGen {
    mu: Mutex<UuidGen>
}

pub fn uuid_shared_new() -> UuidSharedGen {
    return UuidSharedGen { mu: mutex(uuid_gen_new()) }
}

pub fn uuid_shared_v7_into(s: UuidSharedGen, mut out_pair: i64_buf) -> int {
    return s.mu.lock(g => {
        let u = uuid_v7(g)
        out_pair[0] = u.hi
        out_pair[1] = u.lo
        0
    })
}

pub fn uuid_shared_v7(s: UuidSharedGen) -> Uuid {
    mut pair = i64_buf(2)
    let _rc = uuid_shared_v7_into(s, pair)
    return Uuid { hi: pair[0], lo: pair[1] }
}

pub fn uuid_shared_v4(s: UuidSharedGen) -> Uuid {
    mut pair = i64_buf(2)
    let _rc = s.mu.lock(g => {
        let u = uuid_v4(g)
        pair[0] = u.hi
        pair[1] = u.lo
        0
    })
    return Uuid { hi: pair[0], lo: pair[1] }
}

pub fn uuid_shared_v8_prefixed(s: UuidSharedGen, prefix16: int) -> Uuid {
    mut pair = i64_buf(2)
    let _rc = s.mu.lock(g => {
        let u = uuid_v8_prefixed(g, prefix16)
        pair[0] = u.hi
        pair[1] = u.lo
        0
    })
    return Uuid { hi: pair[0], lo: pair[1] }
}

pub fn uuid_shared_v7_batch(s: UuidSharedGen, mut out_hi: i64_buf, mut out_lo: i64_buf, count: int) -> int {
    return s.mu.lock(g => uuid_v7_batch(g, out_hi, out_lo, count))
}

// ---------------------------------------------------------------------------
// 4. Zero-Alloc 16-Bit LUT Hex & Crockford Base32 (`ULID`) Codec
// ---------------------------------------------------------------------------

struct UuidCodec {
    hex_lo16: i64_buf,
    hex_hi16: i64_buf,
    hex_dec: i64_buf,
    b32_enc: u8_buf,
    b32_dec: i64_buf
}

fn uuid_init_hex_char(v: int, upper: int) -> int {
    if v < 10 { return 48 + v }
    if upper != 0 { return 65 + (v - 10) }
    return 97 + (v - 10)
}

pub fn uuid_codec_new() -> UuidCodec {
    mut lo16 = i64_buf(256)
    mut hi16 = i64_buf(256)
    mut b = 0
    while b < 256 {
        let n0 = (b >> 4) & 15
        let n1 = b & 15
        lo16[b] = uuid_init_hex_char(n0, 0) + (uuid_init_hex_char(n1, 0) << 8)
        hi16[b] = uuid_init_hex_char(n0, 1) + (uuid_init_hex_char(n1, 1) << 8)
        b += 1
    }

    mut hdec = i64_buf(256)
    mut i = 0
    while i < 256 { hdec[i] = -1; i += 1 }
    i = 0
    while i < 10 { hdec[48 + i] = i; i += 1 }
    i = 0
    while i < 6 { hdec[65 + i] = 10 + i; hdec[97 + i] = 10 + i; i += 1 }

    mut b32e = u8_buf(32)
    let _nw = u8_write_str(b32e, 0, "0123456789ABCDEFGHJKMNPQRSTVWXYZ")
    mut b32d = i64_buf(256)
    i = 0
    while i < 256 { b32d[i] = -1; i += 1 }
    i = 0
    while i < 32 {
        let ch = b32e[i]
        b32d[ch] = i
        if ch >= 65 && ch <= 90 {
            b32d[ch + 32] = i
        }
        i += 1
    }
    // Crockford ambiguities: O/o -> 0, I/i/L/l -> 1
    b32d[79] = 0; b32d[111] = 0
    b32d[73] = 1; b32d[105] = 1
    b32d[76] = 1; b32d[108] = 1

    return UuidCodec {
        hex_lo16: lo16,
        hex_hi16: hi16,
        hex_dec: hdec,
        b32_enc: b32e,
        b32_dec: b32d
    }
}

fn uuid_fmt_hyphen_with_lut(lut: i64_buf, u: Uuid, mut dst: u8_buf, off: int) -> int {
    u8_put_le(dst, off, 2, lut[(u.hi >> 56) & 255])
    u8_put_le(dst, off + 2, 2, lut[(u.hi >> 48) & 255])
    u8_put_le(dst, off + 4, 2, lut[(u.hi >> 40) & 255])
    u8_put_le(dst, off + 6, 2, lut[(u.hi >> 32) & 255])
    dst[off + 8] = 45
    u8_put_le(dst, off + 9, 2, lut[(u.hi >> 24) & 255])
    u8_put_le(dst, off + 11, 2, lut[(u.hi >> 16) & 255])
    dst[off + 13] = 45
    u8_put_le(dst, off + 14, 2, lut[(u.hi >> 8) & 255])
    u8_put_le(dst, off + 16, 2, lut[u.hi & 255])
    dst[off + 18] = 45
    u8_put_le(dst, off + 19, 2, lut[(u.lo >> 56) & 255])
    u8_put_le(dst, off + 21, 2, lut[(u.lo >> 48) & 255])
    dst[off + 23] = 45
    u8_put_le(dst, off + 24, 2, lut[(u.lo >> 40) & 255])
    u8_put_le(dst, off + 26, 2, lut[(u.lo >> 32) & 255])
    u8_put_le(dst, off + 28, 2, lut[(u.lo >> 24) & 255])
    u8_put_le(dst, off + 30, 2, lut[(u.lo >> 16) & 255])
    u8_put_le(dst, off + 32, 2, lut[(u.lo >> 8) & 255])
    u8_put_le(dst, off + 34, 2, lut[u.lo & 255])
    return 36
}

pub fn uuid_fmt_hyphen(c: UuidCodec, u: Uuid, mut dst: u8_buf, off: int) -> int {
    return uuid_fmt_hyphen_with_lut(c.hex_lo16, u, dst, off)
}

pub fn uuid_fmt_hyphen_upper(c: UuidCodec, u: Uuid, mut dst: u8_buf, off: int) -> int {
    return uuid_fmt_hyphen_with_lut(c.hex_hi16, u, dst, off)
}

pub fn uuid_fmt_simple(c: UuidCodec, u: Uuid, mut dst: u8_buf, off: int) -> int {
    let lut = c.hex_lo16
    u8_put_le(dst, off, 2, lut[(u.hi >> 56) & 255])
    u8_put_le(dst, off + 2, 2, lut[(u.hi >> 48) & 255])
    u8_put_le(dst, off + 4, 2, lut[(u.hi >> 40) & 255])
    u8_put_le(dst, off + 6, 2, lut[(u.hi >> 32) & 255])
    u8_put_le(dst, off + 8, 2, lut[(u.hi >> 24) & 255])
    u8_put_le(dst, off + 10, 2, lut[(u.hi >> 16) & 255])
    u8_put_le(dst, off + 12, 2, lut[(u.hi >> 8) & 255])
    u8_put_le(dst, off + 14, 2, lut[u.hi & 255])
    u8_put_le(dst, off + 16, 2, lut[(u.lo >> 56) & 255])
    u8_put_le(dst, off + 18, 2, lut[(u.lo >> 48) & 255])
    u8_put_le(dst, off + 20, 2, lut[(u.lo >> 40) & 255])
    u8_put_le(dst, off + 22, 2, lut[(u.lo >> 32) & 255])
    u8_put_le(dst, off + 24, 2, lut[(u.lo >> 24) & 255])
    u8_put_le(dst, off + 26, 2, lut[(u.lo >> 16) & 255])
    u8_put_le(dst, off + 28, 2, lut[(u.lo >> 8) & 255])
    u8_put_le(dst, off + 30, 2, lut[u.lo & 255])
    return 32
}

// Encodes 128-bit big-endian (hi, lo) into 26 Crockford Base32 chars (ULID bit alignment).
// Char 0 = top 3 bits (0..7); chars 1..25 = 25 * 5 = 125 bits MSB-first. Returns 26.
pub fn uuid_fmt_base32(c: UuidCodec, u: Uuid, mut dst: u8_buf, off: int) -> int {
    let e = c.b32_enc
    dst[off] = e[(u.hi >> 61) & 7]
    dst[off + 1] = e[(u.hi >> 56) & 31]
    dst[off + 2] = e[(u.hi >> 51) & 31]
    dst[off + 3] = e[(u.hi >> 46) & 31]
    dst[off + 4] = e[(u.hi >> 41) & 31]
    dst[off + 5] = e[(u.hi >> 36) & 31]
    dst[off + 6] = e[(u.hi >> 31) & 31]
    dst[off + 7] = e[(u.hi >> 26) & 31]
    dst[off + 8] = e[(u.hi >> 21) & 31]
    dst[off + 9] = e[(u.hi >> 16) & 31]
    dst[off + 10] = e[(u.hi >> 11) & 31]
    dst[off + 11] = e[(u.hi >> 6) & 31]
    dst[off + 12] = e[(u.hi >> 1) & 31]
    dst[off + 13] = e[((u.hi & 1) << 4) + ((u.lo >> 60) & 15)]
    dst[off + 14] = e[(u.lo >> 55) & 31]
    dst[off + 15] = e[(u.lo >> 50) & 31]
    dst[off + 16] = e[(u.lo >> 45) & 31]
    dst[off + 17] = e[(u.lo >> 40) & 31]
    dst[off + 18] = e[(u.lo >> 35) & 31]
    dst[off + 19] = e[(u.lo >> 30) & 31]
    dst[off + 20] = e[(u.lo >> 25) & 31]
    dst[off + 21] = e[(u.lo >> 20) & 31]
    dst[off + 22] = e[(u.lo >> 15) & 31]
    dst[off + 23] = e[(u.lo >> 10) & 31]
    dst[off + 24] = e[(u.lo >> 5) & 31]
    dst[off + 25] = e[u.lo & 31]
    return 26
}

pub fn uuid_to_str(c: UuidCodec, u: Uuid) -> str {
    mut b = u8_buf(36)
    let _n = uuid_fmt_hyphen(c, u, b, 0)
    return str_from_u8(b, 0, 36)
}

pub fn uuid_to_base32_str(c: UuidCodec, u: Uuid) -> str {
    mut b = u8_buf(26)
    let _n = uuid_fmt_base32(c, u, b, 0)
    return str_from_u8(b, 0, 26)
}

fn uuid_parse_hex8(hdec: i64_buf, src: u8_buf, off: int) -> int {
    mut acc = 0
    mut i = 0
    while i < 8 {
        let d = hdec[src[off + i]]
        if d < 0 { return -1 }
        acc = (acc << 4) + d
        i += 1
    }
    return acc
}

fn uuid_parse_hex4(hdec: i64_buf, src: u8_buf, off: int) -> int {
    let d0 = hdec[src[off]]
    let d1 = hdec[src[off + 1]]
    let d2 = hdec[src[off + 2]]
    let d3 = hdec[src[off + 3]]
    if d0 < 0 || d1 < 0 || d2 < 0 || d3 < 0 { return -1 }
    return (d0 << 12) + (d1 << 8) + (d2 << 4) + d3
}

fn uuid_parse_hex12(hdec: i64_buf, src: u8_buf, off: int) -> int {
    mut acc = 0
    mut i = 0
    while i < 12 {
        let d = hdec[src[off + i]]
        if d < 0 { return -1 }
        acc = (acc << 4) + d
        i += 1
    }
    return acc
}

// Parses 36-char hyphen hex, 38-char braced `{...}`, 32-char compact hex, or 26-char Base32/ULID.
// Writes out_pair[0] = hi, out_pair[1] = lo. Returns 0 on success, < 0 on error.
pub fn uuid_parse_buf(c: UuidCodec, src: u8_buf, off: int, n: int, mut out_pair: i64_buf) -> int {
    mut p = off
    mut ln = n
    if ln == 38 {
        if src[p] != 123 || src[p + 37] != 125 { return -1 }
        p += 1
        ln = 36
    }

    let h = c.hex_dec
    if ln == 36 {
        if src[p + 8] != 45 || src[p + 13] != 45 || src[p + 18] != 45 || src[p + 23] != 45 {
            return -2
        }
        let g1 = uuid_parse_hex8(h, src, p)
        let g2 = uuid_parse_hex4(h, src, p + 9)
        let g3 = uuid_parse_hex4(h, src, p + 14)
        let g4 = uuid_parse_hex4(h, src, p + 19)
        let g5 = uuid_parse_hex12(h, src, p + 24)
        if g1 < 0 || g2 < 0 || g3 < 0 || g4 < 0 || g5 < 0 { return -3 }
        out_pair[0] = (g1 << 32) + (g2 << 16) + g3
        out_pair[1] = (g4 << 48) + g5
        return 0
    }

    if ln == 32 {
        let hi_h = uuid_parse_hex8(h, src, p)
        let hi_l = uuid_parse_hex8(h, src, p + 8)
        let lo_h = uuid_parse_hex8(h, src, p + 16)
        let lo_l = uuid_parse_hex8(h, src, p + 24)
        if hi_h < 0 || hi_l < 0 || lo_h < 0 || lo_l < 0 { return -3 }
        out_pair[0] = (hi_h << 32) + hi_l
        out_pair[1] = (lo_h << 32) + lo_l
        return 0
    }

    if ln == 26 {
        let d = c.b32_dec
        let v0 = d[src[p]]
        if v0 < 0 || v0 > 7 { return -4 }

        mut hi = v0 << 61
        mut i = 1
        while i <= 12 {
            let vi = d[src[p + i]]
            if vi < 0 { return -4 }
            hi += vi << (61 - i * 5)
            i += 1
        }
        let v13 = d[src[p + 13]]
        if v13 < 0 { return -4 }
        hi += (v13 >> 4) & 1

        mut lo = (v13 & 15) << 60
        mut j = 0
        while j < 12 {
            let vj = d[src[p + 14 + j]]
            if vj < 0 { return -4 }
            lo += vj << (55 - j * 5)
            j += 1
        }
        out_pair[0] = hi
        out_pair[1] = lo
        return 0
    }

    return -1
}

pub fn uuid_parse_str(c: UuidCodec, s: str, mut out_pair: i64_buf) -> int {
    let n = len(s)
    if n != 26 && n != 32 && n != 36 && n != 38 { return -1 }
    mut b = u8_buf(40)
    let _nw = u8_write_str(b, 0, s)
    return uuid_parse_buf(c, b, 0, n, out_pair)
}
