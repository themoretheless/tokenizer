// Comprehensive test suite for time (JIT + AOT, --io --threads 4)
// Returns 0 on success, unique non-zero code on failure.

// ---------- Suite 1: Howard Hinnant Calendar & DateOnly ----------
fn test_hinnant_calendar_and_dates() -> int {
    // Known anchor dates & weekdays (1=Mon .. 7=Sun)
    let d1970 = date_from_ymd(1970, 1, 1)
    if d1970.days != 0 || date_weekday(d1970) != 4 || date_day_of_year(d1970) != 1 { return 101 }

    let d1969 = date_from_ymd(1969, 12, 31)
    if d1969.days != -1 || date_weekday(d1969) != 3 || date_day_of_year(d1969) != 365 { return 102 }

    let d2000 = date_from_ymd(2000, 2, 29)
    if date_year(d2000) != 2000 || date_month(d2000) != 2 || date_day(d2000) != 29 { return 103 }
    if date_weekday(d2000) != 2 || date_is_leap_year(2000) != 1 { return 104 }

    if date_is_leap_year(1900) != 0 || date_is_leap_year(2100) != 0 || date_is_leap_year(2024) != 1 { return 105 }
    if date_weekday(date_from_ymd(1, 1, 1)) != 1 { return 106 }
    if date_weekday(date_from_ymd(2026, 12, 17)) != 4 { return 107 }

    // Exhaustive round-trip across 150,000 consecutive days (year 1800 .. ~2210)
    mut ymd = i64_buf(4)
    let start_d = date_from_ymd(1800, 1, 1).days
    mut cur_d = start_d
    mut prev_wd = date_weekday(date_from_epoch_days(cur_d))
    mut i = 0
    while i < 150000 {
        let do_obj = date_from_epoch_days(cur_d)
        let _rc = date_ymd_into(do_obj, ymd)
        if tm_days_from_civil(ymd[0], ymd[1], ymd[2]) != cur_d { return 108 }
        let dim = date_days_in_month(ymd[0], ymd[1])
        if ymd[1] < 1 || ymd[1] > 12 || ymd[2] < 1 || ymd[2] > dim { return 109 }
        if i > 0 {
            let wd = date_weekday(do_obj)
            let exp_wd = (prev_wd % 7) + 1
            if wd != exp_wd { return 110 }
            prev_wd = wd
        }
        cur_d += 1
        i += 1
    }

    // End-of-month clamping & year/month math
    let jan31_25 = date_from_ymd(2025, 1, 31)
    let feb28_25 = date_add_months(jan31_25, 1)
    if date_year(feb28_25) != 2025 || date_month(feb28_25) != 2 || date_day(feb28_25) != 28 { return 111 }

    let jan31_24 = date_from_ymd(2024, 1, 31)
    let feb29_24 = date_add_months(jan31_24, 1)
    if date_year(feb29_24) != 2024 || date_month(feb29_24) != 2 || date_day(feb29_24) != 29 { return 112 }

    let feb28_next = date_add_years(feb29_24, 1)
    if date_year(feb28_next) != 2025 || date_month(feb28_next) != 2 || date_day(feb28_next) != 28 { return 113 }

    // Invalid calendar dates must fail
    mut out_d = i64_buf(2)
    if date_try_from_ymd(2025, 2, 29, out_d) == 0 { return 114 }
    if date_try_from_ymd(2026, 4, 31, out_d) == 0 { return 115 }
    if date_try_from_ymd(2026, 0, 10, out_d) == 0 { return 116 }
    if date_try_from_ymd(2026, 13, 1, out_d) == 0 { return 117 }
    return 0
}

// ---------- Suite 2: TimeOnly, Duration & Monotonic Instant ----------
fn test_time_only_and_duration() -> int {
    let t1 = time_from_hms_ns(23, 30, 15, 123456789)
    if time_hour(t1) != 23 || time_minute(t1) != 30 || time_second(t1) != 15 { return 201 }
    if time_millisecond(t1) != 123 || time_microsecond(t1) != 456 || time_nanosecond(t1) != 123456789 { return 202 }

    // Wrap forward across midnight (23:30 + 1h -> 00:30)
    let t2 = time_add_duration(time_from_hms(23, 30, 0), dur_from_hours(1))
    if time_hour(t2) != 0 || time_minute(t2) != 30 || time_second(t2) != 0 { return 203 }

    // Wrap backward across midnight (00:15 - 30m -> 23:45)
    let t3 = time_add_duration(time_from_hms(0, 15, 0), dur_neg(dur_from_mins(30)))
    if time_hour(t3) != 23 || time_minute(t3) != 45 { return 204 }

    // ISO Duration formatting
    mut b = u8_buf(32)
    let n0 = dur_fmt_iso(dur_zero(), b, 0)
    if n0 != 4 || u8_eq(b, 0, 4, "PT0S") == 0 { return 205 }
    let d_mix = dur_add(dur_add(dur_from_hours(1), dur_from_mins(23)), dur_add(dur_from_secs(45), dur_from_ms(500)))
    let n1 = dur_fmt_iso(d_mix, b, 0)
    if n1 != 12 || u8_eq(b, 0, 12, "PT1H23M45.5S") == 0 { return 206 }
    let n2 = dur_fmt_iso(dur_neg(dur_from_secs(5)), b, 0)
    if n2 != 5 || u8_eq(b, 0, 5, "-PT5S") == 0 { return 207 }

    // Monotonic Instant
    let ins0 = instant_now()
    io_sleep(10)
    let el = instant_elapsed(ins0)
    if dur_ms(el) < 8 { return 208 }
    return 0
}

