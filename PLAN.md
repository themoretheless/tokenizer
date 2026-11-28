# План развития `themoretheless-tokenizer`

Единый актуальный план незавершённых задач и дальнейшей архитектуры репозитория (актуализирован по состоянию ветки `main` на коммите `c4b06ef`). Всё уже реализованное исключено из этого файла и описано в нормативных документах:

- Контракт плагинов и движков: [`docs/plugin-api-design.md`](docs/plugin-api-design.md)
- Спецификация языка Rush: [`docs/rush-language-spec.md`](docs/rush-language-spec.md)
- Спецификация языка Forma: [`packages/forma/LANGUAGE.md`](packages/forma/LANGUAGE.md)
- Каталог языковых движков и уровней поддержки: [`docs/languages.md`](docs/languages.md)

Все задачи ниже обязаны сохранять базовые инварианты проекта: ноль runtime-зависимостей у ядра и языковых движков (`std`/`alloc` only), полуоткрытые UTF-8 `Span`, lossless-потоки токенов и честные `Capabilities`.

---

## 1. Rush (`crates/tokenizer-rush`): регионы памяти, управляемая куча и Bytecode VM

### 1.1. CoW-контейнеры и завершение миграции `Value` на управляемое хранилище
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/memory.rs`, `crates/tokenizer-rush/src/runtime/types.rs`, `crates/tokenizer-rush/src/bytecode/vm/`, `crates/tokenizer-rush/src/parser.rs`.

- Перевести `Value::List`, `Value::Record`, строковые представления, варианты и геометрические данные с глубоко клонируемых стандартных коллекций на внутреннее разделяемое представление с подсчётом ссылок и общим резервом байтов (`Shared`, `Buffer`, `Text`, `Record`), используя copy-on-write (`make_mut`) при локальной мутации (`arr[i] = v`, `rec.f = v`, `push`). Это убирает `O(N)` копирование коллекций на `GetLocal` / `SetLocal` в Bytecode VM.
- Отделить публичный хостовый `Value` от внутреннего управляемого представления runtime с проверкой и учётом бюджета памяти на границе импорта и экспорта.
- Откалибровать оценку `max_ast_bytes` в парсере (`parser.rs`) относительно фактического объёма выделяемых структур AST.

### 1.2. Физический пул буферов региона и байтовые бюджеты
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/regions.rs`, `crates/tokenizer-rush/src/bytecode/vm/regions.rs`, `crates/tokenizer-rush/src/runtime.rs`, `crates/tokenizer-rush/src/bin/rush.rs`.

- Добавить физический пул буферов региона, переиспользующий уже выделенную ёмкость контейнеров после `arena_reset(...)` и при выходе из лексического `region <name> { ... }` в циклах без возврата памяти системному аллокатору.
- Расширить `RegionStats`, параметры бюджетов регионов/арен и отчёт CLI `--region-report` метриками байтового бюджета (`live_bytes`, `peak_bytes`, `max_bytes`, число переиспользований из пула) в дополнение к счётчикам живых ячеек.

### 1.3. Строгий контроль опустошённых ячеек после `move` и `arena_reset`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/regions.rs`, `crates/tokenizer-rush/src/bytecode/vm/regions.rs`, `crates/tokenizer-rush/src/analysis/`.

- Добавить в строгий режим регионов и арен отслеживание опустошённых слотов (tombstone / поколение ячейки): чтение после `move(x)` или `arena_reset(a)` в рантайме должно завершаться явной ошибкой (`use-after-move` / `use-after-reset`) с исходным `Span`, а не молчаливым возвратом `null`.
- Расширить поток-чувствительный статический анализ (`crates/tokenizer-rush/src/analysis/`), чтобы заранее диагностировать гарантированное обращение к значениям после `arena_reset` внутри одной области видимости.

### 1.4. Выравнивание Bytecode VM до основного движка Rush и CLI
**Затрагиваемые модули:** `crates/tokenizer-rush/src/bytecode/`, `crates/tokenizer-rush/src/runtime.rs`, `crates/tokenizer-rush/src/bin/rush.rs`.

- Проверять типовые контракты изменяемых слотов (`mut x: T`) при записи и мутации полей/индексов внутри `Vm`.
- Поддержать транзакционные блоки `try { ... }` и оператор `?` в `Vm` через инструкции отката (`BeginTry` / `CommitTry` / `RollbackTry`) и журнал отката только реально изменённых слотов и фреймов регионов (`O(dirty)`).
- Поддержать в `Vm` зарегистрированные функции хоста (`HostFunction`, `HostRegistration`, `sys`), входные параметры скрипта (`inputs`) и слинкованные модули (`import`).
- Снять ограничение узкого скалярного фильтра `bytecode/scalar_file.rs` и перевести CLI `rush` (`bin/rush.rs`) на прямое исполнение полного набора синхронных программ на `Vm` с сохранением поддержки `--steps`, лимитов памяти и `--region-report`.

