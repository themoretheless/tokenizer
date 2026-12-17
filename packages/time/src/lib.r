// time — Zero-Allocation, Nanosecond DateTime, DateOnly, TimeOnly, Duration & Instant in Pure Rush 0.1.0
//
// Features:
//   - `Duration` & monotonic `Instant` (`clock_ns()`)
//   - `DateOnly` with Howard Hinnant O(1) civil<->days math (proleptic Gregorian, negative/pre-1970 & multi-millennia safe)
//   - `TimeOnly` with nanosecond resolution and wrapping arithmetic across midnight
//   - `DateTime` (`unix_secs: int, nsec: int, offset_sec: int`) with nanosecond precision & zero year-2262 overflow
//   - Zero-alloc `TimeCodec` with 16-bit 2-digit LUT (`u8_put_le`) for RFC 3339 / ISO 8601 & RFC 9110 HTTP-date (IMF-fixdate)
//   - Strict zero-alloc parsers (`date_parse_iso`, `time_parse_iso`, `dt_parse_rfc3339`, `dt_parse_http_date`, `dt_parse_rfc9557`)
//   - Full IANA `TimeZone` & UTC support: RFC 8536 TZif v1/v2/v3 parser, POSIX TZ DST rules (both hemispheres, post-2038),
//     host `/etc/localtime` (`tz_local`), O(log N) conversions, DST gap/fold disambiguation, and RFC 9557 `[Zone/Name]`

// ---------------------------------------------------------------------------
// 1. Euclidean Floor Math, `Duration` & Monotonic `Instant`
// ---------------------------------------------------------------------------

fn tm_floor_div(a: int, b: int) -> int {
    mut q = a / b
    if (a ^ b) < 0 && q * b != a { q -= 1 }
    return q
}

fn tm_floor_mod(a: int, b: int) -> int {
    let r = a % b
    if r < 0 { return r + b }
    return r
}

struct Duration {
    ns: int
}

pub fn dur_zero() -> Duration { return Duration { ns: 0 } }
pub fn dur_from_ns(ns: int) -> Duration { return Duration { ns: ns } }
pub fn dur_from_us(us: int) -> Duration { return Duration { ns: us * 1000 } }
pub fn dur_from_ms(ms: int) -> Duration { return Duration { ns: ms * 1000000 } }
pub fn dur_from_secs(s: int) -> Duration { return Duration { ns: s * 1000000000 } }
pub fn dur_from_mins(m: int) -> Duration { return Duration { ns: m * 60000000000 } }
pub fn dur_from_hours(h: int) -> Duration { return Duration { ns: h * 3600000000000 } }
pub fn dur_from_days(d: int) -> Duration { return Duration { ns: d * 86400000000000 } }

pub fn dur_ns(d: Duration) -> int { return d.ns }
pub fn dur_us(d: Duration) -> int { return d.ns / 1000 }
pub fn dur_ms(d: Duration) -> int { return d.ns / 1000000 }
pub fn dur_secs(d: Duration) -> int { return d.ns / 1000000000 }

pub fn dur_abs(d: Duration) -> Duration {
    if d.ns < 0 { return Duration { ns: 0 - d.ns } }
    return d
}

pub fn dur_neg(d: Duration) -> Duration { return Duration { ns: 0 - d.ns } }
pub fn dur_add(a: Duration, b: Duration) -> Duration { return Duration { ns: a.ns + b.ns } }
pub fn dur_sub(a: Duration, b: Duration) -> Duration { return Duration { ns: a.ns - b.ns } }
pub fn dur_mul(d: Duration, k: int) -> Duration { return Duration { ns: d.ns * k } }

pub fn dur_cmp(a: Duration, b: Duration) -> int {
    if a.ns < b.ns { return -1 }
    if a.ns > b.ns { return 1 }
    return 0
}

struct Instant {
    mono_ns: int
}

pub fn instant_now() -> Instant { return Instant { mono_ns: clock_ns() } }
pub fn instant_diff(t1: Instant, t0: Instant) -> Duration { return Duration { ns: t1.mono_ns - t0.mono_ns } }
pub fn instant_elapsed(t0: Instant) -> Duration { return Duration { ns: clock_ns() - t0.mono_ns } }
pub fn instant_add(t0: Instant, d: Duration) -> Instant { return Instant { mono_ns: t0.mono_ns + d.ns } }

// ---------------------------------------------------------------------------
// 2. `DateOnly` — Howard Hinnant O(1) Civil Calendar
// ---------------------------------------------------------------------------

struct DateOnly {
    days: int
}

pub fn date_is_leap_year(y: int) -> int {
    if tm_floor_mod(y, 4) == 0 && (tm_floor_mod(y, 100) != 0 || tm_floor_mod(y, 400) == 0) {
        return 1
    }
    return 0
}

pub fn date_days_in_month(y: int, m: int) -> int {
    if m < 1 || m > 12 { return 0 }
    if m == 2 {
        if date_is_leap_year(y) != 0 { return 29 }
        return 28
    }
    if m == 4 || m == 6 || m == 9 || m == 11 { return 30 }
    return 31
}

fn tm_days_from_civil(y: int, m: int, d: int) -> int {
    mut yr = y
    if m <= 2 { yr -= 1 }
    let era = tm_floor_div(yr, 400)
    let yoe = yr - era * 400
    mut mp = m - 3
    if m <= 2 { mp = m + 9 }
    let doy = (153 * mp + 2) / 5 + d - 1
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
    return era * 146097 + doe - 719468
}

pub fn date_ymd_into(d: DateOnly, mut out: i64_buf) -> int {
    let z = d.days + 719468
    let era = tm_floor_div(z, 146097)
    let doe = z - era * 146097
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
    mut y = yoe + era * 400
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    let mp = (5 * doy + 2) / 153
    let day = doy - (153 * mp + 2) / 5 + 1
    mut month = mp + 3
    if mp >= 10 { month = mp - 9 }
    if month <= 2 { y += 1 }
    out[0] = y
    out[1] = month
    out[2] = day
    return 0
}

pub fn date_from_epoch_days(days: int) -> DateOnly { return DateOnly { days: days } }

pub fn date_from_ymd(y: int, m: int, d: int) -> DateOnly {
    return DateOnly { days: tm_days_from_civil(y, m, d) }
}

pub fn date_try_from_ymd(y: int, m: int, d: int, mut out_days: i64_buf) -> int {
    let dim = date_days_in_month(y, m)
    if dim <= 0 || d < 1 || d > dim { return -1 }
    out_days[0] = tm_days_from_civil(y, m, d)
    return 0
}

pub fn date_year(d: DateOnly) -> int {
    mut tmp = i64_buf(4)
    let _rc = date_ymd_into(d, tmp)
    return tmp[0]
}

pub fn date_month(d: DateOnly) -> int {
    mut tmp = i64_buf(4)
    let _rc = date_ymd_into(d, tmp)
    return tmp[1]
}

pub fn date_day(d: DateOnly) -> int {
    mut tmp = i64_buf(4)
    let _rc = date_ymd_into(d, tmp)
    return tmp[2]
}

// ISO 8601 weekday: 1=Monday .. 7=Sunday. (1970-01-01 days=0 is Thursday=4).
pub fn date_weekday(d: DateOnly) -> int {
    return tm_floor_mod(d.days + 3, 7) + 1
}

pub fn date_day_of_year(d: DateOnly) -> int {
    mut tmp = i64_buf(4)
    let _rc = date_ymd_into(d, tmp)
    let jan1 = tm_days_from_civil(tmp[0], 1, 1)
    return d.days - jan1 + 1
}

pub fn date_add_days(d: DateOnly, n: int) -> DateOnly { return DateOnly { days: d.days + n } }
pub fn date_diff_days(a: DateOnly, b: DateOnly) -> int { return a.days - b.days }

pub fn date_add_months(d: DateOnly, months: int) -> DateOnly {
    mut tmp = i64_buf(4)
    let _rc = date_ymd_into(d, tmp)
    let total_m = tmp[0] * 12 + (tmp[1] - 1) + months
    let ny = tm_floor_div(total_m, 12)
    let nm = tm_floor_mod(total_m, 12) + 1
    let max_d = date_days_in_month(ny, nm)
    mut nd = tmp[2]
    if nd > max_d { nd = max_d }
    return DateOnly { days: tm_days_from_civil(ny, nm, nd) }
}

pub fn date_add_years(d: DateOnly, years: int) -> DateOnly {
    return date_add_months(d, years * 12)
}

pub fn date_cmp(a: DateOnly, b: DateOnly) -> int {
    if a.days < b.days { return -1 }
    if a.days > b.days { return 1 }
    return 0
}

// ---------------------------------------------------------------------------
// 3. `TimeOnly` — Nanosecond Time-of-Day (`0 .. 86_399_999_999_999`)
// ---------------------------------------------------------------------------

struct TimeOnly {
    ns_of_day: int
}

pub fn time_from_ns_of_day(ns: int) -> TimeOnly {
    return TimeOnly { ns_of_day: tm_floor_mod(ns, 86400000000000) }
}

pub fn time_from_hms(h: int, m: int, s: int) -> TimeOnly {
    let total = (h * 3600 + m * 60 + s) * 1000000000
    return TimeOnly { ns_of_day: tm_floor_mod(total, 86400000000000) }
}

pub fn time_from_hms_ns(h: int, m: int, s: int, ns: int) -> TimeOnly {
    let total = (h * 3600 + m * 60 + s) * 1000000000 + ns
    return TimeOnly { ns_of_day: tm_floor_mod(total, 86400000000000) }
}

pub fn time_try_from_hms_ns(h: int, m: int, s: int, ns: int, mut out_ns: i64_buf) -> int {
    if h < 0 || h > 23 || m < 0 || m > 59 || s < 0 || s > 59 || ns < 0 || ns > 999999999 {
        return -1
    }
    out_ns[0] = (h * 3600 + m * 60 + s) * 1000000000 + ns
    return 0
}

pub fn time_hour(t: TimeOnly) -> int { return t.ns_of_day / 3600000000000 }
pub fn time_minute(t: TimeOnly) -> int { return (t.ns_of_day / 60000000000) % 60 }
pub fn time_second(t: TimeOnly) -> int { return (t.ns_of_day / 1000000000) % 60 }
pub fn time_millisecond(t: TimeOnly) -> int { return (t.ns_of_day / 1000000) % 1000 }
pub fn time_microsecond(t: TimeOnly) -> int { return (t.ns_of_day / 1000) % 1000 }
pub fn time_nanosecond(t: TimeOnly) -> int { return t.ns_of_day % 1000000000 }

pub fn time_add_duration(t: TimeOnly, d: Duration) -> TimeOnly {
    return TimeOnly { ns_of_day: tm_floor_mod(t.ns_of_day + d.ns, 86400000000000) }
}

pub fn time_diff(a: TimeOnly, b: TimeOnly) -> Duration {
    return Duration { ns: a.ns_of_day - b.ns_of_day }
}

pub fn time_cmp(a: TimeOnly, b: TimeOnly) -> int {
    if a.ns_of_day < b.ns_of_day { return -1 }
    if a.ns_of_day > b.ns_of_day { return 1 }
    return 0
}

// ---------------------------------------------------------------------------
// 4. `DateTime` — UTC + Offset, Nanosecond Precision, Multi-Millennia Safe
// ---------------------------------------------------------------------------

struct DateTime {
    unix_secs: int,
    nsec: int,
    offset_sec: int
}

fn dt_normalize(unix_secs: int, nsec: int, offset_sec: int) -> DateTime {
    let extra_s = tm_floor_div(nsec, 1000000000)
    let norm_ns = tm_floor_mod(nsec, 1000000000)
    return DateTime {
        unix_secs: unix_secs + extra_s,
        nsec: norm_ns,
        offset_sec: offset_sec
    }
}

pub fn dt_now_utc() -> DateTime {
    let ms = io_now_ms()
    return DateTime {
        unix_secs: tm_floor_div(ms, 1000),
        nsec: tm_floor_mod(ms, 1000) * 1000000,
        offset_sec: 0
    }
}

pub fn dt_now_offset(offset_sec: int) -> DateTime {
    let ms = io_now_ms()
    return DateTime {
        unix_secs: tm_floor_div(ms, 1000),
        nsec: tm_floor_mod(ms, 1000) * 1000000,
        offset_sec: offset_sec
    }
}

pub fn dt_from_unix_secs(s: int) -> DateTime {
    return DateTime { unix_secs: s, nsec: 0, offset_sec: 0 }
}

pub fn dt_from_unix_ms(ms: int) -> DateTime {
    return DateTime {
        unix_secs: tm_floor_div(ms, 1000),
        nsec: tm_floor_mod(ms, 1000) * 1000000,
        offset_sec: 0
    }
}

pub fn dt_from_unix_ns(ns: int) -> DateTime {
    return DateTime {
        unix_secs: tm_floor_div(ns, 1000000000),
        nsec: tm_floor_mod(ns, 1000000000),
        offset_sec: 0
    }
}

pub fn dt_from_triple(t: i64_buf) -> DateTime {
    return dt_normalize(t[0], t[1], t[2])
}

pub fn dt_from_date_time(d: DateOnly, t: TimeOnly, offset_sec: int) -> DateTime {
    let local_s = d.days * 86400 + t.ns_of_day / 1000000000
    let ns = t.ns_of_day % 1000000000
    return DateTime {
        unix_secs: local_s - offset_sec,
        nsec: ns,
        offset_sec: offset_sec
    }
}

pub fn dt_from_parts(y: int, m: int, d: int, hh: int, mm: int, ss: int, ns: int, offset_sec: int) -> DateTime {
    let days = tm_days_from_civil(y, m, d)
    let local_s = days * 86400 + hh * 3600 + mm * 60 + ss
    return dt_normalize(local_s - offset_sec, ns, offset_sec)
}

pub fn dt_try_from_ymd_hms(
    y: int,
    m: int,
    d: int,
    hh: int,
    mm: int,
    ss: int,
    offset_sec: int,
    mut out_triple: i64_buf
) -> int {
    let dim = date_days_in_month(y, m)
    if dim <= 0 || d < 1 || d > dim { return -1 }
    if hh < 0 || hh > 23 || mm < 0 || mm > 59 || ss < 0 || ss > 59 { return -2 }
    if offset_sec < -86399 || offset_sec > 86399 { return -3 }
    let days = tm_days_from_civil(y, m, d)
    let local_s = days * 86400 + hh * 3600 + mm * 60 + ss
    out_triple[0] = local_s - offset_sec
    out_triple[1] = 0
    out_triple[2] = offset_sec
    return 0
}

pub fn dt_to_utc(dt: DateTime) -> DateTime {
    return DateTime { unix_secs: dt.unix_secs, nsec: dt.nsec, offset_sec: 0 }
}

pub fn dt_with_offset(dt: DateTime, offset_sec: int) -> DateTime {
    return DateTime { unix_secs: dt.unix_secs, nsec: dt.nsec, offset_sec: offset_sec }
}

pub fn dt_date(dt: DateTime) -> DateOnly {
    let local_s = dt.unix_secs + dt.offset_sec
    return DateOnly { days: tm_floor_div(local_s, 86400) }
}

pub fn dt_time(dt: DateTime) -> TimeOnly {
    let local_s = dt.unix_secs + dt.offset_sec
    let sod = tm_floor_mod(local_s, 86400)
    return TimeOnly { ns_of_day: sod * 1000000000 + dt.nsec }
}

// Writes local calendar components into out[0..8]:
// [0]=year, [1]=month, [2]=day, [3]=hour, [4]=min, [5]=sec, [6]=nsec, [7]=offset_sec, [8]=weekday(1..7)
pub fn dt_parts_into(dt: DateTime, mut out: i64_buf) -> int {
    let local_s = dt.unix_secs + dt.offset_sec
    let days = tm_floor_div(local_s, 86400)
    let sod = tm_floor_mod(local_s, 86400)
    let _rc = date_ymd_into(DateOnly { days: days }, out)
    out[3] = sod / 3600
    out[4] = (sod / 60) % 60
    out[5] = sod % 60
    out[6] = dt.nsec
    out[7] = dt.offset_sec
    out[8] = tm_floor_mod(days + 3, 7) + 1
    return 0
}

