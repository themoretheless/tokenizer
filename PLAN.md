# План развития `themoretheless-tokenizer`

- [x] Выделение Rush из workspace tokenizer завершено (`06a0a89`, `3f8558f`). Удалены регистрация движка, интеграция с Playground и отдельное задание CI. Разделы 1 и 2 сохраняют задачи отдельного проекта Rush. Их выполнение здесь не проверяется.
- Действующий роадмап Rush для математики, 2D/3D и языковых моделей ведётся в отдельном репозитории `rush`, файл `docs/PLAN.md`. Разделы 1 и 2 ниже написаны для удалённого крейта `crates/tokenizer-rush` и с новым движком не сверялись.
- Раздел 4 относится к текущему workspace tokenizer.

Исходная сводка (по состоянию ветки `main` на коммите `ff40ec8`, PR `#65` «Budgets, depth ceilings and engine parity across the workspace»: оператор `??`, field punning, пределы вложенности во всех парсерах и передача host-бюджета `InputLimits::max_depth` в HTML/XML/YAML с клампом к потолку движка, lossless-покрытие дыр JSONL под бюджетом, каталог чистых функций и `#[sealed]` в Forma, playground-фикстуры, facade-исполнение `max_tokens`/`max_diagnostics` с lossless-покрывающим `error`-токеном, документ-бюджеты JSONL и декодирование JSON5, зарядка `json_parse`/`json_stringify`/`collect` в Rush против лимитов коллекций и строк). Связанные документы:

- Контракт плагинов и движков: [`docs/plugin-api-design.md`](docs/plugin-api-design.md)
- Спецификация языка Rush: перенесена в репозиторий `rush` (`docs/rush-language-spec.md`)
- Спецификация языка Forma: [`packages/forma/LANGUAGE.md`](packages/forma/LANGUAGE.md)
- Каталог языковых движков и уровней поддержки: [`docs/languages.md`](docs/languages.md)
- История изменений: [`CHANGELOG.md`](CHANGELOG.md)

Номера разделов сохранены после закрытия пунктов (выполнены 1.6, 2.5, весь раздел 3 и 4.1), чтобы ссылки в отчётах и чатах не расходились с содержанием.

Все задачи ниже обязаны сохранять базовые инварианты проекта: ноль runtime-зависимостей у ядра и языковых движков (`std`/`alloc` only), полуоткрытые UTF-8 `Span`, lossless-потоки токенов и честные `Capabilities`.

---

## 1. Rush (`crates/tokenizer-rush`): регионы памяти, управляемая куча и Bytecode VM

### 1.1. CoW-контейнеры и завершение миграции `Value` на управляемое хранилище
**Затрагиваемые модули:** `crates/tokenizer-rush/src/memory.rs`, `crates/tokenizer-rush/src/runtime/types.rs`, `crates/tokenizer-rush/src/bytecode/vm/`, `crates/tokenizer-rush/src/bin/rush.rs`.

Уже есть: `Shared`, `Buffer`, `Text`, `Record` с общим резервом байтов в `src/memory.rs`; на них переведены `Environment` и ленивые источники последовательностей; оценка `max_ast_bytes` в парсере учитывает реальный объём AST.

- Перевести `Value::List`, `Value::String` и поля `RecordMap` с глубоко клонируемых стандартных коллекций на внутренние разделяемые представления и применить copy-on-write (`make_mut`) при локальной мутации (`arr[i] = v`, `rec.f = v`, `push`), чтобы убрать `O(N)` копирование коллекций на `GetLocal` / `SetLocal` в Bytecode VM.
- Отделить публичный хостовый `Value` от внутреннего управляемого представления runtime с проверкой и учётом бюджета памяти на границе импорта и экспорта.

### 1.2. Физический пул буферов региона и байтовые бюджеты
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/regions.rs`, `crates/tokenizer-rush/src/bytecode/vm/regions.rs`, `crates/tokenizer-rush/src/bin/rush.rs`.

Уже есть: пул кадров вызова VM (`frame_pool`) со счётчиками `reused_slots`, их вывод в отчёте `--region-report`.

- Переиспользовать уже выделенную ёмкость контейнеров региона после `arena_reset(...)` и при выходе из лексического `region <name> { ... }` в циклах, без возврата памяти системному аллокатору.
- Расширить `RegionStats` и параметры бюджетов метриками байтового бюджета (`live_bytes`, `peak_bytes`, `max_bytes`, число переиспользований буферов) и показать их в `--region-report`: сейчас в `runtime/regions.rs` учтены только счётчики живых ячеек.

### 1.3. Строгий контроль опустошённых ячеек после `move` и `arena_reset`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/regions.rs`, `crates/tokenizer-rush/src/runtime/calls.rs`, `crates/tokenizer-rush/src/analysis/regions.rs`.

