# `time` — zero-alloc типы `Duration`, `Instant`, `DateOnly`, `TimeOnly` и `DateTime` для Rush 0.1.0

Высокоточная библиотека даты и времени на чистом Rush 0.1.0 без кучных аллокаций на горячем пути:

- **`Duration` и `Instant`:** наносекундная длительность (`dur_from_*`, `dur_add`, `dur_abs`) и монотонный таймер `instant_now()` / `instant_elapsed()` поверх `clock_ns()`.
- **`DateOnly`:** календарная дата на базе **O(1) алгоритма Howard Hinnant** (`civil_from_days` / `days_from_civil`), безопасного для отрицательных дат (до 1970 года) и пролептического григорианского календаря. Евклидово деление `tm_floor_div` / `tm_floor_mod`, клемпинг конца месяца (`date_add_months`, `date_add_years`), `date_weekday` (`1=Mon..7=Sun`).
- **`TimeOnly`:** наносекундное время суток (`0 .. 86_399_999_999_999`) с wrap-арифметикой через полночь (`time_add_duration`).
- **`DateTime`:** момент времени с наносекундной точностью и смещением UTC (`unix_secs: int, nsec: int, offset_sec: int`) — **без переполнения в 2262 году** (диапазон $\pm 2.9 \times 10^{11}$ лет), точные операции `dt_with_offset`, `dt_to_utc`, `dt_start_of_day`, `dt_truncate_*`, `dt_add` / `dt_diff`.
- **`TimeZone` и UTC (IANA TZif + POSIX TZ + RFC 9557):**
  - Загрузка системных зон IANA (`tz_load("America/New_York")`, `tz_load("Europe/Moscow")`, `tz_load("Australia/Sydney")`) из `/usr/share/zoneinfo/` и `/var/db/timezone/zoneinfo/`, быстрые пути `tz_utc()` и `tz_fixed(name, offset_sec)`, а также определение локальной зоны хоста `tz_local()` (переменная `TZ` и `/etc/localtime` через `io_realpath`).
  - Полный парсер бинарного формата **RFC 8536 TZif v1/v2/v3** (`tz_from_tzif_bytes`) + **POSIX TZ DST-правила** (`Mm.w.d` включая `w=5`, `Jn`, `n`, `/time`) для дат после 2038 года в северном (`start < end`) и южном (`start > end`) полушариях.
  - Zero-alloc `O(log N)` бинарный поиск смещения и DST-флага (`tz_offset_at`, `tz_is_dst_at`, `tz_offset_info_at`, `tz_abbr_str_at`), конвертации `dt_in_tz`, `dt_now_in_tz`, `dt_now_local` и разрешение неоднозначного/пропущенного локального времени `dt_from_local_in_tz` (fold + spring-forward gap).
- **`TimeCodec` и предкомпилированный `TimePattern` (zero-alloc LUT):**
  - Стандартные форматы: **RFC 3339 / ISO 8601** (`dt_fmt_rfc3339`), **RFC 9557 IXDTF** (`dt_fmt_rfc9557`), **RFC 2822 / RFC 5322** (`dt_fmt_rfc2822`, `Thu, 17 Dec 2026 14:24:43 +0400`), **RFC 9110 HTTP-date** (`dt_fmt_http_date` + парсер всех 3 HTTP-форматов `dt_parse_http_date_any`: `IMF-fixdate`, RFC 850 и `asctime`), **ISO Duration** (`dur_fmt_iso` / `dur_parse_iso`), **ISO Week Date** (`YYYY-Www-D`: `date_fmt_iso_week` / `date_parse_iso_week`).
  - Быстрые пресеты: `HH:mm` / гибкий парсер времени (`time_fmt_hm`, `time_parse_hm`, `time_parse_flexible`), SQL (`dt_fmt_sql`, `dt_parse_sql`), EU `dd.MM.yyyy` (`date_fmt_dmy_dot`), US `MM/dd/yyyy` (`date_fmt_mdy_slash`), компактный ISO `yyyyMMdd` и `yyyyMMddTHHmmssZ`.
  - Календарная DST-арифметика и границы: `dt_add_days_in_tz`, `dt_add_months_in_tz`, `date_quarter`, `date_start_of_month` / `date_end_of_month`, `date_start_of_year` / `date_end_of_year`.
  - Пользовательские шаблоны **LDML / C# / Java / Day.js** (`time_pattern_compile`: `HH:mm`, `hh:mm tt`, `dd.MM.yyyy`, `MMM d, yyyy`, `dddd, d MMMM yyyy`, `f..fffffffff`, `F..FFFFFFFFF`, `zzz`/`zzzz`/`zz`/`z`/`Z`/`K`/`VV`, `'...'`, `''`, `\x`) и **POSIX `strftime` / `strptime`** (`time_pattern_compile_strftime`: `%Y`, `%m`, `%d`, `%e`, `%b`/`%B`, `%a`/`%A`, `%H`, `%I`, `%M`, `%S`, `%f`/`%3f`/`%9f`, `%p`, `%z`/`%:z`/`%Z`, `%F`, `%T`, `%R`, `%D`, `%%`).

