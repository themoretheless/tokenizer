#ifndef RUSH_H
#define RUSH_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct RushProgram RushProgram;

typedef struct RushIsaInfo {
    const char *arch;
    const char *cpu_brand;
    bool has_neon;
    bool has_fma;
    bool has_crc32;
    bool has_lse;
    bool has_lse2;
    bool has_dotprod;
    bool has_i8mm;
    bool has_sme;
    bool has_sme2;
    bool has_jscvt;
    bool has_frintts;
    bool has_flagm2;
    bool has_avx2;
    bool has_fma3;
    bool has_bmi2;
    bool has_popcnt;
    bool has_avx512f;
    bool modern_ok;
} RushIsaInfo;

typedef struct RushLimits {
    uint64_t max_steps;
    uint32_t max_depth;
    size_t max_heap_bytes;
    _Atomic bool *cancel_flag;
} RushLimits;

static inline RushLimits rush_limits_default(uint64_t max_steps) {
    return (RushLimits){
        .max_steps = max_steps,
        .max_depth = 512,
        .max_heap_bytes = 64u * 1024u * 1024u,
        .cancel_flag = NULL,
    };
}

typedef enum RushValKind {
    RUSH_KIND_NULL = 0,
    RUSH_KIND_BOOL,
    RUSH_KIND_INT,
    RUSH_KIND_FLOAT,
    RUSH_KIND_VEC2,
    RUSH_KIND_VEC3,
    RUSH_KIND_VEC4,
    RUSH_KIND_MAT4,
    RUSH_KIND_STRING,
    RUSH_KIND_OTHER,
} RushValKind;

typedef struct RushResult {
    bool ok;
    RushValKind kind;
    int64_t as_int;
    double as_float;
    double vec[4];
    bool as_bool;
    uint32_t span_start;
    uint32_t span_end;
    char *formatted; /* heap-allocated, freed by rush_result_free */
    char *error;     /* heap-allocated on !ok, freed by rush_result_free */
} RushResult;

typedef struct RushModuleBinding {
    const char *name;
    const char *source;
} RushModuleBinding;

const RushIsaInfo *rush_isa_detect(void);

/* Configure/query native work-stealing runtime worker count (call before spawning tasks). */
void rush_runtime_set_threads(uint32_t num_threads);
uint32_t rush_runtime_num_threads(void);

RushProgram *rush_compile(
    const char *source,
    const RushModuleBinding *modules,
    size_t module_count,
    char **out_error
);

void rush_program_free(RushProgram *prog);

bool rush_compile_jit(RushProgram *prog);
bool rush_jit_supported(const RushProgram *prog);
uint32_t rush_jit_fn_count(const RushProgram *prog);
size_t rush_jit_code_bytes(const RushProgram *prog);

RushResult rush_exec_jit(RushProgram *prog, RushLimits limits);
RushResult rush_exec_vm(RushProgram *prog, RushLimits limits);
RushResult rush_eval(const char *source, RushLimits limits, bool allow_jit);

void rush_result_free(RushResult *res);

/* Returns freshly allocated disassembly string (free() by caller). */
char *rush_disasm(RushProgram *prog);

/* Generates standalone native binary via clang -O3 -mcpu=native. Returns true on success. */
bool rush_aot_compile(RushProgram *prog, const char *output_path, char **out_error);

/* Verifies x86-64 AVX2+FMA3+BMI2 encoder byte sequences (executable on any host). */
bool rush_jit_x64_selftest(char **out_error);

#ifdef __cplusplus
}
#endif

#endif /* RUSH_H */