// ---------- Suite 3: DateTime Offsets, Negative Pre-1970, Post-2262 ----------
fn test_datetime_offsets_and_arithmetic() -> int {
    // 2026-12-17T14:24:43.123+04:00 == 2026-12-17T10:24:43.123Z
    let dt_off = dt_from_parts(2026, 12, 17, 14, 24, 43, 123000000, 14400)
    let dt_utc = dt_from_parts(2026, 12, 17, 10, 24, 43, 123000000, 0)
    if dt_eq_instant(dt_off, dt_utc) != 1 || dt_cmp(dt_off, dt_utc) != 0 { return 301 }

    // Convert 2026-12-17T23:30:00Z -> +04:00 => 2026-12-18T03:30:00+04:00
    let late_utc = dt_from_parts(2026, 12, 17, 23, 30, 0, 0, 0)
    let shifted = dt_with_offset(late_utc, 14400)
    mut parts = i64_buf(10)
    let _rc = dt_parts_into(shifted, parts)
    if parts[0] != 2026 || parts[1] != 12 || parts[2] != 18 || parts[3] != 3 || parts[4] != 30 { return 302 }

    // Pre-1970 negative ms (-500ms -> 1969-12-31T23:59:59.500Z)
    let neg_dt = dt_from_unix_ms(-500)
    let _rc2 = dt_parts_into(neg_dt, parts)
    if parts[0] != 1969 || parts[1] != 12 || parts[2] != 31 || parts[3] != 23 || parts[4] != 59 || parts[5] != 59 || parts[6] != 500000000 {
        return 303
    }

    // Post-2262 multi-century safety (2500-06-15T12:00:00Z)
    let c = time_codec_new()
    let far = dt_from_parts(2500, 6, 15, 12, 0, 0, 0, 0)
    let far_s = dt_to_rfc3339_str(c, far, 0)
    mut tri = i64_buf(4)
    if dt_parse_rfc3339_str(far_s, tri) != 0 { return 304 }
    let far2 = dt_from_triple(tri)
    if dt_eq_instant(far, far2) != 1 { return 305 }

    // Truncate / start of day / add & sub
    let plus2h = dt_add(dt_utc, dur_from_hours(2))
    if dur_ns(dt_diff(plus2h, dt_utc)) != 7200000000000 { return 306 }
    let sod = dt_start_of_day(dt_off)
    let _rc3 = dt_parts_into(sod, parts)
    if parts[2] != 17 || parts[3] != 0 || parts[4] != 0 || parts[5] != 0 || parts[6] != 0 { return 307 }
    return 0
}

// ---------- Suite 4: RFC 3339 Format & Strict Parser ----------
fn test_rfc3339_format_and_parse() -> int {
    let c = time_codec_new()
    let dt = dt_from_parts(2026, 12, 17, 14, 24, 43, 123456789, 14400)
    mut b = u8_buf(64)
    mut tri = i64_buf(4)

    let n0 = dt_fmt_rfc3339(c, dt_to_utc(dt), 0, b, 0)
    if n0 != 20 || u8_eq(b, 0, 20, "2026-12-17T10:24:43Z") == 0 { return 401 }
    if dt_parse_rfc3339(b, 0, n0, tri) != 0 || tri[1] != 0 { return 402 }

    let n3 = dt_fmt_rfc3339(c, dt, 3, b, 0)
    if n3 != 29 || u8_eq(b, 0, 29, "2026-12-17T14:24:43.123+04:00") == 0 { return 403 }

    let n6 = dt_fmt_rfc3339(c, dt, 6, b, 0)
    if n6 != 32 || u8_eq(b, 0, 32, "2026-12-17T14:24:43.123456+04:00") == 0 { return 404 }

    let n9 = dt_fmt_rfc3339(c, dt, 9, b, 0)
    if n9 != 35 || u8_eq(b, 0, 35, "2026-12-17T14:24:43.123456789+04:00") == 0 { return 405 }
    if dt_parse_rfc3339(b, 0, n9, tri) != 0 { return 406 }
    let round = dt_from_triple(tri)
    if dt_eq_instant(dt, round) != 1 || round.offset_sec != 14400 || round.nsec != 123456789 { return 407 }

    // Space separator, lowercase t/z, -05:30, compact +0400, .5 & .05 scaling
    if dt_parse_rfc3339_str("2026-12-17 10:24:43.5z", tri) != 0 || tri[1] != 500000000 { return 408 }
    if dt_parse_rfc3339_str("2026-12-17t10:24:43.05-05:30", tri) != 0 || tri[1] != 50000000 || tri[2] != -19800 { return 409 }
    if dt_parse_rfc3339_str("2026-12-17T14:24:43+0400", tri) != 0 || tri[2] != 14400 { return 410 }

    // Reject malformed RFC 3339
    if dt_parse_rfc3339_str("2025-02-29T00:00:00Z", tri) >= 0 { return 411 }
    if dt_parse_rfc3339_str("2026-12-17T24:00:00Z", tri) >= 0 { return 412 }
    if dt_parse_rfc3339_str("2026-12-17T10:24:43", tri) >= 0 { return 413 }
    if dt_parse_rfc3339_str("2026-12-17T10:24:43.Z", tri) >= 0 { return 414 }
    return 0
}

