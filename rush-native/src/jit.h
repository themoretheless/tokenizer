#ifndef RUSH_JIT_H
#define RUSH_JIT_H

#include "bc.h"
#include "rush.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define JIT_MAX_ARGS     16
#define JIT_MAX_UPVALS   16
#define JIT_MAX_STAGES   8
#define JIT_MAX_LOCALS   64
#define JIT_MAX_STACK    64

typedef enum JitTypeKind : uint8_t {
    JIT_VOID = 0,
    JIT_NULL,
    JIT_BOOL,
    JIT_INT,
    JIT_FLOAT,
    JIT_VEC2,
    JIT_VEC3,
    JIT_VEC4,
    JIT_STRUCT,
    JIT_CLOSURE,
    JIT_RANGE,
    JIT_PIPELINE,
    JIT_ARENA,
    JIT_STR_CONST,
    JIT_TASK,
} JitTypeKind;

typedef enum JitPipelineStageKind : uint8_t {
    PIPE_STAGE_MAP = 0,
    PIPE_STAGE_FILTER,
} JitPipelineStageKind;

typedef struct JitPipelineStage {
    JitPipelineStageKind kind;
    int32_t spec_id;
    uint32_t closure_chunk_id;
} JitPipelineStage;

typedef struct JitType {
    JitTypeKind kind;
    uint16_t aux_id; /* struct_idx for JIT_STRUCT; chunk_id for JIT_CLOSURE; spec_id if >=0 stored in spec_id */
    int32_t spec_id; /* resolved JitFuncSpec id for JIT_CLOSURE, or -1 if unresolved */
    int32_t env_template_id; /* closure upvalue template id for JIT_CLOSURE, or -1 */
    uint32_t arena_cap;
    JitTypeKind elem_kind;
    uint8_t stage_count;
    JitPipelineStage stages[JIT_MAX_STAGES];
} JitType;

typedef enum JitResolvedKind : uint8_t {
    JIT_RES_NONE = 0,
    JIT_RES_SELF,
    JIT_RES_DIRECT,
    JIT_RES_BUILTIN,
    JIT_RES_PIPELINE_FOLD,
    JIT_RES_PIPELINE_SUM,
    JIT_RES_PIPELINE_COUNT,
    JIT_RES_ARENA_RUN,
    JIT_RES_SPAWN,
    JIT_RES_AWAIT,
    JIT_RES_PAR_SUM,
    JIT_RES_PAR_COUNT,
    JIT_RES_PAR_FOLD,
} JitResolvedKind;

typedef struct JitResolvedOp {
    JitResolvedKind kind;
    int32_t target_spec_id;
    RushBuiltinId builtin_id;
    uint32_t arena_cap;
    uint32_t arena_cost;
    int32_t fold_spec_id;
    JitType pipeline_seq;
    JitType acc_type;
    /* Scalar-replaced struct field offsets (in 64-bit slots from struct base) */
    uint16_t field_slot_offset;
    uint16_t field_slot_count;
    JitType field_type;
    bool fuse_fmadd_next; /* OP_MUL followed by OP_ADD -> FMADD */
    bool fuse_fmsub_next; /* OP_MUL followed by OP_SUB -> FMSUB */
    bool fused_skip;      /* consumed by preceding fused op */
} JitResolvedOp;

typedef struct JitInsnState {
    bool reachable;
    JitType stack[JIT_MAX_STACK];
    bool stack_exact_int[JIT_MAX_STACK]; /* Float constant representing exact int <= 2^53-1 */
    size_t stack_len;
    JitType locals[JIT_MAX_LOCALS];
    bool local_init[JIT_MAX_LOCALS];
} JitInsnState;

typedef struct JitFuncSpec {
    uint32_t spec_id;
    const RushChunk *chunk;
    JitType arg_types[JIT_MAX_ARGS];
    size_t arg_count;
    JitType upval_types[JIT_MAX_UPVALS];
    size_t upval_count;
    bool upval_used[JIT_MAX_UPVALS];
    JitType return_type;
    bool captured_locals[JIT_MAX_LOCALS];
    JitType local_cell_types[JIT_MAX_LOCALS];

    bool *block_starts;
    JitInsnState *states;
    JitResolvedOp *resolved;
    bool in_progress;
    bool needs_reanalysis;
} JitFuncSpec;

typedef struct JitClosureTemplate {
    uint16_t chunk_id;
    uint8_t upval_count;
    JitType upval_types[JIT_MAX_UPVALS];
} JitClosureTemplate;

typedef struct JitStructLayout {
    const RushStructDesc *desc;
    JitType field_types[32];
    uint16_t field_offsets[32];
    uint16_t total_slots;
    bool jit_supported;
} JitStructLayout;

typedef struct JitProgramPlan {
    const RushBytecodeProgram *bc;
    JitFuncSpec **specs;
    size_t spec_count;
    size_t spec_cap;
    JitClosureTemplate *closure_templates;
    size_t template_count;
    size_t template_cap;
    JitStructLayout *structs;
    size_t struct_count;
    int32_t main_spec_id;
} JitProgramPlan;

typedef enum JitErrCode : uint32_t {
    JIT_ERR_NONE = 0,
    JIT_ERR_FUEL = 1,
    JIT_ERR_CANCEL = 2,
    JIT_ERR_STACK_OVERFLOW = 3,
    JIT_ERR_DIV_ZERO = 4,
    JIT_ERR_INT_OVERFLOW = 5,
    JIT_ERR_NON_FINITE_VEC = 6,
    JIT_ERR_RANGE_STAGNANT = 7,
    JIT_ERR_REGION_BUDGET = 8,
    JIT_ERR_TYPE_COERCE = 9,
    JIT_ERR_SQRT_NEG = 10,
    JIT_ERR_OOM = 11,
} JitErrCode;

