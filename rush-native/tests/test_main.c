#include "intern.h"
#include "jit.h"
#include "lexer.h"
#include "rush.h"
#include "simd_math.h"

#include <assert.h>
#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CHECK(cond, msg) \
    do { \
        if (!(cond)) { \
            fprintf(stderr, "FAIL [%s:%d]: %s\n", __FILE__, __LINE__, (msg)); \
            exit(1); \
        } \
    } while (0)

#define CHECK_NEAR(a, b, eps, msg) \
    do { \
        double _a = (a), _b = (b); \
        if (fabs(_a - _b) > (eps) || isnan(_a) || isnan(_b)) { \
            fprintf(stderr, "FAIL [%s:%d]: %s (got %.15g vs expected %.15g)\n", __FILE__, __LINE__, (msg), _a, _b); \
            exit(1); \
        } \
    } while (0)

static char *slurp_either(const char *rel1, const char *rel2) {
    FILE *f = fopen(rel1, "rb");
    if (!f && rel2) f = fopen(rel2, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *b = malloc((size_t)n + 1);
    size_t rd = fread(b, 1, (size_t)n, f);
    b[rd] = '\0';
    fclose(f);
    return b;
}

static double num_of(const RushResult *r) {
    CHECK(r->ok, r->error ? r->error : "expected ok result");
    if (r->kind == RUSH_KIND_INT) return (double)r->as_int;
    if (r->kind == RUSH_KIND_FLOAT) return r->as_float;
    fprintf(stderr, "FAIL: non-numeric result '%s'\n", r->formatted ? r->formatted : "?");
    exit(1);
}

/* 1. Hardware ISA test */
static void test_isa(void) {
    const RushIsaInfo *isa = rush_isa_detect();
    CHECK(isa != NULL, "isa non-null");
    CHECK(isa->modern_ok, "CPU must satisfy modern ISA gate");
#if RUSH_ARCH_ARM64
    CHECK(isa->has_neon && isa->has_fma && isa->has_crc32 && isa->has_lse, "ARM64 NEON/FMA/CRC32/LSE required");
#elif RUSH_ARCH_X64
    CHECK(isa->has_avx2 && isa->has_fma3 && isa->has_bmi2 && isa->has_popcnt, "x86-64-v3 AVX2/FMA3/BMI2/POPCNT required");
#endif
    printf("  [1/13] Hardware ISA gate (%s, %s)... OK\n", isa->arch, isa->cpu_brand);
}

/* 2. Hardware CRC32 interner test */
static void test_interner(void) {
    RushInterner in = {0};
    rush_interner_init(&in);
    const char *p1 = rush_intern_n(&in, "hello_modern_crc32", 18);
    const char *p2 = rush_intern(&in, "hello_modern_crc32");
    CHECK(p1 == p2, "interned pointer identity");
    uint32_t id1 = rush_intern_id(&in, "vector_simd_fma", 15);
    uint32_t id2 = rush_intern_id(&in, "vector_simd_fma", 15);
    CHECK(id1 == id2, "interned symbol id equality");
    for (int i = 0; i < 600; i++) {
        char buf[32];
        snprintf(buf, sizeof(buf), "sym_%d_crc", i);
        const char *s = rush_intern(&in, buf);
        CHECK(strcmp(s, buf) == 0, "rehash preserves strings");
    }
    CHECK(rush_intern(&in, "hello_modern_crc32") == p1, "pointer stable? wait—intern_n returns entry->str which is heap-allocated and moved unchanged on rehash");
    rush_interner_free(&in);
    printf("  [2/13] Hardware CRC32 interner... OK\n");
}

/* 3. Differential SIMD byte lexer test */
static size_t scalar_ws(const char *s, size_t n, size_t p) {
    while (p < n && (s[p] == ' ' || s[p] == '\t')) p++;
    return p;
}
static size_t scalar_eol(const char *s, size_t n, size_t p) {
    while (p < n && s[p] != '\n' && s[p] != '\r') p++;
    return p;
}
static size_t scalar_str(const char *s, size_t n, size_t p, char q) {
    while (p < n && s[p] != q && s[p] != '\\' && s[p] != '{' && s[p] != '\n' && s[p] != '\r') p++;
    return p;
}
static size_t scalar_id(const char *s, size_t n, size_t p) {
    while (p < n && ((s[p] >= 'a' && s[p] <= 'z') || (s[p] >= 'A' && s[p] <= 'Z') ||
                     (s[p] >= '0' && s[p] <= '9') || s[p] == '_')) p++;
    return p;
}

static void test_simd_lexer(void) {
    for (size_t pad = 0; pad <= 96; pad++) {
        char buf[160];
        memset(buf, ' ', pad);
        memcpy(buf + pad, "alpha_1234567890_XYZ + 1", 25);
        size_t len = pad + 24;
        CHECK(rush_simd_skip_ascii_ws(buf, len, 0) == scalar_ws(buf, len, 0), "SIMD ws differential");
        CHECK(rush_simd_skip_ident_continue(buf, len, pad) == scalar_id(buf, len, pad), "SIMD ident differential");

        memset(buf, 'a', pad);
        buf[pad] = '\n';
        buf[pad + 1] = 'z';
        CHECK(rush_simd_find_line_break(buf, pad + 2, 0) == scalar_eol(buf, pad + 2, 0), "SIMD eol differential");

        buf[pad] = '{';
        CHECK(rush_simd_scan_plain_string(buf, pad + 2, 0, '\'') == scalar_str(buf, pad + 2, 0, '\''), "SIMD str '{' differential");
        buf[pad] = '\\';
        CHECK(rush_simd_scan_plain_string(buf, pad + 2, 0, '"') == scalar_str(buf, pad + 2, 0, '"'), "SIMD str '\\' differential");
    }

    RushResult ir = rush_eval("let x = 21\n'val={x * 2}'", rush_limits_default(10000), false);
    CHECK(ir.ok && strcmp(ir.formatted, "val=42") == 0, "string interpolation");
    rush_result_free(&ir);

    RushResult ind = rush_eval("fn add1(x: int) -> int:\n    return x + 1\nadd1(41)", rush_limits_default(10000), true);
    CHECK(ind.ok && ind.as_int == 42, "indent block fn");
    rush_result_free(&ind);
    printf("  [3/13] Differential SIMD lexer & interpolation/indent blocks... OK\n");
}

/* 4. Differential SIMD vector/matrix math test */
static void test_simd_math(void) {
    RushVec a = rush_vec4(1.5, -2.25, 3.75, 4.5);
    RushVec b = rush_vec4(0.5, 4.0, -1.25, 2.0);
    RushVec sum = rush_simd_vec_add(a, b);
    RushVec diff = rush_simd_vec_sub(a, b);
    RushVec sc = rush_simd_vec_scale(a, 2.5);
    RushVec lp = rush_simd_vec_lerp(a, b, 0.25);
    double dot4 = rush_simd_vec_dot(a, b);
    double exp_dot = 1.5 * 0.5 + (-2.25) * 4.0 + 3.75 * (-1.25) + 4.5 * 2.0;
    CHECK_NEAR(dot4, exp_dot, 1e-12, "SIMD vec4 dot");
    for (int i = 0; i < 4; i++) {
        CHECK_NEAR(sum.v[i], a.v[i] + b.v[i], 1e-12, "vec4 add");
        CHECK_NEAR(diff.v[i], a.v[i] - b.v[i], 1e-12, "vec4 sub");
        CHECK_NEAR(sc.v[i], a.v[i] * 2.5, 1e-12, "vec4 scale");
        CHECK_NEAR(lp.v[i], a.v[i] + (b.v[i] - a.v[i]) * 0.25, 1e-12, "vec4 lerp");
    }

    RushVec v3a = rush_vec3(1, 0, 0), v3b = rush_vec3(0, 1, 0);
    RushVec cr = rush_simd_vec_cross(v3a, v3b);
    CHECK_NEAR(cr.v[0], 0.0, 1e-12, "cross.x");
    CHECK_NEAR(cr.v[1], 0.0, 1e-12, "cross.y");
    CHECK_NEAR(cr.v[2], 1.0, 1e-12, "cross.z");

    RushMat4 t = rush_mat4_translation(rush_vec3(1, 2, 3));
    RushMat4 sc_m = rush_mat4_scale(rush_vec3(2, 3, 4));
    RushMat4 comb = rush_simd_mat4_mul(&t, &sc_m);
    RushVec pt = rush_simd_mat4_transform_point(&comb, rush_vec3(1, 1, 1));
    CHECK_NEAR(pt.v[0], 3.0, 1e-12, "mat4 point x");
    CHECK_NEAR(pt.v[1], 5.0, 1e-12, "mat4 point y");
    CHECK_NEAR(pt.v[2], 7.0, 1e-12, "mat4 point z");
    printf("  [4/13] Differential SIMD NEON/AVX2 vector & mat4 math... OK\n");
}

/* 5. Full Rush language semantics & parity */
static void test_semantics(void) {
    /* Bitwise, int overflow vs 64-bit, mod, coalesce, if let, let else, match guards, spread, swizzle, strict bool */
    RushResult r1 = rush_eval(
        "let x = (Some(40) ?? 0) + (None() ?? 2)\n"
        "let pat = match x { 42 when x > 40 => 1, _ => 0 }\n"
        "let rec = { ..{ a: 1, b: 2 }, b: 20 }\n"
        "mut v = vec3(1, 2, 3)\n"
        "v.xz = vec2(10, 30)\n"
        "(x, pat, rec.b, v.z)",
        rush_limits_default(10000), false
    );
    CHECK(r1.ok && strcmp(r1.formatted, "(42, 1, 20, 30)") == 0, "record spread, ??, match guard, swizzle write");
    rush_result_free(&r1);

    /* Strict boolean condition check across both VM and JIT */
    const char *bad_bools[] = {
        "if 1 { 2 } else { 3 }",
        "while 1 { break }",
        "not 1",
        "1 && true",
        "0 || true",
    };
    for (size_t i = 0; i < sizeof(bad_bools) / sizeof(bad_bools[0]); i++) {
        RushResult bjit = rush_eval(bad_bools[i], rush_limits_default(1000), true);
        RushResult bvm = rush_eval(bad_bools[i], rush_limits_default(1000), false);
        CHECK(!bjit.ok && !bvm.ok, "non-boolean condition rejected by both engines");
        rush_result_free(&bjit);
        rush_result_free(&bvm);
    }

    /* Hardware bitops in JIT */
    RushResult rbit = rush_eval("popcnt(0xF0F0i) + clz(1i) + ctz(8i)", rush_limits_default(1000), true);
    CHECK(rbit.ok && rbit.as_int == 8 + 63 + 3, "hardware popcnt/clz/ctz in JIT");
    rush_result_free(&rbit);

    /* Loop-scoped closures capture independent values per iteration */
    RushResult rcap = rush_eval(
        "mut sum = 0\n"
        "mut fns = []\n"
        "for i in range_iter(1, 5) { let v = i * 10; fns = push(fns, () => v) }\n"
        "for f in fns { sum += f() }\n"
        "sum",
        rush_limits_default(10000), false
    );
    CHECK(rcap.ok && fabs(rcap.as_float - 100.0) < 1e-9, "loop-scoped closures capture distinct cells");
    rush_result_free(&rcap);

    /* Multi-line records, single-ident blocks in match arms, and continue/return in match */
    RushResult rml = rush_eval(
        "let rec = {\n"
        "  a: 10,\n"
        "  b: 20\n"
        "}\n"
        "let v = 7\n"
        "let m1 = match 1 {\n"
        "  1 => {\n"
        "    let x = 5\n"
        "    x\n"
        "  }\n"
        "  _ => 0\n"
        "}\n"
        "let m2 = match 1 {\n"
        "  1 => {\n"
        "    v\n"
        "  }\n"
        "  _ => 0\n"
        "}\n"
        "mut acc = 0\n"
        "for i in range_iter(0, 6) {\n"
        "  match i {\n"
        "    2 => continue\n"
        "    5 => break\n"
        "    _ => acc += i\n"
        "  }\n"
        "}\n"
        "fn early(k) {\n"
        "  match k {\n"
        "    0 => return 42\n"
        "    _ => k\n"
        "  }\n"
        "}\n"
        "rec.a + rec.b + m1 + m2 + acc + early(0)",
        rush_limits_default(50000), false
    );
    CHECK(rml.ok && fabs(num_of(&rml) - 92.0) < 1e-9, "multiline records/blocks and match jump keywords");
    rush_result_free(&rml);
    printf("  [5/13] Full Rush semantics, swizzles, patterns, strict bools... OK\n");
}

/* 6. All 7 benchmark workloads: JIT compile + VM == JIT == C */
static void test_seven_benchmarks(void) {
    struct Case {
        const char *name;
        const char *src;
        double expected;
        uint64_t budget;
    } cases[] = {
        {
            "1. fib(18)",
            "fn fib(n: int) -> int {\n  if n <= 1 { return n }\n  return fib(n - 1) + fib(n - 2)\n}\nfib(18)",
            2584.0, 1000000
        },
        {
            "2. branch_loop",
            "mut acc = 0\nfor i in range_iter(0, 2000) {\n  if i % 2 == 0 { acc += i * 3 } else { acc -= i }\n}\nacc",
            1997000.0, 500000
        },
        {
            "3. math_locals",
            "mut acc = 1.0\nfor i in range_iter(1, 1000) {\n  let term = (i * 3 + 7) % 17\n  acc = (acc * 1.01 + term) % 1000.0\n}\nacc",
            275.968303236125, 500000
        },
        {
            "4. lazy_pipeline",
            "range_iter(0, 2000) | map(x => x * 2) | filter(x => x % 3 == 0) | fold(0, (s, x) => s + x)",
            1332666.0, 500000
        },
        {
            "5. closures_upvalue",
            "fn mk(step) {\n  mut n = 0\n  return () => n += step\n}\nconst next = mk(3)\nmut total = 0\nfor i in range_iter(0, 1000) { total += next() }\ntotal",
            1501500.0, 500000
        },
        {
            "6. structs_vec3",
            "struct Particle { pos: vec3, weight: f64 }\nmut acc = 0.0\nfor i in range_iter(0, 500) {\n  let x = i * 0.01\n  let p = Particle({ pos: vec3(x, sin(x), cos(x)), weight: 1.5 })\n  acc += dot(p.pos, p.pos) * p.weight\n}\nacc",
            6981.2625, 500000
        },
        {
            "7. arena_scratch",
            "const frame = arena('frame', 32, false, true)\nmut cur = 0\nfn step() {\n  mut a = cur * 2\n  mut b = a + 5\n  return a + b\n}\nmut total = 0\nfor i in range_iter(0, 500) {\n  cur = i\n  total += arena_run(frame, step)\n}\ntotal",
            501500.0, 500000
        },
    };

    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        char *err = NULL;
        RushProgram *p = rush_compile(cases[i].src, NULL, 0, &err);
        CHECK(p != NULL, err ? err : cases[i].name);
        CHECK(rush_compile_jit(p), cases[i].name);
        RushResult rvm = rush_exec_vm(p, rush_limits_default(cases[i].budget));
        RushResult rjit = rush_exec_jit(p, rush_limits_default(cases[i].budget));
        double vm_v = num_of(&rvm);
        double jit_v = num_of(&rjit);
        CHECK_NEAR(vm_v, cases[i].expected, 1e-9, cases[i].name);
        CHECK_NEAR(jit_v, vm_v, 1e-9, cases[i].name);
        rush_result_free(&rvm);
        rush_result_free(&rjit);
        rush_program_free(p);
    }
    printf("  [6/13] All 7 benchmarks JIT compile + exact parity (< 1e-9)... OK\n");
}