// ---------- Suite 5: RFC 9110 HTTP-Date (IMF-fixdate) ----------
fn test_http_date_imf_fixdate() -> int {
    let c = time_codec_new()
    let dt = dt_from_parts(2026, 12, 17, 10, 24, 43, 0, 0)
    mut b = u8_buf(36)
    let n = dt_fmt_http_date(c, dt, b, 0)
    if n != 29 || u8_eq(b, 0, 29, "Thu, 17 Dec 2026 10:24:43 GMT") == 0 { return 501 }

    mut tri = i64_buf(4)
    if dt_parse_http_date(b, 0, 29, tri) != 0 { return 502 }
    if dt_eq_instant(dt, dt_from_triple(tri)) != 1 { return 503 }

    // Round-trip all 12 months
    mut m = 1
    while m <= 12 {
        let dm = dt_from_parts(2026, m, 15, 8, 9, 10, 0, 0)
        let nm = dt_fmt_http_date(c, dm, b, 0)
        if nm != 29 { return 504 }
        if dt_parse_http_date(b, 0, 29, tri) != 0 { return 505 }
        if dt_eq_instant(dm, dt_from_triple(tri)) != 1 { return 506 }
        m += 1
    }

    // Invalid HTTP-date checks
    if dt_parse_http_date_str("Thu, 17 Foo 2026 10:24:43 GMT", tri) >= 0 { return 507 }
    if dt_parse_http_date_str("Thu, 17 Dec 2026 10:24:43 UTC", tri) >= 0 { return 508 }
    if dt_parse_http_date_str("Fri, 29 Feb 2025 10:24:43 GMT", tri) >= 0 { return 509 }
    return 0
}

// ---------- Suite 6: Live Clock Sanity ----------
fn test_now_and_live_clock() -> int {
    let raw_ms = io_now_ms()
    let now_u = dt_now_utc()
    let now_off = dt_now_offset(14400)
    mut parts = i64_buf(10)
    let _rc = dt_parts_into(now_u, parts)
    if parts[0] < 2024 { return 601 }
    let dms = dt_unix_ms(now_u) - raw_ms
    if dms < -1000 || dms > 1000 { return 602 }
    if now_off.offset_sec != 14400 { return 603 }
    return 0
}

