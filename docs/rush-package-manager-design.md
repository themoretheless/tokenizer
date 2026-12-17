# Архитектура системы версий пакетов и пакетного менеджера `rush-pkg`

Спецификация проектирует систему версионирования, разрешения зависимостей, безопасности цепочки поставок (supply chain) и сборки запечатанных бандлов модулей для языка **Rush** (см. [`docs/rush-language-spec.md`](rush-language-spec.md)).

---

## 1. Принципы и инварианты

Большинство проблем классических пакетных менеджеров (npm, Cargo, pip/PyPI, Go Modules) возникают из пяти проектных компромиссов. В `rush-pkg` они устраняются на уровне базовых инвариантов:

| Болезнь классических систем | Инвариант `rush-pkg` |
|---|---|
| **SemVer «на честном слове»** (ломающие изменения в patch/minor, вечные `0.x`) | **Machine-Checked SemVer**: компилятор строит снимок публичного интерфейса (`ApiSnapshot`) и блокирует публикацию несовместимой версии как `MINOR`/`PATCH`. |
| **Смешивание публичных и приватных зависимостей** (скрытая утечка типов в экспортируемые сигнатуры) | Жёсткое разделение `[dependencies]` и `[public_dependencies]`, проверяемое анализатором (`leaked-private-dependency`). |
| **Ambient authority и `postinstall`-скрипты** (`build.rs`, `setup.py`, скрытый доступ к сети и ФС) | **Ноль исполнения кода при установке** + **per-package capability-модель** с политикой default-deny. |
| **Phantom dependencies и плоское дерево** (`node_modules`, глобальные пути импорта) | Строгая изоляция видимости (пакет видит только прямые зависимости из своего манифеста) + content-addressed хранилище (CAS). |
| **Разрыв имени/версии и содержимого** (перезапись тегов, split-view атаки реестра) | Криптографическая идентификация релиза через Merkle-корень дерева исходников (`sha256` / `blake3`) + неизменяемость публикаций. |

Для языка **Rush** добавляется шестой ключевой инвариант (из §8 [`docs/rush-language-spec.md`](rush-language-spec.md)):

> **Runtime никогда не ищет файлы и пакеты на диске или в сети.** Весь цикл разрешения версий, проверки подписей и построения графа модулей выполняется *до исполнения* (resolve/build time), а в хост-приложение и `ScriptInstance` передаётся запечатанный детерминированный `ModuleBundle`.

Дополнительная интеграция с контрактами Rush:
- **Транзакционность (`try { ... }` / `call_transactional`)**: транзитивно проверяется по графу пакетов. Транзакционный пакет может зависеть только от транзакционных пакетов.
- **Hot-reload и сериализация состояния (`StateValue`)**: отслеживается отдельной осью `state_epoch`, независимой от совместимости кода.
- **Бюджеты памяти и шагов**: каждый узел `ModuleBundle` несёт принадлежность к `(PackageId, ApiEpoch)`, позволяя хосту атрибутировать потребление ресурсов по пакетам.

---

## 2. Модель идентичности и версионирования

Система разделяет четыре ортогональные сущности: **имя пакета**, **контент-идентичность релиза**, **API-версию** и **схему состояния**.

### 2.1. Идентичность пакета (`PackageId`)
- Обязательное пространство имён: `@scope/name` (например, `@std/math`, `@studio/camera-rig`).
- Правила валидации:
  - обязательный префикс `@` и ровно один разделитель `/`;
  - `scope` и `name` состоят из символов `[a-z0-9-]`, начинаются со строчной латинской буквы `[a-z]`, не заканчиваются на `-` и не содержат `--`.
- Локальный алиас по умолчанию в коде Rush — `name` с заменой `-` на `_` (`@studio/camera-rig` → `camera_rig`). При коллизии имён в одном манифесте задаётся явный алиас.
- Внутренняя идентичность релиза определяется каноническим Merkle-хешем дерева пакета (`sha256:<64 hex>` в базовом прототипе / `blake3:<64 hex>` в продакшен-профиле).
- Для децентрализованных пакетов напрямую из Git-репозитория источник в `rush.lock` фиксируется в канонической форме `git+<canonical_url>[?subdir=<rel_path>]#<commit_oid>` (хвостовые `/` и `.git` нормализуются; URL с управляющими символами, пробелами или ведущим `-` отклоняются для защиты от option injection).

### 2.2. Версия и `ApiEpoch`
Формат версии: `MAJOR.MINOR.PATCH[-pre.N]`. Метаданные `+build` запрещены в идентификаторе релиза.

Вводится понятие **эпохи совместимости (`ApiEpoch`)**:
- для стабильных версий (`MAJOR >= 1`): `ApiEpoch::Major(MAJOR)` (например, `1.x`, `2.x`);
- для пре-релизных эпох `0.y.z` (`MAJOR == 0`): `ApiEpoch::Zero(MINOR)` (например, `0.1.x`, `0.2.x`). Каждое увеличение `MINOR` в `0.y.z` образует изолированную несовместимую эпоху.

