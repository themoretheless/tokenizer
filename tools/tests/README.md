# airbug-rush

Быстрый, расширяемый мульти-фреймворковый движок тестирования и микробенчмарков на **100% чистом Rush** (ARM64 AOT, без Python/curl), интегрированный в стандартную библиотеку языка через `use airbug`.

## Возможности
- **Выбор тест-фреймворка:** `--engine auto|rush|cargo|nextest|pytest|vitest|jest|go|dotnet|tap|custom|<plugin>`
- **Запуск нескольких фреймворков за один прогон:** `--engines rush,cargo,tap` → единая консоль, HTML, JSON и JUnit XML
- **Декларативная расширяемость (`airbug.toml` / `.airbug/plugins/*.toml` / `~/.airbug/plugins/*.toml` / `--plugin`):**
  - `[engine.<name>]` — свои раннеры с `cmd`, `detect_file`, `filter_flag`, `tag_flag`, `cwd`, `junit_file`, `env`, `retries`, `parser`
  - `[profile.<name>]` — пресеты для CI/локальных прогонов (`--profile ci`)
  - `[hooks]` — lifecycle-хуки `before_run`, `after_run`, `before_engine`, `after_engine` с шаблонами `{root}`, `{engine}`, `{run_dir}`, `{report_json}`, `{passed}`, `{failed}`, `{total}`
  - `[defect.<rule>]` — пользовательские правила классификации ошибок по подстрокам (`contains`, `category`, `rule`)
  - `[reporter.<name>]` — пользовательские репортёры + прямой запуск `--reporter ./script.sh`
- **Гибкие входные парсеры (`--parser` / `parser = ...`):** `airbug`, `tap`, `junit` (входной JUnit XML + `junit_file`), `cargo`, `nextest`, `pytest`, `go`, `dotnet`, `vitest`, `jest`, `auto`, а также внешние плагин-парсеры `cmd:<script>` (stdin → `@@AIRBUG|...` / TAP / JUnit)
- **Нативная библиотека [lib/airbug.r](lib/airbug.r):**
  - `ab_suite`, `ab_probe`, `ab_test`, `ab_skip`, `ab_step`, `ab_meta`, `ab_tag`, `ab_attach`
  - Rich assertions (`ab_ok/eq/ne/lt/le/gt/ge/approx/str_eq/str_has/buf_eq/sorted/unique/subset`) + мягкий `AbCheck`
  - Seeded RNG (`ab_rng`), граничные значения (`ab_boundaries_i64`), Property-based testing + автоматический shrinking (`AbProp`)
  - Mocks, captures, `ab_returns_seq`, cross-method `AbSeq` (`CallSequence`)
  - Fake clock (`AbClock`), файловые снапшоты (`ab_snap`, `--update-snapshots`)
  - Встроенный микробенчмарк (`AbBench` с расчётом median/min/max/mean/sd/ops/s и контролем регрессии)
- **Встроенный движок бенчмарков (`airbug-rush bench`, уровень BenchmarkDotNet):**
  - Нативные Rush-бенчи (`benches/bench_*.r`), нативный CLI-бенчмаркер (`--engine shell`), а также `cargo`, `criterion`, `go` (`-benchmem`), `airbug` и плагины
  - BDN-статистика и фильтры: Tukey-очистка выбросов (`--outliers remove-upper|remove-lower|remove-all|dont-remove`), Q1/Median/Q3/P95/P99, Mean, StdDev, 99.9% CI Error, Job-пресеты (`--job dry|short|default|long`), `[Params]` (`ab_bench_params`), `[Baseline]` (`ab_bench_baseline` → Ratio & Rank), `[MemoryDiagnoser]` (`ab_bench_alloc`), `ab_black_box`, `ab_bench_pause`/`ab_bench_resume`
  - Экспорт в Markdown-таблицу (`--md`, `benchmarks.md`), CSV (`--csv`, `benchmarks.csv`), HTML и JSON; сохранение и сравнение с бейзлайном (`--save-baseline`, `--compare`, `--gate`)
- **OpenTelemetry (логи, трейсы, метрики) + локальный оркестратор Rush Hub (`hub` / `dev` / `up` / `dashboard`):**
  - В тестах Rush: `ab_log(s, lvl, msg)`, `ab_metric(s, name, val, unit)`, `ab_span_start` / `ab_span_end`
  - Автоэкспорт `otel-traces.json`, `otel-metrics.json`, `otel-logs.json` (OTLP/JSON) + отправка на `--otlp-endpoint` / `OTEL_EXPORTER_OTLP_ENDPOINT`
  - `[service.<name>]` / `[app.<name>]` в `airbug.toml` (`cmd`, `cwd`, `port`, `url`, `health`, `env`, `depends_on`) → `rush hub --port 4318` / `rush dev --port 4318` поднимает сервисы и десктопные приложения локально, принимает OTLP HTTP/JSON и открывает интерактивный Rush Hub Web Dashboard
- **Airbug Hub формат:** пишет `.airbug/runs/<id>/{manifest.json,progress.json,report.json,output.log,index.html}` + `--junit`, `--json`, `--html`, `--retries N` (`flaky`).

## Команды и запуск
```bash
make
./build/airbug-rush init --root .
./build/airbug-rush list --root .
./build/airbug-rush plugins --root .
./build/airbug-rush up --port 4318 --root .
./build/airbug-rush --engine rush --otlp-endpoint http://127.0.0.1:4318
./build/airbug-rush bench --engine rush --save-baseline v1
```