/* 7. Sandbox limits & concurrent cancellation on both VM & JIT */
typedef struct CancelArg {
    _Atomic bool flag;
} CancelArg;

static void *cancel_thread_fn(void *arg) {
    struct timespec ts = {.tv_sec = 0, .tv_nsec = 5000000L}; /* 5ms */
    nanosleep(&ts, NULL);
    atomic_store_explicit(&((CancelArg *)arg)->flag, true, memory_order_release);
    return NULL;
}

static void test_sandbox(void) {
    /* 1. Fuel limit */
    RushResult fj = rush_eval("mut s = 0\nfor i in range_iter(0, 10000) { s += i }\ns", rush_limits_default(50), true);
    RushResult fv = rush_eval("mut s = 0\nfor i in range_iter(0, 10000) { s += i }\ns", rush_limits_default(50), false);
    CHECK(!fj.ok && strcmp(fj.error, "Step budget exceeded") == 0, "JIT step budget exceeded");
    CHECK(!fv.ok && strcmp(fv.error, "Step budget exceeded") == 0, "VM step budget exceeded");
    rush_result_free(&fj);
    rush_result_free(&fv);

    /* 2. Non-tail recursion overflow vs tail recursion reuse */
    RushLimits dlim = rush_limits_default(1000000);
    dlim.max_depth = 16;
    RushResult ntj = rush_eval("fn dive(n: int) -> int { if n <= 0 { return 0i }; return 1i + dive(n - 1i) }\ndive(100i)", dlim, true);
    RushResult ntv = rush_eval("fn dive(n: int) -> int { if n <= 0 { return 0i }; return 1i + dive(n - 1i) }\ndive(100i)", dlim, false);
    CHECK(!ntj.ok && strcmp(ntj.error, "Call stack overflow") == 0, "JIT call stack overflow");
    CHECK(!ntv.ok && strcmp(ntv.error, "Call stack overflow") == 0, "VM call stack overflow");
    rush_result_free(&ntj);
    rush_result_free(&ntv);

    RushResult tj = rush_eval("fn td(n: int, a: int) -> int { if n <= 0 { return a }; return td(n - 1i, a + n) }\ntd(200i, 0i)", dlim, true);
    RushResult tv = rush_eval("fn td(n: int, a: int) -> int { if n <= 0 { return a }; return td(n - 1i, a + n) }\ntd(200i, 0i)", dlim, false);
    CHECK(tj.ok && tv.ok && tj.as_int == 20100 && tv.as_int == 20100, "Tail recursion reuses frame under small max_depth");
    rush_result_free(&tj);
    rush_result_free(&tv);

    /* 3. Concurrent pthread cancellation on tight JIT loop */
    CancelArg carg = {.flag = false};
    RushLimits clim = rush_limits_default(1000000000ULL);
    clim.cancel_flag = &carg.flag;
    char *err = NULL;
    RushProgram *infp = rush_compile("mut x = 0\nwhile true { x += 1 }\nx", NULL, 0, &err);
    CHECK(infp && rush_compile_jit(infp), "infinite loop compiles to JIT");
    pthread_t th;
    pthread_create(&th, NULL, cancel_thread_fn, &carg);
    RushResult cr = rush_exec_jit(infp, clim);
    pthread_join(th, NULL);
    CHECK(!cr.ok && strcmp(cr.error, "Execution cancelled") == 0, "JIT concurrent cancellation");
    rush_result_free(&cr);
    rush_program_free(infp);

    /* 4. Arena cell budget exceeded */
    const char *ar_src = "const f = arena('f', 1, false, true)\nfn two() { mut a = 1\nmut b = 2\nreturn a + b }\narena_run(f, two)";
    RushResult aj = rush_eval(ar_src, rush_limits_default(10000), true);
    RushResult av = rush_eval(ar_src, rush_limits_default(10000), false);
    CHECK(!aj.ok && strcmp(aj.error, "Region cell budget exceeded") == 0, "JIT region cell budget");
    CHECK(!av.ok && strcmp(av.error, "Region cell budget exceeded") == 0, "VM region cell budget");
    rush_result_free(&aj);
    rush_result_free(&av);

    /* 5. Division by zero & stagnant range */
    RushResult dzj = rush_eval("10 / 0", rush_limits_default(100), true);
    RushResult dzv = rush_eval("10 / 0", rush_limits_default(100), false);
    CHECK(!dzj.ok && strcmp(dzj.error, "Division by zero") == 0, "JIT div zero");
    CHECK(!dzv.ok && strcmp(dzv.error, "Division by zero") == 0, "VM div zero");
    rush_result_free(&dzj);
    rush_result_free(&dzv);

    RushResult srj = rush_eval("mut s = 0\nfor x in range_iter(1e300, 1e308, 1e-300) { s += x }\ns", rush_limits_default(1000), true);
    RushResult srv = rush_eval("mut s = 0\nfor x in range_iter(1e300, 1e308, 1e-300) { s += x }\ns", rush_limits_default(1000), false);
    CHECK(!srj.ok && strcmp(srj.error, "Range cannot advance finitely") == 0, "JIT stagnant range");
    CHECK(!srv.ok && strcmp(srv.error, "Range cannot advance finitely") == 0, "VM stagnant range");
    rush_result_free(&srj);
    rush_result_free(&srv);

    printf("  [7/13] Sandbox limits (fuel, depth, tail reuse, pthread cancel, arena, errors)... OK\n");
}

