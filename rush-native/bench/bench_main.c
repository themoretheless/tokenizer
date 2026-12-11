#include "rush.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static volatile double g_sink_f = 0.0;
static volatile int64_t g_sink_i = 0;

static uint64_t thread_cpu_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static uint64_t wall_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static int cmp_double(const void *a, const void *b) {
    double da = *(const double *)a, db = *(const double *)b;
    return (da > db) - (da < db);
}

#define MEASURE_US(iters, expr) ({ \
    bool use_cpu = getenv("RUSH_BENCH_CPU_TIME") != NULL; \
    for (size_t _w = 0; _w < 5; _w++) { expr; } \
    double _samples[7]; \
    for (int _s = 0; _s < 7; _s++) { \
        uint64_t _t0 = use_cpu ? thread_cpu_ns() : wall_ns(); \
        for (size_t _k = 0; _k < (iters); _k++) { expr; } \
        uint64_t _t1 = use_cpu ? thread_cpu_ns() : wall_ns(); \
        _samples[_s] = (double)(_t1 - _t0) / 1000.0 / (double)(iters); \
    } \
    qsort(_samples, 7, sizeof(double), cmp_double); \
    _samples[3]; \
})

__attribute__((noinline))
static int64_t c_fib(int64_t n) {
    if (n <= 1) return n;
    return c_fib(n - 1) + c_fib(n - 2);
}

__attribute__((noinline))
static double c_branch_loop(int64_t limit) {
    double acc = 0.0;
    for (int64_t i = 0; i < limit; i++) {
        if ((i & 1) == 0) acc += (double)(i * 3);
        else acc -= (double)i;
    }
    return acc;
}

__attribute__((noinline))
static double c_math_locals(int64_t limit) {
    double acc = 1.0;
    for (int64_t i = 1; i < limit; i++) {
        double term = (double)((i * 3 + 7) % 17);
        acc = fmod(acc * 1.01 + term, 1000.0);
    }
    return acc;
}

__attribute__((noinline))
static double c_lazy_pipeline(int64_t limit) {
    double sum = 0.0;
    for (int64_t i = 0; i < limit; i++) {
        double v = (double)i * 2.0;
        if (fmod(v, 3.0) == 0.0) sum += v;
    }
    return sum;
}

__attribute__((noinline))
static double c_closures_upvalue(int64_t steps, double step) {
    double n = 0.0;
    double total = 0.0;
    for (int64_t i = 0; i < steps; i++) {
        n += step;
        total += n;
    }
    return total;
}

typedef struct { double x, y, z, w; } CParticle;

__attribute__((noinline))
static double c_structs_vec3(int64_t steps) {
    double acc = 0.0;
    for (int64_t i = 0; i < steps; i++) {
        double x = (double)i * 0.01;
        CParticle p = {x, sin(x), cos(x), 1.5};
        double dot = p.x * p.x + p.y * p.y + p.z * p.z;
        acc += dot * p.w;
    }
    return acc;
}

__attribute__((noinline))
static double c_step_frame(double cur) {
    double a = cur * 2.0;
    double b = a + 5.0;
    return a + b;
}

__attribute__((noinline))
static double c_arena_scratch(int64_t frames) {
    double total = 0.0;
    for (int64_t i = 0; i < frames; i++) {
        total += c_step_frame((double)i);
    }
    return total;
}

static double res_num(const RushResult *r) {
    return r->kind == RUSH_KIND_INT ? (double)r->as_int : r->as_float;
}

static double fn_c_fib(void) { int64_t v = 18; g_sink_i = v; return (double)c_fib(g_sink_i); }
static double fn_c_branch(void) { int64_t v = 2000; g_sink_i = v; return c_branch_loop(g_sink_i); }
static double fn_c_math(void) { int64_t v = 1000; g_sink_i = v; return c_math_locals(g_sink_i); }
static double fn_c_pipe(void) { int64_t v = 2000; g_sink_i = v; return c_lazy_pipeline(g_sink_i); }
static double fn_c_clos(void) { int64_t v = 1000; g_sink_i = v; g_sink_f = 3.0; return c_closures_upvalue(g_sink_i, g_sink_f); }
static double fn_c_struct(void) { int64_t v = 500; g_sink_i = v; return c_structs_vec3(g_sink_i); }
static double fn_c_arena(void) { int64_t v = 500; g_sink_i = v; return c_arena_scratch(g_sink_i); }