### 1.5. Компактный поток байткода и байткод-корутины
**Затрагиваемые модули:** `crates/tokenizer-rush/src/bytecode/opcode.rs`, `crates/tokenizer-rush/src/bytecode/compiler/`, `crates/tokenizer-rush/src/bytecode/vm/`, `crates/tokenizer-rush/src/runtime/coroutine.rs`, `crates/tokenizer-rush/src/runtime/scheduler.rs`.

- Заменить широкий `Vec<Opcode>` на плоский выровненный поток инструкций (`u32`/`u64`) с отдельной таблицей констант и локальными слотами inline-кэшей (`IC`) на местах доступа к полям и вызовам.
- Реализовать сохраняемые и возобновляемые кадры байткод-корутин для `async fn`, асинхронных замыканий, `await` и `yield` под управлением `CoroutineScheduler`, сняв запрет компиляции `async`/`await` в байткод.

### 1.6. Разрыв циклической зависимости `runtime` ↔ `bytecode` через общий слой значений
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/types.rs`, `crates/tokenizer-rush/src/runtime/ops.rs`, `crates/tokenizer-rush/src/runtime/memory.rs`, `crates/tokenizer-rush/src/runtime/sequence.rs`, `crates/tokenizer-rush/src/runtime/calls.rs`, `crates/tokenizer-rush/src/runtime/instance.rs`, `crates/tokenizer-rush/src/bytecode/`, `crates/tokenizer-rush/src/lib.rs`.

Текущее состояние (по факту импортов): `runtime` ссылается на `bytecode` — варианты `Value::BytecodeFunction/BytecodeSequence/BytecodeIterator` (`runtime/types.rs`), конвертеры sequence в обе стороны (`runtime/sequence.rs`), учёт `size_of::<BytecodeClosure>()` в бюджете (`runtime/instance.rs`), прямой запуск `Vm::with_shared_budget` (`runtime/calls.rs`). Обратная дуга: `bytecode` импортирует `Value`, `RuntimeError`, `Budget` и fallback-семантику операторов из `runtime::ops` (`eval_binary_values`, `is_truthy`, `exact_remainder`) и реализации встроенных функций из `runtime::builtins`. Цикл не даёт компилировать и развивать движки независимо и блокирует 1.4–1.5.

Целевая топология: оба движка зависят только от общего слоя значений уровня крейта (`Value`, бюджет памяти, семантика операторов), обратных дуг нет; `runtime` видит bytecode-значения только через трейты слоя значений.

Корректировка тактики по факту: шаг 2 (вынос `runtime/types.rs` в `src/value.rs`) отменён — `types.rs` содержит `impl Runtime`, а `Closure` встраивает `Environment` из `runtime/env.rs`, поэтому перенос потянул бы весь субстрат интерпретатора. Вместо общего `src/value.rs` слоение такое: `src/ops.rs` + `src/memory.rs` — общий слой крейта, `runtime` — субстрат значений и tree-walk-интерпретатор, `bytecode` — надстройка над ним; цикл разрывается удалением дуг `runtime` → `bytecode` (трейт-объекты, шаг 3). Публичные трейты обязаны жить рядом с `Value` и называются `NativeClosure` / `NativeSequence` / `NativeIterator` (`runtime/native.rs`); равенство — через `native_eq` с даункастом (у `BytecodeClosure` уже pointer-based `PartialEq`).

Порядок шагов (каждый шаг компилируется и заканчивается зелёным `cargo test -p themoretheless-tokenizer-rush`):

- **Шаг 0. Базовая линия.** Зафиксировать полный прогон тестов и показатели `benches/rush_vs_rust.rs` (контроль деградации от динамической диспетчеризации на шагах 3–5; допустимая просадка ≤ 2%, иначе шаг пересматривается).
- **Шаг 1. Поднять `runtime/ops.rs` и `runtime/memory.rs` на уровень крейта** (`src/ops.rs`, `src/memory.rs`), поправить `use`. Чистый перенос без изменения кода; после него `bytecode` не импортирует `runtime::ops` / `runtime::memory`.
- **Шаг 2. ~~Вынести `Value` и родственные типы~~** — отменён (см. корректировку выше); слоем значений служит сам модуль `runtime`.
- **Шаг 3. Заменить конкретные типы в `Value::Bytecode*`** на трейт-объекты (`Rc<dyn NativeClosure>` и т.п.) из `runtime/native.rs`. Это меняет публичные варианты `Value` под `feature = "vm"` — зафиксировать в CHANGELOG как ломающее изменение Unreleased. Поглощает шаги 4–6: конвертеры `Sequence` ↔ `BytecodeSequence` переезжают в `bytecode/native.rs` (`from_runtime_sequence`, `NativeSequence::to_runtime_sequence`), вызов VM из tree-walk идёт через `NativeClosure::run_with_budget`, учёт памяти — через `NativeClosure::heap_size`. Фасадный `Program::scalar_bytecode` переносится в `bytecode.rs` (inherent impl), чтобы `runtime.rs` не называл типы `bytecode`.
- **Шаги 4–6.** Поглощены шагом 3 (конвертеры, вызов VM, учёт памяти закрываются теми же трейтами). Контрольные наборы: `tests/bytecode_sequences_and_try.rs`, `tests/limits.rs`, `tests/regions.rs`; контрольный бенчмарк: `rush_vs_rust` (сценарий `closures_upvalue`).
- **Шаг 7. Гигиена.** CI-проверка ацикличности модулей крейта (тест `tests/module_acyclicity.rs`: субстрат `runtime` + `src/ops.rs` + `src/memory.rs` не должен ссылаться на `crate::bytecode`), запись в CHANGELOG, актуализация `docs/rush-performance.md` при изменении показателей.

Не входит в задачу: объединение семантик двух движков, отказ от tree-walk-исполнителя, изменение набора встроенных функций.

---

## 2. Rush (`crates/tokenizer-rush`): развитие языка, типов и сериализации состояния

### 2.1. Сокращённая запись полей `{ x, y }` (field punning) и паттерны в `for`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`, `crates/tokenizer-rush/src/project.rs`.