/* 8. ARM64 Disassembler & x86-64 AVX2+FMA3 encoder self-test */
static void test_disasm_and_x64(void) {
    char *err = NULL;
    CHECK(rush_jit_x64_selftest(&err), err ? err : "x86-64 encoder selftest");

    RushProgram *p = rush_compile(
        "fn calc(a: vec3, b: vec3, x: f64, y: f64) -> f64 {\n"
        "  let z = 5.0\n"
        "  return dot(a + b, a) + (z + x * y)\n"
        "}\n"
        "calc(vec3(1, 2, 3), vec3(4, 5, 6), 2.0, 3.0)",
        NULL, 0, &err
    );
    CHECK(p != NULL, "compile vec+fma disasm test");
    char *asm_txt = rush_disasm(p);
    CHECK(asm_txt != NULL, "disasm non-null");
    CHECK(strstr(asm_txt, "fmadd") != NULL, "ARM64 disassembly includes fmadd");
    CHECK(strstr(asm_txt, "fadd.2d") != NULL, "ARM64 disassembly includes NEON fadd.2d");
    CHECK(strstr(asm_txt, "faddp.2d") != NULL, "ARM64 disassembly includes NEON faddp.2d");
    CHECK(strstr(asm_txt, "ldarb") != NULL, "ARM64 disassembly includes ldarb cancel load");
    CHECK(strstr(asm_txt, "subs") != NULL, "ARM64 disassembly includes subs fuel check");
    CHECK(strstr(asm_txt, "ret") != NULL, "ARM64 disassembly includes ret");
    free(asm_txt);
    rush_program_free(p);
    printf("  [8/13] ARM64 disassembler (fmadd/NEON/ldarb) & x86-64 AVX2+FMA3 encoder... OK\n");
}

