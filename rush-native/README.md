# Rush Native Engine (`rush-native`)

Zero-Rust, standalone C23 native runtime, computed-goto VM, direct machine-code JIT, and AOT compiler for the Rush scripting language — built explicitly around modern CPU instructions (`-mcpu=native` on Apple Silicon / ARM64, `x86-64-v3` with AVX2+FMA3+BMI2+POPCNT+CRC32+LZCNT on x86-64).

## Architecture

- **Zero external runtime dependencies**: pure C23 linked only against `/usr/lib/libSystem.B.dylib` (no Rust, LLVM, or Cranelift).
- **Hardware ISA Gate (`src/isa.c`)**: validates required modern CPU features at startup (`NEON + FMA + CRC32 + LSE` on ARM64; `AVX2 + FMA3 + BMI2 + POPCNT + CRC32 + LZCNT` on x86-64).
- **Hardware-Accelerated Core**:
  - `src/intern.c`: CRC32 hardware string interner (`__crc32cd` / `_mm_crc32_u64`).
  - `src/simd_math.c`: explicit ARM64 NEON / x86-64 AVX2+FMA3 4-wide (`vec2`/`vec3`/`vec4`) & `mat4` vector kernels.
  - `src/lexer.c`: SIMD-accelerated indentation/interpolation lexer using NEON 16B / AVX2 32B block scanners.
  - `src/value.h` / `src/value.c`: 64-bit NaN-boxed `RushVal`.
- **Execution Tiers**:
  - **Computed-Goto VM (`src/vm.c`)**: direct-threaded dispatch with exact mixed `Int + exact-float` semantics, sequence pipelines, closures, modules, and arena scratchframes.
  - **Direct Machine-Code JIT**:
    - `src/jit_analyze.c`: worklist CFG analysis, type specialization, and `c + a * b` / `c - a * b` FMA fusion hints.
    - `src/jit_arm64.c`: direct ARM64 encoder emitting native scalar/NEON/FMA/LSE instructions (`fmadd`, `fmsub`, `fadd.2d`, `fmul.2d`, `fmla.2d`, `faddp.2d`, `ldarb`/`ldrb`, callee-saved register pinning, tail-call self loop).
    - `src/jit_x64.c`: x86-64-v3 VEX AVX2+FMA3+BMI2 machine-code emitter + self-test.
    - `src/disasm_arm64.c`: built-in ARM64 disassembler (`--disasm`).
  - **Async & Multi-Core Runtime (`src/runtime.c`)**: Chase-Lev work-stealing thread pool, structured concurrency (`spawn`/`await`, `task_all`, `task_race`), Vyukov lock-free bounded MPMC channels (`chan`/`send`/`recv`/`try_recv`/`close`), and parallel range/sequence pipelines (`par_sum`, `par_count`, `par_fold`, `par_map`, `par_for`).
  - **Native AOT (`src/aot.c`)**: compiles scripts to standalone executables via `clang`.

## Build, Test, Sanitizers & Cross-Check

Makefile (`Makefile`) and CMake (`CMakeLists.txt`) are provided:

```sh
# Clean build (clang -std=c23 -Wall -Wextra -Werror -Wstrict-prototypes -Wmissing-prototypes)
make -C rush-native clean && make -C rush-native all

# Unit, concurrency, and differential tests (13 suites)
make -C rush-native test

# AddressSanitizer + UndefinedBehaviorSanitizer tests
make -C rush-native test-asan

# Cross-check x86-64-v3 (AVX2+FMA3+BMI2+POPCNT+CRC32+LZCNT) on all C sources
make -C rush-native check-x64

# Benchmark C23 vs ARM64 JIT vs VM (CPU thread time)
make -C rush-native bench
```

## CLI Usage

```sh
./rush-native/build/rush [options] <script.r>
```

Options:
- `-e <expr>` — evaluate inline Rush source
- `--jit` — enable native JIT (default)
- `--no-jit` — force computed-goto VM only
- `--disasm` — disassemble JIT-compiled ARM64 machine code
- `--aot <out_bin>` — compile script to standalone native executable via `clang`
- `--check` — parse & compile without executing
- `--isa` — print detected modern CPU features
- `--steps <N>` — execution fuel budget (default `1000000`)
- `--depth <N>` — max call stack depth (default `512`)
- `--threads <N>` — worker thread pool size (default CPU count, minimum 4 on auto-detect)
- `--module <k=path>` — bind an imported module file

## Observed Benchmark Results

Measured via `make -C rush-native bench` (`RUSH_BENCH_CPU_TIME=1 ./build/rush_bench`) on `arm64 · Apple M4 Max` (all 7 workloads verified `< 1e-9` parity):

| Scenario | C23 (us) | JIT (us) | VM (us) | JIT/C23 | VM/JIT | JIT compile (us) | VM compile (us) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1. `fib(18)` | 8.4475 | 67.7781 | 485.554 | 8.02x | 7.2x | 74.99 | 4.42 |
| 2. `branch_loop (2000 iters)` | 4.2276 | 21.6555 | 164.505 | 5.12x | 7.6x | 50.38 | 3.22 |
| 3. `math_locals (1000 iters)` | 7.3892 | 24.9434 | 115.383 | 3.38x | 4.6x | 51.44 | 3.65 |
| 4. `lazy_pipeline (2000 items)` | 30.1549 | 29.7015 | 221.348 | 0.98x | 7.5x | 62.10 | 5.07 |
| 5. `closures_upvalue (1000 calls)` | 0.9631 | 10.8697 | 57.878 | 11.29x | 5.3x | 64.97 | 5.78 |
| 6. `structs_vec3 (500 steps)` | 4.0187 | 26.2448 | 132.769 | 6.53x | 5.1x | 55.78 | 6.12 |
| 7. `arena_scratch (500 frames)` | 0.6507 | 8.4944 | 63.302 | 13.05x | 7.5x | 71.85 | 5.66 |