pub fn dt_unix_secs(dt: DateTime) -> int { return dt.unix_secs }
pub fn dt_unix_ms(dt: DateTime) -> int { return dt.unix_secs * 1000 + dt.nsec / 1000000 }
pub fn dt_unix_ns(dt: DateTime) -> int { return dt.unix_secs * 1000000000 + dt.nsec }

pub fn dt_add(dt: DateTime, d: Duration) -> DateTime {
    let ds = tm_floor_div(d.ns, 1000000000)
    let dns = tm_floor_mod(d.ns, 1000000000)
    return dt_normalize(dt.unix_secs + ds, dt.nsec + dns, dt.offset_sec)
}

pub fn dt_sub(dt: DateTime, d: Duration) -> DateTime {
    return dt_add(dt, Duration { ns: 0 - d.ns })
}

pub fn dt_diff(a: DateTime, b: DateTime) -> Duration {
    return Duration { ns: (a.unix_secs - b.unix_secs) * 1000000000 + (a.nsec - b.nsec) }
}

pub fn dt_cmp(a: DateTime, b: DateTime) -> int {
    if a.unix_secs < b.unix_secs { return -1 }
    if a.unix_secs > b.unix_secs { return 1 }
    if a.nsec < b.nsec { return -1 }
    if a.nsec > b.nsec { return 1 }
    return 0
}

pub fn dt_eq_instant(a: DateTime, b: DateTime) -> int {
    if a.unix_secs == b.unix_secs && a.nsec == b.nsec { return 1 }
    return 0
}

pub fn dt_truncate_sec(dt: DateTime) -> DateTime {
    return DateTime { unix_secs: dt.unix_secs, nsec: 0, offset_sec: dt.offset_sec }
}

pub fn dt_truncate_min(dt: DateTime) -> DateTime {
    let local_s = dt.unix_secs + dt.offset_sec
    let trunc_l = local_s - tm_floor_mod(local_s, 60)
    return DateTime { unix_secs: trunc_l - dt.offset_sec, nsec: 0, offset_sec: dt.offset_sec }
}

pub fn dt_truncate_hour(dt: DateTime) -> DateTime {
    let local_s = dt.unix_secs + dt.offset_sec
    let trunc_l = local_s - tm_floor_mod(local_s, 3600)
    return DateTime { unix_secs: trunc_l - dt.offset_sec, nsec: 0, offset_sec: dt.offset_sec }
}

pub fn dt_start_of_day(dt: DateTime) -> DateTime {
    let local_s = dt.unix_secs + dt.offset_sec
    let trunc_l = local_s - tm_floor_mod(local_s, 86400)
    return DateTime { unix_secs: trunc_l - dt.offset_sec, nsec: 0, offset_sec: dt.offset_sec }
}

// ---------------------------------------------------------------------------
// 5. Zero-Alloc 16-Bit LUT Formatting (`TimeCodec`: RFC 3339 & RFC 9110 HTTP-date)
// ---------------------------------------------------------------------------

struct TimeCodec {
    d2_lut16: i64_buf,
    dow3: u8_buf,
    mon3: u8_buf
}

pub fn time_codec_new() -> TimeCodec {
    mut lut = i64_buf(100)
    mut i = 0
    while i < 100 {
        let d0 = 48 + i / 10
        let d1 = 48 + (i % 10)
        lut[i] = d0 + (d1 << 8)
        i += 1
    }
    mut dow = u8_buf(24)
    let _w1 = u8_write_str(dow, 0, "MonTueWedThuFriSatSun")
    mut mon = u8_buf(40)
    let _w2 = u8_write_str(mon, 0, "JanFebMarAprMayJunJulAugSepOctNovDec")
    return TimeCodec {
        d2_lut16: lut,
        dow3: dow,
        mon3: mon
    }
}

fn tm_fmt_year(lut: i64_buf, y: int, mut dst: u8_buf, off: int) -> int {
    mut p = off
    mut yr = y
    if yr < 0 {
        dst[p] = 45
        p += 1
        yr = 0 - yr
    }
    if yr <= 9999 {
        u8_put_le(dst, p, 2, lut[yr / 100])
        u8_put_le(dst, p + 2, 2, lut[yr % 100])
        return p + 4
    }
    return p + u8_write_int(dst, p, yr)
}

fn tm_fmt_ymd_parts(lut: i64_buf, y: int, m: int, d: int, mut dst: u8_buf, off: int) -> int {
    mut p = tm_fmt_year(lut, y, dst, off)
    dst[p] = 45
    u8_put_le(dst, p + 1, 2, lut[m])
    dst[p + 3] = 45
    u8_put_le(dst, p + 4, 2, lut[d])
    return p + 6
}

fn tm_fmt_hms_parts(
    lut: i64_buf,
    hh: int,
    mm: int,
    ss: int,
    ns: int,
    frac_digits: int,
    mut dst: u8_buf,
    off: int
) -> int {
    u8_put_le(dst, off, 2, lut[hh])
    dst[off + 2] = 58
    u8_put_le(dst, off + 3, 2, lut[mm])
    dst[off + 5] = 58
    u8_put_le(dst, off + 6, 2, lut[ss])
    mut p = off + 8
    if frac_digits <= 0 { return p }
    dst[p] = 46
    p += 1
    mut digits = frac_digits
    if digits > 9 { digits = 9 }
    mut div = 100000000
    mut i = 0
    while i < digits {
        dst[p + i] = 48 + ((ns / div) % 10)
        div = div / 10
        i += 1
    }
    return p + digits
}

pub fn date_fmt_iso(c: TimeCodec, d: DateOnly, mut dst: u8_buf, off: int) -> int {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    let end_p = tm_fmt_ymd_parts(c.d2_lut16, ymd[0], ymd[1], ymd[2], dst, off)
    return end_p - off
}

pub fn time_fmt_iso(c: TimeCodec, t: TimeOnly, frac_digits: int, mut dst: u8_buf, off: int) -> int {
    let hh = t.ns_of_day / 3600000000000
    let mm = (t.ns_of_day / 60000000000) % 60
    let ss = (t.ns_of_day / 1000000000) % 60
    let ns = t.ns_of_day % 1000000000
    let end_p = tm_fmt_hms_parts(c.d2_lut16, hh, mm, ss, ns, frac_digits, dst, off)
    return end_p - off
}

pub fn dt_fmt_rfc3339(c: TimeCodec, dt: DateTime, frac_digits: int, mut dst: u8_buf, off: int) -> int {
    let local_s = dt.unix_secs + dt.offset_sec
    let days = tm_floor_div(local_s, 86400)
    let sod = tm_floor_mod(local_s, 86400)
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(DateOnly { days: days }, ymd)

    let lut = c.d2_lut16
    mut p = tm_fmt_ymd_parts(lut, ymd[0], ymd[1], ymd[2], dst, off)
    dst[p] = 84 // 'T'
    p += 1
    p = tm_fmt_hms_parts(lut, sod / 3600, (sod / 60) % 60, sod % 60, dt.nsec, frac_digits, dst, p)

    if dt.offset_sec == 0 {
        dst[p] = 90 // 'Z'
        return p + 1 - off
    }
    mut osec = dt.offset_sec
    if osec < 0 {
        dst[p] = 45 // '-'
        osec = 0 - osec
    } else {
        dst[p] = 43 // '+'
    }
    let omin = osec / 60
    u8_put_le(dst, p + 1, 2, lut[(omin / 60) % 100])
    dst[p + 3] = 58
    u8_put_le(dst, p + 4, 2, lut[omin % 60])
    return p + 6 - off
}

// Formats UTC instant as exact 29-byte RFC 9110 IMF-fixdate: "Thu, 17 Dec 2026 10:24:43 GMT".
pub fn dt_fmt_http_date(c: TimeCodec, dt: DateTime, mut dst: u8_buf, off: int) -> int {
    let days = tm_floor_div(dt.unix_secs, 86400)
    let sod = tm_floor_mod(dt.unix_secs, 86400)
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(DateOnly { days: days }, ymd)
    let wd = tm_floor_mod(days + 3, 7)

    let lut = c.d2_lut16
    buf_copy(dst, off, c.dow3, wd * 3, 3)
    dst[off + 3] = 44 // ','
    dst[off + 4] = 32 // ' '
    u8_put_le(dst, off + 5, 2, lut[ymd[2]])
    dst[off + 7] = 32
    buf_copy(dst, off + 8, c.mon3, (ymd[1] - 1) * 3, 3)
    dst[off + 11] = 32
    mut p = tm_fmt_year(lut, ymd[0], dst, off + 12)
    dst[p] = 32
    p = tm_fmt_hms_parts(lut, sod / 3600, (sod / 60) % 60, sod % 60, 0, 0, dst, p + 1)
    let _g = u8_write_str(dst, p, " GMT")
    return p + 4 - off
}

pub fn dur_fmt_iso(dur: Duration, mut dst: u8_buf, off: int) -> int {
    mut p = off
    mut total = dur.ns
    if total == 0 {
        return u8_write_str(dst, p, "PT0S")
    }
    if total < 0 {
        dst[p] = 45
        p += 1
        total = 0 - total
    }
    p += u8_write_str(dst, p, "PT")
    let total_s = total / 1000000000
    let rem_ns = total % 1000000000
    let hrs = total_s / 3600
    let mins = (total_s / 60) % 60
    let secs = total_s % 60
    if hrs > 0 {
        p += u8_write_int(dst, p, hrs)
        dst[p] = 72; p += 1
    }
    if mins > 0 {
        p += u8_write_int(dst, p, mins)
        dst[p] = 77; p += 1
    }
    if secs > 0 || rem_ns > 0 || (hrs == 0 && mins == 0) {
        p += u8_write_int(dst, p, secs)
        if rem_ns > 0 {
            dst[p] = 46; p += 1
            mut div = 100000000
            mut rem = rem_ns
            while div > 0 && rem > 0 {
                let d = (rem_ns / div) % 10
                dst[p] = 48 + d
                p += 1
                rem = rem_ns % div
                div = div / 10
            }
        }
        dst[p] = 83; p += 1
    }
    return p - off
}

pub fn date_to_str(c: TimeCodec, d: DateOnly) -> str {
    mut b = u8_buf(16)
    let n = date_fmt_iso(c, d, b, 0)
    return str_from_u8(b, 0, n)
}

pub fn time_to_str(c: TimeCodec, t: TimeOnly, frac_digits: int) -> str {
    mut b = u8_buf(24)
    let n = time_fmt_iso(c, t, frac_digits, b, 0)
    return str_from_u8(b, 0, n)
}

pub fn dt_to_rfc3339_str(c: TimeCodec, dt: DateTime, frac_digits: int) -> str {
    mut b = u8_buf(48)
    let n = dt_fmt_rfc3339(c, dt, frac_digits, b, 0)
    return str_from_u8(b, 0, n)
}

pub fn dt_to_http_str(c: TimeCodec, dt: DateTime) -> str {
    mut b = u8_buf(36)
    let n = dt_fmt_http_date(c, dt, b, 0)
    return str_from_u8(b, 0, n)
}

// ---------------------------------------------------------------------------
// 6. Zero-Alloc Strict Parsers (`date_parse_iso`, `time_parse_iso`, `dt_parse_rfc3339`, `dt_parse_http_date`)
// ---------------------------------------------------------------------------

fn tm_parse_dig2(src: u8_buf, p: int) -> int {
    let d0 = src[p] - 48
    let d1 = src[p + 1] - 48
    if d0 < 0 || d0 > 9 || d1 < 0 || d1 > 9 { return -1 }
    return d0 * 10 + d1
}

fn tm_parse_dig4(src: u8_buf, p: int) -> int {
    let hi = tm_parse_dig2(src, p)
    let lo = tm_parse_dig2(src, p + 2)
    if hi < 0 || lo < 0 { return -1 }
    return hi * 100 + lo
}

pub fn date_parse_iso(src: u8_buf, off: int, n: int, mut out_days: i64_buf) -> int {
    if n != 10 { return -1 }
    if src[off + 4] != 45 || src[off + 7] != 45 { return -1 }
    let y = tm_parse_dig4(src, off)
    let m = tm_parse_dig2(src, off + 5)
    let d = tm_parse_dig2(src, off + 8)
    if y < 0 || m < 0 || d < 0 { return -1 }
    return date_try_from_ymd(y, m, d, out_days)
}

// Parses `HH:MM:SS` plus optional `.frac` inside `src[off .. off + n]`.
pub fn time_parse_iso(src: u8_buf, off: int, n: int, mut out_ns: i64_buf) -> int {
    if n < 8 { return -1 }
    if src[off + 2] != 58 || src[off + 5] != 58 { return -1 }
    let hh = tm_parse_dig2(src, off)
    let mm = tm_parse_dig2(src, off + 3)
    let ss = tm_parse_dig2(src, off + 6)
    mut ns = 0
    if n > 8 {
        if src[off + 8] != 46 || n == 9 { return -1 }
        mut pos = off + 9
        let end = off + n
        mut scale = 100000000
        while pos < end {
            let dig = src[pos] - 48
            if dig < 0 || dig > 9 { return -1 }
            if scale > 0 {
                ns += dig * scale
                scale = scale / 10
            }
            pos += 1
        }
    }
    return time_try_from_hms_ns(hh, mm, ss, ns, out_ns)
}

// Strict RFC 3339 parser (`T`/`t`/` `, optional `.frac`, `Z`/`z`/`±HH:MM`/`±HHMM`).
// Writes out_triple[0]=unix_secs, [1]=nsec, [2]=offset_sec. Returns 0 or < 0.
pub fn dt_parse_rfc3339(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    if n < 20 { return -1 }
    if src[off + 4] != 45 || src[off + 7] != 45 { return -1 }
    let sep = src[off + 10]
    if sep != 84 && sep != 116 && sep != 32 { return -1 }
    if src[off + 13] != 58 || src[off + 16] != 58 { return -1 }

    let y = tm_parse_dig4(src, off)
    let m = tm_parse_dig2(src, off + 5)
    let d = tm_parse_dig2(src, off + 8)
    let hh = tm_parse_dig2(src, off + 11)
    let mm = tm_parse_dig2(src, off + 14)
    let ss = tm_parse_dig2(src, off + 17)
    let dim = date_days_in_month(y, m)
    if y < 0 || dim <= 0 || d < 1 || d > dim { return -2 }
    if hh < 0 || hh > 23 || mm < 0 || mm > 59 || ss < 0 || ss > 59 { return -2 }

    mut p = off + 19
    let end = off + n
    mut ns = 0
    if p < end && src[p] == 46 {
        p += 1
        if p >= end { return -3 }
        mut fdigits = 0
        mut scale = 100000000
        while p < end {
            let dig = src[p] - 48
            if dig < 0 || dig > 9 { break }
            if scale > 0 {
                ns += dig * scale
                scale = scale / 10
            }
            fdigits += 1
            p += 1
        }
        if fdigits == 0 { return -3 }
    }

    if p >= end { return -4 }
    mut offset_sec = 0
    let tz = src[p]
    if tz == 90 || tz == 122 {
        if p + 1 != end { return -4 }
        offset_sec = 0
    } else if tz == 43 || tz == 45 {
        let rem = end - (p + 1)
        mut th = -1
        mut tm = -1
        if rem == 5 && src[p + 3] == 58 {
            th = tm_parse_dig2(src, p + 1)
            tm = tm_parse_dig2(src, p + 4)
        } else if rem == 4 {
            th = tm_parse_dig2(src, p + 1)
            tm = tm_parse_dig2(src, p + 3)
        } else {
            return -4
        }
        if th < 0 || th > 23 || tm < 0 || tm > 59 { return -4 }
        offset_sec = (th * 60 + tm) * 60
        if tz == 45 { offset_sec = 0 - offset_sec }
    } else {
        return -4
    }

    let days = tm_days_from_civil(y, m, d)
    let local_s = days * 86400 + hh * 3600 + mm * 60 + ss
    out_triple[0] = local_s - offset_sec
    out_triple[1] = ns
    out_triple[2] = offset_sec
    return 0
}