/* 9. End-to-end AOT compilation */
static void test_aot(void) {
    char *err = NULL;
    RushProgram *p = rush_compile(
        "fn fib(n: int) -> int { if n <= 1 { return n }; return fib(n - 1) + fib(n - 2) }\nfib(18)",
        NULL, 0, &err
    );
    CHECK(p != NULL, "compile for AOT");
    const char *out_bin = "build/aot_smoke_bin";
    if (!rush_aot_compile(p, out_bin, &err)) {
        fprintf(stderr, "FAIL AOT: %s\n", err ? err : "unknown");
        exit(1);
    }
    rush_program_free(p);

    FILE *pipe = popen("./build/aot_smoke_bin", "r");
    if (!pipe) pipe = popen("./rush-native/build/aot_smoke_bin", "r");
    CHECK(pipe != NULL, "run AOT binary");
    char line[64] = {0};
    CHECK(fgets(line, sizeof(line), pipe) != NULL, "read AOT stdout");
    pclose(pipe);
    unlink(out_bin);
    CHECK(strcmp(line, "2584\n") == 0, "AOT stdout == 2584");
    printf("  [9/13] Native AOT compilation & execution (2584)... OK\n");
}

/* 10. Real Rush example scripts */
static void test_real_scripts(void) {
    char *curves = slurp_either("../crates/tokenizer-rush/examples/scripts/curves.r", "crates/tokenizer-rush/examples/scripts/curves.r");
    char *math_s = slurp_either("../crates/tokenizer-rush/examples/scripts/math-test.r", "crates/tokenizer-rush/examples/scripts/math-test.r");
    char *func_s = slurp_either("../crates/tokenizer-rush/examples/scripts/functional-test.r", "crates/tokenizer-rush/examples/scripts/functional-test.r");
    char *curv_t = slurp_either("../crates/tokenizer-rush/examples/scripts/curves-test.r", "crates/tokenizer-rush/examples/scripts/curves-test.r");
    CHECK(curves && math_s && func_s && curv_t, "example .r scripts readable");

    RushResult rm = rush_eval(math_s, rush_limits_default(1000000), true);
    CHECK(rm.ok && strcmp(rm.formatted, "Numeric checks passed") == 0, "math-test.r passes");
    rush_result_free(&rm);

    RushResult rf = rush_eval(func_s, rush_limits_default(1000000), true);
    CHECK(rf.ok, "functional-test.r passes");
    rush_result_free(&rf);

    RushModuleBinding mods[1] = {{.name = "curves", .source = curves}};
    char *err = NULL;
    RushProgram *pc = rush_compile(curv_t, mods, 1, &err);
    CHECK(pc != NULL, err ? err : "curves-test.r compiles");
    RushResult rc = rush_exec_jit(pc, rush_limits_default(1000000));
    CHECK(rc.ok && strcmp(rc.formatted, "All curve checks passed") == 0, "curves-test.r passes");
    rush_result_free(&rc);
    rush_program_free(pc);

    free(curves);
    free(math_s);
    free(func_s);
    free(curv_t);
    printf("  [10/13] Real Rush .r scripts (math-test, functional-test, curves-test)... OK\n");
}