int main(void) {
    const RushIsaInfo *isa = rush_isa_detect();
    printf("Rush Native Engine Benchmark · %s · %s · CPU_TIME=%d\n",
           isa->arch, isa->cpu_brand, getenv("RUSH_BENCH_CPU_TIME") != NULL);
    printf("scenario\tC23 (us)\tJIT (us)\tVM (us)\tJIT/C23\tVM/JIT\tJIT compile (us)\tVM compile (us)\n");

    struct Spec {
        const char *name;
        const char *src;
        uint64_t budget;
        size_t c_iters;
        size_t jit_iters;
        size_t vm_iters;
        double (*c_fn)(void);
    };

    struct Spec specs[] = {
        {
            "1. fib(18)",
            "fn fib(n: int) -> int {\n  if n <= 1 { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfib(18)",
            1000000, 1000, 1000, 30, fn_c_fib
        },
        {
            "2. branch_loop (2000 iters)",
            "mut acc = 0\nfor i in range_iter(0, 2000) {\n  if i % 2 == 0 { acc += i * 3 } else { acc -= i }\n}\nacc",
            500000, 20000, 5000, 100, fn_c_branch
        },
        {
            "3. math_locals (1000 iters)",
            "mut acc = 1.0\nfor i in range_iter(1, 1000) {\n  let term = (i * 3 + 7) % 17\n  acc = (acc * 1.01 + term) % 1000.0\n}\nacc",
            500000, 5000, 5000, 100, fn_c_math
        },
        {
            "4. lazy_pipeline (2000 items)",
            "range_iter(0, 2000) | map(x => x * 2) | filter(x => x % 3 == 0) | fold(0, (s, x) => s + x)",
            500000, 20000, 5000, 80, fn_c_pipe
        },
        {
            "5. closures_upvalue (1000 calls)",
            "fn make_counter(step) {\n  mut n = 0\n  return () => n += step\n}\nconst next = make_counter(3)\nmut total = 0\nfor i in range_iter(0, 1000) { total += next() }\ntotal",
            500000, 20000, 5000, 80, fn_c_clos
        },
        {
            "6. structs_vec3 (500 steps)",
            "struct Particle { pos: vec3, weight: f64 }\nmut acc = 0.0\nfor i in range_iter(0, 500) {\n  let x = i * 0.01\n  let p = Particle({ pos: vec3(x, sin(x), cos(x)), weight: 1.5 })\n  acc += dot(p.pos, p.pos) * p.weight\n}\nacc",
            500000, 5000, 2000, 60, fn_c_struct
        },
        {
            "7. arena_scratch (500 frames)",
            "const frame = arena('frame', 32, false, true)\nmut cur = 0\nfn step_frame() {\n  mut a = cur * 2\n  mut b = a + 5\n  return a + b\n}\nmut total = 0\nfor i in range_iter(0, 500) {\n  cur = i\n  total += arena_run(frame, step_frame)\n}\ntotal",
            500000, 20000, 5000, 80, fn_c_arena
        },
    };

    for (size_t i = 0; i < sizeof(specs) / sizeof(specs[0]); i++) {
        const struct Spec *sp = &specs[i];
        char *err = NULL;
        RushProgram *p = rush_compile(sp->src, NULL, 0, &err);
        if (!p || !rush_compile_jit(p)) {
            fprintf(stderr, "Failed to JIT compile %s: %s\n", sp->name, err ? err : "");
            return 1;
        }
        double expected = sp->c_fn();
        RushLimits lim = rush_limits_default(sp->budget);
        RushResult rjit = rush_exec_jit(p, lim);
        RushResult rvm = rush_exec_vm(p, lim);
        if (!rjit.ok || !rvm.ok || fabs(res_num(&rjit) - expected) > 1e-9 || fabs(res_num(&rvm) - expected) > 1e-9) {
            fprintf(stderr, "Parity mismatch on %s: C=%.15g JIT=%.15g VM=%.15g\n",
                    sp->name, expected, res_num(&rjit), res_num(&rvm));
            return 1;
        }
        rush_result_free(&rjit);
        rush_result_free(&rvm);

        double c_us = MEASURE_US(sp->c_iters, { g_sink_f = sp->c_fn(); });
        double jit_us = MEASURE_US(sp->jit_iters, {
            RushResult r = rush_exec_jit(p, lim);
            g_sink_f = res_num(&r);
            rush_result_free(&r);
        });
        double vm_us = MEASURE_US(sp->vm_iters, {
            RushResult r = rush_exec_vm(p, lim);
            g_sink_f = res_num(&r);
            rush_result_free(&r);
        });
        double jit_comp_us = MEASURE_US(200, {
            char *ce = NULL;
            RushProgram *tp = rush_compile(sp->src, NULL, 0, &ce);
            rush_compile_jit(tp);
            rush_program_free(tp);
        });
        double vm_comp_us = MEASURE_US(200, {
            char *ce = NULL;
            RushProgram *tp = rush_compile(sp->src, NULL, 0, &ce);
            rush_program_free(tp);
        });

        printf("%s\t%.4f\t%.4f\t%.3f\t%.2fx\t%.1fx\t%.2f\t%.2f\n",
               sp->name, c_us, jit_us, vm_us, jit_us / c_us, vm_us / jit_us, jit_comp_us, vm_comp_us);
        rush_program_free(p);
    }

    /* Multi-core Parallel & Async Wall-Time Benchmarks */
    printf("\nParallel & Async Multi-Core Benchmark (Wall Time · %u workers)\n", rush_runtime_num_threads());
    printf("scenario\tC23 1T (us)\tSeq JIT (us)\tPar JIT (us)\tPar VM (us)\tSeq/Par JIT\tPar/C23\n");

    #define MEASURE_WALL_US(iters, expr) ({ \
        for (size_t _w = 0; _w < 3; _w++) { expr; } \
        double _samples[5]; \
        for (int _s = 0; _s < 5; _s++) { \
            uint64_t _t0 = wall_ns(); \
            for (size_t _k = 0; _k < (iters); _k++) { expr; } \
            uint64_t _t1 = wall_ns(); \
            _samples[_s] = (double)(_t1 - _t0) / 1000.0 / (double)(iters); \
        } \
        qsort(_samples, 5, sizeof(double), cmp_double); \
        _samples[2]; \
    })

    /* 8. Parallel vs Sequential Pipeline Sum (200k items) */
    {
        const char *seq_src =
            "range_iter(0, 200000) | map(x => (x * 1.001 + 3.0) % 97.0) | filter(x => x > 10.0) | sum()";
        const char *par_src =
            "range_iter(0, 200000) | map(x => (x * 1.001 + 3.0) % 97.0) | filter(x => x > 10.0) | par_sum()";
        double c_exp = 0.0;
        for (int64_t i = 0; i < 200000; i++) {
            double v = fmod((double)i * 1.001 + 3.0, 97.0);
            if (v > 10.0) c_exp += v;
        }
        char *err = NULL;
        RushProgram *p_seq = rush_compile(seq_src, NULL, 0, &err);
        RushProgram *p_par = rush_compile(par_src, NULL, 0, &err);
        if (!p_seq || !p_par || !rush_compile_jit(p_seq) || !rush_compile_jit(p_par)) {
            fprintf(stderr, "Failed to compile parallel pipeline bench\n");
            return 1;
        }
        RushLimits lim = rush_limits_default(5000000ULL);
        RushResult r_sj = rush_exec_jit(p_seq, lim);
        RushResult r_pj = rush_exec_jit(p_par, lim);
        RushResult r_pv = rush_exec_vm(p_par, lim);
        if (!r_sj.ok || !r_pj.ok || !r_pv.ok ||
            fabs(res_num(&r_sj) - c_exp) > 1e-3 ||
            fabs(res_num(&r_pj) - c_exp) > 1e-3 ||
            fabs(res_num(&r_pv) - c_exp) > 1e-3) {
            fprintf(stderr, "Parity mismatch on par_pipeline_sum\n");
            return 1;
        }
        rush_result_free(&r_sj);
        rush_result_free(&r_pj);
        rush_result_free(&r_pv);

        double c_us = MEASURE_WALL_US(10, {
            double sum = 0.0;
            for (int64_t i = 0; i < 200000; i++) {
                double v = fmod((double)i * 1.001 + 3.0, 97.0);
                if (v > 10.0) sum += v;
            }
            g_sink_f = sum;
        });
        double sj_us = MEASURE_WALL_US(10, {
            RushResult r = rush_exec_jit(p_seq, lim); g_sink_f = res_num(&r); rush_result_free(&r);
        });
        double pj_us = MEASURE_WALL_US(10, {
            RushResult r = rush_exec_jit(p_par, lim); g_sink_f = res_num(&r); rush_result_free(&r);
        });
        double pv_us = MEASURE_WALL_US(3, {
            RushResult r = rush_exec_vm(p_par, lim); g_sink_f = res_num(&r); rush_result_free(&r);
        });
        printf("8. par_pipeline_sum (200k)\t%.3f\t%.3f\t%.3f\t%.3f\t%.2fx\t%.2fx\n",
               c_us, sj_us, pj_us, pv_us, sj_us / pj_us, pj_us / c_us);
        rush_program_free(p_seq);
        rush_program_free(p_par);
    }

    /* 9. Fork-Join Parallel Fib(30) */
    {
        const char *seq_src =
            "fn fib(n: int) -> int {\n  if n <= 1 { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfib(30)\n";
        const char *par_src =
            "fn seq_fib(n: int) -> int {\n  if n <= 1 { return n }\n  return seq_fib(n - 1) + seq_fib(n - 2)\n}\n"
            "fn par_fib(n: int) -> int {\n  if n <= 20 { return seq_fib(n) }\n"
            "  let t = spawn par_fib(n - 1)\n  let b = par_fib(n - 2)\n  return (await t) + b\n}\npar_fib(30)\n";
        char *err = NULL;
        RushProgram *p_seq = rush_compile(seq_src, NULL, 0, &err);
        RushProgram *p_par = rush_compile(par_src, NULL, 0, &err);
        if (!p_seq || !p_par || !rush_compile_jit(p_seq) || !rush_compile_jit(p_par)) {
            fprintf(stderr, "Failed to compile par_fib bench\n");
            return 1;
        }
        RushLimits lim = rush_limits_default(20000000ULL);
        RushResult r_sj = rush_exec_jit(p_seq, lim);
        RushResult r_pj = rush_exec_jit(p_par, lim);
        if (!r_sj.ok || !r_pj.ok || r_sj.as_int != 832040 || r_pj.as_int != 832040) {
            fprintf(stderr, "Parity mismatch on par_fib(30)\n");
            return 1;
        }
        rush_result_free(&r_sj);
        rush_result_free(&r_pj);

        double c_us = MEASURE_WALL_US(10, { g_sink_i = c_fib(30); });
        double sj_us = MEASURE_WALL_US(10, {
            RushResult r = rush_exec_jit(p_seq, lim); g_sink_i = r.as_int; rush_result_free(&r);
        });
        double pj_us = MEASURE_WALL_US(10, {
            RushResult r = rush_exec_jit(p_par, lim); g_sink_i = r.as_int; rush_result_free(&r);
        });
        double pv_us = MEASURE_WALL_US(3, {
            RushResult r = rush_exec_vm(p_par, lim); g_sink_i = r.as_int; rush_result_free(&r);
        });
        printf("9. par_fib_forkjoin (30)\t%.3f\t%.3f\t%.3f\t%.3f\t%.2fx\t%.2fx\n",
               c_us, sj_us, pj_us, pv_us, sj_us / pj_us, pj_us / c_us);
        rush_program_free(p_seq);
        rush_program_free(p_par);
    }

    /* 10. Concurrent MPMC Channel Pipeline (1000 messages) */
    {
        const char *ch_src =
            "const ch = chan(64)\n"
            "let prod = spawn { for i in range_iter(0, 1000) { send(ch, int(i)) } }\n"
            "let cons = spawn {\n"
            "  mut s = 0\n"
            "  while true { match recv(ch) { Some(v) => s += v, None() => break } }\n"
            "  s\n"
            "}\n"
            "await prod\nclose(ch)\nawait cons\n";
        char *err = NULL;
        RushProgram *p_ch = rush_compile(ch_src, NULL, 0, &err);
        RushLimits lim = rush_limits_default(5000000ULL);
        RushResult rc = rush_exec_vm(p_ch, lim);
        if (!rc.ok || fabs(res_num(&rc) - 499500.0) > 1e-9) {
            fprintf(stderr, "Channel bench error: %s\n", rc.error ? rc.error : "bad val");
            return 1;
        }
        rush_result_free(&rc);
        double pv_us = MEASURE_WALL_US(10, {
            RushResult r = rush_exec_vm(p_ch, lim); g_sink_f = res_num(&r); rush_result_free(&r);
        });
        printf("10. async_channels (1k)\t-\t-\t-\t%.3f\t-\t-\n", pv_us);
        rush_program_free(p_ch);
    }
    return 0;
}