typedef struct JitCellChunk {
    struct JitCellChunk *next;
    uint64_t *cells;
} JitCellChunk;

typedef struct JitCtx {
    int64_t steps_rem;         /* offset 0  */
    int64_t depth_rem;         /* offset 8  */
    const volatile uint8_t *cancel_ptr; /* offset 16 */
    uint32_t error_code;       /* offset 24 */
    uint32_t err_start;        /* offset 28 */
    uint32_t err_end;          /* offset 32 */
    uint32_t _pad0;            /* offset 36 */
    double out_vec[4];         /* offset 40 */
    uint64_t *upval_cells;     /* offset 72 */
    size_t upval_bump;         /* offset 80 */
    size_t upval_cap;          /* offset 88 */
    size_t max_heap_bytes;     /* offset 96 */
    size_t extra_bytes_used;   /* offset 104 */
    JitCellChunk *overflow_chunks; /* offset 112 */
    uint64_t inline_cells[256];
    void *task_group;
    const struct RushJitModule *jit_mod;
} JitCtx;

/* Verify offsets assumed directly by ARM64/x64 machine-code emitters */
#if RUSH_ARCH_ARM64 || RUSH_ARCH_X64
static_assert(offsetof(JitCtx, steps_rem) == 0, "steps_rem offset");
static_assert(offsetof(JitCtx, depth_rem) == 8, "depth_rem offset");
static_assert(offsetof(JitCtx, cancel_ptr) == 16, "cancel_ptr offset");
static_assert(offsetof(JitCtx, error_code) == 24, "error_code offset");
static_assert(offsetof(JitCtx, err_start) == 28, "err_start offset");
static_assert(offsetof(JitCtx, err_end) == 32, "err_end offset");
static_assert(offsetof(JitCtx, out_vec) == 40, "out_vec offset");
static_assert(offsetof(JitCtx, upval_cells) == 72, "upval_cells offset");
static_assert(offsetof(JitCtx, upval_bump) == 80, "upval_bump offset");
static_assert(offsetof(JitCtx, upval_cap) == 88, "upval_cap offset");
#endif

typedef struct RushJitCompiledFn {
    uint32_t spec_id;
    const char *name;
    size_t code_offset;
    size_t code_size;
} RushJitCompiledFn;

typedef struct RushJitModule {
    JitProgramPlan *plan;
    void *code_mem;
    size_t code_bytes;
    size_t map_size;
    RushJitCompiledFn *fns;
    size_t fn_count;
    void (*entry_fn)(JitCtx *ctx, void *env_ptr, void *out_ret);
    void **spawn_thunks;
    size_t spawn_thunk_count;
    void **par_kernels;
    size_t par_kernel_count;
} RushJitModule;

size_t rush_jit_type_slots(const JitProgramPlan *plan, JitType t);
bool rush_jit_types_equal(JitType a, JitType b);

JitProgramPlan *rush_jit_analyze(const RushBytecodeProgram *bc);
void rush_jit_plan_free(JitProgramPlan *plan);

RushJitModule *rush_jit_compile_arm64(JitProgramPlan *plan);
RushJitModule *rush_jit_compile_x64(JitProgramPlan *plan);
void rush_jit_module_free(RushJitModule *mod);
RushResult rush_jit_execute(RushJitModule *mod, RushLimits limits);

/* Runtime helpers called from emitted JIT machine code */
uint64_t *rush_jit_alloc_cells(JitCtx *ctx, size_t count);
void rush_jit_range_check(JitCtx *ctx, double start, double end, double step, uint32_t s, uint32_t e);
int64_t rush_jit_coerce_f64_to_i64(JitCtx *ctx, double d, uint32_t s, uint32_t e);
double rush_jit_fmod(double a, double b);
int rush_jit_int_f64_eq_helper(int64_t a, double b);
int rush_jit_int_f64_cmp_helper(int64_t a, double b);

typedef void (*RushJitSpawnThunkFn)(JitCtx *ctx, void *env, const uint64_t *arg_slots, uint64_t *out_ret);
typedef void (*RushJitParChunkFn)(JitCtx *ctx, const uint64_t *stage_envs, double start, double end, double step, uint64_t *io_acc);
typedef void (*RushJitCombineFn)(JitCtx *ctx, void *env, uint64_t a, uint64_t b, uint64_t *out_ret);

typedef struct RushJitParCall {
    uint32_t kernel_id;
    uint32_t combine_id;
    uint32_t kind;       /* 0 = SUM, 1 = COUNT, 2 = FOLD */
    uint32_t sp_s;
    uint32_t sp_e;
    uint32_t acc_is_float;
    uint64_t init_acc;
    double start;
    double end;
    double step;
    const uint64_t *stage_envs;
    void *fold_env;
} RushJitParCall;

void *rush_jit_spawn(
    JitCtx *ctx,
    uint32_t spec_id,
    void *env_ptr,
    const uint64_t *arg_slots,
    size_t slot_count,
    uint32_t ret_kind
);
void rush_jit_await(JitCtx *ctx, void *task_ptr, uint64_t *out_ret);
uint64_t rush_jit_par_pipe_exec(JitCtx *ctx, const RushJitParCall *call);
int64_t rush_jit_num_threads(void);

/* ARM64 disassembler */
char *rush_disasm_arm64(const RushJitModule *mod);

#endif /* RUSH_JIT_H */