**Правило стабильности публичного графа**: пакет с версией `>= 1.0.0` **не имеет права** указывать зависимость с `ApiEpoch::Zero(_)` в секции `[public_dependencies]` (в приватных `[dependencies]` — разрешено). Это не позволяет нестабильным типам проникать в публичный API стабильных библиотек.

### 2.3. Ось состояния (`state_epoch`)
Для пакетов, чьи структуры участвуют в `export_state` / `import_state` и hot-reload:
- Манифест объявляет `state_epoch: u32` (по умолчанию `1`).
- Добавление поля в `struct` со значением по умолчанию совместимо со старыми снапшотами (при `import_state` подставляется дефолт) → `MINOR` без смены `state_epoch`.
- Изменение типа поля, переименование поля/варианта, удаление поля или ужесточение `where`-инварианта ломает десериализацию старого состояния → требует увеличения `state_epoch`.

### 2.4. Строгие ограничения версий (`VersionReq`)
В публикуемых библиотеках запрещён «булев ад» произвольных диапазонов:
- **Compatible (`"1.4"` / `"1.4.2"` / `"^1.4.2"` / `">= 1.4.2"`)**: означает `>= min, < конец текущей ApiEpoch`. Запись `"1.4"` нормализуется в `1.4.0`.
- **MultiEpoch (`"1.2 | 2.0"`)**: допускается **только** в приватных `[dependencies]` (если библиотека использует внутренний адаптер под две эпохи зависимости без экспорта её типов). Запрещено в `[public_dependencies]`.
- **Exact (`"=1.4.2"`)**: разрешено **только** в корневом проекте/приложении, но запрещено в публикуемых библиотеках.
- **Произвольные верхние границы** (`"< 1.8.0"`, `">= 1.2, < 1.5"`) запрещены: поломка внутри одной `ApiEpoch` считается дефектом релиза и лечится через `yank`, а не фрагментацией графа зависимостей.

### 2.5. Неизменяемость релизов, `yank`, `deprecated` и `advisory`
Опубликованная версия никогда не перезаписывается и не удаляется. Индекс поддерживает три мета-статуса:
1. `yanked = "<причина>"`: резолвер исключает версию при новом разрешении, но существующие `rush.lock` продолжают воспроизводимо собираться с предупреждением.
2. `deprecated`: рекомендация перехода на новую версию/пакет.
3. `advisory`: структурированное уведомление об уязвимости (`id`, `severity`, `summary`), которое блокирует выбор версии политикой `deny_advisories = true`.

---

## 3. Формальная грамматика `ApiSnapshot` и Machine-Checked SemVer

Компилятор Rush извлекает из экспортируемых символов пакета нормализованное представление `ApiSnapshot` и сравнивает его с опубликованным снимком предыдущей версии.

### 3.1. Модель типов в `ApiSnapshot`
Участвуют все типы Rush (см. §8 [`docs/rush-language-spec.md`](rush-language-spec.md)):
- Примитивы и математика: `number`, `int`, `str`, `bool`, `null`, `angle`, `vec2`, `vec3`, `vec4`, `mat4`, `quat`, `polygon`, `mesh`, `sequence`.
- Параметризованные типы: `list[T]`, `tuple[T1, ..., Tn]`, `Option[T]`, `Result[T, E]`, `Fn[tuple[P1, ..., Pm], R]`.
- Номинальные типы (`NominalTypeId`): четверка `(package: PackageId, epoch: ApiEpoch, module: String, name: String)`.

Экспортируемые элементы (`ExportedItem`):
1. `Function { params: Vec<ParamSpec>, ret: TypeRef, is_async: bool, is_transactional: bool }`, где `ParamSpec { name, ty, has_default }`.
2. `Struct { fields: BTreeMap<String, FieldSpec>, invariants: Vec<String> }`, где `FieldSpec { ty, has_default }`.
3. `Enum { variants: BTreeMap<String, Vec<TypeRef>> }`.
4. `Const { ty: TypeRef }`.

Глобальные свойства снимка пакета:
- `package: PackageId`
- `state_epoch: u32`
- `transactional: bool`
- `capabilities: CapabilitySet`
- `public_deps: BTreeMap<PackageId, ApiEpoch>`
- `exports: BTreeMap<String, ExportedItem>`

### 3.2. Проверка утечки приватных зависимостей
Перед расчётом SemVer выполняется обход всех `TypeRef` в `exports`:
- Если встречается `NominalTypeId`, чей `package` принадлежит `[dependencies]`, а не `[public_dependencies]`, возникает ошибка **`leaked-private-dependency`**.
- Если `NominalTypeId` ссылается на пакет из `[public_dependencies]`, но с другой `ApiEpoch` — ошибка несогласованности эпохи.

### 3.3. Таблица правил Machine-Checked SemVer