- Поддержать сокращённый синтаксис `{ x, y }` в литералах записей, конструкторах `struct`, spread-выражениях `{ ..base, x }` и паттернах деструктуризации `{ x, y }`.
- Разрешить произвольные неопровержимые паттерны в заголовке цикла `for <pattern> in expr` (`(i, p)`, `{ x, y }`, `Point { x, y }`).
- Научить `rename_project_symbol` при переименовании локальной переменной аккуратно раскрывать сокращение `{ x }` в `{ x: new_name }`, не ломая ключ записи.

### 2.2. Блочные ветви и ИЛИ-паттерны в `match`, блочные лямбды
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`.

- Поддержать многострочные блочные ветви `pattern => { ... }` в `match` и блочные тела лямбд `(x) => { ... }` в AST-интерпретаторе, корутинах и Bytecode VM.
- Поддержать ИЛИ-паттерны `P1 | P2` на любом уровне вложенности (включая вложенные в `Some(...)` / кортежи / `struct`) с проверкой совпадения множества и типов связанных переменных между альтернативами и учётом в проверке исчерпанности (`exhaustiveness`).

### 2.3. Полная сериализация и hot-reload в `StateValue`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/runtime/instance.rs`, `src/rush_bridge.rs`.

- Расширить `StateValue`, `export_state` и `import_state` на `vec2`, `vec3`, `vec4`, `quat`, `mat4`, `tuple`, `Option`, `Result` и пользовательские `struct` / `enum` (включая сериализацию в JSON-мосте Playground).
- Обеспечить атомарную проверку `where`-инвариантов пользовательских структур при `import_state` без частичной записи состояния при ошибке валидации.

### 2.4. Значения по умолчанию для полей `struct` и параметров `fn`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, ast.rs, format.rs, analysis/, runtime/, bytecode/}`, `crates/tokenizer-rush/src/runtime/instance.rs`.

- Добавить значения по умолчанию для полей `struct` (`field: Type = expr`) и хвостовых параметров `fn` (`b: num = 1.0`) с проверкой чистоты/константности и типов.
- Поддерживать автоматическое заполнение новых отсутствующих полей значениями по умолчанию при `import_state` во время hot-reload.

### 2.5. Короткозамкнутый оператор `??` для `Option[T]`
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{lexer.rs, parser.rs, format.rs, analysis/, runtime/, bytecode/}`.

- Добавить правоассоциативный короткозамкнутый оператор `lhs ?? rhs` (с приоритетом ниже `||`): для `Some(v)` возвращает `v` без вычисления `rhs`, для `None` вычисляет `rhs`, для других типов выдаёт диагностику несовместимого типа и на этапе анализа, и в runtime; статически сужает тип `Option[T] ?? T -> T`.

### 2.6. Размерные числовые литералы углов и времени
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{lexer.rs, parser.rs, format.rs, analysis/, runtime/, bytecode/}`.