fn tm_parse_month3(src: u8_buf, p: int) -> int {
    let c0 = src[p]
    let c1 = src[p + 1]
    let c2 = src[p + 2]
    if c0 == 74 && c1 == 97 && c2 == 110 { return 1 }  // Jan
    if c0 == 70 && c1 == 101 && c2 == 98 { return 2 }  // Feb
    if c0 == 77 && c1 == 97 && c2 == 114 { return 3 }  // Mar
    if c0 == 65 && c1 == 112 && c2 == 114 { return 4 } // Apr
    if c0 == 77 && c1 == 97 && c2 == 121 { return 5 }  // May
    if c0 == 74 && c1 == 117 && c2 == 110 { return 6 } // Jun
    if c0 == 74 && c1 == 117 && c2 == 108 { return 7 } // Jul
    if c0 == 65 && c1 == 117 && c2 == 103 { return 8 } // Aug
    if c0 == 83 && c1 == 101 && c2 == 112 { return 9 } // Sep
    if c0 == 79 && c1 == 99 && c2 == 116 { return 10 } // Oct
    if c0 == 78 && c1 == 111 && c2 == 118 { return 11 }// Nov
    if c0 == 68 && c1 == 101 && c2 == 99 { return 12 } // Dec
    return -1
}

// Parses exact 29-byte RFC 9110 IMF-fixdate: "Thu, 17 Dec 2026 10:24:43 GMT".
pub fn dt_parse_http_date(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    if n != 29 { return -1 }
    if src[off + 3] != 44 || src[off + 4] != 32 || src[off + 7] != 32 || src[off + 11] != 32 || src[off + 16] != 32 || src[off + 25] != 32 {
        return -1
    }
    if src[off + 19] != 58 || src[off + 22] != 58 { return -1 }
    if u8_eq(src, off + 26, 3, "GMT") == 0 { return -1 }

    let d = tm_parse_dig2(src, off + 5)
    let m = tm_parse_month3(src, off + 8)
    let y = tm_parse_dig4(src, off + 12)
    let hh = tm_parse_dig2(src, off + 17)
    let mm = tm_parse_dig2(src, off + 20)
    let ss = tm_parse_dig2(src, off + 23)
    if y < 0 || m < 0 || d < 0 || hh < 0 || mm < 0 || ss < 0 { return -2 }
    return dt_try_from_ymd_hms(y, m, d, hh, mm, ss, 0, out_triple)
}

pub fn dt_parse_rfc3339_str(s: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n < 20 || n > 64 { return -1 }
    mut b = u8_buf(64)
    let _nw = u8_write_str(b, 0, s)
    return dt_parse_rfc3339(b, 0, n, out_triple)
}

pub fn dt_parse_http_date_str(s: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n != 29 { return -1 }
    mut b = u8_buf(32)
    let _nw = u8_write_str(b, 0, s)
    return dt_parse_http_date(b, 0, 29, out_triple)
}

// ---------------------------------------------------------------------------
// 7. IANA TimeZone & UTC (`TimeZone`, RFC 8536 TZif v1/v2/v3, POSIX TZ DST, RFC 9557)
// ---------------------------------------------------------------------------
//
// `meta` i64_buf(8):
//   [0] valid (1/0)
//   [1] timecnt
//   [2] typecnt
//   [3] default_tt (first standard ttinfo index, or 0)
//   [4] has_posix (1/0)
//   [5] kind (0 = UTC fast-path, 1 = fixed offset fast-path, 2 = full TZif)
//   [6] fixed_off
//   [7] fixed_abbr_len
//
// `posix` i64_buf(20):
//   [0] std_off (seconds east of UTC; inverted from POSIX TZ sign)
//   [1] std_abbr_off, [2] std_abbr_len
//   [3] has_dst (1/0)
//   [4] dst_off (seconds east of UTC)
//   [5] dst_abbr_off, [6] dst_abbr_len
//   [7..11]  start rule: [7]=kind(1=Mm.w.d, 2=Jn, 3=n), [8]=a, [9]=b, [10]=c, [11]=time_sec
//   [12..16] end rule:   [12]=kind, [13]=a, [14]=b, [15]=c, [16]=time_sec

struct TimeZone {
    name: str,
    trans_times: i64_buf,
    trans_types: u8_buf,
    tt_utoff: i64_buf,
    tt_isdst: u8_buf,
    tt_abbr_off: i64_buf,
    tt_abbr_len: i64_buf,
    abbr_buf: u8_buf,
    meta: i64_buf,
    posix: i64_buf
}

fn tm_be_u32(b: u8_buf, p: int) -> int {
    return ((b[p] & 255) << 24) + ((b[p + 1] & 255) << 16) + ((b[p + 2] & 255) << 8) + (b[p + 3] & 255)
}

fn tm_be_i32(b: u8_buf, p: int) -> int {
    let u = tm_be_u32(b, p)
    if u >= 2147483648 { return u - 4294967296 }
    return u
}

fn tm_be_i64(b: u8_buf, p: int) -> int {
    return (tm_be_u32(b, p) << 32) + tm_be_u32(b, p + 4)
}

fn tm_tz_invalid(name: str) -> TimeZone {
    mut tt = i64_buf(1)
    mut ttp = u8_buf(1)
    mut uo = i64_buf(1)
    mut id = u8_buf(1)
    mut ao = i64_buf(1)
    mut al = i64_buf(1)
    mut ab = u8_buf(1)
    mut m = i64_buf(8)
    mut px = i64_buf(20)
    return TimeZone {
        name: name,
        trans_times: tt,
        trans_types: ttp,
        tt_utoff: uo,
        tt_isdst: id,
        tt_abbr_off: ao,
        tt_abbr_len: al,
        abbr_buf: ab,
        meta: m,
        posix: px
    }
}

fn tm_is_ascii_alpha(ch: int) -> int {
    if (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) { return 1 }
    return 0
}

fn tm_posix_read_abbr(
    src: u8_buf,
    pos: int,
    end: int,
    mut abbr_buf: u8_buf,
    abbr_cursor: int,
    mut out_span: i64_buf
) -> int {
    if pos >= end { return -1 }
    mut p = pos
    mut c = abbr_cursor
    mut slen = 0
    if src[p] == 60 {
        // Angle-bracketed abbreviation: <+04>, <-03>, etc.
        p += 1
        let start_p = p
        while p < end && src[p] != 62 {
            if c + 1 >= len(abbr_buf) { return -1 }
            abbr_buf[c] = src[p]
            c += 1
            slen += 1
            p += 1
        }
        if p >= end || slen < 1 || start_p >= end { return -1 }
        p += 1 // skip '>'
    } else {
        while p < end && tm_is_ascii_alpha(src[p]) == 1 {
            if c + 1 >= len(abbr_buf) { return -1 }
            abbr_buf[c] = src[p]
            c += 1
            slen += 1
            p += 1
        }
        if slen < 3 { return -1 }
    }
    abbr_buf[c] = 0
    out_span[0] = abbr_cursor
    out_span[1] = slen
    out_span[2] = c + 1
    return p
}

fn tm_posix_read_hms(src: u8_buf, pos: int, end: int, mut out_sec: i64_buf) -> int {
    if pos >= end { return -1 }
    mut p = pos
    mut neg = 0
    if src[p] == 45 {
        neg = 1
        p += 1
    } else if src[p] == 43 {
        p += 1
    }
    if p >= end { return -1 }
    mut hrs = 0
    mut hdig = 0
    while p < end && hdig < 3 {
        let d = src[p] - 48
        if d < 0 || d > 9 { break }
        hrs = hrs * 10 + d
        hdig += 1
        p += 1
    }
    if hdig == 0 { return -1 }
    mut mins = 0
    mut secs = 0
    if p < end && src[p] == 58 {
        p += 1
        if p + 2 > end { return -1 }
        mins = tm_parse_dig2(src, p)
        if mins < 0 || mins > 59 { return -1 }
        p += 2
        if p < end && src[p] == 58 {
            p += 1
            if p + 2 > end { return -1 }
            secs = tm_parse_dig2(src, p)
            if secs < 0 || secs > 59 { return -1 }
            p += 2
        }
    }
    mut total = hrs * 3600 + mins * 60 + secs
    if neg == 1 { total = 0 - total }
    out_sec[0] = total
    return p
}

fn tm_posix_read_uint(src: u8_buf, pos: int, end: int, mut out_val: i64_buf) -> int {
    mut p = pos
    mut val = 0
    mut digs = 0
    while p < end {
        let d = src[p] - 48
        if d < 0 || d > 9 { break }
        val = val * 10 + d
        digs += 1
        p += 1
    }
    if digs == 0 { return -1 }
    out_val[0] = val
    return p
}

fn tm_posix_read_rule(src: u8_buf, pos: int, end: int, mut posix: i64_buf, base: int) -> int {
    if pos >= end { return -1 }
    mut p = pos
    mut tmp = i64_buf(2)
    if src[p] == 77 {
        // Mm.w.d
        p += 1
        p = tm_posix_read_uint(src, p, end, tmp)
        if p < 0 || tmp[0] < 1 || tmp[0] > 12 { return -1 }
        let m = tmp[0]
        if p >= end || src[p] != 46 { return -1 }
        p += 1
        p = tm_posix_read_uint(src, p, end, tmp)
        if p < 0 || tmp[0] < 1 || tmp[0] > 5 { return -1 }
        let w = tmp[0]
        if p >= end || src[p] != 46 { return -1 }
        p += 1
        p = tm_posix_read_uint(src, p, end, tmp)
        if p < 0 || tmp[0] < 0 || tmp[0] > 6 { return -1 }
        let d = tmp[0]
        posix[base] = 1
        posix[base + 1] = m
        posix[base + 2] = w
        posix[base + 3] = d
    } else if src[p] == 74 {
        // Jn (1..365, Feb 29 not counted)
        p += 1
        p = tm_posix_read_uint(src, p, end, tmp)
        if p < 0 || tmp[0] < 1 || tmp[0] > 365 { return -1 }
        posix[base] = 2
        posix[base + 1] = tmp[0]
        posix[base + 2] = 0
        posix[base + 3] = 0
    } else {
        // n (0..365, zero-based Julian day including Feb 29)
        p = tm_posix_read_uint(src, p, end, tmp)
        if p < 0 || tmp[0] < 0 || tmp[0] > 365 { return -1 }
        posix[base] = 3
        posix[base + 1] = tmp[0]
        posix[base + 2] = 0
        posix[base + 3] = 0
    }

    mut tsec = 7200 // default 02:00:00
    if p < end && src[p] == 47 {
        p += 1
        p = tm_posix_read_hms(src, p, end, tmp)
        if p < 0 { return -1 }
        tsec = tmp[0]
    }
    posix[base + 4] = tsec
    return p
}

fn tm_parse_posix_tz(
    src: u8_buf,
    start: int,
    end: int,
    mut abbr_buf: u8_buf,
    abbr_cursor: int,
    mut posix: i64_buf
) -> int {
    mut span = i64_buf(4)
    mut tmp = i64_buf(2)
    mut cur = abbr_cursor
    mut p = tm_posix_read_abbr(src, start, end, abbr_buf, cur, span)
    if p < 0 { return -1 }
    posix[1] = span[0]
    posix[2] = span[1]
    cur = span[2]

    p = tm_posix_read_hms(src, p, end, tmp)
    if p < 0 { return -1 }
    // POSIX TZ offset sign is inverted relative to UTC east-positive offset.
    let std_off = 0 - tmp[0]
    posix[0] = std_off

    if p >= end {
        posix[3] = 0
        return cur
    }

    // Read DST abbreviation
    p = tm_posix_read_abbr(src, p, end, abbr_buf, cur, span)
    if p < 0 { return -1 }
    posix[3] = 1
    posix[5] = span[0]
    posix[6] = span[1]
    cur = span[2]

    mut dst_off = std_off + 3600
    if p < end && src[p] != 44 {
        p = tm_posix_read_hms(src, p, end, tmp)
        if p < 0 { return -1 }
        dst_off = 0 - tmp[0]
    }
    posix[4] = dst_off

    if p >= end || src[p] != 44 { return -1 }
    p += 1
    p = tm_posix_read_rule(src, p, end, posix, 7)
    if p < 0 { return -1 }
    if p >= end || src[p] != 44 { return -1 }
    p += 1
    p = tm_posix_read_rule(src, p, end, posix, 12)
    if p < 0 { return -1 }
    if p != end { return -1 }
    return cur
}

fn tm_posix_transition_utc(year: int, posix: i64_buf, base: int, prev_off: int) -> int {
    let kind = posix[base]
    let a = posix[base + 1]
    let b = posix[base + 2]
    let c = posix[base + 3]
    let tsec = posix[base + 4]
    mut day_epoch = 0
    if kind == 1 {
        let days1 = tm_days_from_civil(year, a, 1)
        // 1970-01-01 was Thursday (4 in 0=Sun..6=Sat)
        let dow1 = tm_floor_mod(days1 + 4, 7)
        let delta = tm_floor_mod(c - dow1, 7)
        mut day = 1 + delta + (b - 1) * 7
        let dim = date_days_in_month(year, a)
        while day > dim { day -= 7 }
        day_epoch = days1 + day - 1
    } else if kind == 2 {
        let jan1 = tm_days_from_civil(year, 1, 1)
        mut doy = a - 1
        if date_is_leap_year(year) == 1 && a >= 60 { doy += 1 }
        day_epoch = jan1 + doy
    } else {
        day_epoch = tm_days_from_civil(year, 1, 1) + a
    }
    return day_epoch * 86400 + tsec - prev_off
}

fn tm_year_from_days(days: int) -> int {
    let z = days + 719468
    let era = tm_floor_div(z, 146097)
    let doe = z - era * 146097
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
    let y = yoe + era * 400
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    let mp = (5 * doy + 2) / 153
    if mp >= 10 { return y + 1 }
    return y
}

fn tm_eval_posix_is_dst(posix: i64_buf, unix_secs: int) -> int {
    if posix[3] == 0 { return 0 }
    let std_off = posix[0]
    let dst_off = posix[4]
    let days = tm_floor_div(unix_secs + std_off, 86400)
    let year = tm_year_from_days(days)
    let t_start = tm_posix_transition_utc(year, posix, 7, std_off)
    let t_end = tm_posix_transition_utc(year, posix, 12, dst_off)
    if t_start < t_end {
        if unix_secs >= t_start && unix_secs < t_end { return 1 }
        return 0
    }
    // Southern hemisphere: DST spans across Jan 1 (start in spring Oct, end in autumn Apr)
    if unix_secs < t_end || unix_secs >= t_start { return 1 }
    return 0
}

fn tm_eval_posix_at(posix: i64_buf, unix_secs: int, mut out_info: i64_buf) -> int {
    if tm_eval_posix_is_dst(posix, unix_secs) == 1 {
        out_info[0] = posix[4]
        out_info[1] = 1
        out_info[2] = posix[5]
        out_info[3] = posix[6]
    } else {
        out_info[0] = posix[0]
        out_info[1] = 0
        out_info[2] = posix[1]
        out_info[3] = posix[2]
    }
    return 0
}

pub fn tz_utc() -> TimeZone {
    mut tt = i64_buf(1)
    mut ttp = u8_buf(1)
    mut uo = i64_buf(1)
    mut id = u8_buf(1)
    mut ao = i64_buf(1)
    mut al = i64_buf(1)
    al[0] = 3
    mut ab = u8_buf(8)
    let _w = u8_write_str(ab, 0, "UTC")
    ab[3] = 0
    mut m = i64_buf(8)
    m[0] = 1
    m[2] = 1
    m[5] = 0
    m[7] = 3
    mut px = i64_buf(20)
    return TimeZone {
        name: "UTC",
        trans_times: tt,
        trans_types: ttp,
        tt_utoff: uo,
        tt_isdst: id,
        tt_abbr_off: ao,
        tt_abbr_len: al,
        abbr_buf: ab,
        meta: m,
        posix: px
    }
}