Уже есть: статический `moved-value` для обращения к значению после `move` в `analysis/regions.rs`.

- Добавить в строгий режим регионов и арен отслеживание опустошённых слотов (tombstone / поколение ячейки): чтение после `move(x)` или `arena_reset(a)` должно завершаться явной ошибкой (`use-after-move` / `use-after-reset`) с исходным `Span`, а не молчаливым возвратом `null`, который сейчас происходит в `runtime/calls.rs`.
- Расширить поток-чувствительный статический анализ, чтобы заранее диагностировать гарантированное обращение к значениям после `arena_reset` внутри одной области видимости (упоминаний `arena_reset` в `src/analysis/` нет).

### 1.4. Выравнивание Bytecode VM до основного движка Rush и CLI
**Затрагиваемые модули:** `crates/tokenizer-rush/src/bytecode/`, `crates/tokenizer-rush/src/bin/rush.rs`.

Уже есть: оператор `?` в VM (`Opcode::TryPropagate`) и проверка типовых контрактов при записи полей `struct`.

- Проверять типовые контракты изменяемых слотов (`mut x: T`) при записи через `SetLocal` / `StoreLocal` и при мутации полей и индексов внутри `Vm`.
- Поддержать транзакционные блоки `try { ... }` в `Vm` через инструкции отката (`BeginTry` / `CommitTry` / `RollbackTry`) и журнал отката только реально изменённых слотов и фреймов регионов (`O(dirty)`); компилятор на них отказывает.
- Поддержать в `Vm` зарегистрированные функции хоста (`HostFunction`, `HostRegistration`, `sys`), входные параметры скрипта (`inputs`) и слинкованные модули (`import`).
- Снять ограничение узкого скалярного фильтра `bytecode/scalar_file.rs` и перевести CLI `rush` (`bin/rush.rs`) на прямое исполнение полного набора синхронных программ на `Vm` с сохранением поддержки `--steps`, лимитов памяти и `--region-report`.
- Прогонять `compile_analysis` и в `BytecodeProgram::compile` (`src/bytecode.rs`): точка входа tree-walk
  (`Program::compile_parsed`, `src/runtime.rs`) отвергает программу, которую не принял анализатор, а точка
  входа VM проверяет только диагностику парсера, поэтому `evaluate_bytecode` принимает программы
  (`if 1`, `assert()`, `?` у нетипизированного операнда, арифметика не-чисел в `for`), отвергаемые основным
  движком. Правка меняет поведение публичного API и задевает `tests/bytecode_sequences_and_try.rs`
  (`test_for_nested` и пять `test_try_*`), которые намеренно компилируют нетипизированные источники в байткод:
  сначала нужны аннотированные варианты этих источников или отдельный вход «скомпилировать без анализа».

### 1.5. Компактный поток байткода и байткод-корутины
**Затрагиваемые модули:** `crates/tokenizer-rush/src/bytecode/opcode.rs`, `crates/tokenizer-rush/src/bytecode/compiler/`, `crates/tokenizer-rush/src/bytecode/vm/`, `crates/tokenizer-rush/src/runtime/coroutine.rs`, `crates/tokenizer-rush/src/runtime/scheduler.rs`.

Уже есть: таблица констант и слоты inline-кэшей в `Chunk`.

- Заменить широкий `Vec<Opcode>` на плоский выровненный поток инструкций (`u32`/`u64`) с отдельной таблицей констант и локальными слотами inline-кэшей (`IC`) на местах доступа к полям и вызовам.
- Реализовать сохраняемые и возобновляемые кадры байткод-корутин для `async fn`, асинхронных замыканий, `await` и `yield` под управлением `CoroutineScheduler`, сняв запрет компиляции `async`/`await` в байткод.

---

## 2. Rush (`crates/tokenizer-rush`): развитие языка и сериализация состояния

### 2.1. Паттерны в заголовке цикла `for`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`, `crates/tokenizer-rush/src/runtime/coroutine.rs`.