| Изменение между `old` и `new` | Требуемый бамп | Влияние на `state_epoch` | Обоснование |
|---|---|---|---|
| Удалён экспорт или сменился его вид (`fn` ↔ `struct` ↔ `enum` ↔ `const`) | **`MAJOR`** | Да (для `struct`/`enum`) | Ломает вызывающий код |
| Смена `fn` ↔ `async fn` | **`MAJOR`** | Нет | Меняется модель вызова (`task` vs значение) |
| Потеря `transactional = true` (пакет или экспортная `fn`) | **`MAJOR`** | Нет | Вызовы внутри `try { ... }` и `call_transactional` перестают компилироваться |
| Добавлена новая `capability` в `required` | **`MAJOR`** | Нет | Эскалация прав требует явного пересмотра `[grants]` потребителем |
| Удалён обязательный/опциональный параметр `fn` или добавлен параметр без дефолта | **`MAJOR`** | Нет | Нарушает арность вызовов |
| Изменён тип параметра или возвращаемого значения `fn` / типа `const` | **`MAJOR`** | Нет | Номинальная/контрактная несовместимость |
| Добавлен хвостовой параметр `fn` с `has_default == true` (существующие параметры не менялись) | **`MINOR`** | Нет | Старые вызовы остаются валидными |
| Параметр с дефолтом стал без дефолта | **`MAJOR`** | Нет | Ломает короткие вызовы |
| Добавлен/удалён/изменён тип поля `struct` без дефолта | **`MAJOR`** | Да | Ломает литералы конструкторов и поля |
| Удалено поле `struct` (даже с дефолтом) | **`MAJOR`** | Да | Ломает чтение поля |
| Добавлено поле `struct` с `has_default == true` | **`MINOR`** | Нет | Конструкторы и `import_state` дозаполняют дефолт |
| Изменены `where`-инварианты `struct` | **`MAJOR`** | Да | Контракт типа и валидация `import_state` изменились |
| Добавлен, удалён или изменён вариант `enum` | **`MAJOR`** | Да | Добавление варианта ломает `exhaustiveness` в `match` |
| Повышена `ApiEpoch` у `public_dependency` или добавлена новая `public_dependency` | **`MAJOR`** (смена эпохи) / **`MINOR`** (добавление без поломки экспортов) | По типам | Защита от тихой смены номинальной идентичности |
| Добавлен новый экспорт (`fn`/`struct`/`enum`/`const`) | **`MINOR`** | Нет | Чисто аддитивное расширение API |
| Снято требование `capability` или добавлен флаг `transactional = true` | **`MINOR`** | Нет | Пакет стал безопаснее/строже без поломки потребителей |
| Снимок `ApiSnapshot` побайтово эквивалентен (`old.api_hash() == new.api_hash()`) | **`PATCH`** | Нет | Внутренний рефакторинг, оптимизация, багфикс |

### 3.4. Канонический `api_hash` и Early Cutoff
`ApiSnapshot` сериализуется в детерминированный поток байтов с разделителем домена `"rush-pkg-api-v1\0"` (ключи `BTreeMap` отсортированы лексикографически, длины строк и векторов префиксуются `u64` LE) и хешируется SHA-256.
- При обновлении зависимости `PATCH`-версии, если её `api_hash` не изменился, компилятор и кэш анализатора пропускают перекомпиляцию и повторный typecheck всех зависимых пакетов (**early cutoff**).

---

## 4. Граф зависимостей

### 4.1. `dependencies` vs `public_dependencies`
- `[public_dependencies]`: зависимости, чьи номинальные типы (`struct`, `enum`) встречаются в экспортируемых `fn`, `struct`, `enum`, `const` данного пакета.
- `[dependencies]`: полностью приватные детали реализации. Потребитель не видит их модули и не получает конфликта, если сам использует другую эпоху того же пакета.
- `[dev_dependencies]`: участвуют только при запуске тестов/бенчмарков самого пакета и никогда не попадают в граф потребителей.

### 4.2. Side-by-side сосуществование эпох и `singleton = true`
Номинальный идентификатор типа включает `(PackageId, ApiEpoch)`. Поэтому:
- Внутри одной `ApiEpoch` (`@std/math 1.2.0` и `1.5.0`) всегда выбирается одна общая версия.
- Разные `ApiEpoch` (`@std/math 1.x` и `@std/math 2.x`) могут свободно сосуществовать в одном графе, если никто не смешивает их типы через публичную границу.
- Если пакет представляет уникальный глобальный ресурс хоста или ABI-состояние, он объявляет `singleton = true`. Тогда присутствие двух разных `ApiEpoch` этого пакета в одном графе запрещается резолвером.

### 4.3. Нулевые фантомные зависимости и отказ от feature-флагов
- **Zero Phantom Dependencies**: таблица `ImportMap` строится персонально для каждого пакета строго из его `[public_dependencies]` + `[dependencies]`. Транзитивные пакеты физически неразрешимы в `import`.
- **Нет пользовательских feature-флагов**: вместо глобально унифицируемых `features = [...]` (источник комбинаторного взрыва в Cargo) используются именованные точки входа в `[exports]` (`"." = "src/lib.r"`, `"debug" = "src/debug.r"`) и отдельные адаптер-пакеты (`@std/geom-json`). Целевой отбор (например, под WASM/хост) допустим только декларативно.