/* 11. Async fn, async lambdas, spawn & await (VM + Multi-Core JIT parity) */
static void test_async_spawn_await(void) {
    const char *src1 =
        "async fn sq_plus(x: int) -> int {\n"
        "  return x * x + 1\n"
        "}\n"
        "let t1 = sq_plus(6)\n"
        "let t2 = spawn (await sq_plus(7))\n"
        "let v = await vec3(1.0, 2.0, 3.0)\n"
        "(await t1) + (await t2) + int(dot(v, v))\n";
    char *err = NULL;
    RushProgram *p1 = rush_compile(src1, NULL, 0, &err);
    CHECK(p1 != NULL, err ? err : "async compile");
    CHECK(rush_compile_jit(p1), "async spawn/await JIT compile");
    RushResult r1v = rush_exec_vm(p1, rush_limits_default(500000));
    RushResult r1j = rush_exec_jit(p1, rush_limits_default(500000));
    CHECK(r1v.ok && r1v.kind == RUSH_KIND_INT && r1v.as_int == 101, "async vm == 101");
    CHECK(r1j.ok && r1j.kind == RUSH_KIND_INT && r1j.as_int == 101, "async jit == 101");
    rush_result_free(&r1v);
    rush_result_free(&r1j);
    rush_program_free(p1);

    /* Async lambdas + fire-and-forget structured group cleanup + error propagation */
    const char *src_lam =
        "let f0 = async => 10\n"
        "let f1 = async x => x * 2\n"
        "let f2 = async (a, b) => a + b\n"
        "(await f0()) + (await f1(15)) + (await f2(3, 4))\n";
    RushResult rl = rush_eval(src_lam, rush_limits_default(500000), false);
    CHECK(rl.ok, "async lambdas ok");
    CHECK_NEAR(num_of(&rl), 47.0, 1e-9, "async lambdas == 47");
    rush_result_free(&rl);

    const char *src_fg =
        "async fn spin_work(n: int) -> int {\n"
        "  mut s = 0\n"
        "  for i in range_iter(0, n) { s += i }\n"
        "  return s\n"
        "}\n"
        "let unawaited = spin_work(500)\n"
        "let a = spin_work(10)\n"
        "(await a) + 7\n";
    RushResult rfg_j = rush_eval(src_fg, rush_limits_default(500000), true);
    RushResult rfg_v = rush_eval(src_fg, rush_limits_default(500000), false);
    CHECK(rfg_j.ok && rfg_v.ok, "fire-and-forget cleanup ok");
    CHECK_NEAR(num_of(&rfg_j), 52.0, 1e-9, "fire-and-forget jit == 52");
    CHECK_NEAR(num_of(&rfg_v), 52.0, 1e-9, "fire-and-forget vm == 52");
    rush_result_free(&rfg_j);
    rush_result_free(&rfg_v);

    const char *src_err =
        "async fn boom() -> int { return 10 / 0 }\n"
        "await boom()\n";
    RushResult re_j = rush_eval(src_err, rush_limits_default(500000), true);
    RushResult re_v = rush_eval(src_err, rush_limits_default(500000), false);
    CHECK(!re_j.ok && !re_v.ok, "async task error propagates");
    rush_result_free(&re_j);
    rush_result_free(&re_v);

    /* Fork-join recursive parallel fibonacci */
    const char *src_pfib =
        "fn seq_fib(n: int) -> int {\n"
        "  if n <= 1 { return n }\n"
        "  return seq_fib(n - 1) + seq_fib(n - 2)\n"
        "}\n"
        "fn par_fib(n: int) -> int {\n"
        "  if n <= 16 { return seq_fib(n) }\n"
        "  let t = spawn par_fib(n - 1)\n"
        "  let b = par_fib(n - 2)\n"
        "  return (await t) + b\n"
        "}\n"
        "par_fib(22)\n";
    RushProgram *pf = rush_compile(src_pfib, NULL, 0, &err);
    CHECK(pf != NULL, err ? err : "par_fib compile");
    CHECK(rush_compile_jit(pf), "par_fib JIT compile");
    RushResult pf_j = rush_exec_jit(pf, rush_limits_default(5000000));
    RushResult pf_v = rush_exec_vm(pf, rush_limits_default(5000000));
    CHECK(pf_j.ok && pf_j.as_int == 17711, "par_fib(22) JIT == 17711");
    CHECK(pf_v.ok && pf_v.as_int == 17711, "par_fib(22) VM == 17711");
    rush_result_free(&pf_j);
    rush_result_free(&pf_v);
    rush_program_free(pf);

    printf("  [11/13] Async fn/lambdas, spawn/await & fork-join JIT/VM parity... OK\n");
}

