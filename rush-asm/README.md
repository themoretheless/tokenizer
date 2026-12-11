# `rush-asm` — 100% Pure ARM64 Assembly Native Engine for Rush

Полностью автономный нативный движок Rush на чистом ARM64 assembly (`.S`) для Apple Silicon без единого `.c`-файла и без зависимости от Rust. Единственная системная библиотека при линковке — `/usr/lib/libSystem.B.dylib`.

## Архитектура и файлы

- `src/defs.inc` — системные константы macOS ARM64 (`SYS_MAP_JIT_FLAGS`, `SYS_PROT_RWX`, `SYS_CLOCK_MONOTONIC_RAW`), смещения структур (`RushWorkDeque`, `RushTaskGroup`, `RushJitTask`, `RushChannel`, `RushToken`, `RushAsmResult`), коды токенов и типов.
- `src/io.S` — системный I/O (`_write`, `_open`/`_lseek`/`_read`), форматирование чисел (`i64`, `u64`, `f64`, hex), монотонное время (`_clock_gettime_nsec_np`) и рапорт ISA (`_rush_isa_report`).
- `src/simd.S` — векторизованное сканирование лексера (`_rush_simd_skip_ws`, `_rush_simd_scan_ident` через NEON 16B `cmeq` + `shrn` + `rbit`/`clz`), векторная математика NEON (`_rush_simd_vec4_dot`, `_rush_simd_vec4_add`, `_rush_simd_vec4_fma`, `_rush_simd_f64_sum` через `fmul`/`fmla.2d`/`faddp.2d`) и аппаратное хэширование CRC32 (`crc32cx`/`crc32cb`).
- `src/runtime.S` — многопоточный lock-free runtime:
  - пул потоков с work-stealing очередями Chase-Lev на ARMv8.1 LSE атомиках (`casal`, `ldaddal`, `swpal`);
  - структурированный параллелизм (`RushTaskGroup`, `_rush_jit_spawn`, `_rush_jit_await`, `_rush_task_all`, `_rush_task_race`);
  - ограниченный MPMC-канал Vyukov (`_rush_chan_create`, `_rush_chan_send`, `_rush_chan_recv`, `_rush_chan_close`, `_rush_chan_free`) на LSE `casal`;
  - многоядерный исполнитель диапазонов `_rush_par_range_exec` для `par_sum`, `par_count` и `par_for`.
- `src/lexer.S` — NEON-ускоренный лексер `_rush_lex`, преобразующий float-литералы в биты IEEE-754 (`_strtod`) и идентификаторы в хэши CRC32.
- `src/jit_compiler.S` — рекурсивно-нисходящий компилятор с прямым эмиттером машинного кода ARM64 в память `MAP_JIT` (`_pthread_jit_write_protect_np`, `_sys_icache_invalidate`), автоспециализацией `fn`/`async fn` под типы аргументов (`int64`/`float64`), аппаратным слиянием FMA (`fmadd`/`fmsub`), замыканиями для `spawn { ... }`, `par_for` и конвейеров `range_iter | map | filter | par_sum / par_count`, а также встроенный дизассемблер `_rush_asm_disasm`.
- `src/main.S` — CLI (`--isa`, `--disasm`, `--threads N`, `-e`, `<script.r>`).
- `tests/test_main.S` — 8 наборов тестов на чистом ARM64 `.S`.
- `bench/bench_main.S` — бенчмарки на чистом ARM64 `.S`.

## Современные инструкции ARM64

- **ARMv8.1 LSE**: `casal`, `ldaddal`, `swpal` (без цикла `ldaxr`/`stlxr`) в work-stealing пуле, группах задач и Vyukov MPMC-каналах.
- **NEON / AdvSIMD**: 16-байтовое сканирование пробелов и идентификаторов, двухполосная и горизонтальная редукция `fmla.2d`, `fadd.2d`, `faddp.2d`.
- **FMA**: автоматическая свёртка `c + a * b` в `fmadd d0, d1, d0, d2` и `c - a * b` в `fmsub d0, d1, d0, d2` прямо при JIT-кодогенерации.
- **CRC32**: `crc32cx` / `crc32cb` для быстрого хэширования имён переменных и функций.
- **Apple Silicon JIT & Runtime**: `MAP_JIT` (`0x1802`) + W^X переключатель `_pthread_jit_write_protect_np` + `_sys_icache_invalidate` + `yield`.

## Сборка, тесты и CLI

```sh
make -C rush-asm all
make -C rush-asm test
make -C rush-asm bench
```

Примеры запуска CLI:

```sh
./rush-asm/build/rush-asm --isa
./rush-asm/build/rush-asm --disasm -e 'fn f(a, b, c) { return c + a * b }; f(2.0, 3.0, 5.0)'
./rush-asm/build/rush-asm --threads 8 -e 'range_iter(0, 100000) | map(x => x * 2 + 1) | filter(y => y % 3 != 0) | par_sum()'
./rush-asm/build/rush-asm path/to/script.r
```

## Результаты бенчмарков (Apple M4 Max, 16 ядер)

| Бенчмарк | Метрика | Результат |
| --- | --- | --- |
| `par_pipeline_sum` (1M элементов) | `sum()` 1T ASM-JIT / `par_sum()` 16T | `4.80 ms` / `3.66 ms` (**1.31x** ускорение, результат `666667333333`) |
| `par_fib_forkjoin` (`fib(34)`) | 1T ASM-JIT / multi-core fork-join | `103.74 ms` / `14.77 ms` (**7.02x** ускорение, результат `5702887`) |
| `mpmc_channel_100k` (4P/4C, 100k сообщений) | пропускная способность / задержка | **10.01 M msgs/sec**, `99.90 ns/msg` (`9.99 ms`, сумма `1250050000`) |
| `neon_vec4_dot_1m` (1M вызовов) | общее время / на операцию | `1.25 ms` / **1.25 ns/dot** |
| `asm_jit_compile` (1000 компиляций) | время на компиляцию / размер кода | `218.36 us/compile`, `212 bytes` |
