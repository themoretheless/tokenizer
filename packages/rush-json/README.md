# `rush_json` — сверхбыстрая асинхронная JSON-библиотека с минимумом аллокаций на чистом Rush

Библиотека сериализации, десериализации и потоковой/параллельной обработки JSON по RFC 8259 для нативного ARM64-движка **Rush 0.1.0** (`u8_buf`, NEON SIMD, 8-байтовый SWAR, `Mutex<u8_buf>`, lock-free Vyukov-каналы, `spawn`/`await`).

## Архитектура и нулевые аллокации

После однократного выделения рабочих структур (`JsonTape`, `JsonReader`, `JsonWriter`, `JsonRing4`, `JsonNdjsonStream`) горячий путь **не делает ни одной кучной аллокации**:

1. **`JsonTape` — плоский DOM-лента (simdjson-style)**
   - Параллельные плоские буферы (`kinds: u8_buf`, `a: i64_buf`, `b: i64_buf`, `floats: f64_buf`, `scratch: u8_buf`).
   - Неэкранированные строки (`JSON_STR_RAW`) хранятся как zero-copy ссылки `(off, len)` в исходный `u8_buf`.
   - Контейнеры `{...}` и `[...]` хранят индекс закрывающего узла `a[open_idx] = close_idx` для пропуска поддерева за **O(1)** (`json_tape_next`).
   - `json_tape_reset(t)` сбрасывает счётчики за **O(1)** с нулём аллокаций при повторном разборе.

2. **`JsonReader` — on-demand pull-десериализация**
   - Читает поля напрямую в переменные и пользовательские структуры без построения дерева DOM или ленты (`jr_begin_obj`, `jr_next_key`, `jr_key_eq`, `jr_i64`, `jr_f64`, `jr_bool`, `jr_str`, `jr_skip_value`).
   - Сравнение ключей `jr_key_eq` выполняется через нативный NEON `u8_eq` без копирования строк.

3. **`JsonWriter` — быстрая сериализация с SWAR-экранированием**
   - 8-байтовый SWAR-сканер проверяет `< 0x20`, `"` и `\` за 1 инструкцию на 8 байт; чистые фрагменты копируются блоками через `buf_copy`.
   - Литералы `true`, `false`, `null` пишутся через невыровненную запись `u8_put_le(..., 4, ...)`.
   - `jw_write_tape` переносит любое поддерево из `JsonTape` обратно в JSON итеративно без аллокаций.
   - При переполнении буфера чисто возвращает `json_err_cap() == 8`.

4. **NEON + SWAR + exact RFC 8259**
   - Поиск закрывающей `"` использует 16-байтный NEON-интринсик `u8_find_byte`, затем 8-байтовый SWAR для проверки управляющих символов и `\`.
   - Полная поддержка экранирования `\" \\ \/ \b \f \n \r \t`, `\uXXXX` и суррогатных пар UTF-16 (`\uD800..\uDBFF` + `\uDC00..\uDFFF` -> 4-байтовый UTF-8).
   - Строгое отклонение невалидного JSON: висячие запятые, ведущие нули (`01`, `-01`), незакрытые строки/контейнеры, сырые `< 0x20`, одинокие суррогаты, мусор в конце, превышение `max_depth`.

5. **Асинхронность и многопоточность (`JsonRing4`, `JsonNdjsonStream`)**
   - **`JsonRing4`**: кольцевой буфер из 4 независимых слотов `Mutex<u8_buf>` + два неблокирующих канала `chan(8)` (`work_ch` и `free_ch`). Продюсер и консьюмер работают на разных ядрах над разными слотами **без конкуренции за общий мьютекс**.
   - **`json_async_stream_ndjson`**: асинхронная конвейерная потоковая обработка чанками произвольного размера (вплоть до 5–7 байт на чанк) со склейкой разорванных записей через переиспользуемый `carry`-буфер и zero-copy разбором целых строк на месте.
   - **`json_async_serialize_ndjson`**: асинхронная конвейерная сериализация батчей в слоты кольца на одном ядре с одновременной проверкой аппаратного `u8_crc32c` и дренажом на другом.
   - **`json_par_parse_ndjson`**: многоядерный параллельный разбор NDJSON с разбивкой исходного буфера по границам `\n` через `u8_find_byte` на 4 задачи (`spawn` + `await`), по одному переиспользуемому `JsonReader` на воркер.

## Замеры на Apple Silicon (ARM64, `--threads 4`)

Набор: **20 000** NDJSON-записей (~1.91 MiB/раунд × 10 раундов, 200 000 записей суммарно):

| Режим | JIT (`rush --io --threads 4`) | AOT (`clang -O3`, `--threads 4`) | Назначение |
|---|---:|---:|---|
| `JsonWriter` (zero-alloc) | **253.9 MiB/s** (358 ns/rec) | **282.2 MiB/s** (322 ns/rec) | Сериализация в переиспользуемый буфер |
| `json_par_parse_ndjson` (4x) | **127.5 MiB/s** (714 ns/rec) | **176.3 MiB/s** (516 ns/rec) | Параллельный батч-парсинг на 4 ядрах |
| `json_async_serialize_ndjson` | **102.1 MiB/s** (565 ns/rec) | **98.8 MiB/s** (583 ns/rec) | Асинхронная потоковая запись + CRC32C |
| `JsonReader` (pull) | **88.7 MiB/s** (1026 ns/rec) | **70.3 MiB/s** (1293 ns/rec) | Прямая pull-десериализация полей |
| `JsonTape` (zero-alloc) | **58.7 MiB/s** (1551 ns/rec) | **82.5 MiB/s** (1102 ns/rec) | Полный разбор в переиспользуемую ленту |
| `json_async_stream_ndjson` (16 KiB) | **41.2 MiB/s** (2205 ns/rec) | **24.0 MiB/s** (3792 ns/rec) | Потоковый асинхронный парсинг через `JsonRing4` |

## Структура пакета

- [Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/Rush.toml) — манифест библиотеки (`kind = "lib"`, `rush = "^0.1.0"`)
- [src/lib.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/src/lib.r) — реализация (`JsonTape`, `JsonReader`, `JsonWriter`, `JsonRing4`, `JsonNdjsonStream`, `json_par_parse_ndjson`)
- [tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/tests/test.r) — тесты RFC 8259, суррогатных пар, zero-alloc reuse, round-trip, `JsonReader`, async streaming и multi-core
- [bench/Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/bench/Rush.toml) и [bench/src/main.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/bench/src/main.r) — нативные бенчмарки

## Проверка и запуск

Проверка тестов (JIT и AOT через объединённый файл для `rush-asm`):

```sh
/Users/themoretheless/Documents/Sources/rush/build/rush --check packages/rush-json/src/lib.r
```

## Compile-Time кодогенерация (`derive_json!`)

В `rush_json` встроен `comptime fn derive_json(T)` на базе compile-time рефлексии `@fields(T)`:

```rush
struct Endpoint { host: str, port: int }
derive_json!(Endpoint)

struct Packet { id: int, active: bool, score: float, nums: i64_buf, ep: Endpoint }
derive_json!(Packet)

mut p = json_default_Packet()
mut w = jw_new(1024, 32)
Packet_to_json(w, p)
```

Генерирует `json_default_${T}`, `${T}_to_json`, `${T}_to_ndjson`, `${T}_from_json_into`, `${T}_from_json_tape` и вложенные хуки. Для больших схем (>32 структур / >16 полей) используйте AOT-генератор [`rush_serde_codegen`](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/README.md).