### 4.4. Подмодули и пространства имён (`mod` / `pub mod`)
Внутри одного пакета допускается иерархия файлов-подмодулей (гибрид Go-подпакетов и Rust `pub mod`), обрабатываемая при построении `ApiSnapshot` и `ModuleBundle`:
- **Декларация в родительском модуле:** `mod scope` (приватный по умолчанию), `pub mod scope` / `export mod scope` или `export scope` (публичный реэкспорт). Дочерний файл ищется однозначно как `<dir>/<name>.r` или `<dir>/<name>/mod.r`; наличие обоих даёт ошибку `AmbiguousFile`, отсутствие обоих — `MissingFile`.
- **Изоляция графа импортов в `ModuleBundle`:**
  - Потребители пакета получают в карту импортов `alias` → корневой модуль и `alias.<submod>` (например `lifecycle.scope`, `lifecycle.lazy.sync`) **только** для подмодулей с эффективной видимостью `is_public == true` (публичный ребёнок внутри приватного родителя остаётся скрытым).
  - Модули внутри одного пакета видят все свои подмодули по `self.<submod>` и прямых детей по короткому `<child>` (коллизия `<child>` с алиасом внешней зависимости отклоняется с `ImportNameCollision`).
- **Qualified `ApiSnapshot` и Early Cutoff:** `extract_api_snapshot` собирает экспорты (`export ...` и `pub fn`/`pub struct`/`pub enum`/`pub const`) корня и всех эффективных `pub mod` под ключами `<submod>.<item>`, сохраняя точный `NominalTypeId::module`. Изменения внутри приватных подмодулей не попадают в `ApiSnapshot` и сохраняют прежний `api_hash`.

---

## 5. Алгоритм разрешения зависимостей (`MVS + PubGrub`)

Разрешение строится в два сопряжённых контура: **детерминированная политика выбора** и **объясняющий солвер конфликтов**.

### 5.1. Политика выбора: Conservative MVS (по умолчанию) и `Latest` (для `update`)
1. **Фильтрация кандидатов**: версия из индекса отбрасывается с записью точной причины, если:
   - не удовлетворяет минимальной версии эпохи;
   - является prerelease без явного разрешения;
   - имеет статус `yanked` при `deny_yanked = true`;
   - имеет блокирующий `advisory` при `deny_advisories = true`;
   - нарушает совместимость с текущей версией языка (`lang_min > current_lang`);
   - моложе окна `cooldown` (`published_at + cooldown > now`).
2. **Фиксированная точка MVS**:
   - Состояние хранит отображение `(PackageId, ApiEpoch) -> (SelectedEntry, MinBound, ProvenancePath)`.
   - Для `ResolveMode::Minimal` (стандартный `add`/`resolve`): для каждого `(PackageId, ApiEpoch)` выбирается **минимальная** допустимая версия `>= max(всех нижних границ)`. Это даёт `100%` воспроизводимость и реально проверяет нижние границы в тестах.
   - Для `ResolveMode::Latest` (`rush pkg update`): выбирается максимальная допустимая версия внутри той же `ApiEpoch`.
   - При `MultiEpoch` (например, `"1.2 | 2.0"`): если одна из допустимых эпох уже выбрана в графе и содержит валидную версию — используется она (чтобы не плодить лишние эпохи); иначе выбирается минимальная эпоха (в `Minimal`) или максимальная допустимая эпоха (в `Latest`).
3. **Пост-проверки графа**:
   - Поиск циклов (DFS, запрещены все циклы пакетов).
   - Проверка `singleton = true` (не более одной `ApiEpoch` на пакет).
   - Проверка замыкания `transactional = true`.
   - Проверка `CapabilityAudit` против `[grants]`.

### 5.2. PubGrub-диагностика конфликтов
При любом сбое (недоступная версия, конфликт `singleton`, цикл, нарушение `transactional`, эскалация прав) возвращается структурированный отчёт с полными цепочками вывода от корня (`DependencyPath`), перечнем отброшенных версий и точной причиной отказа по каждому кандидату.

---

## 6. Безопасность цепочки поставок и Capability-модель

### 6.1. Принцип Default-Deny и Capability-передача
- Пакет по умолчанию имеет `capabilities.required = []` — ему доступны только чистый код Rush и чистые/транзакционные зависимости.
- Внешние хост-функции группируются в именованные возможности (`host:clock`, `host:scene.read`, `host:scene.write`, `host:net.http`, `host:fs.read`).
- **Запрет тихой эскалации**:
  1. Добавление capability в существующем пакете запрещено без `MAJOR`-бампа.
  2. На стороне потребителя в корневом `rush.pkg` задаётся явная таблица `[grants]`. Если транзитивный или прямой пакет запрашивает право, не включённое в `[grants]` для этого пакета, сборка отклоняется с ошибкой **`capability-escalation`**.
- Во время `Program::instantiate` рантайм Rush фильтрует переданные хостом `HostRegistration` для каждого пакета строго по его `CapabilityGrantSet`.