pub fn tz_fixed(name: str, offset_sec: int) -> TimeZone {
    if offset_sec < -86399 || offset_sec > 86399 {
        return tm_tz_invalid(name)
    }
    let nlen = len(name)
    if nlen <= 0 || nlen > 63 {
        return tm_tz_invalid(name)
    }
    mut tt = i64_buf(1)
    mut ttp = u8_buf(1)
    mut uo = i64_buf(1)
    uo[0] = offset_sec
    mut id = u8_buf(1)
    mut ao = i64_buf(1)
    mut al = i64_buf(1)
    al[0] = nlen
    mut ab = u8_buf(68)
    let _w = u8_write_str(ab, 0, name)
    ab[nlen] = 0
    mut m = i64_buf(8)
    m[0] = 1
    m[2] = 1
    m[5] = 1
    m[6] = offset_sec
    m[7] = nlen
    mut px = i64_buf(20)
    return TimeZone {
        name: name,
        trans_times: tt,
        trans_types: ttp,
        tt_utoff: uo,
        tt_isdst: id,
        tt_abbr_off: ao,
        tt_abbr_len: al,
        abbr_buf: ab,
        meta: m,
        posix: px
    }
}

pub fn tz_from_tzif_bytes(name: str, buf: u8_buf, n: int) -> TimeZone {
    if n < 44 { return tm_tz_invalid(name) }
    if buf[0] != 84 || buf[1] != 90 || buf[2] != 105 || buf[3] != 102 {
        return tm_tz_invalid(name)
    }
    let ver = buf[4]
    let isut1 = tm_be_u32(buf, 20)
    let isstd1 = tm_be_u32(buf, 24)
    let leap1 = tm_be_u32(buf, 28)
    let time1 = tm_be_u32(buf, 32)
    let type1 = tm_be_u32(buf, 36)
    let char1 = tm_be_u32(buf, 40)

    mut hdr_off = 0
    mut use64 = 0
    if ver == 50 || ver == 51 {
        let v1_data = time1 * 5 + type1 * 6 + char1 + leap1 * 8 + isstd1 + isut1
        hdr_off = 44 + v1_data
        if hdr_off + 44 > n { return tm_tz_invalid(name) }
        if buf[hdr_off] != 84 || buf[hdr_off + 1] != 90 || buf[hdr_off + 2] != 105 || buf[hdr_off + 3] != 102 {
            return tm_tz_invalid(name)
        }
        use64 = 1
    }

    let isutcnt = tm_be_u32(buf, hdr_off + 20)
    let isstdcnt = tm_be_u32(buf, hdr_off + 24)
    let leapcnt = tm_be_u32(buf, hdr_off + 28)
    let timecnt = tm_be_u32(buf, hdr_off + 32)
    let typecnt = tm_be_u32(buf, hdr_off + 36)
    let charcnt = tm_be_u32(buf, hdr_off + 40)

    if typecnt <= 0 || timecnt > 65536 || typecnt > 4096 || charcnt > 16384 {
        return tm_tz_invalid(name)
    }

    let tsize = 4 + use64 * 4
    let lsize = 8 + use64 * 4
    mut data_off = hdr_off + 44
    let total_data = timecnt * tsize + timecnt + typecnt * 6 + charcnt + leapcnt * lsize + isstdcnt + isutcnt
    if data_off + total_data > n { return tm_tz_invalid(name) }

    mut tt_alloc = timecnt
    if tt_alloc < 1 { tt_alloc = 1 }
    mut trans_times = i64_buf(tt_alloc)
    mut trans_types = u8_buf(tt_alloc)

    mut p = data_off
    mut i = 0
    while i < timecnt {
        if use64 == 1 {
            trans_times[i] = tm_be_i64(buf, p)
        } else {
            trans_times[i] = tm_be_i32(buf, p)
        }
        p += tsize
        i += 1
    }

    i = 0
    while i < timecnt {
        let tidx = buf[p + i] & 255
        if tidx >= typecnt { return tm_tz_invalid(name) }
        trans_types[i] = tidx
        i += 1
    }
    p += timecnt

    let tt_off = p
    let char_off = tt_off + typecnt * 6
    mut abbr_buf = u8_buf(charcnt + 96)
    i = 0
    while i < charcnt {
        abbr_buf[i] = buf[char_off + i]
        i += 1
    }
    abbr_buf[charcnt] = 0

    mut tt_utoff = i64_buf(typecnt)
    mut tt_isdst = u8_buf(typecnt)
    mut tt_abbr_off = i64_buf(typecnt)
    mut tt_abbr_len = i64_buf(typecnt)
    mut def_tt = -1

    i = 0
    while i < typecnt {
        let ep = tt_off + i * 6
        tt_utoff[i] = tm_be_i32(buf, ep)
        let dst_flag = buf[ep + 4] & 255
        tt_isdst[i] = dst_flag
        if def_tt < 0 && dst_flag == 0 { def_tt = i }
        let didx = buf[ep + 5] & 255
        if didx >= charcnt { return tm_tz_invalid(name) }
        mut alen = 0
        while didx + alen < charcnt && abbr_buf[didx + alen] != 0 {
            alen += 1
        }
        tt_abbr_off[i] = didx
        tt_abbr_len[i] = alen
        i += 1
    }
    if def_tt < 0 { def_tt = 0 }

    mut has_posix = 0
    mut posix = i64_buf(20)
    if use64 == 1 {
        let f_start = data_off + total_data
        if f_start + 2 <= n && buf[f_start] == 10 {
            mut f_end = f_start + 1
            while f_end < n && buf[f_end] != 10 {
                f_end += 1
            }
            if f_end < n && f_end > f_start + 1 {
                let p_cur = tm_parse_posix_tz(buf, f_start + 1, f_end, abbr_buf, charcnt + 1, posix)
                if p_cur >= 0 { has_posix = 1 }
            }
        }
    }

    mut meta = i64_buf(8)
    meta[0] = 1
    meta[1] = timecnt
    meta[2] = typecnt
    meta[3] = def_tt
    meta[4] = has_posix
    meta[5] = 2
    meta[6] = 0
    meta[7] = charcnt

    return TimeZone {
        name: name,
        trans_times: trans_times,
        trans_types: trans_types,
        tt_utoff: tt_utoff,
        tt_isdst: tt_isdst,
        tt_abbr_off: tt_abbr_off,
        tt_abbr_len: tt_abbr_len,
        abbr_buf: abbr_buf,
        meta: meta,
        posix: posix
    }
}

pub fn tz_load_file(name: str, path: str) -> TimeZone {
    let real_p = io_realpath(path)
    mut target = path
    if len(real_p) > 0 { target = real_p }
    let fd = io_open(target, 0)
    if fd < 0 { return tm_tz_invalid(name) }
    let max_cap = 65536
    mut buf = u8_buf(max_cap)
    mut total = 0
    while total < max_cap {
        let nr = io_read(fd, buf, total, max_cap - total)
        if nr <= 0 { break }
        total += nr
    }
    let _cl = io_close(fd)
    if total < 44 { return tm_tz_invalid(name) }
    return tz_from_tzif_bytes(name, buf, total)
}

fn tm_path_join(prefix: str, tail: str) -> str {
    let pn = len(prefix)
    let tn = len(tail)
    mut b = u8_buf(pn + tn + 2)
    let _w1 = u8_write_str(b, 0, prefix)
    let _w2 = u8_write_str(b, pn, tail)
    return str_from_u8(b, 0, pn + tn)
}

fn tm_tz_file_ok(path: str) -> int {
    let real_p = io_realpath(path)
    mut target = path
    if len(real_p) > 0 { target = real_p }
    let fd = io_open(target, 0)
    if fd < 0 { return 0 }
    mut hdr = u8_buf(8)
    let nr = io_read(fd, hdr, 0, 4)
    let _cl = io_close(fd)
    if nr != 4 { return 0 }
    if hdr[0] == 84 && hdr[1] == 90 && hdr[2] == 105 && hdr[3] == 102 { return 1 }
    return 0
}

fn tm_zoneinfo_tail(path: str) -> str {
    let n = len(path)
    if n < 10 || n > 512 { return "Local" }
    mut b = u8_buf(520)
    let _w = u8_write_str(b, 0, path)
    let m = 9 // len("zoneinfo/")
    mut i = 0
    while i + m < n {
        if u8_eq(b, i, m, "zoneinfo/") == 1 {
            return str_from_u8(b, i + m, n - (i + m))
        }
        i += 1
    }
    return "Local"
}

fn tm_tz_from_posix_str(name: str, spec: str) -> TimeZone {
    let n = len(spec)
    if n < 4 || n > 128 { return tm_tz_invalid(name) }
    mut src = u8_buf(132)
    let _w = u8_write_str(src, 0, spec)
    mut tt = i64_buf(1)
    mut ttp = u8_buf(1)
    mut uo = i64_buf(1)
    mut id = u8_buf(1)
    mut ao = i64_buf(1)
    mut al = i64_buf(1)
    mut ab = u8_buf(96)
    mut px = i64_buf(20)
    let cur = tm_parse_posix_tz(src, 0, n, ab, 0, px)
    if cur < 0 { return tm_tz_invalid(name) }
    mut m = i64_buf(8)
    m[0] = 1
    m[4] = 1
    m[5] = 2
    return TimeZone {
        name: name,
        trans_times: tt,
        trans_types: ttp,
        tt_utoff: uo,
        tt_isdst: id,
        tt_abbr_off: ao,
        tt_abbr_len: al,
        abbr_buf: ab,
        meta: m,
        posix: px
    }
}

pub fn tz_load(iana_name: str) -> TimeZone {
    let n = len(iana_name)
    if n == 0 || n > 128 { return tm_tz_invalid(iana_name) }
    if iana_name == "UTC" || iana_name == "Etc/UTC" || iana_name == "GMT" || iana_name == "Z" {
        return tz_utc()
    }
    mut check = u8_buf(132)
    let _wc = u8_write_str(check, 0, iana_name)
    if check[0] == 47 || check[0] == 92 { return tm_tz_invalid(iana_name) }
    mut i = 0
    while i < n {
        let ch = check[i]
        if ch == 0 || ch == 92 { return tm_tz_invalid(iana_name) }
        if i + 1 < n && ch == 46 && check[i + 1] == 46 { return tm_tz_invalid(iana_name) }
        i += 1
    }
    let p1 = tm_path_join("/usr/share/zoneinfo/", iana_name)
    if tm_tz_file_ok(p1) == 1 {
        return tz_load_file(iana_name, p1)
    }
    let p2 = tm_path_join("/var/db/timezone/zoneinfo/", iana_name)
    return tz_load_file(iana_name, p2)
}

pub fn tz_local() -> TimeZone {
    let env_tz = io_env("TZ")
    let en = len(env_tz)
    if en > 0 && en <= 256 {
        mut eb = u8_buf(260)
        let _we = u8_write_str(eb, 0, env_tz)
        mut spec = env_tz
        mut start = 0
        if eb[0] == 58 {
            start = 1
            spec = str_from_u8(eb, 1, en - 1)
        }
        if len(spec) > 0 {
            if eb[start] == 47 {
                if tm_tz_file_ok(spec) == 1 {
                    return tz_load_file(tm_zoneinfo_tail(spec), spec)
                }
            } else {
                let zp = tm_path_join("/usr/share/zoneinfo/", spec)
                if tm_tz_file_ok(zp) == 1 {
                    return tz_load_file(spec, zp)
                }
                if spec == "UTC" || spec == "Etc/UTC" || spec == "GMT" || spec == "Z" {
                    return tz_utc()
                }
                return tm_tz_from_posix_str(spec, spec)
            }
        }
    }
    let real_p = io_realpath("/etc/localtime")
    mut target = "/etc/localtime"
    if len(real_p) > 0 { target = real_p }
    let zname = tm_zoneinfo_tail(target)
    return tz_load_file(zname, target)
}

pub fn tz_is_valid(tz: TimeZone) -> int {
    return tz.meta[0]
}

pub fn tz_name(tz: TimeZone) -> str {
    return tz.name
}

// Returns ttinfo index >= 0 for table hit, or -1 if post-transition POSIX applies.
fn tm_lookup_tt_idx(tz: TimeZone, unix_secs: int) -> int {
    let timecnt = tz.meta[1]
    if timecnt == 0 {
        if tz.meta[4] == 1 { return -1 }
        return tz.meta[3]
    }
    if unix_secs < tz.trans_times[0] {
        return tz.meta[3]
    }
    if unix_secs >= tz.trans_times[timecnt - 1] {
        if tz.meta[4] == 1 { return -1 }
        return tz.trans_types[timecnt - 1] & 255
    }
    mut lo = 0
    mut hi = timecnt - 1
    while lo < hi {
        let mid = lo + (hi - lo + 1) / 2
        if tz.trans_times[mid] <= unix_secs {
            lo = mid
        } else {
            hi = mid - 1
        }
    }
    return tz.trans_types[lo] & 255
}

// Writes out_info[0]=utoff, [1]=isdst, [2]=abbr_off, [3]=abbr_len. Returns 0 or -1.
pub fn tz_offset_info_at(tz: TimeZone, unix_secs: int, mut out_info: i64_buf) -> int {
    if tz.meta[0] != 1 { return -1 }
    let kind = tz.meta[5]
    if kind == 0 {
        out_info[0] = 0
        out_info[1] = 0
        out_info[2] = 0
        out_info[3] = 3
        return 0
    }
    if kind == 1 {
        out_info[0] = tz.meta[6]
        out_info[1] = 0
        out_info[2] = 0
        out_info[3] = tz.meta[7]
        return 0
    }

    let tt = tm_lookup_tt_idx(tz, unix_secs)
    if tt < 0 {
        return tm_eval_posix_at(tz.posix, unix_secs, out_info)
    }
    out_info[0] = tz.tt_utoff[tt]
    out_info[1] = tz.tt_isdst[tt] & 255
    out_info[2] = tz.tt_abbr_off[tt]
    out_info[3] = tz.tt_abbr_len[tt]
    return 0
}

pub fn tz_offset_at(tz: TimeZone, unix_secs: int) -> int {
    if tz.meta[0] != 1 { return 0 }
    if tz.meta[5] == 0 { return 0 }
    if tz.meta[5] == 1 { return tz.meta[6] }
    let tt = tm_lookup_tt_idx(tz, unix_secs)
    if tt < 0 {
        if tm_eval_posix_is_dst(tz.posix, unix_secs) == 1 { return tz.posix[4] }
        return tz.posix[0]
    }
    return tz.tt_utoff[tt]
}

pub fn tz_is_dst_at(tz: TimeZone, unix_secs: int) -> int {
    if tz.meta[0] != 1 { return 0 }
    if tz.meta[5] != 2 { return 0 }
    let tt = tm_lookup_tt_idx(tz, unix_secs)
    if tt < 0 {
        return tm_eval_posix_is_dst(tz.posix, unix_secs)
    }
    return tz.tt_isdst[tt] & 255
}

pub fn tz_abbr_copy_at(tz: TimeZone, unix_secs: int, mut dst: u8_buf, off: int) -> int {
    mut info = i64_buf(4)
    if tz_offset_info_at(tz, unix_secs, info) != 0 { return 0 }
    let alen = info[3]
    buf_copy(dst, off, tz.abbr_buf, info[2], alen)
    return alen
}

pub fn tz_abbr_str_at(tz: TimeZone, unix_secs: int) -> str {
    mut info = i64_buf(4)
    if tz_offset_info_at(tz, unix_secs, info) != 0 { return "" }
    return str_from_u8(tz.abbr_buf, info[2], info[3])
}

pub fn dt_in_tz(dt: DateTime, tz: TimeZone) -> DateTime {
    let off = tz_offset_at(tz, dt.unix_secs)
    return DateTime {
        unix_secs: dt.unix_secs,
        nsec: dt.nsec,
        offset_sec: off
    }
}

pub fn dt_now_in_tz(tz: TimeZone) -> DateTime {
    return dt_in_tz(dt_now_utc(), tz)
}

pub fn dt_now_local() -> DateTime {
    return dt_now_in_tz(tz_local())
}