---

## Быстрый старт

```rush
let codec = time_codec_new()

// 1. Текущее время в UTC, в IANA-зоне и в локальной зоне хоста
let now_utc = dt_now_utc()
let ny = tz_load("America/New_York")
let now_ny = dt_in_tz(now_utc, ny)
let now_local = dt_now_local()

// 2. Предкомпилированный шаблон (zero-alloc на горячем пути) + популярные строки
let pat = time_pattern_compile("dd.MM.yyyy HH:mm")
mut out = u8_buf(128)
let n_pat = dt_fmt_compiled(codec, now_ny, pat, out, 0)         // 17.12.2026 08:24
let hm_s  = time_to_pattern_str(codec, dt_time(now_ny), "HH:mm") // 08:24
let am_s  = time_to_pattern_str(codec, dt_time(now_ny), "hh:mm tt")
let py_s  = dt_to_strftime_str(codec, now_ny, "%Y-%m-%d %H:%M:%S %z")

// 3. DST-aware арифметика и неоднозначное локальное время (fold/gap)
let tomorrow_ny = dt_add_days_in_tz(now_ny, 1, ny, 0)            // 23ч или 25ч в день перевода стрелок
let fold_early  = dt_from_local_in_tz(2026, 11, 1, 1, 30, 0, ny, 0) // -04:00 EDT

// 4. Zero-alloc парсинг шаблонов, RFC 9557, RFC 2822 и HTTP-date (все 3 формата RFC 9110)
mut tri = i64_buf(4)
mut tz_span = i64_buf(2)
let _rc1 = dt_parse_compiled(out, 0, n_pat, pat, tri)
let _rc2 = dt_parse_rfc9557_str("2026-07-15T08:00:00-04:00[America/New_York]", tri, tz_span)
let _rc3 = dt_parse_http_date_any_str("Sunday, 06-Nov-94 08:49:37 GMT", tri)
```

---

## Тесты и бенчмарк (macOS ARM64)

### Тесты ([tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/time/tests/test.r)) — 14 сьютов, JIT и AOT ARM64 -> `0`

1. Якорные даты (`1970-01-01`, `1969-12-31`, `2000-02-29`, `1900-02-28`, `0001-01-01`, `2026-12-17`), **150 000 последовательных дней** (`1800`..`2210+`) round-trip + монотонность дня недели, клемпинг месяцев/високосных лет, отказ на невалидных датах.
2. `TimeOnly` wrap через полночь (`23:30 + 1h`, `00:15 - 30m`), наносекундные компоненты, `dur_fmt_iso`, монотонный `Instant`.
3. `DateTime` смещения (`+04:00` <-> `Z` со сдвигом даты через полночь), отрицательные до-1970 ms (`-500`), далёкие даты (`2500` год без 2262-переполнения), `dt_start_of_day`.
4. RFC 3339 формат (`0`, `3`, `6`, `9` знаков дроби) и строгий парсинг (`T`/`t`/пробел, `Z`/`z`/`±HH:MM`/`±HHMM`, масштабирование `.5`/`.05`, отклонение ошибок).
5. RFC 9110 `IMF-fixdate`: `Thu, 17 Dec 2026 10:24:43 GMT` + все 12 месяцев и 7 дней недели.
6. Проверка живых часов `dt_now_utc()` / `dt_now_offset()`.
7. `TimeZone`: `tz_utc()`, `tz_fixed()`, `tz_load("Europe/Moscow")` (современный `+03:00 MSK` и исторический 2010 `+04:00 MSD`), `tz_load("Asia/Dubai")`, `tz_local()` (`/etc/localtime` и переопределение `TZ`), защита от path traversal (`../etc/passwd`, `/etc/localtime`).
8. Переходы DST и правила POSIX TZ (после 2038): `America/New_York` (`2026` и `2050` год, точные границы spring-forward/fall-back с точностью до секунды) и `Australia/Sydney` (южное полушарие `start > end`, `2026` и `2050`).
9. Локальное время `dt_from_local_in_tz` (fall-back fold `early`/`late`, spring-forward gap `compat`/`earlier`) и конвертации `UTC -> New York -> Sydney -> Moscow -> UTC`.
10. RFC 9557 IXDTF: форматирование и zero-copy парсинг `[America/New_York]` / `[UTC]` и отказ на невалидных скобках.
11. LDML / C# / Java / Day.js шаблоны (`HH:mm`, `H:m`, `hh:mm tt`, `dd.MM.yyyy`, `MM/dd/yyyy`, `MMM d, yyyy`, `dddd, d MMMM yyyy`, `.fff`, `.FFF`, `zzz`/`z`/`VV`, `'...'`, `'''`, `\T`) и предкомпилированный `TimePattern`.
12. `strftime`/`strptime` (`%Y-%m-%d %H:%M:%S`, `%d.%m.%Y %R`, `%F %T.%f %:z`, `%a, %e %b %Y %I:%M %p %z %%`) и пресеты (`HH:mm`, SQL, `dd.MM.yyyy`, `MM/dd/yyyy`, `yyyyMMdd`, `yyyyMMddTHHmmssZ`).
13. RFC 2822 (`Thu, 17 Dec 2026 14:24:43 +0400`, `EST`, `GMT`), все 3 HTTP-даты RFC 9110 (`IMF-fixdate`, RFC 850, `asctime`) и `dur_parse_iso`.
14. ISO 8601 Week Date (`2026-W51-4`, `2020-W53-4`, `2020-W53-5`, `2020-W01-1`, отказ на `2025-W53-1`), кварталы/границы месяца и года, DST-aware `dt_add_days_in_tz` (23ч spring-forward / 25ч fall-back) и `dt_add_months_in_tz`.
15. 4-пакетный E2E (`http` + `json` + `uuid` + `time`, 0 коллизий символов): UUIDv7 -> timestamp -> HTTP `Date` + JSON RFC 3339 + JSON RFC 9557 `[America/New_York]` -> zero-copy парсинг из `HttpExchange.resp_buf` (JIT и AOT -> `0`).