### 6.2. Криптографическая верификация, Cooldown и Scoped Routing
- **Zero install-time scripts**: загрузка и распаковка не выполняют никакого кода.
- **Merkle CAS**: дерево файлов каждого пакета канонизируется (сортированные относительные UTF-8 пути без `..`, нормализованные байты) и сверяется с `content_hash`.
- **Provenance & Transparency Log**: при публикации пакет подписывается ключом автора или OIDC-токеном CI, а хеш `content_hash` фиксируется в append-only журнале (защита от подмены и split-view атак).
- **Scoped Registry Routing**: приватные scope (`@mycompany/*`) привязываются к внутреннему URL реестра; клиент никогда не делает fallback на публичный реестр (защита от dependency confusion).
- **Cooldown (`exclude-newer`)**: по умолчанию новые релизы моложе заданного окна (например, `72h`) игнорируются при автоматическом разрешении, снижая риск попадания свежих скомпрометированных релизов.

---

## 7. Спецификация `rush.pkg` и `rush.lock`

### 7.1. Манифест `rush.pkg`
```toml
[package]
name = "@studio/procedural-mesh"
version = "1.4.0"
lang = "1.2.0"
state_epoch = 1
license = "MIT OR Apache-2.0"
entry = "src/lib.r"
singleton = false
transactional = true

[exports]
"." = "src/lib.r"
"debug" = "src/debug.r"

[capabilities]
required = []
optional = ["host:debug.draw"]

[public_dependencies]
"@std/math" = "2.1.0"

[dependencies]
"@std/noise" = "1.2.0"
fast_hash = { package = "@std/xxhash", version = "1.0.2" }

[dev_dependencies]
"@std/test" = "1.1.0"

# Только для корневого проекта (в библиотеках запрещены)
[workspace]
members = ["packages/*"]

[policy]
cooldown = "72h"
allow_prerelease = false
deny_yanked = true
deny_advisories = true

[grants]
"@studio/scene-io" = ["host:scene.read", "host:scene.write"]

[overrides]
"@std/noise" = "../local-noise"

[registries]
default = "https://pkg.rush-lang.org"
"@corp" = "https://pkg.corp.internal"
```

Правила валидации манифеста (`PackageManifest::validate`):
- Для не-корневых библиотек запрещены `Exact` (`=`), `MultiEpoch` в `public_dependencies`, `0.x` в `public_dependencies` при версии пакета `>= 1.0.0`, а также корневые секции `[policy]`, `[grants]`, `[overrides]`, `[workspace]`, `[registries]`.
- Локальные алиасы импорта не должны дублироваться между `[public_dependencies]` и `[dependencies]`.

### 7.2. Формат `rush.lock`
Плоский, отсортированный по `(id, version)` список для минимальных конфликтов слияния в Git:
```toml
lockfile_version = 1
lang_version = "1.2.0"

[[package]]
id = "@std/math"
version = "2.1.3"
source = "git+https://github.com/rush-lang/math#0123456789abcdef0123456789abcdef01234567"
content_hash = "sha256:..."
api_hash = "sha256:..."
state_epoch = 1
transactional = true
singleton = false
capabilities = []
public_deps = []
deps = []
```

### 7.3. Пакеты напрямую через Git-репозиторий (теги = версии, ветки = каналы)
Любой пакет Rush можно подключать и публиковать напрямую через обычный Git-репозиторий без централизованного реестра:

```toml
[public_dependencies]
# SemVer-теги в репозитории: v1.2.0, v1.3.0, ... (version в rush.pkg библиотеки можно не указывать!)
"@std/math" = { git = "https://github.com/rush-lang/math.git", version = "1.2.0" }

[dependencies]
# Монорепозиторий: подкаталог можно не указывать при наличии [workspace] members в корне репо
"@studio/geom" = { git = "https://github.com/studio/mono.git", version = "1.0.0" }
# Или явно указать subdir и свой префикс тегов:
"@studio/noise" = { git = "https://github.com/studio/mono.git", subdir = "packages/noise", tag_prefix = "noise-", version = "1.0.0" }

# Точная фиксация коммита или конкретного тега
fast_hash = { package = "@std/xxhash", git = "https://github.com/std/xxhash.git", rev = "0123456789abcdef0123456789abcdef01234567" }

# Ветка как канал обновлений (разрешена ТОЛЬКО в корневом проекте/приложении, запрещена в библиотеках):
# - channel = "v1" / "release/1.x" — канал эпохи (при update блокирует MAJOR-поломки API);
# - channel = "main" (или branch = "main") — rolling-канал разработки.
live_ui = { package = "@studio/ui", git = "https://github.com/studio/ui.git", channel = "v1" }
```

Ключевые гарантии Git-режима:
- **Тег как единственный источник истины для версии**:
  - поле `version` в `[package]` файла `rush.pkg` опционально; при установке из SemVer-тега (`vX.Y.Z`, `<leaf>-vX.Y.Z`, `<prefix>vX.Y.Z`) версия берётся из тега;
  - если `version` в `rush.pkg` всё же указана явно, менеджер проверяет точное совпадение `tag_version == manifest.version` (ошибка `TagVersionMismatch` при рассинхроне).