// Converts civil wall-clock time (y,m,d,hh,mm,ss) in `tz` to a `DateTime`.
// `disambig`: 0 = compatible (earlier on fold, advance past gap),
//             1 = later on fold / advance past gap,
//             2 = earlier on fold / shift before gap.
pub fn dt_from_local_in_tz(
    y: int,
    m: int,
    d: int,
    hh: int,
    mm: int,
    ss: int,
    tz: TimeZone,
    disambig: int
) -> DateTime {
    let local_s = tm_days_from_civil(y, m, d) * 86400 + hh * 3600 + mm * 60 + ss
    let off_b = tz_offset_at(tz, local_s - 86400)
    let off_a = tz_offset_at(tz, local_s + 86400)

    let u_b = local_s - off_b
    let act_b = tz_offset_at(tz, u_b)
    let ok_b = act_b == off_b

    let u_a = local_s - off_a
    let act_a = tz_offset_at(tz, u_a)
    let ok_a = act_a == off_a

    if ok_b && ok_a && u_b != u_a {
        mut u_early = u_b
        mut o_early = off_b
        mut u_late = u_a
        mut o_late = off_a
        if u_a < u_b {
            u_early = u_a
            o_early = off_a
            u_late = u_b
            o_late = off_b
        }
        if disambig == 1 {
            return DateTime { unix_secs: u_late, nsec: 0, offset_sec: o_late }
        }
        return DateTime { unix_secs: u_early, nsec: 0, offset_sec: o_early }
    }
    if ok_b {
        return DateTime { unix_secs: u_b, nsec: 0, offset_sec: off_b }
    }
    if ok_a {
        return DateTime { unix_secs: u_a, nsec: 0, offset_sec: off_a }
    }
    if disambig == 2 {
        return DateTime { unix_secs: u_a, nsec: 0, offset_sec: act_a }
    }
    return DateTime { unix_secs: u_b, nsec: 0, offset_sec: act_b }
}

// Formats RFC 9557 IXDTF: e.g. `2026-07-15T08:00:00-04:00[America/New_York]`.
pub fn dt_fmt_rfc9557(
    c: TimeCodec,
    dt: DateTime,
    tz: TimeZone,
    frac_digits: int,
    mut dst: u8_buf,
    off: int
) -> int {
    let z = dt_in_tz(dt, tz)
    mut n = dt_fmt_rfc3339(c, z, frac_digits, dst, off)
    let p = off + n
    dst[p] = 91 // '['
    let zn = u8_write_str(dst, p + 1, tz.name)
    dst[p + 1 + zn] = 93 // ']'
    return n + zn + 2
}

pub fn dt_to_rfc9557_str(c: TimeCodec, dt: DateTime, tz: TimeZone, frac_digits: int) -> str {
    mut b = u8_buf(192)
    let n = dt_fmt_rfc9557(c, dt, tz, frac_digits, b, 0)
    return str_from_u8(b, 0, n)
}

// Parses RFC 9557 IXDTF (RFC 3339 timestamp + optional `[Zone/Name]`).
// Writes out_triple[0..2] and out_tz_span[0]=tz_off, [1]=tz_len (0 if absent).
pub fn dt_parse_rfc9557(
    src: u8_buf,
    off: int,
    n: int,
    mut out_triple: i64_buf,
    mut out_tz_span: i64_buf
) -> int {
    let end = off + n
    mut br = -1
    mut p = off
    while p < end {
        if src[p] == 91 {
            br = p
            break
        }
        p += 1
    }
    if br < 0 {
        out_tz_span[0] = 0
        out_tz_span[1] = 0
        return dt_parse_rfc3339(src, off, n, out_triple)
    }
    if br <= off || src[end - 1] != 93 { return -5 }
    let tz_off = br + 1
    let tz_len = (end - 1) - tz_off
    if tz_len <= 0 { return -5 }
    mut q = tz_off
    while q < end - 1 {
        if src[q] == 91 || src[q] == 93 { return -5 }
        q += 1
    }
    let rc = dt_parse_rfc3339(src, off, br - off, out_triple)
    if rc != 0 { return rc }
    out_tz_span[0] = tz_off
    out_tz_span[1] = tz_len
    return 0
}

pub fn dt_parse_rfc9557_str(s: str, mut out_triple: i64_buf, mut out_tz_span: i64_buf) -> int {
    let n = len(s)
    if n < 20 || n > 192 { return -1 }
    mut b = u8_buf(192)
    let _w = u8_write_str(b, 0, s)
    return dt_parse_rfc9557(b, 0, n, out_triple, out_tz_span)
}

// ---------------------------------------------------------------------------
// 8. Precompiled Zero-Alloc `TimePattern` Engine (LDML/C#/Java + `strftime`)
// ---------------------------------------------------------------------------
//
// Opcodes stored in `ops` (pairs [opcode, arg]):
//   1=LIT((lit_off<<16)+lit_len), 2=YYYY, 3=YY, 4=MM, 5=M, 6=MMM, 7=MMMM,
//   8=DD, 9=D, 10=D_SPACE, 11=DDD, 12=DDDD, 13=HH, 14=H, 15=HH12, 16=H12,
//   17=MIN2, 18=MIN1, 19=SS, 20=S, 21=FRAC(digits), 22=FRAC_TRIM(digits),
//   23=AMPM, 24=TZ_ISO(Z/K), 25=TZ_COLON(zzz), 26=TZ_NOCOLON(zzzz),
//   27=TZ_HH(zz), 28=TZ_ABBR(z/%Z), 29=TZ_IANA(VV)

struct TimePattern {
    ops: i64_buf,
    lits: u8_buf,
    meta: i64_buf
}

fn tm_pat_invalid() -> TimePattern {
    mut ops = i64_buf(2)
    mut lits = u8_buf(1)
    mut meta = i64_buf(4)
    return TimePattern { ops: ops, lits: lits, meta: meta }
}

pub fn time_pattern_is_valid(p: TimePattern) -> int {
    return p.meta[0]
}

fn tm_ascii_lower(ch: int) -> int {
    if ch >= 65 && ch <= 90 { return ch + 32 }
    return ch
}

fn tm_buf_eq_ci(src: u8_buf, off: int, n: int, lit: str) -> int {
    let ln = len(lit)
    if n != ln { return 0 }
    mut lb = u8_buf(20)
    let _w = u8_write_str(lb, 0, lit)
    mut i = 0
    while i < ln {
        if tm_ascii_lower(src[off + i]) != tm_ascii_lower(lb[i]) { return 0 }
        i += 1
    }
    return 1
}

fn tm_month_full_name(m: int) -> str {
    if m == 1 { return "January" }
    if m == 2 { return "February" }
    if m == 3 { return "March" }
    if m == 4 { return "April" }
    if m == 5 { return "May" }
    if m == 6 { return "June" }
    if m == 7 { return "July" }
    if m == 8 { return "August" }
    if m == 9 { return "September" }
    if m == 10 { return "October" }
    if m == 11 { return "November" }
    if m == 12 { return "December" }
    return ""
}

fn tm_dow_full_name(wd: int) -> str {
    if wd == 1 { return "Monday" }
    if wd == 2 { return "Tuesday" }
    if wd == 3 { return "Wednesday" }
    if wd == 4 { return "Thursday" }
    if wd == 5 { return "Friday" }
    if wd == 6 { return "Saturday" }
    if wd == 7 { return "Sunday" }
    return ""
}

fn tm_parse_month_name(src: u8_buf, pos: int, end: int, full: int, mut out_pos: i64_buf) -> int {
    if full == 1 {
        mut m = 1
        while m <= 12 {
            let name = tm_month_full_name(m)
            let nl = len(name)
            if pos + nl <= end && tm_buf_eq_ci(src, pos, nl, name) == 1 {
                out_pos[0] = pos + nl
                return m
            }
            m += 1
        }
        return -1
    }
    if pos + 3 > end { return -1 }
    if tm_buf_eq_ci(src, pos, 3, "Jan") == 1 { out_pos[0] = pos + 3; return 1 }
    if tm_buf_eq_ci(src, pos, 3, "Feb") == 1 { out_pos[0] = pos + 3; return 2 }
    if tm_buf_eq_ci(src, pos, 3, "Mar") == 1 { out_pos[0] = pos + 3; return 3 }
    if tm_buf_eq_ci(src, pos, 3, "Apr") == 1 { out_pos[0] = pos + 3; return 4 }
    if tm_buf_eq_ci(src, pos, 3, "May") == 1 { out_pos[0] = pos + 3; return 5 }
    if tm_buf_eq_ci(src, pos, 3, "Jun") == 1 { out_pos[0] = pos + 3; return 6 }
    if tm_buf_eq_ci(src, pos, 3, "Jul") == 1 { out_pos[0] = pos + 3; return 7 }
    if tm_buf_eq_ci(src, pos, 3, "Aug") == 1 { out_pos[0] = pos + 3; return 8 }
    if tm_buf_eq_ci(src, pos, 3, "Sep") == 1 { out_pos[0] = pos + 3; return 9 }
    if tm_buf_eq_ci(src, pos, 3, "Oct") == 1 { out_pos[0] = pos + 3; return 10 }
    if tm_buf_eq_ci(src, pos, 3, "Nov") == 1 { out_pos[0] = pos + 3; return 11 }
    if tm_buf_eq_ci(src, pos, 3, "Dec") == 1 { out_pos[0] = pos + 3; return 12 }
    return -1
}

fn tm_parse_dow_name(src: u8_buf, pos: int, end: int, full: int, mut out_pos: i64_buf) -> int {
    if full == 1 {
        mut wd = 1
        while wd <= 7 {
            let name = tm_dow_full_name(wd)
            let nl = len(name)
            if pos + nl <= end && tm_buf_eq_ci(src, pos, nl, name) == 1 {
                out_pos[0] = pos + nl
                return wd
            }
            wd += 1
        }
        return -1
    }
    if pos + 3 > end { return -1 }
    if tm_buf_eq_ci(src, pos, 3, "Mon") == 1 { out_pos[0] = pos + 3; return 1 }
    if tm_buf_eq_ci(src, pos, 3, "Tue") == 1 { out_pos[0] = pos + 3; return 2 }
    if tm_buf_eq_ci(src, pos, 3, "Wed") == 1 { out_pos[0] = pos + 3; return 3 }
    if tm_buf_eq_ci(src, pos, 3, "Thu") == 1 { out_pos[0] = pos + 3; return 4 }
    if tm_buf_eq_ci(src, pos, 3, "Fri") == 1 { out_pos[0] = pos + 3; return 5 }
    if tm_buf_eq_ci(src, pos, 3, "Sat") == 1 { out_pos[0] = pos + 3; return 6 }
    if tm_buf_eq_ci(src, pos, 3, "Sun") == 1 { out_pos[0] = pos + 3; return 7 }
    return -1
}

fn tm_parse_uint_range(
    src: u8_buf,
    pos: int,
    end: int,
    min_d: int,
    max_d: int,
    mut out_pair: i64_buf
) -> int {
    mut p = pos
    mut val = 0
    mut cnt = 0
    while p < end && cnt < max_d {
        let d = src[p] - 48
        if d < 0 || d > 9 { break }
        val = val * 10 + d
        cnt += 1
        p += 1
    }
    if cnt < min_d { return -1 }
    out_pair[0] = val
    out_pair[1] = p
    return 0
}

fn tm_parse_tz_named_or_num(
    src: u8_buf,
    pos: int,
    end: int,
    mode: int,
    mut out_pair: i64_buf
) -> int {
    if pos >= end { return -1 }
    let ch = src[pos]
    if ch == 90 || ch == 122 {
        out_pair[0] = 0
        out_pair[1] = pos + 1
        return 0
    }
    if ch == 43 || ch == 45 {
        if pos + 3 > end { return -1 }
        let th = tm_parse_dig2(src, pos + 1)
        if th < 0 || th > 23 { return -1 }
        if mode == 27 {
            mut osec = th * 3600
            if ch == 45 { osec = 0 - osec }
            out_pair[0] = osec
            out_pair[1] = pos + 3
            return 0
        }
        if pos + 6 <= end && src[pos + 3] == 58 {
            let tm = tm_parse_dig2(src, pos + 4)
            if tm < 0 || tm > 59 { return -1 }
            mut osec = (th * 60 + tm) * 60
            if ch == 45 { osec = 0 - osec }
            out_pair[0] = osec
            out_pair[1] = pos + 6
            return 0
        }
        if pos + 5 <= end && src[pos + 3] >= 48 && src[pos + 3] <= 57 {
            let tm = tm_parse_dig2(src, pos + 3)
            if tm < 0 || tm > 59 { return -1 }
            mut osec = (th * 60 + tm) * 60
            if ch == 45 { osec = 0 - osec }
            out_pair[0] = osec
            out_pair[1] = pos + 5
            return 0
        }
        mut osec = th * 3600
        if ch == 45 { osec = 0 - osec }
        out_pair[0] = osec
        out_pair[1] = pos + 3
        return 0
    }
    if mode != 28 { return -1 }
    if pos + 4 <= end {
        if tm_buf_eq_ci(src, pos, 4, "AEDT") == 1 { out_pair[0] = 39600; out_pair[1] = pos + 4; return 0 }
        if tm_buf_eq_ci(src, pos, 4, "AEST") == 1 { out_pair[0] = 36000; out_pair[1] = pos + 4; return 0 }
        if tm_buf_eq_ci(src, pos, 4, "CEST") == 1 { out_pair[0] = 7200; out_pair[1] = pos + 4; return 0 }
    }
    if pos + 3 <= end {
        if tm_buf_eq_ci(src, pos, 3, "UTC") == 1 || tm_buf_eq_ci(src, pos, 3, "GMT") == 1 {
            out_pair[0] = 0; out_pair[1] = pos + 3; return 0
        }
        if tm_buf_eq_ci(src, pos, 3, "EST") == 1 || tm_buf_eq_ci(src, pos, 3, "CDT") == 1 {
            out_pair[0] = -18000; out_pair[1] = pos + 3; return 0
        }
        if tm_buf_eq_ci(src, pos, 3, "EDT") == 1 { out_pair[0] = -14400; out_pair[1] = pos + 3; return 0 }
        if tm_buf_eq_ci(src, pos, 3, "CST") == 1 || tm_buf_eq_ci(src, pos, 3, "MDT") == 1 {
            out_pair[0] = -21600; out_pair[1] = pos + 3; return 0
        }
        if tm_buf_eq_ci(src, pos, 3, "MST") == 1 || tm_buf_eq_ci(src, pos, 3, "PDT") == 1 {
            out_pair[0] = -25200; out_pair[1] = pos + 3; return 0
        }
        if tm_buf_eq_ci(src, pos, 3, "PST") == 1 { out_pair[0] = -28800; out_pair[1] = pos + 3; return 0 }
        if tm_buf_eq_ci(src, pos, 3, "MSK") == 1 { out_pair[0] = 10800; out_pair[1] = pos + 3; return 0 }
        if tm_buf_eq_ci(src, pos, 3, "CET") == 1 || tm_buf_eq_ci(src, pos, 3, "BST") == 1 {
            out_pair[0] = 3600; out_pair[1] = pos + 3; return 0
        }
        if tm_buf_eq_ci(src, pos, 3, "JST") == 1 { out_pair[0] = 32400; out_pair[1] = pos + 3; return 0 }
        if tm_buf_eq_ci(src, pos, 3, "IST") == 1 { out_pair[0] = 19800; out_pair[1] = pos + 3; return 0 }
    }
    if pos + 2 <= end && tm_buf_eq_ci(src, pos, 2, "UT") == 1 {
        out_pair[0] = 0; out_pair[1] = pos + 2; return 0
    }
    return -1
}

fn tm_pat_emit_op(mut ops: i64_buf, mut meta: i64_buf, op: int, arg: int) -> int {
    let cnt = meta[1]
    if cnt >= 128 { return -1 }
    ops[cnt * 2] = op
    ops[cnt * 2 + 1] = arg
    meta[1] = cnt + 1
    return 0
}