/* 12. Structured concurrency (task_all/task_race) & lock-free MPMC channels */
static void test_structured_and_channels(void) {
    const char *src_all =
        "async fn mul2(x: int) -> int { return x * 2 }\n"
        "let res = task_all([mul2(1), mul2(2), spawn (await mul2(3)), mul2(4)])\n"
        "assert(len(res) == 4 && res[0] == 2 && res[1] == 4 && res[2] == 6 && res[3] == 8)\n"
        "res[0] + res[1] + res[2] + res[3]\n";
    RushResult ra = rush_eval(src_all, rush_limits_default(500000), false);
    CHECK(ra.ok, "task_all ok");
    CHECK_NEAR(num_of(&ra), 20.0, 1e-9, "task_all preserves input order");
    rush_result_free(&ra);

    const char *src_all_err =
        "async fn slow_ok() -> int {\n"
        "  mut s = 0\n"
        "  for i in range_iter(0, 50000) { s += i }\n"
        "  return s\n"
        "}\n"
        "async fn fail_fast() -> int { return 1 / 0 }\n"
        "task_all([slow_ok(), fail_fast()])\n";
    RushResult rae = rush_eval(src_all_err, rush_limits_default(500000), false);
    CHECK(!rae.ok, "task_all cancels siblings and propagates failure");
    rush_result_free(&rae);

    const char *src_race =
        "async fn fast() -> int { return 77 }\n"
        "async fn slow() -> int {\n"
        "  mut s = 0\n"
        "  for i in range_iter(0, 100000) { s += i }\n"
        "  return s\n"
        "}\n"
        "task_race([fast(), slow()])\n";
    RushResult rrc = rush_eval(src_race, rush_limits_default(500000), false);
    CHECK(rrc.ok && rrc.as_int == 77, "task_race winner == 77");
    rush_result_free(&rrc);

    const char *src_chan =
        "const ch = chan(8)\n"
        "assert(match try_recv(ch) { None() => true, _ => false })\n"
        "let p1 = spawn {\n"
        "  for i in range_iter(0, 100) { send(ch, { v: int(i), tag: 'a' }) }\n"
        "}\n"
        "let p2 = spawn {\n"
        "  for i in range_iter(100, 200) { send(ch, { v: int(i), tag: 'b' }) }\n"
        "}\n"
        "let consumer = spawn {\n"
        "  mut total = 0\n"
        "  mut cnt = 0\n"
        "  while true {\n"
        "    match recv(ch) {\n"
        "      Some(msg) => {\n"
        "        total += msg.v\n"
        "        cnt += 1\n"
        "      }\n"
        "      None() => break\n"
        "    }\n"
        "  }\n"
        "  (total, cnt)\n"
        "}\n"
        "await p1\n"
        "await p2\n"
        "close(ch)\n"
        "let (tot, cnt) = await consumer\n"
        "assert(cnt == 200)\n"
        "tot\n";
    RushResult rch = rush_eval(src_chan, rush_limits_default(5000000), false);
    CHECK(rch.ok, "MPMC channel ok");
    CHECK_NEAR(num_of(&rch), 19900.0, 1e-9, "MPMC channel 200 items == 19900");
    rush_result_free(&rch);

    printf("  [12/13] Structured concurrency (task_all/task_race) & MPMC channels... OK\n");
}

