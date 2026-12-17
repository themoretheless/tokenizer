# `uuid` — сверхбыстрый RFC 9562 UUIDv7 / UUIDv4 / UUIDv8 на Rush 0.1.0

Zero-allocation библиотека генерации, парсинга и форматирования 128-битных UUID по стандарту **IETF RFC 9562** на чистом Rush 0.1.0:

- **Монотонный UUIDv7 (RFC 9562 §6.2):**
  - `48 бит` Unix epoch ms (`io_now_ms()`) + `4 бита` версии (`7`) + `12 бит` монотонного счётчика (с рандомной инициализацией нижних 11 бит при переходе миллисекунды) + `2 бита` варианта (`10`) + `62 бита` криптографической энтропии (`io_random` / `_arc4random_buf`).
  - Защита от отката системных часов назад (`clock rollback`) и перенос переполнения `seq >= 4096` в `ms + 1` — строгий монотонный рост как по байтам (`uuid_cmp`), так и лексикографически по строкам.
  - Батчевый пул энтропии (`4 KiB`, 1 вызов `_arc4random_buf` на 512 64-битных слов) и `uuid_v7_batch`.
- **UUIDv4:** чистый 122-битный CSPRNG из того же батчевого пула (`uuid_v4`).
- **UUIDv8 («лучшее из v9 по официальному стандарту»):**
  - `uuid_v8_custom` — произвольные 122 прикладных бита с честными `version = 8`, `variant = 10`.
  - `uuid_v8_prefixed` / `uuid_v8_prefixed_at` — `16 бит` префикс (`prefix16`) + `44 бита` timestamp ms + `version = 8` + `variant = 10` + `54 бита` CSPRNG + **CRC-8/SMBUS (`poly = 0x07`)** в последнем байте (`uuid_v8_verify_crc8` ловит одиночные битовые ошибки/опечатки).
- **Zero-Alloc LUT-кодек (`UuidCodec`):**
  - Форматирование через 256-элементные 16-битные LUT (`u8_put_le(..., 2, ...)`): `36` байт canonical hex (`uuid_fmt_hyphen`, `uuid_fmt_hyphen_upper`), `32` байта compact (`uuid_fmt_simple`) и `26` байт **Crockford Base32 / ULID** (`uuid_fmt_base32`, сохраняет сортировку).
  - Парсинг без аллокаций (`uuid_parse_buf`, `uuid_parse_str`) с авто-определением длины `36`, `38` (`{...}`), `32` и `26` (включая `O/o -> 0`, `I/i/L/l -> 1`).
- **Многопоточность:** потокобезопасный `UuidSharedGen` поверх `Mutex<UuidGen>` (`uuid_shared_v7`, `uuid_shared_v4`, `uuid_shared_v8_prefixed`, `uuid_shared_v7_batch`).

---

## Быстрый старт

```rush
mut gen = uuid_gen_new()
let codec = uuid_codec_new()

// 1. Монотонный UUIDv7 -> прямо в u8_buf (без аллокаций)
let id = uuid_v7(gen)
mut out = u8_buf(64)
let n36 = uuid_fmt_hyphen(codec, id, out, 0)   // "019..." (36 байт)
let n26 = uuid_fmt_base32(codec, id, out, 36)  // Crockford Base32/ULID (26 байт)

// 2. Стандартизованный prefixed UUIDv8 с CRC-8
let shard_id = uuid_v8_prefixed(gen, 0xCAFE)
let ok = uuid_v8_verify_crc8(shard_id)         // 1

// 3. Обратный zero-alloc парсинг из u8_buf (например, напрямую из json / http)
mut pair = i64_buf(2)
if uuid_parse_buf(codec, out, 0, n36, pair) == 0 {
    let parsed = uuid_from_pair(pair)
}
```

---

## Тесты и бенчмарк (macOS ARM64)

### Тесты ([tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/uuid/tests/test.r)) — JIT и AOT ARM64 -> `0`

1. Вектор RFC 9562 Appendix A.6 (`017f22e2-79b0-7cc3-98c4-dc0c0c07398f`), проверка `ts = 1645557742000`, `seq = 3267`, кодировка в Base32 (`01FWHE4YDGFK1SHH6W1G60EECF`), 16B wire, `uuid_nil` / `uuid_max` и unsigned 128-bit `uuid_cmp` через знаковую границу `0x7fff... < 0x8000...`.
2. Монотонность `20 000` UUIDv7 (и бинарно, и строково в `36B` и `26B`), защита от отката часов назад (`-4s`) и sub-ms burst перенос (`5 000` ID на одном `unix_ms`).
3. `1 000` UUIDv4 CSPRNG (`version == 4`, `variant == 2`, уникальность).
4. `uuid_v8_custom` и `uuid_v8_prefixed_at` + проверка 1-битных флипов по CRC-8 и сортировки `(prefix, timestamp)`.
5. Парсинг `36B` lower/upper/mixed, `38B {...}`, `32B` compact, `26B` Crockford Base32 (`o/i/l`), отклонение невалидных строк и переполнения `> 128` бит.
6. `uuid_v7_batch(2048)` + 4 конкурентных потока (`spawn` / `--threads 4`) на общем `UuidSharedGen`: строгий локальный рост и 0 дубликатов.
7. E2E связка `http` + `json` + `uuid`: `Uuid v7` -> `JsonWriter` -> HTTP -> `JsonReader` zero-copy срез `HttpExchange.resp_buf` -> `uuid_parse_buf` (JIT и AOT -> `0`).

### Производительность ([bench/src/main.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/uuid/bench/src/main.r), 2M ops/kernel)

| Операция | JIT (`--io --threads 4`) | AOT (`clang -arch arm64 -O3`) |
|---|---:|---:|
| `uuid_v7` (живой `io_now_ms()` + CSPRNG + seq) | **`37.13 M ops/s`** (`26.9 ns/op`) | **`37.48 M ops/s`** (`26.6 ns/op`) |
| `uuid_v7_batch` (батч 1024, амортиз. clock) | **`62.71 M ops/s`** (`15.9 ns/op`) | **`63.18 M ops/s`** (`15.8 ns/op`) |
| `uuid_v4` (батчевый CSPRNG пул) | **`64.76 M ops/s`** (`15.4 ns/op`) | **`63.22 M ops/s`** (`15.8 ns/op`) |
| `uuid_v8_prefixed` (prefix + ts + rand + CRC-8) | `0.96 M ops/s` (`1031.1 ns/op`) | `0.98 M ops/s` (`1015.4 ns/op`) |
| `uuid_fmt_hyphen` (`36B` LUT `u8_put_le`) | **`14.70 M ops/s`** (`67.9 ns/op`) | **`14.67 M ops/s`** (`68.1 ns/op`) |
| `uuid_fmt_base32` (`26B` Crockford ULID) | **`14.82 M ops/s`** (`67.4 ns/op`) | **`14.75 M ops/s`** (`67.7 ns/op`) |
| `uuid_parse_buf` (`36B` hex) | **`8.20 M ops/s`** (`121.9 ns/op`) | **`8.19 M ops/s`** (`122.0 ns/op`) |
| `uuid_parse_buf` (`26B` Crockford Base32) | **`10.52 M ops/s`** (`95.0 ns/op`) | **`10.66 M ops/s`** (`93.8 ns/op`) |