- Разрешить произвольные неопровержимые паттерны в заголовке цикла `for <pattern> in expr` (`(i, p)`, `{ x, y }`, `Point { x, y }`): `StmtKind::For` хранит только `binding: Name`, а парсер требует `inline_name`, поэтому паттерны придётся пронести через AST, форматтер, анализ, оба исполнителя и корутины.

### 2.2. Блочные ветви и ИЛИ-паттерны в `match`, блочные лямбды
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`.

- Поддержать многострочные блочные ветви `pattern => { ... }` в `match` и блочные тела лямбд `(x) => { ... }` в AST-интерпретаторе, корутинах и Bytecode VM.
- Поддержать ИЛИ-паттерны `P1 | P2` на любом уровне вложенности (включая вложенные в `Some(...)` / кортежи / `struct`) с проверкой совпадения множества и типов связанных переменных между альтернативами и учётом в проверке исчерпанности (`exhaustiveness`).

### 2.3. Полная сериализация и hot-reload в `StateValue`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/instance.rs`, `src/rush_bridge.rs`.

Уже есть: целые числа сохраняются и восстанавливаются через JSON как `StateValue::Int` без потери точности.

- Расширить `StateValue`, `export_state` и `import_state` на `vec2`, `vec3`, `vec4`, `quat`, `mat4`, `tuple`, `Option`, `Result` и пользовательские `struct` / `enum` (включая сериализацию в JSON-мосте Playground).
- Обеспечить атомарную проверку `where`-инвариантов пользовательских структур при `import_state` без частичной записи состояния при ошибке валидации.

### 2.4. Значения по умолчанию для полей `struct` и параметров `fn`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`, `crates/tokenizer-rush/src/runtime/instance.rs`.

- Добавить значения по умолчанию для полей `struct` (`field: Type = expr`) и хвостовых параметров `fn` (`b: num = 1.0`) с проверкой чистоты/константности и типов.
- Поддерживать автоматическое заполнение новых отсутствующих полей значениями по умолчанию при `import_state` во время hot-reload.

### 2.6. Размерные числовые литералы углов и времени
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{lexer.rs, parser.rs, format.rs, analysis/, runtime/, bytecode/}`.

- Добавить суффиксы без пробела для углов (`90deg`, `1.5rad` -> значение угла) и длительности (`250ms`, `2.5s` -> секунды `f64` для `Wait.After(...)`), с явной лексической диагностикой на неизвестные числовые суффиксы; сейчас `lexer.rs` принимает только `i`.

### 2.7. Снятие оставшихся ограничений анализатора и грамматики
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, analysis/, runtime/}`.

Уже есть: взаимная рекурсия и опережающие объявления `fn` через `hoist_declarations`; явные контракты функций высшего порядка `ValueType::Function` / аннотации `Fn[tuple[T, ...], R]` для пользовательских HOF и host-регистраций (проверено в `crates/tokenizer-rush/tests/module_contracts.rs`).

- Разрешить `await` в произвольных вложенных позициях выражений (аргументы вызовов, операнды выражений, элементы коллекций) с детерминированным порядком вычисления слева направо; исполнитель пока требует `await` на уровне оператора задачи.
- Расширить статический вывод типов и вывод типов callback-аргументов во встроенных `map`/`filter`/`fold` (а также общий/обобщённый вывод типов).

---

## 4. Ядро токенизатора, JSON и языковые движки (`tokenizer-core`, `tokenizer-json`, `tokenizer-languages`)

### 4.2. Контракт `DIALECT_SCOPE` и аудит честности `Capabilities::SEMANTIC`
**Затрагиваемые модули:** `crates/tokenizer-core/src/`, `crates/tokenizer-languages/src/`.

Аудит `SEMANTIC` выполнен. Из 63 движков с этим битом 8 на всём своём корпусе (фикстура +
кейсы плейграунда) и на пробах реального синтаксиса возвращают тот же поток, что и
синтаксический слой: `assembly`, `clojure`, `cobol`, `erlang`, `lisp`, `prolog`, `r`,
`scheme`. Замер закреплён тестом `a_semantic_layer_refines_on_the_engines_own_corpus` в
`tests/wiring_completeness.rs`. Остальные кандидаты уточнять умеют, у них был тонкий корпус:
`matlab`/`powershell`/`sql` (`function`), `bash` (`function`, `let`), `c`/`dlang` (`struct`,
`class`, `auto`), `haskell` (`data`, `class`, `type`), `mongo` (`function`, `const`) — для них
в `tests/fixtures/playground-cases.json` добавлены корпусные кейсы `function-declaration` /
`declaration`, бит подтверждён корпусом. Для оставшихся 8 форма объявления не моделируется
общим парсером, честный выход — снять бит; это меняет только дескрипторы (рантайм слоя от
бита не зависит: `analyze_host` его не проверяет), поэтому решение владельца API.
По `DIALECT_SCOPE`: определения `DialectScope` в `docs/plugin-api-design.md` §12 нет, сначала
нужна форма типа. `LANGUAGE_ID`, в отличие от него, существует — его эмитит
`define_full_engine!` для 49 профильных языков, плюс вручную в `json`, `url`, `forma`.