- **Ветки как каналы обновлений (`channel` / `branch`)**:
  - канал всегда замораживается в `rush.lock` на конкретный `commit_oid` (`git+<url>?channel=<ch>#<oid>`) и `content_hash`, поэтому `sync` не сдвигает код без явного `update`;
  - для нетегированного коммита на канале или `rev` автоматически синтезируется детерминированная **псевдоверсия** от ближайшего тега-предка (`1.2.1-dev.<commit_ts>.<sha7>`) либо от эпохи канала (`1.0.0-dev.<ts>.<sha7>`);
  - для каналов эпохи (`v1`, `release/1.x`, `v0.3`) функция `verify_channel_update` запускает `ApiSnapshot`-дифф между старым и новым коммитом и отклоняет любое `MAJOR`-изменение или эскалацию прав (`ChannelApiBreak`), а также несовпадение эпохи (`ChannelEpochMismatch`).
- **Несколько версий в одном репозитории**:
  - **через историю и ветки сопровождения**: `v1.x` на `release/1.x` и `v2.x` на `main` — потребители могут одновременно использовать `1.x` и `2.x` из одного и того же репо side-by-side в одном `ModuleBundle`;
  - **через Go-style подпапки `v2/`, `v3/`**: при запросе тега `v2.x` менеджер автоматически находит `v2/rush.pkg` даже без явного `subdir`.
- **Монорепозитории (десятки и сотни независимых пакетов в одном репо)**:
  - тегирование без коллизий вложенных папок: поддерживаются path-prefixed теги в стиле Go (`packages/crates/core/v1.2.0`, `packages/plugins/core/v2.0.0`), leaf-теги (`geom-v1.0.0`), явный `tag_prefix` и общие `v1.0.0`;
  - авто-поиск пакетов через корневой `[workspace] members` (включая `packages/*`, рекурсивные `packages/**` и `**`) без обязательного `subdir`, кэшируемый в батч-индексе коммита `RWS1` (`~/.rush/git/ws/`);
  - внутрирепозиторные зависимости `path = "../math"` (с проверкой против выхода за корень репо) автоматически переписываются в тот же Git-репозиторий (с `version = "..."` — через SemVer-теги, без `version` — на точный коммит родителя);
  - дедупликация `git fetch` и списка тегов на сессию резолва (1 синхронизация на репозиторий независимо от числа подключённых пакетов) и partial bare-клоны `--filter=blob:none` с ленивой докачкой только нужного `subdir`;
  - исторические теги, существовавшие до появления подпакета, корректно пропускаются.
- **Cooldown и безопасность дерева**:
  - фильтр `cooldown` применяется по Unix-времени коммита (`%ct`);
  - при чтении дерева через `git ls-tree` запрещаются симлинки (`120000`) и сабмодули (`160000`) (`UnsafeTreeEntry`);
  - `verify_locked_tag` ловит перезапись тегов (`git tag -f` → `TagMoved`) и подмену содержимого (`ContentMismatch`), а `SourceOriginConflict` не даёт подтянуть одну `(PackageId, ApiEpoch)` из двух разных репо/подпапок без `[overrides]`.

---

## 8. Запечатанный `ModuleBundle` для рантайма и редактора Rush

`ModuleBundle` — единственный артефакт, который хост передаёт движку исполнения и анализатору проекта:

- **`ModuleKey { package, epoch, rel_path }`**: глобально уникальный идентификатор модуля.
- **`BundledPackage`**: метаданные релиза (`version`, `content_hash`, `api_hash`, `state_epoch`, `transactional`, `capabilities`, `entry`).
- **`BundledModule`**: исходный текст + персональная таблица импортов `imports: BTreeMap<String, ModuleKey>`.
- **Верификация при сборке бандла**: перед включением исходников внешнего пакета вычисляется `hash_source_tree`. Расхождение даже в 1 байт немедленно возвращает `BundleError::HashMismatch`.
- **Изоляция при исполнении**: `resolve_import(current_module, alias)` смотрит только в `BundledModule::imports`. Транзитивные зависимости недоступны, а две эпохи одного пакета (`1.x` и `2.x`) имеют независимые `ModuleKey`, независимое состояние в `ScriptInstance` и несовместимые `NominalTypeId`.
- **Проверка hot-reload (`check_hot_reload_compat`)**: сравнивает два `ModuleBundle` по `(PackageId, ApiEpoch)` и выдаёт статус (`Compatible`, `MigrationRequired { old_epoch, new_epoch }`, `Added`, `Removed`).
- **Интеграция с редактором**: `analyze_editor_project` использует `ModuleBundle::modules` и `imports` для `import_completions` (только прямые зависимости), перехода к определению в read-only CAS и ограничения `rename_project_symbol` рамками workspace.

---

## 9. Протокол Sparse HTTP Index и CLI UX