fn tm_pat_emit_lit(mut ops: i64_buf, mut lits: u8_buf, mut meta: i64_buf, ch: int) -> int {
    let lpos = meta[2]
    if lpos >= 512 { return -1 }
    lits[lpos] = ch
    meta[2] = lpos + 1
    let cnt = meta[1]
    if cnt > 0 && ops[(cnt - 1) * 2] == 1 {
        let prev = ops[(cnt - 1) * 2 + 1]
        let po = (prev >> 16) & 65535
        let pl = prev & 65535
        if po + pl == lpos {
            ops[(cnt - 1) * 2 + 1] = (po << 16) + (pl + 1)
            return 0
        }
    }
    return tm_pat_emit_op(ops, meta, 1, (lpos << 16) + 1)
}

pub fn time_pattern_compile(pat: str) -> TimePattern {
    let n = len(pat)
    if n == 0 || n > 256 { return tm_pat_invalid() }
    mut pb = u8_buf(260)
    let _w = u8_write_str(pb, 0, pat)
    mut ops = i64_buf(256)
    mut lits = u8_buf(512)
    mut meta = i64_buf(4)

    mut i = 0
    while i < n {
        let ch = pb[i]
        if ch == 39 {
            // Single-quoted literal: '' -> literal ', or 'text' with '' -> '
            i += 1
            if i < n && pb[i] == 39 && (i + 1 >= n || pb[i + 1] != 39) {
                if tm_pat_emit_lit(ops, lits, meta, 39) != 0 { return tm_pat_invalid() }
                i += 1
            } else {
                mut closed = 0
                while i < n {
                    if pb[i] == 39 {
                        if i + 1 < n && pb[i + 1] == 39 {
                            if tm_pat_emit_lit(ops, lits, meta, 39) != 0 { return tm_pat_invalid() }
                            i += 2
                        } else {
                            i += 1
                            closed = 1
                            break
                        }
                    } else {
                        if tm_pat_emit_lit(ops, lits, meta, pb[i]) != 0 { return tm_pat_invalid() }
                        i += 1
                    }
                }
                if closed == 0 { return tm_pat_invalid() }
            }
        } else if ch == 92 {
            // Backslash escape: \x -> literal x
            i += 1
            if i >= n { return tm_pat_invalid() }
            if tm_pat_emit_lit(ops, lits, meta, pb[i]) != 0 { return tm_pat_invalid() }
            i += 1
        } else {
            mut run = 1
            while i + run < n && pb[i + run] == ch { run += 1 }
            mut op = 0
            mut arg = 0
            mut step = run
            if ch == 121 {
                // 'y'
                if run == 2 { op = 3 } else { op = 2; step = 4 }
                if run != 2 && run != 4 { return tm_pat_invalid() }
            } else if ch == 77 {
                // 'M'
                if run == 1 { op = 5 }
                else if run == 2 { op = 4 }
                else if run == 3 { op = 6 }
                else if run == 4 { op = 7 }
                else { return tm_pat_invalid() }
            } else if ch == 100 {
                // 'd'
                if run == 1 { op = 9 }
                else if run == 2 { op = 8 }
                else if run == 3 { op = 11 }
                else if run == 4 { op = 12 }
                else { return tm_pat_invalid() }
            } else if ch == 72 {
                // 'H'
                if run == 1 { op = 14 } else if run == 2 { op = 13 } else { return tm_pat_invalid() }
            } else if ch == 104 {
                // 'h'
                if run == 1 { op = 16 } else if run == 2 { op = 15 } else { return tm_pat_invalid() }
            } else if ch == 109 {
                // 'm'
                if run == 1 { op = 18 } else if run == 2 { op = 17 } else { return tm_pat_invalid() }
            } else if ch == 115 {
                // 's'
                if run == 1 { op = 20 } else if run == 2 { op = 19 } else { return tm_pat_invalid() }
            } else if ch == 102 || ch == 83 {
                // 'f' or 'S'
                if run > 9 { return tm_pat_invalid() }
                op = 21; arg = run
            } else if ch == 70 {
                // 'F'
                if run > 9 { return tm_pat_invalid() }
                op = 22; arg = run
            } else if ch == 116 || ch == 97 {
                // 'tt' or 'a'
                if (ch == 116 && run == 2) || (ch == 97 && run == 1) {
                    op = 23
                } else {
                    return tm_pat_invalid()
                }
            } else if ch == 75 || ch == 90 {
                // 'K' or 'Z'
                if run == 1 { op = 24 } else { return tm_pat_invalid() }
            } else if ch == 122 {
                // 'z'
                if run == 1 { op = 28 }
                else if run == 2 { op = 27 }
                else if run == 3 { op = 25 }
                else if run == 4 { op = 26 }
                else { return tm_pat_invalid() }
            } else if ch == 86 {
                // 'VV'
                if run == 2 { op = 29 } else { return tm_pat_invalid() }
            } else if (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) {
                return tm_pat_invalid()
            } else {
                // Punctuation/delimiter literal (single char)
                step = 1
                if tm_pat_emit_lit(ops, lits, meta, ch) != 0 { return tm_pat_invalid() }
            }
            if op != 0 {
                if tm_pat_emit_op(ops, meta, op, arg) != 0 { return tm_pat_invalid() }
            }
            i += step
        }
    }
    meta[0] = 1
    return TimePattern { ops: ops, lits: lits, meta: meta }
}

pub fn time_pattern_compile_strftime(pat: str) -> TimePattern {
    let n = len(pat)
    if n == 0 || n > 256 { return tm_pat_invalid() }
    mut pb = u8_buf(260)
    let _w = u8_write_str(pb, 0, pat)
    mut ops = i64_buf(256)
    mut lits = u8_buf(512)
    mut meta = i64_buf(4)

    mut i = 0
    while i < n {
        let ch = pb[i]
        if ch != 37 {
            if tm_pat_emit_lit(ops, lits, meta, ch) != 0 { return tm_pat_invalid() }
            i += 1
        } else {
            i += 1
            if i >= n { return tm_pat_invalid() }
            let spec = pb[i]
            mut rc = 0
            if spec == 37 { rc = tm_pat_emit_lit(ops, lits, meta, 37) }
            else if spec == 89 { rc = tm_pat_emit_op(ops, meta, 2, 0) }   // %Y
            else if spec == 121 { rc = tm_pat_emit_op(ops, meta, 3, 0) }  // %y
            else if spec == 109 { rc = tm_pat_emit_op(ops, meta, 4, 0) }  // %m
            else if spec == 98 || spec == 104 { rc = tm_pat_emit_op(ops, meta, 6, 0) } // %b/%h
            else if spec == 66 { rc = tm_pat_emit_op(ops, meta, 7, 0) }   // %B
            else if spec == 100 { rc = tm_pat_emit_op(ops, meta, 8, 0) }  // %d
            else if spec == 101 { rc = tm_pat_emit_op(ops, meta, 10, 0) } // %e
            else if spec == 97 { rc = tm_pat_emit_op(ops, meta, 11, 0) }  // %a
            else if spec == 65 { rc = tm_pat_emit_op(ops, meta, 12, 0) }  // %A
            else if spec == 72 { rc = tm_pat_emit_op(ops, meta, 13, 0) }  // %H
            else if spec == 73 { rc = tm_pat_emit_op(ops, meta, 15, 0) }  // %I
            else if spec == 77 { rc = tm_pat_emit_op(ops, meta, 17, 0) }  // %M
            else if spec == 83 { rc = tm_pat_emit_op(ops, meta, 19, 0) }  // %S
            else if spec == 102 { rc = tm_pat_emit_op(ops, meta, 21, 6) } // %f
            else if spec == 112 { rc = tm_pat_emit_op(ops, meta, 23, 0) } // %p
            else if spec == 122 { rc = tm_pat_emit_op(ops, meta, 26, 0) } // %z
            else if spec == 90 { rc = tm_pat_emit_op(ops, meta, 28, 0) }  // %Z
            else if spec == 70 {
                // %F = %Y-%m-%d
                rc = tm_pat_emit_op(ops, meta, 2, 0)
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 45) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 4, 0) }
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 45) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 8, 0) }
            } else if spec == 84 {
                // %T = %H:%M:%S
                rc = tm_pat_emit_op(ops, meta, 13, 0)
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 58) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 17, 0) }
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 58) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 19, 0) }
            } else if spec == 82 {
                // %R = %H:%M
                rc = tm_pat_emit_op(ops, meta, 13, 0)
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 58) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 17, 0) }
            } else if spec == 68 {
                // %D = %m/%d/%y
                rc = tm_pat_emit_op(ops, meta, 4, 0)
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 47) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 8, 0) }
                if rc == 0 { rc = tm_pat_emit_lit(ops, lits, meta, 47) }
                if rc == 0 { rc = tm_pat_emit_op(ops, meta, 3, 0) }
            } else if spec == 58 && i + 1 < n && pb[i + 1] == 122 {
                // %:z
                rc = tm_pat_emit_op(ops, meta, 25, 0)
                i += 1
            } else if (spec == 51 || spec == 54 || spec == 57) && i + 1 < n && pb[i + 1] == 102 {
                // %3f / %6f / %9f
                rc = tm_pat_emit_op(ops, meta, 21, spec - 48)
                i += 1
            } else {
                return tm_pat_invalid()
            }
            if rc != 0 { return tm_pat_invalid() }
            i += 1
        }
    }
    meta[0] = 1
    return TimePattern { ops: ops, lits: lits, meta: meta }
}

fn tm_fmt_u2_or_u1(lut: i64_buf, val: int, pad: int, mut dst: u8_buf, p: int) -> int {
    if pad == 1 || val >= 10 {
        if val < 100 {
            u8_put_le(dst, p, 2, lut[val])
            return p + 2
        }
        return p + u8_write_int(dst, p, val)
    }
    dst[p] = 48 + val
    return p + 1
}

fn tm_fmt_frac_digits(ns: int, w: int, trim: int, mut dst: u8_buf, p: int) -> int {
    mut end_w = w
    if end_w > 9 { end_w = 9 }
    mut div = 100000000
    if trim == 1 {
        mut rem_scale = 1
        mut k = 0
        while k < 9 - end_w {
            rem_scale *= 10
            k += 1
        }
        mut val = ns / rem_scale
        mut actual = 0
        mut pow = 1
        mut d = 0
        while d < end_w {
            pow *= 10
            d += 1
        }
        // Compute non-trailing-zero length
        mut check = val
        mut len_nz = end_w
        while len_nz > 0 && (check % 10) == 0 {
            check = check / 10
            len_nz -= 1
        }
        end_w = len_nz
    }
    mut i = 0
    mut pos = p
    while i < end_w {
        dst[pos] = 48 + ((ns / div) % 10)
        pos += 1
        div = div / 10
        i += 1
    }
    return pos
}

fn tm_fmt_tz_off_into(lut: i64_buf, osec_in: int, mode: int, mut dst: u8_buf, p: int) -> int {
    if mode == 24 && osec_in == 0 {
        dst[p] = 90
        return p + 1
    }
    mut osec = osec_in
    mut pos = p
    if osec < 0 {
        dst[pos] = 45
        osec = 0 - osec
    } else {
        dst[pos] = 43
    }
    pos += 1
    let omin = osec / 60
    u8_put_le(dst, pos, 2, lut[(omin / 60) % 100])
    pos += 2
    if mode == 27 { return pos }
    if mode == 24 || mode == 25 {
        dst[pos] = 58
        pos += 1
    }
    u8_put_le(dst, pos, 2, lut[omin % 60])
    return pos + 2
}

fn tm_fmt_compiled_core(
    c: TimeCodec,
    dt: DateTime,
    pat: TimePattern,
    has_tz: int,
    tz: TimeZone,
    mut dst: u8_buf,
    off: int
) -> int {
    if pat.meta[0] != 1 { return -1 }
    mut use_dt = dt
    if has_tz == 1 { use_dt = dt_in_tz(dt, tz) }
    mut parts = i64_buf(10)
    let _rc = dt_parts_into(use_dt, parts)
    let y = parts[0]
    let m = parts[1]
    let d = parts[2]
    let hh = parts[3]
    let mm = parts[4]
    let ss = parts[5]
    let ns = parts[6]
    let osec = parts[7]
    let wd = parts[8]
    mut h12 = hh % 12
    if h12 == 0 { h12 = 12 }

    let lut = c.d2_lut16
    let cnt = pat.meta[1]
    mut p = off
    mut i = 0
    while i < cnt {
        let op = pat.ops[i * 2]
        let arg = pat.ops[i * 2 + 1]
        if op == 1 {
            let lo = (arg >> 16) & 65535
            let ll = arg & 65535
            buf_copy(dst, p, pat.lits, lo, ll)
            p += ll
        } else if op == 2 {
            p = tm_fmt_year(lut, y, dst, p)
        } else if op == 3 {
            u8_put_le(dst, p, 2, lut[tm_floor_mod(y, 100)])
            p += 2
        } else if op == 4 || op == 5 {
            p = tm_fmt_u2_or_u1(lut, m, op == 4, dst, p)
        } else if op == 6 {
            buf_copy(dst, p, c.mon3, (m - 1) * 3, 3)
            p += 3
        } else if op == 7 {
            p += u8_write_str(dst, p, tm_month_full_name(m))
        } else if op == 8 || op == 9 {
            p = tm_fmt_u2_or_u1(lut, d, op == 8, dst, p)
        } else if op == 10 {
            if d < 10 {
                dst[p] = 32
                dst[p + 1] = 48 + d
                p += 2
            } else {
                u8_put_le(dst, p, 2, lut[d])
                p += 2
            }
        } else if op == 11 {
            buf_copy(dst, p, c.dow3, (wd - 1) * 3, 3)
            p += 3
        } else if op == 12 {
            p += u8_write_str(dst, p, tm_dow_full_name(wd))
        } else if op == 13 || op == 14 {
            p = tm_fmt_u2_or_u1(lut, hh, op == 13, dst, p)
        } else if op == 15 || op == 16 {
            p = tm_fmt_u2_or_u1(lut, h12, op == 15, dst, p)
        } else if op == 17 || op == 18 {
            p = tm_fmt_u2_or_u1(lut, mm, op == 17, dst, p)
        } else if op == 19 || op == 20 {
            p = tm_fmt_u2_or_u1(lut, ss, op == 19, dst, p)
        } else if op == 21 {
            p = tm_fmt_frac_digits(ns, arg, 0, dst, p)
        } else if op == 22 {
            p = tm_fmt_frac_digits(ns, arg, 1, dst, p)
        } else if op == 23 {
            if hh < 12 { p += u8_write_str(dst, p, "AM") }
            else { p += u8_write_str(dst, p, "PM") }
        } else if op == 24 || op == 25 || op == 26 || op == 27 {
            p = tm_fmt_tz_off_into(lut, osec, op, dst, p)
        } else if op == 28 {
            if has_tz == 1 {
                p += tz_abbr_copy_at(tz, dt.unix_secs, dst, p)
            } else if osec == 0 {
                p += u8_write_str(dst, p, "UTC")
            } else {
                p = tm_fmt_tz_off_into(lut, osec, 25, dst, p)
            }
        } else if op == 29 {
            if has_tz == 1 {
                p += u8_write_str(dst, p, tz.name)
            } else if osec == 0 {
                p += u8_write_str(dst, p, "UTC")
            } else {
                p = tm_fmt_tz_off_into(lut, osec, 25, dst, p)
            }
        }
        i += 1
    }
    return p - off
}

pub fn dt_fmt_compiled(c: TimeCodec, dt: DateTime, pat: TimePattern, mut dst: u8_buf, off: int) -> int {
    return tm_fmt_compiled_core(c, dt, pat, 0, tz_utc(), dst, off)
}

pub fn dt_fmt_compiled_tz(
    c: TimeCodec,
    dt: DateTime,
    tz: TimeZone,
    pat: TimePattern,
    mut dst: u8_buf,
    off: int
) -> int {
    return tm_fmt_compiled_core(c, dt, pat, 1, tz, dst, off)
}

pub fn dt_fmt_pattern(c: TimeCodec, dt: DateTime, pat: str, mut dst: u8_buf, off: int) -> int {
    let cp = time_pattern_compile(pat)
    return tm_fmt_compiled_core(c, dt, cp, 0, tz_utc(), dst, off)
}

