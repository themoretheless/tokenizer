# `rush_serde_codegen` — генератор кодеков JSON / YAML на чистом Rush

AOT-генератор специализированного Rush-кода для сериализации и десериализации структур (`struct Name { ... }`) поверх [`rush_json`](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-json/Rush.toml) и [`rush_yaml`](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-yaml/Rush.toml) без ограничений встроенного `comptime` (до 256 структур / 2048 полей, без лимита в 32 структуры / 16 полей).

Для небольших схем прямо в библиотеках также доступны compile-time макросы `derive_json!(T)` и `derive_yaml!(T)` на базе `comptime for f in @fields(T)`.

## Что генерируется для каждой структуры `T`

Поддерживаемые типы полей: `int`, `float`, `f64`, `bool`, `str`, `i64_buf`, `f64_buf` и любые вложенные структуры (при объявлении внутренней структуры раньше внешней).

1. **Конструктор по умолчанию**: `${T}_default() -> ${T}`
2. **JSON (`cg_flag_json()` = 1)**:
   - `${T}_to_json(mut w: JsonWriter, v: ${T}) -> int`
   - `${T}_to_ndjson(mut w: JsonWriter, v: ${T}) -> int`
   - `${T}_from_json_mask(src: u8_buf, mut r: JsonReader, mut out: ${T}) -> int` — специализированный pull-декодер с **диспетчеризацией по длине ключа** (`klen == N && jr_key_eq(...)`), пропуском неизвестных полей и битовой маской присутствующих полей (`>= 0`) для O(1) проверки обязательных полей.
   - `${T}_from_json_into(src: u8_buf, mut r: JsonReader, mut out: ${T}) -> int`
   - `${T}_from_json_tape(src: u8_buf, t: JsonTape, obj_idx: int, mut out: ${T}) -> int`
3. **YAML (`cg_flag_yaml()` = 2)**:
   - `${T}_to_yaml(mut w: YamlWriter, v: ${T}) -> int`
   - `${T}_to_yaml_doc(mut w: YamlWriter, v: ${T}) -> int`
   - `${T}_from_yaml_mask(src: u8_buf, mut r: YamlReader, base_indent: int, mut out: ${T}) -> int`
   - `${T}_from_yaml_into(src: u8_buf, mut r: YamlReader, base_indent: int, mut out: ${T}) -> int`
   - `${T}_from_yaml_tape(src: u8_buf, t: YamlTape, map_idx0: int, mut out: ${T}) -> int`
4. **Кросс-форматный транскодинг без аллокаций (`cg_flag_cross()` = 4)**:
   - `${T}_json_to_yaml(src: u8_buf, start: int, end: int, mut r: JsonReader, mut w: YamlWriter) -> int`
   - `${T}_yaml_to_json(src: u8_buf, start: int, end: int, mut r: YamlReader, mut w: JsonWriter) -> int`

## E2E-замеры сгенерированных кодеков (Apple Silicon ARM64)

Схема: `TelemetryEvent` (`id`, `ok`, `score`, `zone`, `nums: i64_buf`, вложенная `Endpoint { host, port }`), 20 000 записей × 5 раундов:

| Сгенерированная функция | JIT (`--io --threads 4`) | AOT (`clang -O3`, `--threads 4`) |
|---|---:|---:|
| `TelemetryEvent_to_ndjson` | **228.1 MiB/s** (`493 ns/rec`) | **201.1 MiB/s** (`559 ns/rec`) |
| `TelemetryEvent_from_json_into` | **65.0 MiB/s** (`1731 ns/rec`) | **68.0 MiB/s** (`1653 ns/rec`) |
| `TelemetryEvent_to_yaml_doc` | **119.6 MiB/s** (`956 ns/rec`) | **110.0 MiB/s** (`1040 ns/rec`) |
| `TelemetryEvent_from_yaml_into` | **50.2 MiB/s** (`2277 ns/rec`) | **37.0 MiB/s** (`3091 ns/rec`) |

## Файлы пакета

- [Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/Rush.toml) — манифест библиотеки генератора
- [src/lib.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/src/lib.r) — парсер Rush-структур (`cg_parse_structs`) и эмиттер (`cg_emit_rush_serde`)
- [cli/Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/cli/Rush.toml) и [cli/src/main.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/cli/src/main.r) — CLI (`rush --io <cli> -- <schema.r> [all|json|yaml]`)
- [tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-serde-codegen/tests/test.r) — юнит-тесты парсера схем, флагов и эмиттера