### 9.1. Sparse HTTP Index, Scoped Routing и Transparency Log
Реализованы в [`registry.rs`](../crates/rush-pkg/src/registry.rs) без внешних зависимостей:
- Индекс по предсказуемому пути: `index/v1/<scope>/<name>.ndjson` (одна JSON-строка на `release`, `yank` или `advisory`); `HttpSparseRegistry` кэширует ответы локально в `~/.rush/registry-cache/` с условными запросами `If-None-Match` / `ETag` (`304 Not Modified`, включая `Transfer-Encoding: chunked`).
- Иммутабельные бинарные архивы `RPKG1`: `blobs/sha256/<2hex>/<64hex>.rpkg` с обязательной сверкой SHA-256 Merkle-дерева до записи в локальный кэш.
- **Scoped Registry Routing (`ScopedRegistryRouter`, секция `[registries]`)**: пакеты из настроенного `@scope` направляются строго на выделенный endpoint без fallback в `default` (защита от dependency confusion).
- Прозрачный журнал публикаций: `log/transparency.ndjson` (append-only цепочка SHA-256 хэшей `seq`, `prev_hash`, `entry_hash` и сверка каждого `.rpkg`-блоба через `verify_transparency_log`, поддерживающая как локальные директории/`file://`, так и `http://`/`https://`).

### 9.2. Основные команды CLI (`rush-pkg`)
Реализованные в бинарнике [`crates/rush-pkg/src/bin/rush-pkg.rs`](../crates/rush-pkg/src/bin/rush-pkg.rs) с глобальной базовой директорией `$RUSH_HOME` / `~/.rush`:
- `~/.rush/packages/` — глобальный read-only CAS пакетов (`sha256/<2hex>/<64hex>/`);
- `~/.rush/git/` — bare Git-зеркала (с `--filter=blob:none` для поддерживаемых remote URL) и неизменяемые дисковые кэши метаданных коммитов (`meta/<2hex>/<key>.meta`, формат `RGM2` с реальным `api_hash` из AST/поверхности `.r`) и workspace-индексов монорепо (`ws/<2hex>/<key>.ws`, формат `RWS1`);
- `~/.rush/cache/` — L2-кэш интерфейсов (`iface/`) и L3-кэш байткода (`bc/`) с early cutoff по `api_hash`.

Поддержанные команды:
- `rush-pkg init <@scope/name>` — инициализация `rush.pkg` и `src/lib.r`.
- `rush-pkg add <@scope/name> --git <url> (--version | --channel | --branch | --rev | --tag)` — добавление Git-зависимости с валидацией манифеста.
- `rush-pkg sync [--frozen] [--offline]` — разрешение графа (или строгое воспроизведение из `rush.lock` и `~/.rush/packages` / `vendor/`), потоковое чтение деревьев через `git cat-file --batch`, ленивая загрузка только выбранных версий и параллельная верификация `ModuleBundle`.
- `rush-pkg update [--dry-run]` — обновление до актуальных версий в пределах эпохи с автоматическим контролем epoch-каналов (`verify_channel_update` блокирует breaking MAJOR-изменения) и отчётом об изменении реального `api_hash` и `capabilities`.
- `rush-pkg why <pkg> [--offline]` / `rush-pkg caps [--offline]` — аудит путей зависимостей и прав хоста.
- `rush-pkg verify [--check-tags] [--verify-signatures]` — проверка целостности всех записей `rush.lock` в CAS, сверка с удалёнными Git-тегами (защита от force-push `TagMoved`) и проверка подписей тегов через `git verify-tag`.
- `rush-pkg check-semver (--old <dir> | --base-tag <tag>) [--subdir <path>] [--next <ver>]` — Machine-Checked SemVer и проверка утечек приватных зависимостей прямо по исходникам `.r`.
- `rush-pkg workspace [list | check]` — топологический обход участников `[workspace] members` и пакетная проверка манифестов и утечек приватных типов.
- `rush-pkg release [--subdir <path>] [--apply] [--sign]` — автоматическое планирование и тегирование релизов по Machine-Checked SemVer в одиночных репо и монорепозиториях (`<subdir>/vX.Y.Z` только для изменившихся пакетов).
- `rush-pkg build-plan [--offline]` — топологический план инкрементальной L2/L3-сборки (`HIT`/`REBUILD`) с early cutoff по `api_hash`.
- `rush-pkg publish [--registry <dir|url>] [--version <ver>] [--token <tok> | --token-env <VAR>]` — публикация в локальный `SparseRegistry` или по HTTP(S) `POST /api/v1/publish` с Bearer-авторизацией, проверкой утечек, клиентским/серверным Machine-Checked SemVer и записью в `index/v1` + `log/transparency.ndjson` (без `--registry` выбирается эндпоинт из `[registries]`).
- `rush-pkg registry verify --registry <dir|url>` — сквозная проверка цепочки Transparency Log и Merkle-хэшей всех `.rpkg`-архивов (локально и по HTTP/HTTPS).
- `rush-pkg vendor [--out <dir>]` / `rush-pkg gc` — оффлайн-экспорт замкнутого подмножества CAS и сборка мусора неиспользуемых записей.
- `rush-pkg bundle [--offline] [-o app.rbundle] [--emit-program <path>]` — сборка запечатанного `ModuleBundle` (включая `public_submodules` и изолированные `import.<alias>.<submod>`).
- `rush-pkg check` / `build [--emit-asm]` / `run [-- ARGS...]` — сборка запечатанного `ModuleBundle` в топологически упорядоченную единицу компиляции (поддерживает и `rush.pkg`, и `Rush.toml`) и запуск нативного компилятора `rush` (с автоматической выдачей `--io` только при наличии выданных `capabilities`).