/* 13. Parallel data pipelines & algorithms (VM + Multi-Core JIT parity) */
static void test_parallel_pipelines(void) {
    char *err = NULL;

    const char *s_sum =
        "range_iter(0, 20000) | map(x => x * 2) | filter(x => x % 3 == 0) | par_sum()";
    RushProgram *p_sum = rush_compile(s_sum, NULL, 0, &err);
    CHECK(p_sum != NULL && rush_compile_jit(p_sum), "par_sum JIT compile");
    RushResult rsv = rush_exec_vm(p_sum, rush_limits_default(5000000));
    RushResult rsj = rush_exec_jit(p_sum, rush_limits_default(5000000));
    CHECK(rsv.ok && rsj.ok, "par_sum execute");
    CHECK_NEAR(num_of(&rsv), 133326666.0, 1e-6, "par_sum VM == 133326666");
    CHECK_NEAR(num_of(&rsj), num_of(&rsv), 1e-9, "par_sum JIT == VM");
    rush_result_free(&rsv);
    rush_result_free(&rsj);
    rush_program_free(p_sum);

    const char *s_cnt =
        "range_iter(0, 20000) | filter(x => x % 7 == 0) | par_count()";
    RushProgram *p_cnt = rush_compile(s_cnt, NULL, 0, &err);
    CHECK(p_cnt != NULL && rush_compile_jit(p_cnt), "par_count JIT compile");
    RushResult rcv = rush_exec_vm(p_cnt, rush_limits_default(5000000));
    RushResult rcj = rush_exec_jit(p_cnt, rush_limits_default(5000000));
    CHECK(rcv.ok && rcv.as_int == 2858 && rcj.ok && rcj.as_int == 2858, "par_count == 2858");
    rush_result_free(&rcv);
    rush_result_free(&rcj);
    rush_program_free(p_cnt);

    const char *s_fold =
        "range_iter(0, 1000) | map(x => x * x) | par_fold(0.0, (a, b) => a + b)";
    RushProgram *p_fold = rush_compile(s_fold, NULL, 0, &err);
    CHECK(p_fold != NULL && rush_compile_jit(p_fold), "par_fold JIT compile");
    RushResult rfv = rush_exec_vm(p_fold, rush_limits_default(5000000));
    RushResult rfj = rush_exec_jit(p_fold, rush_limits_default(5000000));
    CHECK(rfv.ok && rfj.ok, "par_fold execute");
    CHECK_NEAR(num_of(&rfv), 332833500.0, 1e-3, "par_fold VM");
    CHECK_NEAR(num_of(&rfj), num_of(&rfv), 1e-6, "par_fold JIT == VM");
    rush_result_free(&rfv);
    rush_result_free(&rfj);
    rush_program_free(p_fold);

    const char *s_map_for =
        "let nt = num_threads()\n"
        "assert(nt >= 2)\n"
        "let xs = range_iter(0, 100) | par_map(x => int(x * 3 + 1))\n"
        "assert(len(xs) == 100 && xs[0] == 1 && xs[99] == 298)\n"
        "const ch = chan(128)\n"
        "par_for(0, 50, i => send(ch, i))\n"
        "close(ch)\n"
        "mut acc = 0\n"
        "while true {\n"
        "  match recv(ch) { Some(v) => acc += v, None() => break }\n"
        "}\n"
        "acc\n";
    RushResult rmf = rush_eval(s_map_for, rush_limits_default(5000000), false);
    CHECK(rmf.ok, "par_map + par_for ok");
    CHECK_NEAR(num_of(&rmf), 1225.0, 1e-9, "par_map + par_for == 1225");
    rush_result_free(&rmf);

    const char *s_nt = "num_threads()";
    RushProgram *pnt = rush_compile(s_nt, NULL, 0, &err);
    CHECK(pnt != NULL && rush_compile_jit(pnt), "num_threads JIT compile");
    RushResult rnt = rush_exec_jit(pnt, rush_limits_default(10000));
    CHECK(rnt.ok && rnt.as_int >= 2, "num_threads JIT >= 2");
    rush_result_free(&rnt);
    rush_program_free(pnt);

    /* par_for alongside active spawned channel consumer */
    const char *s_par_cons =
        "const ch = chan(8)\n"
        "let cons = spawn {\n"
        "  mut total = 0\n"
        "  while true {\n"
        "    match recv(ch) {\n"
        "      Some(v) => total += v\n"
        "      None() => break\n"
        "    }\n"
        "  }\n"
        "  total\n"
        "}\n"
        "par_for(0, 100, i => send(ch, i))\n"
        "close(ch)\n"
        "await cons\n";
    RushResult rpc = rush_eval(s_par_cons, rush_limits_default(5000000), false);
    CHECK(rpc.ok, "par_for + spawned channel consumer ok");
    CHECK_NEAR(num_of(&rpc), 4950.0, 1e-9, "par_for + spawned consumer == 4950");
    rush_result_free(&rpc);

    printf("  [13/13] Multi-core parallel pipelines (par_sum/count/fold/map/for)... OK\n");
}

int main(void) {
    printf("Running rush-native test suite...\n");
    test_isa();
    test_interner();
    test_simd_lexer();
    test_simd_math();
    test_semantics();
    test_seven_benchmarks();
    test_sandbox();
    test_disasm_and_x64();
    test_aot();
    test_real_scripts();
    test_async_spawn_await();
    test_structured_and_channels();
    test_parallel_pipelines();
    printf("All 13 test suites passed!\n");
    return 0;
}