pub fn dt_to_pattern_str(c: TimeCodec, dt: DateTime, pat: str) -> str {
    let cp = time_pattern_compile(pat)
    mut b = u8_buf(192)
    let n = tm_fmt_compiled_core(c, dt, cp, 0, tz_utc(), b, 0)
    if n < 0 { return "" }
    return str_from_u8(b, 0, n)
}

pub fn dt_to_pattern_tz_str(c: TimeCodec, dt: DateTime, tz: TimeZone, pat: str) -> str {
    let cp = time_pattern_compile(pat)
    mut b = u8_buf(256)
    let n = tm_fmt_compiled_core(c, dt, cp, 1, tz, b, 0)
    if n < 0 { return "" }
    return str_from_u8(b, 0, n)
}

pub fn dt_fmt_strftime(c: TimeCodec, dt: DateTime, pat: str, mut dst: u8_buf, off: int) -> int {
    let cp = time_pattern_compile_strftime(pat)
    return tm_fmt_compiled_core(c, dt, cp, 0, tz_utc(), dst, off)
}

pub fn dt_to_strftime_str(c: TimeCodec, dt: DateTime, pat: str) -> str {
    let cp = time_pattern_compile_strftime(pat)
    mut b = u8_buf(192)
    let n = tm_fmt_compiled_core(c, dt, cp, 0, tz_utc(), b, 0)
    if n < 0 { return "" }
    return str_from_u8(b, 0, n)
}

pub fn date_fmt_pattern(c: TimeCodec, d: DateOnly, pat: str, mut dst: u8_buf, off: int) -> int {
    return dt_fmt_pattern(c, dt_from_date_time(d, TimeOnly { ns_of_day: 0 }, 0), pat, dst, off)
}

pub fn date_to_pattern_str(c: TimeCodec, d: DateOnly, pat: str) -> str {
    return dt_to_pattern_str(c, dt_from_date_time(d, TimeOnly { ns_of_day: 0 }, 0), pat)
}

pub fn time_fmt_pattern(c: TimeCodec, t: TimeOnly, pat: str, mut dst: u8_buf, off: int) -> int {
    return dt_fmt_pattern(c, dt_from_date_time(DateOnly { days: 0 }, t, 0), pat, dst, off)
}

pub fn time_to_pattern_str(c: TimeCodec, t: TimeOnly, pat: str) -> str {
    return dt_to_pattern_str(c, dt_from_date_time(DateOnly { days: 0 }, t, 0), pat)
}

pub fn dt_parse_compiled(
    src: u8_buf,
    off: int,
    n: int,
    pat: TimePattern,
    mut out_triple: i64_buf
) -> int {
    if pat.meta[0] != 1 { return -1 }
    // st: [0]=y(1970), [1]=m(1), [2]=d(1), [3]=hh(0), [4]=mm(0), [5]=ss(0),
    //     [6]=ns(0), [7]=offset(0), [8]=has_h12(0), [9]=h12(0), [10]=ampm(-1)
    mut st = i64_buf(12)
    st[0] = 1970
    st[1] = 1
    st[2] = 1
    st[10] = -1

    mut pr = i64_buf(4)
    mut p = off
    let end = off + n
    let cnt = pat.meta[1]
    mut i = 0
    while i < cnt {
        let op = pat.ops[i * 2]
        let arg = pat.ops[i * 2 + 1]
        if op == 1 {
            let lo = (arg >> 16) & 65535
            let ll = arg & 65535
            if p + ll > end { return -2 }
            mut k = 0
            while k < ll {
                if src[p + k] != pat.lits[lo + k] { return -2 }
                k += 1
            }
            p += ll
        } else if op == 2 {
            if tm_parse_uint_range(src, p, end, 4, 4, pr) != 0 { return -3 }
            st[0] = pr[0]; p = pr[1]
        } else if op == 3 {
            if tm_parse_uint_range(src, p, end, 2, 2, pr) != 0 { return -3 }
            mut yy = pr[0]
            if yy >= 70 { st[0] = 1900 + yy } else { st[0] = 2000 + yy }
            p = pr[1]
        } else if op == 4 || op == 5 {
            mut md = 1
            if op == 4 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[1] = pr[0]; p = pr[1]
        } else if op == 6 || op == 7 {
            let mv = tm_parse_month_name(src, p, end, op == 7, pr)
            if mv < 0 { return -3 }
            st[1] = mv; p = pr[0]
        } else if op == 8 || op == 9 {
            mut md = 1
            if op == 8 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[2] = pr[0]; p = pr[1]
        } else if op == 10 {
            if p < end && src[p] == 32 {
                p += 1
                if tm_parse_uint_range(src, p, end, 1, 1, pr) != 0 { return -3 }
                st[2] = pr[0]; p = pr[1]
            } else {
                if tm_parse_uint_range(src, p, end, 1, 2, pr) != 0 { return -3 }
                st[2] = pr[0]; p = pr[1]
            }
        } else if op == 11 || op == 12 {
            let wv = tm_parse_dow_name(src, p, end, op == 12, pr)
            if wv < 0 { return -3 }
            p = pr[0]
        } else if op == 13 || op == 14 {
            mut md = 1
            if op == 13 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[3] = pr[0]; p = pr[1]
        } else if op == 15 || op == 16 {
            mut md = 1
            if op == 15 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[8] = 1; st[9] = pr[0]; p = pr[1]
        } else if op == 17 || op == 18 {
            mut md = 1
            if op == 17 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[4] = pr[0]; p = pr[1]
        } else if op == 19 || op == 20 {
            mut md = 1
            if op == 19 { md = 2 }
            if tm_parse_uint_range(src, p, end, md, 2, pr) != 0 { return -3 }
            st[5] = pr[0]; p = pr[1]
        } else if op == 21 || op == 22 {
            mut scale = 100000000
            mut cnt_f = 0
            mut ns_v = 0
            while p < end && cnt_f < arg {
                let d = src[p] - 48
                if d < 0 || d > 9 { break }
                ns_v += d * scale
                scale = scale / 10
                cnt_f += 1
                p += 1
            }
            if op == 21 && cnt_f != arg { return -3 }
            st[6] = ns_v
        } else if op == 23 {
            if p + 2 > end { return -3 }
            if tm_buf_eq_ci(src, p, 2, "AM") == 1 { st[10] = 0; p += 2 }
            else if tm_buf_eq_ci(src, p, 2, "PM") == 1 { st[10] = 1; p += 2 }
            else { return -3 }
        } else if op >= 24 && op <= 28 {
            if tm_parse_tz_named_or_num(src, p, end, op, pr) != 0 { return -3 }
            st[7] = pr[0]; p = pr[1]
        } else if op == 29 {
            let zstart = p
            while p < end {
                let zc = src[p]
                let is_ok = tm_is_ascii_alpha(zc) == 1 || (zc >= 48 && zc <= 57) || zc == 47 || zc == 95 || zc == 43 || zc == 45
                if is_ok == 0 { break }
                p += 1
            }
            if p == zstart { return -3 }
        }
        i += 1
    }
    if p != end { return -4 }

    mut hh = st[3]
    if st[8] == 1 {
        let h12 = st[9]
        if h12 < 1 || h12 > 12 { return -5 }
        if st[10] == 1 {
            if h12 == 12 { hh = 12 } else { hh = h12 + 12 }
        } else if st[10] == 0 {
            if h12 == 12 { hh = 0 } else { hh = h12 }
        } else {
            hh = h12
        }
    }
    let y = st[0]
    let m = st[1]
    let d = st[2]
    let dim = date_days_in_month(y, m)
    if dim <= 0 || d < 1 || d > dim { return -5 }
    if hh < 0 || hh > 23 || st[4] < 0 || st[4] > 59 || st[5] < 0 || st[5] > 59 { return -5 }

    let days = tm_days_from_civil(y, m, d)
    let local_s = days * 86400 + hh * 3600 + st[4] * 60 + st[5]
    out_triple[0] = local_s - st[7]
    out_triple[1] = st[6]
    out_triple[2] = st[7]
    return 0
}

pub fn dt_parse_pattern(src: u8_buf, off: int, n: int, pat: str, mut out_triple: i64_buf) -> int {
    return dt_parse_compiled(src, off, n, time_pattern_compile(pat), out_triple)
}

pub fn dt_parse_pattern_str(s: str, pat: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n <= 0 || n > 256 { return -1 }
    mut b = u8_buf(256)
    let _w = u8_write_str(b, 0, s)
    return dt_parse_pattern(b, 0, n, pat, out_triple)
}

pub fn dt_parse_strftime(src: u8_buf, off: int, n: int, pat: str, mut out_triple: i64_buf) -> int {
    return dt_parse_compiled(src, off, n, time_pattern_compile_strftime(pat), out_triple)
}

pub fn dt_parse_strftime_str(s: str, pat: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n <= 0 || n > 256 { return -1 }
    mut b = u8_buf(256)
    let _w = u8_write_str(b, 0, s)
    return dt_parse_strftime(b, 0, n, pat, out_triple)
}

pub fn date_parse_pattern(src: u8_buf, off: int, n: int, pat: str, mut out_days: i64_buf) -> int {
    mut tri = i64_buf(4)
    let rc = dt_parse_pattern(src, off, n, pat, tri)
    if rc != 0 { return rc }
    out_days[0] = tm_floor_div(tri[0] + tri[2], 86400)
    return 0
}

pub fn date_parse_pattern_str(s: str, pat: str, mut out_days: i64_buf) -> int {
    let n = len(s)
    if n <= 0 || n > 256 { return -1 }
    mut b = u8_buf(256)
    let _w = u8_write_str(b, 0, s)
    return date_parse_pattern(b, 0, n, pat, out_days)
}

pub fn time_parse_pattern(src: u8_buf, off: int, n: int, pat: str, mut out_ns: i64_buf) -> int {
    mut tri = i64_buf(4)
    let rc = dt_parse_pattern(src, off, n, pat, tri)
    if rc != 0 { return rc }
    let sod = tm_floor_mod(tri[0] + tri[2], 86400)
    out_ns[0] = sod * 1000000000 + tri[1]
    return 0
}

pub fn time_parse_pattern_str(s: str, pat: str, mut out_ns: i64_buf) -> int {
    let n = len(s)
    if n <= 0 || n > 256 { return -1 }
    mut b = u8_buf(256)
    let _w = u8_write_str(b, 0, s)
    return time_parse_pattern(b, 0, n, pat, out_ns)
}

// ---------------------------------------------------------------------------
// 9. Popular Standards, Presets, ISO Duration Parser, ISO Week Date & DST Math
// ---------------------------------------------------------------------------

// `HH:mm` (5 bytes) & flexible time parser (`HH:mm`, `HH:mm:ss`, `HH:mm:ss.frac`)
pub fn time_fmt_hm(c: TimeCodec, t: TimeOnly, mut dst: u8_buf, off: int) -> int {
    let lut = c.d2_lut16
    let hh = t.ns_of_day / 3600000000000
    let mm = (t.ns_of_day / 60000000000) % 60
    u8_put_le(dst, off, 2, lut[hh])
    dst[off + 2] = 58
    u8_put_le(dst, off + 3, 2, lut[mm])
    return 5
}

pub fn time_parse_hm(src: u8_buf, off: int, n: int, mut out_ns: i64_buf) -> int {
    if n != 5 || src[off + 2] != 58 { return -1 }
    let hh = tm_parse_dig2(src, off)
    let mm = tm_parse_dig2(src, off + 3)
    return time_try_from_hms_ns(hh, mm, 0, 0, out_ns)
}

pub fn time_parse_flexible(src: u8_buf, off: int, n: int, mut out_ns: i64_buf) -> int {
    if n == 5 { return time_parse_hm(src, off, n, out_ns) }
    return time_parse_iso(src, off, n, out_ns)
}

// SQL timestamp (`YYYY-MM-DD HH:MM:SS[.frac]`)
pub fn dt_fmt_sql(c: TimeCodec, dt: DateTime, frac_digits: int, mut dst: u8_buf, off: int) -> int {
    let local_s = dt.unix_secs + dt.offset_sec
    let days = tm_floor_div(local_s, 86400)
    let sod = tm_floor_mod(local_s, 86400)
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(DateOnly { days: days }, ymd)
    let lut = c.d2_lut16
    mut p = tm_fmt_ymd_parts(lut, ymd[0], ymd[1], ymd[2], dst, off)
    dst[p] = 32
    p = tm_fmt_hms_parts(lut, sod / 3600, (sod / 60) % 60, sod % 60, dt.nsec, frac_digits, dst, p + 1)
    return p - off
}

pub fn dt_parse_sql(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    if n < 19 { return -1 }
    if src[off + 4] != 45 || src[off + 7] != 45 || src[off + 10] != 32 || src[off + 13] != 58 || src[off + 16] != 58 {
        return -1
    }
    let y = tm_parse_dig4(src, off)
    let m = tm_parse_dig2(src, off + 5)
    let d = tm_parse_dig2(src, off + 8)
    let hh = tm_parse_dig2(src, off + 11)
    let mm = tm_parse_dig2(src, off + 14)
    let ss = tm_parse_dig2(src, off + 17)
    let dim = date_days_in_month(y, m)
    if y < 0 || dim <= 0 || d < 1 || d > dim || hh < 0 || hh > 23 || mm < 0 || mm > 59 || ss < 0 || ss > 59 {
        return -2
    }
    mut ns = 0
    if n > 19 {
        if src[off + 19] != 46 || n == 20 { return -3 }
        mut pos = off + 20
        let end = off + n
        mut scale = 100000000
        while pos < end {
            let dig = src[pos] - 48
            if dig < 0 || dig > 9 { return -3 }
            if scale > 0 { ns += dig * scale; scale = scale / 10 }
            pos += 1
        }
    }
    let days = tm_days_from_civil(y, m, d)
    out_triple[0] = days * 86400 + hh * 3600 + mm * 60 + ss
    out_triple[1] = ns
    out_triple[2] = 0
    return 0
}

// `dd.MM.yyyy` (EU)
pub fn date_fmt_dmy_dot(c: TimeCodec, d: DateOnly, mut dst: u8_buf, off: int) -> int {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    let lut = c.d2_lut16
    u8_put_le(dst, off, 2, lut[ymd[2]])
    dst[off + 2] = 46
    u8_put_le(dst, off + 3, 2, lut[ymd[1]])
    dst[off + 5] = 46
    return tm_fmt_year(lut, ymd[0], dst, off + 6) - off
}

pub fn date_parse_dmy_dot(src: u8_buf, off: int, n: int, mut out_days: i64_buf) -> int {
    if n != 10 || src[off + 2] != 46 || src[off + 5] != 46 { return -1 }
    let d = tm_parse_dig2(src, off)
    let m = tm_parse_dig2(src, off + 3)
    let y = tm_parse_dig4(src, off + 6)
    return date_try_from_ymd(y, m, d, out_days)
}

// `MM/dd/yyyy` (US)
pub fn date_fmt_mdy_slash(c: TimeCodec, d: DateOnly, mut dst: u8_buf, off: int) -> int {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    let lut = c.d2_lut16
    u8_put_le(dst, off, 2, lut[ymd[1]])
    dst[off + 2] = 47
    u8_put_le(dst, off + 3, 2, lut[ymd[2]])
    dst[off + 5] = 47
    return tm_fmt_year(lut, ymd[0], dst, off + 6) - off
}

pub fn date_parse_mdy_slash(src: u8_buf, off: int, n: int, mut out_days: i64_buf) -> int {
    if n != 10 || src[off + 2] != 47 || src[off + 5] != 47 { return -1 }
    let m = tm_parse_dig2(src, off)
    let d = tm_parse_dig2(src, off + 3)
    let y = tm_parse_dig4(src, off + 6)
    return date_try_from_ymd(y, m, d, out_days)
}

// Compact ISO `yyyyMMdd` & `yyyyMMddTHHmmssZ`
pub fn date_fmt_compact(c: TimeCodec, d: DateOnly, mut dst: u8_buf, off: int) -> int {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    let lut = c.d2_lut16
    let p = tm_fmt_year(lut, ymd[0], dst, off)
    u8_put_le(dst, p, 2, lut[ymd[1]])
    u8_put_le(dst, p + 2, 2, lut[ymd[2]])
    return p + 4 - off
}