---

## 10. Архитектура прототипа `crates/rush-pkg` и дорожная карта

Прототип реализован в крейте [`crates/rush-pkg`](../crates/rush-pkg/Cargo.toml) без внешних runtime-зависимостей (`std` only, `#![forbid(unsafe_code)]`):

```text
crates/rush-pkg/src/
  ├── hash.rs          # FIPS 180-4 SHA-256, ContentHash, канонический Merkle-хеш дерева
  ├── core.rs          # PackageId (@scope/name), Version, ApiEpoch, VersionReq, CapabilitySet
  ├── api.rs           # ApiSnapshot, api_hash, leaked-private-dependency, Machine-Checked SemVer
  ├── surface.rs       # Экстрактор публичного API из .r-исходников (fn, struct, enum, const, export, mod/pub mod)
  ├── git/             # Децентрализованные Git-источники (types, store RGM2/RWS1/--filter=blob:none, index)
  ├── manifest.rs      # Парсер/валидатор rush.pkg (включая git-зависимости, [registries] и [overrides]) и rush.lock
  ├── resolver.rs      # MVS + Latest, cooldown/yank/advisory фильтры, SourceOriginConflict, PubGrub-отчёты
  ├── bundle.rs        # Параллельная верификация и сборка ModuleBundle, public_submodules, ImportMap, filter_host_capabilities
  ├── store.rs         # Файловый read-only CAS (~/.rush/packages), vendor, gc, read_dir_tree
  ├── cache.rs         # L2/L3 BuildCache (~/.rush/cache) с топологическими слоями и early cutoff по api_hash
  ├── registry.rs      # SparseRegistry + HttpSparseRegistry (ETag/304), ScopedRegistryRouter, архивы RPKG1, Transparency Log
  ├── ops.rs           # Операции проекта (init, add, sync, update, why/caps, verify, check-semver, workspace, release, build-plan, vendor, gc, bundle)
  ├── lib.rs           # Публичный API крейта и реэкспорты
  └── bin/rush-pkg.rs  # Рабочий CLI-бинарник
```

### Дорожная карта внедрения
1. **Этап 1 (реализован)**: `rush.pkg`/`rush.lock`, децентрализованный `GitStore`/`GitPackageIndex`, `MVS` + `PubGrub`-диагностика, `ApiSnapshot` + Machine-Checked SemVer, capability-аудит, сборка и tamper-check `ModuleBundle`.
2. **Этап 2 (реализован)**: глобальная директория `~/.rush/packages`, файловый read-only `CasStore`, `git cat-file --batch`, ленивая загрузка деревьев, параллельная верификация `ModuleBundle`, `BuildCache` (L2/L3 + early cutoff), `ops`-слой с `[overrides]`, `--frozen`/`--offline`, `vendor`, `gc` и CLI `rush-pkg`.
3. **Этап 3 (реализован)**: парсер публичного API `surface.rs` по исходникам `.r`, реальный `api_hash` в `RGM2` и оверрайдах, автоматический `verify_channel_update` в `update`, команды `check-semver`, `workspace list/check`, `release`, `build-plan` и `ModuleBundle::filter_host_capabilities`.
4. **Этап 4 (реализован)**: проверка подписей Git-тегов (`verify --verify-signatures`), Sparse Index + архивы `RPKG1` + `publish` + hash-chained Transparency Log (`registry verify`).
5. **Этап 5 (реализован)**: HTTP/HTTPS-клиент `HttpSparseRegistry` (`ETag`/`If-None-Match`/`304`, защита заголовков и `Content-Length`, сессионный кэш хэшей, телеметрия `take_last_error`), строгий `ScopedRegistryRouter` без fallback для `[registries]`, сквозная маршрутизация `why`/`caps` (`resolve_project_graph`), а также многофайловые подмодули `mod`/`pub mod`/`export mod` с отображением `public_submodules` в `rush-pkg bundle`.
6. **Этап 6 (реализован)**: удалённый HTTP(S) `rush-pkg publish` (`POST /api/v1/publish` с Bearer-авторизацией через `--token`/`--token-env`/`RUSH_REGISTRY_TOKEN` и роутингом `[registries]`), приёмщик `SparseRegistry::accept_rpkg_publish`, единая поддержка `Rush.toml` + локальных `{ path = "..." }` зависимостей, генерация единой программы `ModuleBundle::emit_rush_program`, команды `check` / `build` / `run` с capability-gate (`--io`) и мост `rush pkg` в `rush/tools/pkg/main.r`.

Интеграция с нативным компилятором `rush` и единой совместимостью `Rush.toml` ↔ `rush.pkg` полностью подключена: команды `rush pkg ...` и проектная работа с `rush.pkg` напрямую делегируются из `tools/pkg/main.r` в `rush-pkg`, а `ModuleBundle::emit_rush_program` компилируется и исполняется нативным `rush`.
