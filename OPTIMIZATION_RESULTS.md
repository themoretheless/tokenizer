# Результаты применения оптимизаций tokenizer

## Дата: 2026-10-02

---

## 1. Компилятор оптимизации (ЗАВЕРШЕНО)

**Файл:** `.cargo/config.toml`

### Примененные изменения
```toml
[profile.release]
opt-level = 3          # Maximum optimization
lto = "fat"            # Whole-program link-time optimization
codegen-units = 1      # Single codegen unit
panic = "abort"        # Remove panic overhead
strip = true           # Remove debug symbols

[profile.bench]
lto = "fat"
codegen-units = 1
opt-level = 3
debug = true           # Stack traces for profiling
```

### Результаты бенчмарка

| Dataset | Operation | Baseline | After Config | Improvement |
|---------|-----------|----------|--------------|-------------|
| small   | lex       | 217.6 ns | 210.9 ns     | **-3%** ✅ |
| small   | parse     | 425.3 ns | 423.7 ns     | -0.4% |
| small   | tokenize  | 514.4 ns | 468.6 ns     | **-9%** ✅ |
| unicode | tokenize  | 69076 ns | 62321 ns     | **-10%** ✅ |
| large   | tokenize  | 571971 ns| 537773 ns    | **-6%** ✅ |
| deep    | tokenize  | 5069.5 ns| 4440.2 ns    | **-12%** ✅ |

**Total improvement:** 5-12% across all datasets

### Пропускная способность (throughput)

| Dataset | Before MiB/s | After MiB/s | Change |
|---------|--------------|-------------|--------|
| small   | 306.8        | 316.5       | +3.2% |
| unicode | 618.9        | 639.3       | +3.3% |
| large   | 557.8        | 585.6       | +5.0% |

---

Дальнейшие задачи оптимизации `tokenizer-json` и ядра перенесены в единый план [`PLAN.md`](PLAN.md).
