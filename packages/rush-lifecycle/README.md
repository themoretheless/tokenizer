# `rush_lifecycle` — ленивая инициализация, потокобезопасные синглтоны и LIFO-скоупы для явного DI на Rush 0.1.0

Пакет предоставляет примитивы управления временем жизни зависимостей без рантайм-контейнера:

1. **`OnceCell<T>`** — однократная инициализация скалярных значений (`int`, `float`, `str`): `once_cell_new`, `is_init`, `set`, `get_or`, `reset`.
2. **`LazyInt<F>` / `LazyFloat<F>` / `LazyStr<F>`** — статически мономорфизированная ленивая инициализация поверх трейтов `LazyInitInt`, `LazyInitFloat`, `LazyInitStr` (без динамической диспетчеризации). Создаются литералом:
   ```rush
   mut lazy_tx = LazyInt<TxOpener> { factory: TxOpener { ... }, value: 0, initialized: 0 }
   ```
3. **`DynLazyInt` / `DynLazyFloat` / `DynLazyStr`** — ленивые провайдеры с подменой фабрики в рантайме через `dyn Trait` (`dyn_lazy_int`, `dyn_lazy_float`, `dyn_lazy_str`).
4. **`SyncOnceInt` / `SyncOnceFloat`** — многопоточные (`Mutex<i64_buf>` / `Mutex<f64_buf>`) однократные ячейки для singleton-сервисов на нескольких потоках (`sync_once_int_new`, `sync_once_int_init`, `sync_once_float_new`, `get_or_set`, `get_or`, `is_init`, `init_count`, `reset`).
5. **`Scope` + `Disposable`** — скоуп запроса/транзакции с фиксированной ёмкостью и идемпотентным освобождением ресурсов в строгом обратном порядке (**LIFO**): `scope_new`, `scope_register`, `scope_close`, `scope_is_closed`, `scope_count`, `scope_cap`, `scope_error_count`.

## Пример: Singleton + Scoped + Lazy без DI-контейнера

```rush
// 1. Singleton-уровень: состояние пула соединений живёт всё время приложения
let pool_state = db_pool_state_new()

// 2. Scoped-уровень: создаётся на каждый запрос
mut sc = scope_new(4)
mut lazy_tx = LazyInt<TxOpener> {
    factory: TxOpener { pool_state: pool_state, sc: sc },
    value: 0,
    initialized: 0
}

// Если запрос только читает кэш и не зовёт lazy_tx.get(), транзакция БД не откроется.
// Если lazy_tx.get() вызван несколькими сервисами, откроется 1 транзакция и сама закоммитится в scope_close(sc).
let errs = scope_close(sc)
```

## Структура пакета

- [Rush.toml](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-lifecycle/Rush.toml) — манифест библиотеки (`kind = "lib"`, `rush = "^0.1.0"`)
- [src/lib.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-lifecycle/src/lib.r) — реализация (`OnceCell<T>`, `Lazy*`, `DynLazy*`, `SyncOnce*`, `Scope`, `Disposable`)
- [tests/test.r](file:///Users/themoretheless/Documents/Sources/tokenizer/packages/rush-lifecycle/tests/test.r) — тесты (скалярный `OnceCell`, статический и `dyn` lazy, многопоточный `SyncOnce` на 4 потоках, LIFO `Scope` и end-to-end DI-запрос)

## Проверка (check, JIT и ARM64 AOT)

```sh
/Users/themoretheless/Documents/Sources/rush/build/rush --check packages/rush-lifecycle/src/lib.r
cat packages/rush-lifecycle/src/lib.r packages/rush-lifecycle/tests/test.r > /tmp/rush_lifecycle_suite.r
/Users/themoretheless/Documents/Sources/rush/build/rush --check /tmp/rush_lifecycle_suite.r
/Users/themoretheless/Documents/Sources/rush/build/rush --threads 4 /tmp/rush_lifecycle_suite.r
/Users/themoretheless/Documents/Sources/rush/build/rush --emit-asm /tmp/rush_lifecycle_suite.r > /tmp/rush_lifecycle_suite.s
clang -arch arm64 -Wl,-dead_strip /tmp/rush_lifecycle_suite.s \
  /Users/themoretheless/Documents/Sources/rush/build/obj/aot_main.o \
  /Users/themoretheless/Documents/Sources/rush/build/librush_asm.a -o /tmp/rush_lifecycle_suite_aot
/tmp/rush_lifecycle_suite_aot
```