pub fn date_parse_compact(src: u8_buf, off: int, n: int, mut out_days: i64_buf) -> int {
    if n != 8 { return -1 }
    return date_try_from_ymd(tm_parse_dig4(src, off), tm_parse_dig2(src, off + 4), tm_parse_dig2(src, off + 6), out_days)
}

pub fn dt_fmt_compact_utc(c: TimeCodec, dt: DateTime, mut dst: u8_buf, off: int) -> int {
    let days = tm_floor_div(dt.unix_secs, 86400)
    let sod = tm_floor_mod(dt.unix_secs, 86400)
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(DateOnly { days: days }, ymd)
    let lut = c.d2_lut16
    mut p = tm_fmt_year(lut, ymd[0], dst, off)
    u8_put_le(dst, p, 2, lut[ymd[1]])
    u8_put_le(dst, p + 2, 2, lut[ymd[2]])
    dst[p + 4] = 84
    u8_put_le(dst, p + 5, 2, lut[sod / 3600])
    u8_put_le(dst, p + 7, 2, lut[(sod / 60) % 60])
    u8_put_le(dst, p + 9, 2, lut[sod % 60])
    dst[p + 11] = 90
    return p + 12 - off
}

pub fn dt_parse_compact_utc(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    if n != 16 || src[off + 8] != 84 || src[off + 15] != 90 { return -1 }
    return dt_try_from_ymd_hms(
        tm_parse_dig4(src, off),
        tm_parse_dig2(src, off + 4),
        tm_parse_dig2(src, off + 6),
        tm_parse_dig2(src, off + 9),
        tm_parse_dig2(src, off + 11),
        tm_parse_dig2(src, off + 13),
        0,
        out_triple
    )
}

// RFC 2822 / RFC 5322 (`Thu, 17 Dec 2026 14:24:43 +0400`)
pub fn dt_fmt_rfc2822(c: TimeCodec, dt: DateTime, mut dst: u8_buf, off: int) -> int {
    let local_s = dt.unix_secs + dt.offset_sec
    let days = tm_floor_div(local_s, 86400)
    let sod = tm_floor_mod(local_s, 86400)
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(DateOnly { days: days }, ymd)
    let wd = tm_floor_mod(days + 3, 7)
    let lut = c.d2_lut16
    buf_copy(dst, off, c.dow3, wd * 3, 3)
    dst[off + 3] = 44
    dst[off + 4] = 32
    u8_put_le(dst, off + 5, 2, lut[ymd[2]])
    dst[off + 7] = 32
    buf_copy(dst, off + 8, c.mon3, (ymd[1] - 1) * 3, 3)
    dst[off + 11] = 32
    mut p = tm_fmt_year(lut, ymd[0], dst, off + 12)
    dst[p] = 32
    p = tm_fmt_hms_parts(lut, sod / 3600, (sod / 60) % 60, sod % 60, 0, 0, dst, p + 1)
    dst[p] = 32
    p = tm_fmt_tz_off_into(lut, dt.offset_sec, 26, dst, p + 1)
    return p - off
}

pub fn dt_to_rfc2822_str(c: TimeCodec, dt: DateTime) -> str {
    mut b = u8_buf(48)
    let n = dt_fmt_rfc2822(c, dt, b, 0)
    return str_from_u8(b, 0, n)
}

pub fn dt_parse_rfc2822(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    let end = off + n
    mut p = off
    while p < end && src[p] == 32 { p += 1 }
    mut pr = i64_buf(4)
    if p + 4 < end && src[p + 3] == 44 {
        let wd = tm_parse_dow_name(src, p, end, 0, pr)
        if wd < 0 { return -1 }
        p += 4
        while p < end && src[p] == 32 { p += 1 }
    }
    if tm_parse_uint_range(src, p, end, 1, 2, pr) != 0 { return -2 }
    let d = pr[0]; p = pr[1]
    if p >= end || src[p] != 32 { return -2 }
    while p < end && src[p] == 32 { p += 1 }

    let m = tm_parse_month_name(src, p, end, 0, pr)
    if m < 0 { return -2 }
    p = pr[0]
    if p >= end || src[p] != 32 { return -2 }
    while p < end && src[p] == 32 { p += 1 }

    if tm_parse_uint_range(src, p, end, 2, 4, pr) != 0 { return -2 }
    mut y = pr[0]
    if pr[1] - p == 2 {
        if y >= 50 { y = 1900 + y } else { y = 2000 + y }
    }
    p = pr[1]
    if p >= end || src[p] != 32 { return -2 }
    while p < end && src[p] == 32 { p += 1 }

    if p + 5 > end || src[p + 2] != 58 { return -3 }
    let hh = tm_parse_dig2(src, p)
    let mm = tm_parse_dig2(src, p + 3)
    p += 5
    mut ss = 0
    if p < end && src[p] == 58 {
        if p + 3 > end { return -3 }
        ss = tm_parse_dig2(src, p + 1)
        p += 3
    }
    if p >= end || src[p] != 32 { return -4 }
    while p < end && src[p] == 32 { p += 1 }

    if tm_parse_tz_named_or_num(src, p, end, 28, pr) != 0 { return -4 }
    let osec = pr[0]
    p = pr[1]
    while p < end && src[p] == 32 { p += 1 }
    if p != end { return -4 }
    return dt_try_from_ymd_hms(y, m, d, hh, mm, ss, osec, out_triple)
}

pub fn dt_parse_rfc2822_str(s: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n < 18 || n > 64 { return -1 }
    mut b = u8_buf(64)
    let _w = u8_write_str(b, 0, s)
    return dt_parse_rfc2822(b, 0, n, out_triple)
}

// RFC 9110 All-3 HTTP-Date Parser (`IMF-fixdate`, RFC 850, `asctime`)
fn tm_parse_http_rfc850(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    let end = off + n
    mut pr = i64_buf(4)
    let wd = tm_parse_dow_name(src, off, end, 1, pr)
    if wd < 0 { return -1 }
    let p = pr[0]
    // ", dd-MMM-yy HH:mm:ss GMT" -> exact 24 bytes after weekday
    if end - p != 24 { return -1 }
    if src[p] != 44 || src[p + 1] != 32 || src[p + 4] != 45 || src[p + 8] != 45 || src[p + 11] != 32 { return -1 }
    if src[p + 14] != 58 || src[p + 17] != 58 || src[p + 20] != 32 { return -1 }
    if u8_eq(src, p + 21, 3, "GMT") == 0 { return -1 }
    let d = tm_parse_dig2(src, p + 2)
    let m = tm_parse_month3(src, p + 5)
    let yy = tm_parse_dig2(src, p + 9)
    let hh = tm_parse_dig2(src, p + 12)
    let mm = tm_parse_dig2(src, p + 15)
    let ss = tm_parse_dig2(src, p + 18)
    if yy < 0 || m < 0 || d < 0 || hh < 0 || mm < 0 || ss < 0 { return -2 }
    mut y = 2000 + yy
    if yy >= 70 { y = 1900 + yy }
    return dt_try_from_ymd_hms(y, m, d, hh, mm, ss, 0, out_triple)
}

fn tm_parse_http_asctime(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    // Exact 24 bytes: "Sun Nov  6 08:49:37 1994"
    if n != 24 { return -1 }
    if src[off + 3] != 32 || src[off + 7] != 32 || src[off + 10] != 32 || src[off + 13] != 58 || src[off + 16] != 58 || src[off + 19] != 32 {
        return -1
    }
    mut pr = i64_buf(4)
    if tm_parse_dow_name(src, off, off + 3, 0, pr) < 0 { return -1 }
    let m = tm_parse_month3(src, off + 4)
    mut d = -1
    if src[off + 8] == 32 {
        let d1 = src[off + 9] - 48
        if d1 >= 1 && d1 <= 9 { d = d1 }
    } else {
        d = tm_parse_dig2(src, off + 8)
    }
    let hh = tm_parse_dig2(src, off + 11)
    let mm = tm_parse_dig2(src, off + 14)
    let ss = tm_parse_dig2(src, off + 17)
    let y = tm_parse_dig4(src, off + 20)
    if y < 0 || m < 0 || d < 0 || hh < 0 || mm < 0 || ss < 0 { return -2 }
    return dt_try_from_ymd_hms(y, m, d, hh, mm, ss, 0, out_triple)
}

pub fn dt_parse_http_date_any(src: u8_buf, off: int, n: int, mut out_triple: i64_buf) -> int {
    if dt_parse_http_date(src, off, n, out_triple) == 0 { return 0 }
    if tm_parse_http_rfc850(src, off, n, out_triple) == 0 { return 0 }
    return tm_parse_http_asctime(src, off, n, out_triple)
}

pub fn dt_parse_http_date_any_str(s: str, mut out_triple: i64_buf) -> int {
    let n = len(s)
    if n < 24 || n > 48 { return -1 }
    mut b = u8_buf(48)
    let _w = u8_write_str(b, 0, s)
    return dt_parse_http_date_any(b, 0, n, out_triple)
}

// ISO 8601 Duration Parser (`[+|-]P[<d>D][T[<h>H][<m>M][<s>[.<frac>]S]]`)
pub fn dur_parse_iso(src: u8_buf, off: int, n: int, mut out_ns: i64_buf) -> int {
    if n < 3 { return -1 }
    mut p = off
    let end = off + n
    mut neg = 0
    if src[p] == 45 { neg = 1; p += 1 }
    else if src[p] == 43 { p += 1 }
    if p >= end || src[p] != 80 { return -1 }
    p += 1
    if p >= end { return -1 }

    mut total_ns = 0
    mut in_time = 0
    mut comps = 0
    mut pr = i64_buf(4)
    while p < end {
        if src[p] == 84 {
            if in_time == 1 { return -2 }
            in_time = 1
            p += 1
            if p >= end { return -2 }
        } else {
            if tm_parse_uint_range(src, p, end, 1, 12, pr) != 0 { return -3 }
            let val = pr[0]
            p = pr[1]
            if p >= end { return -3 }
            let unit = src[p]
            if in_time == 0 {
                if unit == 68 { total_ns += val * 86400000000000; p += 1 }
                else if unit == 87 { total_ns += val * 7 * 86400000000000; p += 1 }
                else { return -3 }
            } else {
                if unit == 72 { total_ns += val * 3600000000000; p += 1 }
                else if unit == 77 { total_ns += val * 60000000000; p += 1 }
                else if unit == 83 { total_ns += val * 1000000000; p += 1 }
                else if unit == 46 {
                    total_ns += val * 1000000000
                    p += 1
                    mut scale = 100000000
                    mut fcnt = 0
                    while p < end {
                        let d = src[p] - 48
                        if d < 0 || d > 9 { break }
                        if scale > 0 { total_ns += d * scale; scale = scale / 10 }
                        fcnt += 1
                        p += 1
                    }
                    if fcnt == 0 || p >= end || src[p] != 83 { return -3 }
                    p += 1
                } else { return -3 }
            }
            comps += 1
        }
    }
    if comps == 0 { return -4 }
    if neg == 1 { total_ns = 0 - total_ns }
    out_ns[0] = total_ns
    return 0
}

pub fn dur_parse_iso_str(s: str, mut out_ns: i64_buf) -> int {
    let n = len(s)
    if n < 3 || n > 64 { return -1 }
    mut b = u8_buf(64)
    let _w = u8_write_str(b, 0, s)
    return dur_parse_iso(b, 0, n, out_ns)
}

// ISO 8601 Week Date (`YYYY-Www-D`) & Calendar Helpers
pub fn date_iso_week_into(d: DateOnly, mut out: i64_buf) -> int {
    let wd = date_weekday(d)
    let thu = DateOnly { days: d.days + (4 - wd) }
    mut tymd = i64_buf(4)
    let _rc = date_ymd_into(thu, tymd)
    let iso_year = tymd[0]
    let jan1 = tm_days_from_civil(iso_year, 1, 1)
    let iso_week = ((thu.days - jan1) / 7) + 1
    out[0] = iso_year
    out[1] = iso_week
    out[2] = wd
    return 0
}

pub fn date_from_iso_week(iso_year: int, iso_week: int, iso_wd: int) -> DateOnly {
    let jan4 = date_from_ymd(iso_year, 1, 4)
    let mon1 = jan4.days - (date_weekday(jan4) - 1)
    return DateOnly { days: mon1 + (iso_week - 1) * 7 + (iso_wd - 1) }
}

pub fn date_fmt_iso_week(c: TimeCodec, d: DateOnly, mut dst: u8_buf, off: int) -> int {
    mut iw = i64_buf(4)
    let _rc = date_iso_week_into(d, iw)
    let lut = c.d2_lut16
    mut p = tm_fmt_year(lut, iw[0], dst, off)
    dst[p] = 45; dst[p + 1] = 87
    u8_put_le(dst, p + 2, 2, lut[iw[1]])
    dst[p + 4] = 45
    dst[p + 5] = 48 + iw[2]
    return p + 6 - off
}

pub fn date_parse_iso_week(src: u8_buf, off: int, n: int, mut out_days: i64_buf) -> int {
    if n != 10 || src[off + 4] != 45 || src[off + 5] != 87 || src[off + 8] != 45 { return -1 }
    let iy = tm_parse_dig4(src, off)
    let iw = tm_parse_dig2(src, off + 6)
    let id = src[off + 9] - 48
    if iy < 0 || iw < 1 || iw > 53 || id < 1 || id > 7 { return -2 }
    let res = date_from_iso_week(iy, iw, id)
    mut chk = i64_buf(4)
    let _rc = date_iso_week_into(res, chk)
    if chk[0] != iy || chk[1] != iw { return -3 }
    out_days[0] = res.days
    return 0
}

pub fn date_quarter(d: DateOnly) -> int {
    return (date_month(d) - 1) / 3 + 1
}

pub fn date_start_of_month(d: DateOnly) -> DateOnly {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    return date_from_ymd(ymd[0], ymd[1], 1)
}

pub fn date_end_of_month(d: DateOnly) -> DateOnly {
    mut ymd = i64_buf(4)
    let _rc = date_ymd_into(d, ymd)
    return date_from_ymd(ymd[0], ymd[1], date_days_in_month(ymd[0], ymd[1]))
}

pub fn date_start_of_year(d: DateOnly) -> DateOnly {
    return date_from_ymd(date_year(d), 1, 1)
}

pub fn date_end_of_year(d: DateOnly) -> DateOnly {
    return date_from_ymd(date_year(d), 12, 31)
}

// DST-Aware Calendar Arithmetic in `TimeZone` (preserves wall-clock time across DST jumps)
pub fn dt_add_days_in_tz(dt: DateTime, days: int, tz: TimeZone, disambig: int) -> DateTime {
    let z = dt_in_tz(dt, tz)
    mut p = i64_buf(10)
    let _rc = dt_parts_into(z, p)
    let nd = date_add_days(date_from_ymd(p[0], p[1], p[2]), days)
    mut ymd = i64_buf(4)
    let _r2 = date_ymd_into(nd, ymd)
    let res = dt_from_local_in_tz(ymd[0], ymd[1], ymd[2], p[3], p[4], p[5], tz, disambig)
    return DateTime { unix_secs: res.unix_secs, nsec: z.nsec, offset_sec: res.offset_sec }
}

pub fn dt_add_months_in_tz(dt: DateTime, months: int, tz: TimeZone, disambig: int) -> DateTime {
    let z = dt_in_tz(dt, tz)
    mut p = i64_buf(10)
    let _rc = dt_parts_into(z, p)
    let nd = date_add_months(date_from_ymd(p[0], p[1], p[2]), months)
    mut ymd = i64_buf(4)
    let _r2 = date_ymd_into(nd, ymd)
    let res = dt_from_local_in_tz(ymd[0], ymd[1], ymd[2], p[3], p[4], p[5], tz, disambig)
    return DateTime { unix_secs: res.unix_secs, nsec: z.nsec, offset_sec: res.offset_sec }
}
