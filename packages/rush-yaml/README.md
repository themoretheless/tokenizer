# `rush_yaml` — сверхбыстрая асинхронная YAML 1.2 библиотека с нулём аллокаций на чистом Rush

Высокопроизводительная библиотека сериализации, десериализации и асинхронной/параллельной потоковой обработки **YAML 1.2 (Core Schema)** на нативном ARM64-движке **Rush 0.1.0** (`u8_buf`, NEON SIMD `u8_find_byte`/`u8_find`/`u8_eq`, 8-байтовый SWAR, `Mutex<u8_buf>`, lock-free Vyukov-каналы, `spawn`/`await`).

## Возможности YAML 1.2

- **YAML 1.2 Core Schema**: `null`/`Null`/`NULL`/`~`/пустое значение, `true`/`false` (при этом `yes`/`no`/`on`/`off` по стандарту 1.2 остаются строками), десятичные `i64` (включая `INT64_MIN/MAX`), `0x...`, `0o...`, `f64`/научная запись, `.inf`, `-.inf`, `.nan`.
- **Строки и скаляры**:
  - Plain-строки без кавычек с корректным распознаванием `# comment` vs `url#anchor` и `: ` vs `https://`.
  - Одиночные `'...'` (zero-copy без `''`, с поддержкой `''` → `'`).
  - Двойные `"..."` с NEON + 8-байтовым SWAR fast path (zero-copy для чистых строк), полным декодированием `\n \t \" \\ \xXX \uXXXX \UXXXXXXXX` и суррогатных пар UTF-16 (`\uD800..\uDBFF` + `\uDC00..\uDFFF` → UTF-8).
  - Блочные скаляры `|`, `|-`, `|+` (literal) и `>`, `>-`, `>+` (folded) с явным и авто-отступом.
- **Коллекции и ссылки**:
  - Блочные отображения и последовательности любой вложенности (включая компактные `- key: val` и последовательности с нулевым смещением под ключом).
  - Flow-коллекции `{...}` и `[...]` (с поддержкой комментариев и trailing comma).
  - Якоря `&name` и алиасы `*name` с авто-разыменованием в `yaml_tape_map_get` / `yaml_tape_seq_get` и защитой от неизвестных алиасов (`yaml_err_alias`).
  - Многодокументные потоки `---` / `...` (`yaml_parse_next_doc`) на одной переиспользуемой ленте.
- **Строгие проверки**: запрет табуляций в отступах (`yaml_err_indent`), контроль глубины (`yaml_err_depth`), проверка незакрытых строк/коллекций, некорректных escape-последовательностей и одиноких суррогатов.

## Архитектура и нулевые аллокации

После однократного создания `YamlTape`, `YamlReader`, `YamlWriter`, `YamlRing4` и `YamlDocStream` горячий путь работает **без кучных аллокаций**:

1. **`YamlTape`** — плоский DOM-буфер (`kinds`, `a`, `b`, `floats`, `scratch`, таблицы якорей) с zero-copy ссылками на исходный `u8_buf`, пропуском поддеревьев за **O(1)** (`yaml_tape_next`) и сбросом за **O(1)** (`yaml_tape_reset`).
2. **`YamlReader`** — on-demand pull-десериализатор (`yr_next_map_key`, `yr_key_eq`, `yr_next_seq_item`, `yr_i64`, `yr_f64`, `yr_bool`, `yr_str`, `yr_skip_value`) без построения ленты.
3. **`YamlWriter`** — блочный и flow-сериализатор с автоматическим умным квотингом (`yaml_needs_quotes`), 8-байтовым SWAR-экранированием, `yw_block_str` (`|` / `|-`) и `yw_write_tape`.
4. **Асинхронный и многоядерный конвейер**:
   - **`YamlRing4`**: 4 независимых слота `Mutex<u8_buf>` + два неблокирующих канала `chan(8)` — продюсер и консьюмер работают на разных ядрах без конкуренции.
   - **`YamlDocStream` / `yaml_async_stream_docs`**: инкрементальный разбор потока документов с произвольным размером чанков (включая разрыв маркера `---` между чанками) и zero-copy разбором целых документов прямо из чанка.
   - **`yaml_async_serialize_docs`**: асинхронная конвейерная генерация многодокументного YAML прямо в слоты кольца с аппаратным `u8_crc32c`-дренажом.
   - **`yaml_par_parse_docs`**: параллельный разбор на 4 воркерах с разбивкой исходного буфера по границам `\n---` через NEON `u8_find`.

## Замеры на Apple Silicon (ARM64, `--threads 4`)

Набор: **20 000** YAML-документов (`1 780 090` байт/раунд × 10 раундов = 200 000 документов):

| Режим | JIT (`--io --threads 4`) | AOT (`clang -O3`, `--threads 4`) |
|---|---:|---:|
| `yaml_async_serialize_docs` (`YamlRing4`+CRC) | **151.8 MiB/s** (`358 ns/doc`) | **200.9 MiB/s** (`270 ns/doc`) |
| `YamlWriter` (zero-alloc) | **124.9 MiB/s** (`679 ns/doc`) | **105.4 MiB/s** (`805 ns/doc`) |
| `yaml_par_parse_docs` (4x) | **89.4 MiB/s** (`949 ns/doc`) | **74.8 MiB/s** (`1134 ns/doc`) |
| `YamlReader` (pull) | **59.4 MiB/s** (`1427 ns/doc`) | **76.4 MiB/s** (`1110 ns/doc`) |
| `YamlTape` (zero-alloc) | **39.7 MiB/s** (`2135 ns/doc`) | **38.1 MiB/s** (`2224 ns/doc`) |
| `yaml_async_stream_docs` (64 KiB) | **25.4 MiB/s** (`3341 ns/doc`) | **22.4 MiB/s** (`3776 ns/doc`) |

## Структура пакета

- [Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/Rush.toml) — манифест библиотеки (`kind = "lib"`, `rush = "^0.1.0"`)
- [src/lib.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/src/lib.r) — реализация (`YamlTape`, `YamlReader`, `YamlWriter`, `YamlRing4`, `YamlDocStream`, `yaml_par_parse_docs`)
- [tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/tests/test.r) — тесты YAML 1.2, блочных/flow-структур, якорей/алиасов, многодокументности, `YamlReader`, `YamlWriter` и async/parallel конвейеров
- [bench/Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/bench/Rush.toml) и [bench/src/main.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/bench/src/main.r) — нативные бенчмарки

## Compile-Time кодогенерация (`derive_yaml!`)

В `rush_yaml` встроен `comptime fn derive_yaml(T)` на базе `@fields(T)`:

```rush
struct Addr { host: str, port: int }
derive_yaml!(Addr)

struct Service { id: int, active: bool, rate: float, ports: i64_buf, addr: Addr }
derive_yaml!(Service)

mut s = yaml_default_Service()
mut w = yw_new(1024, 32)
Service_to_yaml_doc(w, s)
```

Генерирует `yaml_default_${T}`, `${T}_to_yaml`, `${T}_to_yaml_doc`, `${T}_from_yaml_into`, `${T}_from_yaml_tape` (с авто-разыменованием якорей/алиасов) и вложенные хуки. Для крупных схем доступен AOT-генератор [`rush_serde_codegen`](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/README.md).