- Добавить суффиксы без пробела для углов (`90deg`, `1.5rad` -> значение угла) и длительности (`250ms`, `2.5s` -> секунды `f64` для `Wait.After(...)`), с явной лексической диагностикой на неизвестные числовые суффиксы.

### 2.7. Снятие оставшихся ограничений анализатора и грамматики
**Затрагиваемые модули:** `crates/tokenizer-rush/src/{parser.rs, analysis/, runtime/}`.

- Разрешить `await` в произвольных вложенных позициях выражений (аргументы вызовов, операнды выражений, элементы коллекций) с детерминированным порядком вычисления слева направо.
- Поддержать взаимную рекурсию и опережающие объявления функций (`fn`) в пределах модуля и блока.
- Расширить статический вывод типов и контракты функций высшего порядка (`ValueType` для callback-аргументов в `map`/`filter`/`fold` и пользовательских HOF).

---

## 3. Forma (`crates/tokenizer-forma`): статический анализ и контракты

### 3.1. Единый реестр сигнатур встроенных чистых функций
**Затрагиваемые модули:** `crates/tokenizer-forma/src/frontend/ast.rs`, `crates/tokenizer-forma/src/typecheck.rs`, `crates/tokenizer-forma/src/evaluate.rs`.

- Объединить проверку допустимости имени (`is_pure_function`), типизированные сигнатуры в `typecheck.rs` и реализации в `evaluate.rs` в единую декларативную таблицу с автоматическим тестом согласованности между парсером, проверкой типов и вычислителем.

### 3.2. Опциональный `sealed`-режим свойств компонента
**Затрагиваемые модули:** `crates/tokenizer-forma/src/typecheck.rs`.

- Добавить опциональный строгий/закрытый режим компонента (`sealed`), в котором наличие валидного `default` сужает тип чтения `props.<name>`, сохраняя при этом открытую по умолчанию модель для внешних `null`-переопределений хоста.

---

## 4. Ядро токенизатора, JSON и языковые движки (`tokenizer-core`, `tokenizer-json`, `tokenizer-languages`)

### 4.1. Нативные тесты по кейсам playground и расширение property-тестирования
**Затрагиваемые модули:** `tests/`, `crates/tokenizer-core/src/`.

- Перенести по-кейсовые проверки (`expectKinds`, `expectValid`, `maxDiagnostics`) из `playground/tests/language-cases.js` в нативный интеграционный тест Rust, выполняемый через `cargo test`.
- Расширить дифференциальное и property-тестирование (по образцу `tests/property_differential.rs`) на остальные форматные движки помимо `tokenizer-json`.

### 4.2. Контракт `DIALECT_SCOPE` и аудит честности `Capabilities::SEMANTIC`
**Затрагиваемые модули:** `crates/tokenizer-core/src/`, `crates/tokenizer-languages/src/`.

- Формализовать структурированную константу `pub const DIALECT_SCOPE: DialectScope` на уровне ядра и языковых движков согласно [`docs/plugin-api-design.md`](docs/plugin-api-design.md).
- Провести аудит оставшихся профильных языков в `tokenizer-languages`, заявляющих `Capabilities::SEMANTIC`: либо добавить реальные контекстные уточнения поверх `lex`, либо снять бит там, где семантический слой совпадает с синтаксическим.

### 4.3. Ускорение `tokenizer-json` и `tokenizer-core/src/scan.rs` без внешних зависимостей
**Затрагиваемые модули:** `crates/tokenizer-json/src/`, `crates/tokenizer-core/src/scan.rs`.

- Применить SWAR (`u64`) и платформенные SIMD-интринсики (`aarch64` NEON / `x86_64` AVX2) со скалярным fallback для быстрого сканирования строк, escape-последовательностей и пробелов; зафиксировать инвариант побайтовой идентичности токенов и диагностик со скалярной реализацией.
- Перевести узлы AST в `tokenizer-json` (`Parsed`) на плоское индексное хранение вместо разрозненных мелких аллокаций для ускорения `json::parse` и `json::tokenize` на малых и глубоко вложенных документах.

### 4.4. Отложенные расширения контракта плагинов (`docs/plugin-api-design.md`)
**Затрагиваемые модули:** `crates/tokenizer-core/src/`, `crates/tokenizer-json/src/`, языковые движки.

- Опциональные трейты потокового/чанкового лексинга (с полным буфером в роли эталонного оракула).
- Инкрементальный релекс и репарсинг по списку правок (`PreferIncremental`).
- Чистый пост-проход привязки комментариев к узлам CST для форматтеров.
- Сборка ядра и движков в режиме `no_std + alloc` с проверкой в CI.
- Модификаторы семантических токенов (битовая маска для интеграций LSP).