### Производительность ([bench/src/main.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/time/bench/src/main.r), 2M ops/kernel)

| Операция | JIT (`--io --threads 4`) | AOT (`clang -arch arm64 -O3`) |
|---|---:|---:|
| `date_from_ymd` (Howard Hinnant) | `62.19 M ops/s` (`16.0 ns/op`) | **`68.39 M ops/s`** (`14.6 ns/op`) |
| `date_ymd_into` (Howard Hinnant) | **`31.47 M ops/s`** (`31.7 ns/op`) | `30.49 M ops/s` (`32.7 ns/op`) |
| `dt_fmt_rfc3339` (`Z`, `3` знака, `24B`) | **`9.48 M ops/s`** (`105.3 ns/op`) | `9.13 M ops/s` (`109.4 ns/op`) |
| `dt_fmt_rfc3339` (`+04:00`, `9` знаков, `35B`) | **`7.22 M ops/s`** (`138.4 ns/op`) | `7.06 M ops/s` (`141.5 ns/op`) |
| `dt_fmt_http_date` (`29B` `IMF-fixdate`) | **`10.96 M ops/s`** (`91.2 ns/op`) | `10.10 M ops/s` (`98.9 ns/op`) |
| `dt_parse_rfc3339` (`29B` с `+04:00` и ms) | `8.98 M ops/s` (`111.2 ns/op`) | **`9.36 M ops/s`** (`106.8 ns/op`) |
| `dt_parse_http_date` (`29B` `IMF-fixdate`) | **`14.11 M ops/s`** (`70.8 ns/op`) | `12.85 M ops/s` (`77.7 ns/op`) |
| `tz_offset_at` (`America/New_York` TZif) | `27.99 M ops/s` (`35.7 ns/op`) | **`28.00 M ops/s`** (`35.7 ns/op`) |
| `dt_fmt_rfc9557` (`America/New_York` IXDTF) | `5.98 M ops/s` (`167.0 ns/op`) | **`6.04 M ops/s`** (`165.4 ns/op`) |
| `dt_fmt_compiled` (`dd.MM.yyyy HH:mm`) | **`4.70 M ops/s`** (`212.5 ns/op`) | `4.66 M ops/s` (`214.3 ns/op`) |
| `dt_parse_compiled` (`dd.MM.yyyy HH:mm`) | **`5.55 M ops/s`** (`179.9 ns/op`) | `5.41 M ops/s` (`184.7 ns/op`) |
| `dt_fmt_rfc2822` (`31B` email/RSS) | `8.84 M ops/s` (`113.0 ns/op`) | **`9.03 M ops/s`** (`110.6 ns/op`) |