- Формализовать структурированную константу `pub const DIALECT_SCOPE: DialectScope` на уровне ядра и языковых движков согласно [`docs/plugin-api-design.md`](docs/plugin-api-design.md): в Rust-коде типа и константы нет ни в ядре, ни в движках.
- Провести аудит оставшихся профильных языков в `tokenizer-languages`, заявляющих `Capabilities::SEMANTIC`: либо добавить реальные контекстные уточнения поверх `lex`, либо снять бит там, где семантический слой совпадает с синтаксическим.

### 4.3. Ускорение `tokenizer-json` и `tokenizer-core/src/scan.rs` без внешних зависимостей
**Затрагиваемые модули:** `crates/tokenizer-json/src/`, `crates/tokenizer-core/src/scan.rs`.

Частично выполнено (`1bbdc1e` и текущие правки). В [общих сканерах](crates/tokenizer-core/src/scan.rs) реализованы безопасные 8-байтовые SWAR-примитивы (`skip_ascii_whitespace`, `skip_byte`, `find_byte`, `find_line_break`, `scan_plain_string`, `skip_ascii_ident_continue`, `plain_*_prefix`), проверенные тестом `simd_scanners_match_scalar_reference`. В [лексере JSON](crates/tokenizer-json/src/lexer.rs) добавлены гардированные `aarch64` NEON, runtime-диспетчеризуемые `x86_64` AVX2 (`is_x86_feature_detected!("avx2")`) и `x86_64` SSE2 + SWAR-сканеры (`plain_string_prefix`, `find_backslash`, `scan_whitespace`, а также SWAR-сканирование `scan_line_comment` / `scan_block_comment`) с тестами побайтовой эквивалентности токенов и диагностик (`simd_plain_string_prefix_and_backslash_match_scalar`, `swar_whitespace_matches_scalar_across_bytes_and_alignments`, `simd_and_swar_lex_matches_scalar_reference_tokens_and_diagnostics`, `swar_comment_scanning_handles_utf8_boundaries_stars_and_unterminated`). SIMD в `tokenizer-core` и плоское индексное AST в `tokenizer-json` (`Parsed`) остаются открытыми.

Уточнение по NEON/AVX2: ядро объявляет `#![forbid(unsafe_code)]`
([lib.rs](crates/tokenizer-core/src/lib.rs)), а интринсики `core::arch` без `unsafe`-блока
не вызываются (`std::simd` на beta недоступен). Пункт для ядра выполним только после явного решения
о сужении `forbid` для модуля сканеров; `tokenizer-json` такого запрета не имеет, поэтому
SIMD в его лексере от этого решения не зависит. Плоское индексное AST в `tokenizer-json` (`Parsed`) не начато.

- Применить SWAR (`u64`) и платформенные SIMD-интринсики (`aarch64` NEON / `x86_64` AVX2) со скалярным fallback для быстрого сканирования строк, escape-последовательностей и пробелов; зафиксировать инвариант побайтовой идентичности токенов и диагностик со скалярной реализацией.
- Перевести узлы AST в `tokenizer-json` (`Parsed`) на плоское индексное хранение вместо разрозненных мелких аллокаций для ускорения `json::parse` и `json::tokenize` на малых и глубоко вложенных документах.

### 4.4. Отложенные расширения контракта плагинов (`docs/plugin-api-design.md`)
**Затрагиваемые модули:** `crates/tokenizer-core/src/`, `crates/tokenizer-json/src/`, языковые движки.

- Опциональные трейты потокового/чанкового лексинга (с полным буфером в роли эталонного оракула).
- Инкрементальный релекс и репарсинг по списку правок (`PreferIncremental`).
- Чистый пост-проход привязки комментариев к узлам CST для форматтеров.
- Сборка ядра и движков в режиме `no_std + alloc` с проверкой в CI.
- Модификаторы семантических токенов (битовая маска для интеграций LSP).