// ---------- Suite 7: TimeZone UTC, Fixed, Host Local & IANA TZif ----------
fn test_tz_utc_fixed_and_iana_load() -> int {
    let utc = tz_utc()
    if tz_is_valid(utc) != 1 || tz_name(utc) != "UTC" { return 701 }
    let t_ref = dt_from_parts(2026, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(utc, t_ref) != 0 || tz_is_dst_at(utc, t_ref) != 0 { return 702 }
    if tz_abbr_str_at(utc, t_ref) != "UTC" { return 703 }

    let fix = tz_fixed("+04:00", 14400)
    if tz_is_valid(fix) != 1 || tz_offset_at(fix, t_ref) != 14400 { return 704 }
    if tz_abbr_str_at(fix, t_ref) != "+04:00" { return 705 }
    if tz_is_valid(tz_fixed("bad", 90000)) != 0 { return 706 }

    let u1 = tz_load("UTC")
    let u2 = tz_load("Etc/UTC")
    if tz_is_valid(u1) != 1 || tz_offset_at(u1, t_ref) != 0 { return 707 }
    if tz_is_valid(u2) != 1 || tz_offset_at(u2, t_ref) != 0 { return 708 }

    // Europe/Moscow: permanent +03:00 (MSK) since 2014, historical +04:00 (MSD) in summer 2010
    let msk = tz_load("Europe/Moscow")
    if tz_is_valid(msk) != 1 { return 709 }
    if tz_offset_at(msk, t_ref) != 10800 || tz_is_dst_at(msk, t_ref) != 0 { return 710 }
    if tz_abbr_str_at(msk, t_ref) != "MSK" { return 711 }
    let t_2010_sum = dt_from_parts(2010, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(msk, t_2010_sum) != 14400 || tz_is_dst_at(msk, t_2010_sum) != 1 { return 712 }
    if tz_abbr_str_at(msk, t_2010_sum) != "MSD" { return 713 }

    // Asia/Dubai: +04:00 (no DST)
    let dxb = tz_load("Asia/Dubai")
    if tz_is_valid(dxb) != 1 || tz_offset_at(dxb, t_ref) != 14400 || tz_is_dst_at(dxb, t_ref) != 0 { return 714 }

    // Host /etc/localtime
    let loc = tz_local()
    if tz_is_valid(loc) != 1 { return 715 }
    let now_u = dt_now_utc()
    let now_l = dt_now_local()
    if now_l.offset_sec != tz_offset_at(loc, now_u.unix_secs) { return 716 }

    // Path traversal & missing zone protection
    if tz_is_valid(tz_load("../etc/passwd")) != 0 { return 717 }
    if tz_is_valid(tz_load("/etc/localtime")) != 0 { return 718 }
    if tz_is_valid(tz_load("Mars/Olympus")) != 0 { return 719 }
    return 0
}

// ---------- Suite 8: DST Transitions (Northern + Southern + Post-2038 POSIX) ----------
fn test_tz_dst_ny_sydney_and_post2038() -> int {
    let ny = tz_load("America/New_York")
    if tz_is_valid(ny) != 1 { return 801 }

    // Winter / Summer 2026
    let ny_win = dt_from_parts(2026, 1, 15, 12, 0, 0, 0, 0).unix_secs
    let ny_sum = dt_from_parts(2026, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(ny, ny_win) != -18000 || tz_is_dst_at(ny, ny_win) != 0 { return 802 }
    if tz_abbr_str_at(ny, ny_win) != "EST" { return 803 }
    if tz_offset_at(ny, ny_sum) != -14400 || tz_is_dst_at(ny, ny_sum) != 1 { return 804 }
    if tz_abbr_str_at(ny, ny_sum) != "EDT" { return 805 }

    // Exact 2026 spring-forward: 2026-03-08 02:00 EST = 07:00:00Z
    let sp_before = dt_from_parts(2026, 3, 8, 6, 59, 59, 0, 0).unix_secs
    let sp_at = dt_from_parts(2026, 3, 8, 7, 0, 0, 0, 0).unix_secs
    if tz_offset_at(ny, sp_before) != -18000 || tz_is_dst_at(ny, sp_before) != 0 { return 806 }
    if tz_offset_at(ny, sp_at) != -14400 || tz_is_dst_at(ny, sp_at) != 1 { return 807 }

    // Exact 2026 fall-back: 2026-11-01 02:00 EDT = 06:00:00Z
    let fb_before = dt_from_parts(2026, 11, 1, 5, 59, 59, 0, 0).unix_secs
    let fb_at = dt_from_parts(2026, 11, 1, 6, 0, 0, 0, 0).unix_secs
    if tz_offset_at(ny, fb_before) != -14400 || tz_is_dst_at(ny, fb_before) != 1 { return 808 }
    if tz_offset_at(ny, fb_at) != -18000 || tz_is_dst_at(ny, fb_at) != 0 { return 809 }

    // Post-2038 POSIX TZ rule (2050)
    let ny_2050_win = dt_from_parts(2050, 1, 15, 12, 0, 0, 0, 0).unix_secs
    let ny_2050_sum = dt_from_parts(2050, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(ny, ny_2050_win) != -18000 || tz_is_dst_at(ny, ny_2050_win) != 0 { return 810 }
    if tz_abbr_str_at(ny, ny_2050_win) != "EST" { return 811 }
    if tz_offset_at(ny, ny_2050_sum) != -14400 || tz_is_dst_at(ny, ny_2050_sum) != 1 { return 812 }
    if tz_abbr_str_at(ny, ny_2050_sum) != "EDT" { return 813 }

    // 2050-03-13 is 2nd Sunday of March 2050: exact POSIX M3.2.0/2 transition at 07:00:00Z
    if date_weekday(date_from_ymd(2050, 3, 13)) != 7 { return 814 }
    let ny50_before = dt_from_parts(2050, 3, 13, 6, 59, 59, 0, 0).unix_secs
    let ny50_at = dt_from_parts(2050, 3, 13, 7, 0, 0, 0, 0).unix_secs
    if tz_offset_at(ny, ny50_before) != -18000 || tz_offset_at(ny, ny50_at) != -14400 { return 815 }

    // Southern hemisphere (Australia/Sydney): DST in Jan (+11:00 AEDT), standard in Jul (+10:00 AEST)
    let syd = tz_load("Australia/Sydney")
    if tz_is_valid(syd) != 1 { return 816 }
    let syd_jan26 = dt_from_parts(2026, 1, 15, 12, 0, 0, 0, 0).unix_secs
    let syd_jul26 = dt_from_parts(2026, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(syd, syd_jan26) != 39600 || tz_is_dst_at(syd, syd_jan26) != 1 { return 817 }
    if tz_abbr_str_at(syd, syd_jan26) != "AEDT" { return 818 }
    if tz_offset_at(syd, syd_jul26) != 36000 || tz_is_dst_at(syd, syd_jul26) != 0 { return 819 }
    if tz_abbr_str_at(syd, syd_jul26) != "AEST" { return 820 }

    // Post-2038 southern hemisphere POSIX TZ wrap across Jan 1 (2050)
    let syd_jan50 = dt_from_parts(2050, 1, 15, 12, 0, 0, 0, 0).unix_secs
    let syd_jul50 = dt_from_parts(2050, 7, 15, 12, 0, 0, 0, 0).unix_secs
    if tz_offset_at(syd, syd_jan50) != 39600 || tz_is_dst_at(syd, syd_jan50) != 1 { return 821 }
    if tz_offset_at(syd, syd_jul50) != 36000 || tz_is_dst_at(syd, syd_jul50) != 0 { return 822 }
    if tz_abbr_str_at(syd, syd_jan50) != "AEDT" || tz_abbr_str_at(syd, syd_jul50) != "AEST" { return 823 }
    return 0
}

// ---------- Suite 9: Local-Time Disambiguation (Fold & Gap) & Multi-Zone Conversions ----------
fn test_tz_local_disambig_gap_and_fold() -> int {
    let ny = tz_load("America/New_York")
    let syd = tz_load("Australia/Sydney")
    let msk = tz_load("Europe/Moscow")

    // Fold (ambiguous): 2026-11-01 01:30:00 in America/New_York occurs twice (-04:00 EDT then -05:00 EST)
    let f_early = dt_from_local_in_tz(2026, 11, 1, 1, 30, 0, ny, 0)
    let f_late = dt_from_local_in_tz(2026, 11, 1, 1, 30, 0, ny, 1)
    if f_early.offset_sec != -14400 { return 901 }
    if f_late.offset_sec != -18000 { return 902 }
    if f_early.unix_secs != dt_from_parts(2026, 11, 1, 5, 30, 0, 0, 0).unix_secs { return 903 }
    if f_late.unix_secs != dt_from_parts(2026, 11, 1, 6, 30, 0, 0, 0).unix_secs { return 904 }
    if f_late.unix_secs - f_early.unix_secs != 3600 { return 905 }

    // Gap (non-existent): 2026-03-08 02:30:00 in America/New_York skipped on spring-forward
    let g_compat = dt_from_local_in_tz(2026, 3, 8, 2, 30, 0, ny, 0)
    if g_compat.offset_sec != -14400 { return 906 }
    if g_compat.unix_secs != dt_from_parts(2026, 3, 8, 7, 30, 0, 0, 0).unix_secs { return 907 }
    mut parts = i64_buf(10)
    let _p1 = dt_parts_into(g_compat, parts)
    if parts[3] != 3 || parts[4] != 30 { return 908 } // 03:30-04:00

    let g_earlier = dt_from_local_in_tz(2026, 3, 8, 2, 30, 0, ny, 2)
    if g_earlier.offset_sec != -18000 { return 909 }
    if g_earlier.unix_secs != dt_from_parts(2026, 3, 8, 6, 30, 0, 0, 0).unix_secs { return 910 }
    let _p2 = dt_parts_into(g_earlier, parts)
    if parts[3] != 1 || parts[4] != 30 { return 911 } // 01:30-05:00

    // UTC <-> TimeZone conversions preserve exact instant
    let orig = dt_from_parts(2026, 7, 15, 12, 0, 0, 987654321, 0)
    let in_ny = dt_in_tz(orig, ny)
    let in_syd = dt_in_tz(in_ny, syd)
    let in_msk = dt_in_tz(in_syd, msk)
    let back_u = dt_to_utc(in_msk)
    if in_ny.offset_sec != -14400 || in_syd.offset_sec != 36000 || in_msk.offset_sec != 10800 { return 912 }
    if dt_eq_instant(orig, back_u) != 1 || back_u.offset_sec != 0 { return 913 }
    return 0
}

// ---------- Suite 10: RFC 9557 IXDTF `[Zone/Name]` Formatting & Parsing ----------
fn test_rfc9557_zoned_format_and_parse() -> int {
    let c = time_codec_new()
    let ny = tz_load("America/New_York")
    let utc = tz_utc()

    let dt_sum = dt_from_parts(2026, 7, 15, 12, 0, 0, 0, 0)
    mut b = u8_buf(128)
    let n1 = dt_fmt_rfc9557(c, dt_sum, ny, 0, b, 0)
    let exp1 = "2026-07-15T08:00:00-04:00[America/New_York]"
    if n1 != len(exp1) || u8_eq(b, 0, n1, exp1) == 0 { return 1001 }

    let s2 = dt_to_rfc9557_str(c, dt_from_parts(2026, 12, 17, 10, 24, 43, 0, 0), utc, 0)
    if s2 != "2026-12-17T10:24:43Z[UTC]" { return 1002 }

    mut tri = i64_buf(4)
    mut tzs = i64_buf(2)
    if dt_parse_rfc9557(b, 0, n1, tri, tzs) != 0 { return 1003 }
    if dt_eq_instant(dt_sum, dt_from_triple(tri)) != 1 || tri[2] != -14400 { return 1004 }
    if str_from_u8(b, tzs[0], tzs[1]) != "America/New_York" { return 1005 }

    // Plain RFC 3339 without [Zone] is also valid RFC 9557 with tz_len == 0
    if dt_parse_rfc9557_str("2026-12-17T10:24:43Z", tri, tzs) != 0 { return 1006 }
    if tzs[1] != 0 { return 1007 }

    // Invalid bracketed extensions must fail
    if dt_parse_rfc9557_str("2026-07-15T08:00:00-04:00[]", tri, tzs) >= 0 { return 1008 }
    if dt_parse_rfc9557_str("2026-07-15T08:00:00-04:00[America/New_York", tri, tzs) >= 0 { return 1009 }
    return 0
}

// ---------- Suite 11: LDML / C# / Java / Day.js Patterns (`HH:mm`, `dd.MM.yyyy`, `tt`, `VV`) ----------
fn test_patterns_ldml_format_and_parse() -> int {
    let c = time_codec_new()
    mut tri = i64_buf(4)
    mut out_ns = i64_buf(2)
    mut out_d = i64_buf(2)

    // HH:mm & H:m & hh:mm tt
    let t_pm = time_from_hms_ns(17, 34, 5, 123000000)
    if time_to_pattern_str(c, t_pm, "HH:mm") != "17:34" { return 1101 }
    if time_parse_pattern_str("17:34", "HH:mm", out_ns) != 0 || out_ns[0] != 63240000000000 { return 1102 }

    let t_am7 = time_from_hms(7, 5, 0)
    if time_to_pattern_str(c, t_am7, "H:m") != "7:5" { return 1103 }
    if time_parse_pattern_str("7:5", "H:m", out_ns) != 0 || out_ns[0] != t_am7.ns_of_day { return 1104 }

    if time_to_pattern_str(c, t_pm, "hh:mm tt") != "05:34 PM" { return 1105 }
    if time_parse_pattern_str("05:34 PM", "hh:mm tt", out_ns) != 0 || out_ns[0] != 63240000000000 { return 1106 }
    if time_to_pattern_str(c, time_from_hms(0, 15, 0), "hh:mm tt") != "12:15 AM" { return 1107 }
    if time_parse_pattern_str("12:15 am", "hh:mm tt", out_ns) != 0 || out_ns[0] != 900000000000 { return 1108 }
    if time_to_pattern_str(c, time_from_hms(12, 30, 0), "hh:mm a") != "12:30 PM" { return 1109 }
    if time_parse_pattern_str("12:30 pm", "hh:mm a", out_ns) != 0 || out_ns[0] != 45000000000000 { return 1110 }
    if time_to_pattern_str(c, t_pm, "hh:mm:ss.fff tt") != "05:34:05.123 PM" { return 1111 }

    // EU / US / Human-readable date formats
    let d1 = date_from_ymd(2026, 12, 17)
    if date_to_pattern_str(c, d1, "dd.MM.yyyy") != "17.12.2026" { return 1112 }
    if date_parse_pattern_str("17.12.2026", "dd.MM.yyyy", out_d) != 0 || out_d[0] != d1.days { return 1113 }
    if date_to_pattern_str(c, d1, "MM/dd/yyyy") != "12/17/2026" { return 1114 }
    if date_to_pattern_str(c, d1, "MMM d, yyyy") != "Dec 17, 2026" { return 1115 }
    if date_parse_pattern_str("Dec 17, 2026", "MMM d, yyyy", out_d) != 0 || out_d[0] != d1.days { return 1116 }
    if date_to_pattern_str(c, d1, "dddd, d MMMM yyyy") != "Thursday, 17 December 2026" { return 1117 }
    if date_parse_pattern_str("Thursday, 17 December 2026", "dddd, d MMMM yyyy", out_d) != 0 || out_d[0] != d1.days { return 1118 }

    // DateTime + offset + trailing-zero trim (.FFF) + quotes + backslash escape
    let dt = dt_from_parts(2026, 12, 17, 14, 24, 43, 500000000, 14400)
    if dt_to_pattern_str(c, dt, "dd.MM.yyyy HH:mm") != "17.12.2026 14:24" { return 1119 }
    if dt_to_pattern_str(c, dt, "yyyy-MM-dd HH:mm:ss.fff zzz") != "2026-12-17 14:24:43.500 +04:00" { return 1120 }
    if dt_to_pattern_str(c, dt, "yyyy-MM-dd'T'HH:mm:ss.FFFZ") != "2026-12-17T14:24:43.5+04:00" { return 1121 }
    if dt_parse_pattern_str("2026-12-17T14:24:43.5+04:00", "yyyy-MM-dd'T'HH:mm:ss.FFFZ", tri) != 0 { return 1122 }
    if dt_eq_instant(dt, dt_from_triple(tri)) != 1 { return 1123 }

    // Quoted literal 'at', doubled quote '', and backslash escape \T
    if dt_to_pattern_str(c, dt, "yyyy-MM-dd 'at' HH:mm '''z'''") != "2026-12-17 at 14:24 'z'" { return 1124 }
    if dt_to_pattern_str(c, dt, "yyyy-MM-dd\THH:mm") != "2026-12-17T14:24" { return 1125 }

    // TimeZone-aware pattern with z (abbr) and VV (IANA name)
    let ny = tz_load("America/New_York")
    let dt_ny_ref = dt_from_parts(2026, 7, 15, 12, 0, 0, 0, 0)
    let zs = dt_to_pattern_tz_str(c, dt_ny_ref, ny, "yyyy-MM-dd HH:mm z (VV)")
    if zs != "2026-07-15 08:00 EDT (America/New_York)" { return 1126 }
    if dt_parse_pattern_str(zs, "yyyy-MM-dd HH:mm z (VV)", tri) != 0 { return 1127 }
    if dt_eq_instant(dt_ny_ref, dt_from_triple(tri)) != 1 { return 1128 }

    // Compiled TimePattern reuse & strict rejection
    let cp = time_pattern_compile("dd.MM.yyyy HH:mm")
    if time_pattern_is_valid(cp) != 1 { return 1129 }
    mut pb = u8_buf(32)
    let pn = dt_fmt_compiled(c, dt, cp, pb, 0)
    if u8_eq(pb, 0, pn, "17.12.2026 14:24") == 0 { return 1130 }
    if dt_parse_compiled(pb, 0, pn, cp, tri) != 0 || tri[2] != 0 { return 1131 }
    if dt_parse_pattern_str("31.02.2026 14:24", "dd.MM.yyyy HH:mm", tri) >= 0 { return 1132 }
    if dt_parse_pattern_str("17.12.2026 25:00", "dd.MM.yyyy HH:mm", tri) >= 0 { return 1133 }
    if dt_parse_pattern_str("17.12.2026 14:24x", "dd.MM.yyyy HH:mm", tri) >= 0 { return 1134 }
    return 0
}

// ---------- Suite 12: `strftime` / `strptime` & Direct Presets ----------
fn test_patterns_strftime_and_presets() -> int {
    let c = time_codec_new()
    mut tri = i64_buf(4)
    mut out_ns = i64_buf(2)
    mut out_d = i64_buf(2)

    let dt = dt_from_parts(2026, 11, 6, 14, 5, 9, 123456000, 14400)
    if dt_to_strftime_str(c, dt, "%Y-%m-%d %H:%M:%S") != "2026-11-06 14:05:09" { return 1201 }
    if dt_to_strftime_str(c, dt, "%d.%m.%Y %R") != "06.11.2026 14:05" { return 1202 }
    if dt_to_strftime_str(c, dt, "%F %T.%f %:z") != "2026-11-06 14:05:09.123456 +04:00" { return 1203 }
    if dt_to_strftime_str(c, dt, "%a, %e %b %Y %I:%M %p %z %%") != "Fri,  6 Nov 2026 02:05 PM +0400 %" { return 1204 }
    let sp = dt_to_strftime_str(c, dt, "%F %T.%f %:z")
    if dt_parse_strftime_str(sp, "%F %T.%f %:z", tri) != 0 { return 1205 }
    if dt_eq_instant(dt, dt_from_triple(tri)) != 1 { return 1206 }
    if dt_parse_strftime_str("Fri,  6 Nov 2026 02:05 PM +0400 %", "%a, %e %b %Y %I:%M %p %z %%", tri) != 0 { return 1207 }
    if tri[2] != 14400 { return 1208 }

    // Presets: HH:mm, flexible time, SQL, dd.MM.yyyy, MM/dd/yyyy, compact
    mut b = u8_buf(48)
    let t1 = time_from_hms(17, 34, 0)
    if time_fmt_hm(c, t1, b, 0) != 5 || u8_eq(b, 0, 5, "17:34") == 0 { return 1209 }
    if time_parse_hm(b, 0, 5, out_ns) != 0 || out_ns[0] != t1.ns_of_day { return 1210 }
    if time_parse_flexible(b, 0, 5, out_ns) != 0 || out_ns[0] != t1.ns_of_day { return 1211 }
    let _w2 = u8_write_str(b, 0, "17:34:56.25")
    if time_parse_flexible(b, 0, 11, out_ns) != 0 || out_ns[0] != time_from_hms_ns(17, 34, 56, 250000000).ns_of_day { return 1212 }

    let ns = dt_fmt_sql(c, dt_truncate_sec(dt), 0, b, 0)
    if u8_eq(b, 0, ns, "2026-11-06 14:05:09") == 0 { return 1213 }
    if dt_parse_sql(b, 0, ns, tri) != 0 { return 1214 }
    let _wsql = u8_write_str(b, 0, "2026-11-06 14:05:09.123")
    if dt_parse_sql(b, 0, 23, tri) != 0 || tri[1] != 123000000 { return 1215 }

    let d1 = date_from_ymd(2026, 12, 17)
    if date_fmt_dmy_dot(c, d1, b, 0) != 10 || u8_eq(b, 0, 10, "17.12.2026") == 0 { return 1216 }
    if date_parse_dmy_dot(b, 0, 10, out_d) != 0 || out_d[0] != d1.days { return 1217 }
    if date_fmt_mdy_slash(c, d1, b, 0) != 10 || u8_eq(b, 0, 10, "12/17/2026") == 0 { return 1218 }
    if date_parse_mdy_slash(b, 0, 10, out_d) != 0 || out_d[0] != d1.days { return 1219 }
    if date_fmt_compact(c, d1, b, 0) != 8 || u8_eq(b, 0, 8, "20261217") == 0 { return 1220 }
    if date_parse_compact(b, 0, 8, out_d) != 0 || out_d[0] != d1.days { return 1221 }

    let dtu = dt_from_parts(2026, 12, 17, 10, 24, 43, 0, 0)
    if dt_fmt_compact_utc(c, dtu, b, 0) != 16 || u8_eq(b, 0, 16, "20261217T102443Z") == 0 { return 1222 }
    if dt_parse_compact_utc(b, 0, 16, tri) != 0 || dt_eq_instant(dtu, dt_from_triple(tri)) != 1 { return 1223 }
    return 0
}

// ---------- Suite 13: RFC 2822, RFC 9110 All-3 HTTP-Date & ISO Duration Parser ----------
fn test_rfc2822_legacy_http_and_dur_parse() -> int {
    let c = time_codec_new()
    mut tri = i64_buf(4)
    mut out_ns = i64_buf(2)

    let dt = dt_from_parts(2026, 12, 17, 14, 24, 43, 0, 14400)
    let r28 = dt_to_rfc2822_str(c, dt)
    if r28 != "Thu, 17 Dec 2026 14:24:43 +0400" { return 1301 }
    if dt_parse_rfc2822_str(r28, tri) != 0 || dt_eq_instant(dt, dt_from_triple(tri)) != 1 || tri[2] != 14400 { return 1302 }
    if dt_parse_rfc2822_str("17 Dec 2026 10:24:43 GMT", tri) != 0 || dt_eq_instant(dt, dt_from_triple(tri)) != 1 { return 1303 }
    if dt_parse_rfc2822_str("Thu, 6 Nov 2026 08:49:37 EST", tri) != 0 || tri[2] != -18000 { return 1304 }

    // RFC 9110 all-3 HTTP dates -> identical UTC instant 1994-11-06T08:49:37Z
    let exp94 = dt_from_parts(1994, 11, 6, 8, 49, 37, 0, 0)
    if dt_parse_http_date_any_str("Sun, 06 Nov 1994 08:49:37 GMT", tri) != 0 || dt_eq_instant(exp94, dt_from_triple(tri)) != 1 { return 1305 }
    if dt_parse_http_date_any_str("Sunday, 06-Nov-94 08:49:37 GMT", tri) != 0 || dt_eq_instant(exp94, dt_from_triple(tri)) != 1 { return 1306 }
    if dt_parse_http_date_any_str("Sun Nov  6 08:49:37 1994", tri) != 0 || dt_eq_instant(exp94, dt_from_triple(tri)) != 1 { return 1307 }
    if dt_parse_http_date_any_str("Thu Dec 17 10:24:43 2026", tri) != 0 || dt_eq_instant(dt, dt_from_triple(tri)) != 1 { return 1308 }

    // ISO 8601 Duration round-trip
    if dur_parse_iso_str("PT0S", out_ns) != 0 || out_ns[0] != 0 { return 1309 }
    if dur_parse_iso_str("PT1H23M45.5S", out_ns) != 0 || out_ns[0] != 5025500000000 { return 1310 }
    if dur_parse_iso_str("-PT5S", out_ns) != 0 || out_ns[0] != -5000000000 { return 1311 }
    if dur_parse_iso_str("P2DT3H30M", out_ns) != 0 || out_ns[0] != (2 * 86400 + 3 * 3600 + 30 * 60) * 1000000000 { return 1312 }
    if dur_parse_iso_str("P7D", out_ns) != 0 || out_ns[0] != 7 * 86400 * 1000000000 { return 1313 }
    if dur_parse_iso_str("PT0.000000001S", out_ns) != 0 || out_ns[0] != 1 { return 1314 }
    if dur_parse_iso_str("P", out_ns) >= 0 || dur_parse_iso_str("PT", out_ns) >= 0 { return 1315 }
    return 0
}

// ---------- Suite 14: ISO Week Dates, Calendar Boundaries & DST-Aware Math ----------
fn test_iso_week_calendar_and_dst_math() -> int {
    let c = time_codec_new()
    mut iw = i64_buf(4)
    mut b = u8_buf(16)
    mut out_d = i64_buf(2)

    let d_dec17 = date_from_ymd(2026, 12, 17)
    let _w1 = date_iso_week_into(d_dec17, iw)
    if iw[0] != 2026 || iw[1] != 51 || iw[2] != 4 { return 1401 }
    if date_fmt_iso_week(c, d_dec17, b, 0) != 10 || u8_eq(b, 0, 10, "2026-W51-4") == 0 { return 1402 }
    if date_parse_iso_week(b, 0, 10, out_d) != 0 || out_d[0] != d_dec17.days { return 1403 }

    // 53-week year & cross-year ISO week boundaries
    let d2020_1231 = date_from_ymd(2020, 12, 31)
    let _w2 = date_iso_week_into(d2020_1231, iw)
    if iw[0] != 2020 || iw[1] != 53 || iw[2] != 4 { return 1404 }
    let d2021_0101 = date_from_ymd(2021, 1, 1)
    let _w3 = date_iso_week_into(d2021_0101, iw)
    if iw[0] != 2020 || iw[1] != 53 || iw[2] != 5 { return 1405 }
    if date_from_iso_week(2020, 53, 5).days != d2021_0101.days { return 1406 }

    let d2019_1230 = date_from_ymd(2019, 12, 30)
    let _w4 = date_iso_week_into(d2019_1230, iw)
    if iw[0] != 2020 || iw[1] != 1 || iw[2] != 1 { return 1407 }
    if date_from_iso_week(2020, 1, 1).days != d2019_1230.days { return 1408 }
    if date_parse_iso_week(b, 0, 10, out_d) != 0 { return 1409 } // still valid buffer
    let _wbad = u8_write_str(b, 0, "2025-W53-1")
    if date_parse_iso_week(b, 0, 10, out_d) >= 0 { return 1410 } // 2025 has no W53

    // Quarters & boundaries
    if date_quarter(date_from_ymd(2026, 1, 15)) != 1 || date_quarter(date_from_ymd(2026, 12, 17)) != 4 { return 1411 }
    if date_end_of_month(date_from_ymd(2024, 2, 10)).days != date_from_ymd(2024, 2, 29).days { return 1412 }
    if date_end_of_month(date_from_ymd(2025, 2, 10)).days != date_from_ymd(2025, 2, 28).days { return 1413 }
    if date_start_of_year(d_dec17).days != date_from_ymd(2026, 1, 1).days { return 1414 }
    if date_end_of_year(d_dec17).days != date_from_ymd(2026, 12, 31).days { return 1415 }

    // DST-aware calendar math in America/New_York:
    // Spring-forward: 2026-03-07 09:00 EST + 1 day == 2026-03-08 09:00 EDT (23 hours elapsed!)
    let ny = tz_load("America/New_York")
    let sp0 = dt_from_local_in_tz(2026, 3, 7, 9, 0, 0, ny, 0)
    let sp1 = dt_add_days_in_tz(sp0, 1, ny, 0)
    if sp1.offset_sec != -14400 || sp1.unix_secs - sp0.unix_secs != 23 * 3600 { return 1416 }

    // Fall-back: 2026-10-31 09:00 EDT + 1 day == 2026-11-01 09:00 EST (25 hours elapsed!)
    let fb0 = dt_from_local_in_tz(2026, 10, 31, 9, 0, 0, ny, 0)
    let fb1 = dt_add_days_in_tz(fb0, 1, ny, 0)
    if fb1.offset_sec != -18000 || fb1.unix_secs - fb0.unix_secs != 25 * 3600 { return 1417 }

    // DST-aware add_months: Jan 31 + 1m -> Feb 28 EST; Jan 31 + 6m -> Jul 31 EDT
    let m0 = dt_from_local_in_tz(2026, 1, 31, 9, 0, 0, ny, 0)
    let m1 = dt_add_months_in_tz(m0, 1, ny, 0)
    let m6 = dt_add_months_in_tz(m0, 6, ny, 0)
    if m1.offset_sec != -18000 || dt_date(m1).days != date_from_ymd(2026, 2, 28).days { return 1418 }
    if m6.offset_sec != -14400 || dt_date(m6).days != date_from_ymd(2026, 7, 31).days { return 1419 }
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_hinnant_calendar_and_dates()
    if rc != 0 { return rc }
    rc = test_time_only_and_duration()
    if rc != 0 { return rc }
    rc = test_datetime_offsets_and_arithmetic()
    if rc != 0 { return rc }
    rc = test_rfc3339_format_and_parse()
    if rc != 0 { return rc }
    rc = test_http_date_imf_fixdate()
    if rc != 0 { return rc }
    rc = test_now_and_live_clock()
    if rc != 0 { return rc }
    rc = test_tz_utc_fixed_and_iana_load()
    if rc != 0 { return rc }
    rc = test_tz_dst_ny_sydney_and_post2038()
    if rc != 0 { return rc }
    rc = test_tz_local_disambig_gap_and_fold()
    if rc != 0 { return rc }
    rc = test_rfc9557_zoned_format_and_parse()
    if rc != 0 { return rc }
    rc = test_patterns_ldml_format_and_parse()
    if rc != 0 { return rc }
    rc = test_patterns_strftime_and_presets()
    if rc != 0 { return rc }
    rc = test_rfc2822_legacy_http_and_dur_parse()
    if rc != 0 { return rc }
    rc = test_iso_week_calendar_and_dst_math()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
