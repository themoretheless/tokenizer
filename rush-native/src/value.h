#ifndef RUSH_VALUE_H
#define RUSH_VALUE_H

#include "intern.h"
#include "rush.h"
#include "simd_math.h"

#include <math.h>
#include <stdint.h>
#include <string.h>

/*
 * 64-bit NaN-boxing scheme:
 * - Normal double: anything where (bits & NANBOX_MASK) != NANBOX_BASE (non-finite NaNs canonicalized to +qNaN 0x7FF8...).
 * - NANBOX_MASK = 0xFFF8_0000_0000_0000ULL (bits 63..51 = all 1s -> negative quiet NaN space).
 * - Bits 50..48 encode 3-bit subtag (only 4 used currently), bits 47..0 encode 48-bit payload.
 */
#define RUSH_NANBOX_MASK     0xFFF8000000000000ULL
#define RUSH_TAG_MASK        0xFFFF000000000000ULL
#define RUSH_PAYLOAD_MASK    0x0000FFFFFFFFFFFFULL

#define RUSH_TAG_INT48       0xFFF8000000000000ULL
#define RUSH_TAG_SPECIAL     0xFFF9000000000000ULL
#define RUSH_TAG_BUILTIN     0xFFFA000000000000ULL
#define RUSH_TAG_OBJ         0xFFFB000000000000ULL

#define RUSH_VAL_NULL        (RUSH_TAG_SPECIAL | 0ULL)
#define RUSH_VAL_FALSE       (RUSH_TAG_SPECIAL | 2ULL)
#define RUSH_VAL_TRUE        (RUSH_TAG_SPECIAL | 3ULL)
#define RUSH_CANON_QNAN      0x7FF8000000000000ULL

#define RUSH_INT48_MIN       (-140737488355328LL)
#define RUSH_INT48_MAX       (140737488355327LL)

typedef uint64_t RushVal;

typedef enum RushBuiltinId {
    BUILTIN_SIN = 0,
    BUILTIN_COS,
    BUILTIN_SQRT,
    BUILTIN_ABS,
    BUILTIN_FLOOR,
    BUILTIN_CEIL,
    BUILTIN_ROUND,
    BUILTIN_MIN,
    BUILTIN_MAX,
    BUILTIN_POW,
    BUILTIN_DEG,
    BUILTIN_RAD,
    BUILTIN_CLAMP,
    BUILTIN_LERP,
    BUILTIN_SMOOTHSTEP,
    BUILTIN_VEC2,
    BUILTIN_VEC3,
    BUILTIN_VEC4,
    BUILTIN_DOT,
    BUILTIN_CROSS,
    BUILTIN_LENGTH,
    BUILTIN_NORMALIZE,
    BUILTIN_TRANSLATION,
    BUILTIN_SCALING,
    BUILTIN_ROT_X,
    BUILTIN_ROT_Y,
    BUILTIN_ROT_Z,
    BUILTIN_TRANSFORM_POINT,
    BUILTIN_TRANSFORM_VEC,
    BUILTIN_INT,
    BUILTIN_FLOAT,
    BUILTIN_STR,
    BUILTIN_BOOL,
    BUILTIN_TYPEOF,
    BUILTIN_LEN,
    BUILTIN_GET,
    BUILTIN_PUSH,
    BUILTIN_POP,
    BUILTIN_SLICE,
    BUILTIN_KEYS,
    BUILTIN_VALUES,
    BUILTIN_RANGE,
    BUILTIN_RANGE_ITER,
    BUILTIN_MAP,
    BUILTIN_FILTER,
    BUILTIN_FLAT_MAP,
    BUILTIN_FOLD,
    BUILTIN_SUM,
    BUILTIN_COUNT,
    BUILTIN_TAKE,
    BUILTIN_SKIP,
    BUILTIN_ZIP,
    BUILTIN_ALL,
    BUILTIN_ANY,
    BUILTIN_TO_LIST,
    BUILTIN_SOME,
    BUILTIN_NONE,
    BUILTIN_OK,
    BUILTIN_ERR,
    BUILTIN_ASSERT,
    BUILTIN_PRINT,
    BUILTIN_ARENA,
    BUILTIN_ARENA_RUN,
    BUILTIN_POPCNT,
    BUILTIN_CLZ,
    BUILTIN_CTZ,
    BUILTIN_BIT_AND,
    BUILTIN_BIT_OR,
    BUILTIN_BIT_XOR,
    BUILTIN_BIT_NOT,
    BUILTIN_BIT_SHL,
    BUILTIN_BIT_SHR,
    BUILTIN_TASK_ALL,
    BUILTIN_TASK_RACE,
    BUILTIN_PAR_MAP,
    BUILTIN_PAR_SUM,
    BUILTIN_PAR_COUNT,
    BUILTIN_PAR_FOLD,
    BUILTIN_PAR_FOR,
    BUILTIN_CHAN,
    BUILTIN_SEND,
    BUILTIN_RECV,
    BUILTIN_TRY_RECV,
    BUILTIN_CLOSE,
    BUILTIN_NUM_THREADS,
    BUILTIN_COUNT_ENUM
} RushBuiltinId;

typedef enum RushObjKind {
    OBJ_INT64 = 1,
    OBJ_VEC,
    OBJ_MAT4,
    OBJ_STR,
    OBJ_LIST,
    OBJ_TUPLE,
    OBJ_RECORD,
    OBJ_STRUCT,
    OBJ_VARIANT,
    OBJ_CLOSURE,
    OBJ_UPVALUE,
    OBJ_SEQ,
    OBJ_ARENA,
    OBJ_TASK,
    OBJ_CHANNEL,
} RushObjKind;

struct RushVmTask;
struct RushChannel;

typedef struct RushObj {
    struct RushObj *next;
    uint32_t kind;
    uint32_t flags; /* bit 0: is_const */
    size_t alloc_bytes;
} RushObj;

typedef struct RushObjInt64 {
    RushObj hdr;
    int64_t value;
} RushObjInt64;

typedef struct RushObjVec {
    RushObj hdr;
    RushVec vec;
} RushObjVec;

typedef struct RushObjMat4 {
    RushObj hdr;
    RushMat4 mat;
} RushObjMat4;

typedef struct RushObjStr {
    RushObj hdr;
    uint32_t len;
    uint64_t hash;
    char data[];
} RushObjStr;

typedef struct RushObjList {
    RushObj hdr;
    size_t len;
    size_t cap;
    RushVal *items;
} RushObjList;

typedef struct RushObjTuple {
    RushObj hdr;
    size_t len;
    RushVal items[];
} RushObjTuple;

typedef struct RushRecordEntry {
    const char *key;
    RushVal val;
} RushRecordEntry;

typedef struct RushObjRecord {
    RushObj hdr;
    size_t len;
    size_t cap;
    RushRecordEntry *entries;
} RushObjRecord;

typedef struct RushObjStruct {
    RushObj hdr;
    const char *type_name;
    size_t len;
    const char **fields;
    RushVal *values;
} RushObjStruct;

typedef struct RushObjVariant {
    RushObj hdr;
    const char *tag;
    size_t len;
    RushVal items[];
} RushObjVariant;

typedef struct RushObjUpval {
    RushObj hdr;
    RushVal value;
} RushObjUpval;

typedef struct RushChunk RushChunk;

typedef struct RushObjClosure {
    RushObj hdr;
    RushChunk *fn;
    size_t upval_count;
    RushObjUpval **upvals;
} RushObjClosure;

typedef enum RushSeqKind {
    SEQ_RANGE = 0,
    SEQ_LIST,
    SEQ_MAP,
    SEQ_FILTER,
    SEQ_FLAT_MAP,
    SEQ_TAKE,
    SEQ_SKIP,
    SEQ_ZIP,
} RushSeqKind;

typedef struct RushObjSeq {
    RushObj hdr;
    RushSeqKind seq_kind;
    double start;
    double end;
    double step;
    RushVal inner;
    RushVal other;
    RushVal fn_val;
    size_t count_param;
} RushObjSeq;

typedef struct RushObjArena {
    RushObj hdr;
    const char *name;
    size_t max_cells;
    bool persistent;
    bool allow_escape;
} RushObjArena;

typedef struct RushObjTask {
    RushObj hdr;
    struct RushVmTask *task;
} RushObjTask;

typedef struct RushObjChannel {
    RushObj hdr;
    struct RushChannel *ch;
} RushObjChannel;

typedef struct RushHeap {
    RushObj *head;
    size_t bytes_used;
    size_t max_bytes;
    bool is_const;
} RushHeap;

void rush_heap_init(RushHeap *h, size_t max_bytes, bool is_const);
void rush_heap_destroy(RushHeap *h);
void *rush_heap_alloc_raw(RushHeap *h, size_t bytes, bool *out_oom);

RUSH_INLINE bool rush_is_float(RushVal v) {
    return (v & RUSH_NANBOX_MASK) != RUSH_NANBOX_MASK;
}

RUSH_INLINE bool rush_is_int48(RushVal v) {
    return (v & RUSH_TAG_MASK) == RUSH_TAG_INT48;
}

RUSH_INLINE bool rush_is_null(RushVal v) {
    return v == RUSH_VAL_NULL;
}

RUSH_INLINE bool rush_is_bool(RushVal v) {
    return (v & ~1ULL) == RUSH_VAL_FALSE;
}

RUSH_INLINE bool rush_is_builtin(RushVal v) {
    return (v & RUSH_TAG_MASK) == RUSH_TAG_BUILTIN;
}

RUSH_INLINE bool rush_is_obj(RushVal v) {
    return (v & RUSH_TAG_MASK) == RUSH_TAG_OBJ;
}

RUSH_INLINE double rush_as_float(RushVal v) {
    double d;
    memcpy(&d, &v, sizeof(d));
    return d;
}

RUSH_INLINE RushVal rush_val_float(double d) {
    if (RUSH_UNLIKELY(isnan(d))) {
        return RUSH_CANON_QNAN;
    }
    uint64_t bits;
    memcpy(&bits, &d, sizeof(bits));
    return bits;
}

RUSH_INLINE RushVal rush_val_bool(bool b) {
    return b ? RUSH_VAL_TRUE : RUSH_VAL_FALSE;
}

RUSH_INLINE bool rush_as_bool(RushVal v) {
    return (v & 1ULL) != 0;
}

RUSH_INLINE RushVal rush_val_builtin(RushBuiltinId id) {
    return RUSH_TAG_BUILTIN | (uint64_t)id;
}

RUSH_INLINE RushBuiltinId rush_as_builtin(RushVal v) {
    return (RushBuiltinId)(v & 0xFFFFu);
}

RUSH_INLINE RushObj *rush_as_obj(RushVal v) {
    return (RushObj *)(uintptr_t)(v & RUSH_PAYLOAD_MASK);
}

RUSH_INLINE RushVal rush_val_obj(RushObj *obj) {
    return RUSH_TAG_OBJ | ((uint64_t)(uintptr_t)obj & RUSH_PAYLOAD_MASK);
}

RUSH_INLINE bool rush_is_obj_kind(RushVal v, RushObjKind kind) {
    return rush_is_obj(v) && rush_as_obj(v)->kind == (uint32_t)kind;
}

RUSH_INLINE bool rush_is_int(RushVal v) {
    return rush_is_int48(v) || rush_is_obj_kind(v, OBJ_INT64);
}

RUSH_INLINE int64_t rush_as_int(RushVal v) {
    if (RUSH_LIKELY(rush_is_int48(v))) {
        return ((int64_t)(v << 16)) >> 16;
    }
    return ((RushObjInt64 *)rush_as_obj(v))->value;
}

RushVal rush_val_int(RushHeap *h, int64_t i, bool *out_oom);
RushVal rush_make_vec(RushHeap *h, RushVec vec, bool *out_oom);
RushVal rush_make_mat4(RushHeap *h, RushMat4 mat, bool *out_oom);
RushVal rush_make_str(RushHeap *h, const char *s, size_t len, bool *out_oom);
RushVal rush_make_list(RushHeap *h, const RushVal *items, size_t len, bool *out_oom);
RushVal rush_make_tuple(RushHeap *h, const RushVal *items, size_t len, bool *out_oom);
RushVal rush_make_record(RushHeap *h, size_t cap, bool *out_oom);
RushVal rush_make_struct(RushHeap *h, const char *type_name, const char **fields, const RushVal *values, size_t len, bool *out_oom);
RushVal rush_make_variant(RushHeap *h, const char *tag, const RushVal *items, size_t len, bool *out_oom);
RushVal rush_make_closure(RushHeap *h, RushChunk *fn, size_t upval_count, bool *out_oom);
RushObjUpval *rush_make_upval(RushHeap *h, RushVal init, bool *out_oom);
RushVal rush_make_seq(RushHeap *h, RushObjSeq proto, bool *out_oom);
RushVal rush_make_arena(RushHeap *h, const char *name, size_t max_cells, bool persistent, bool allow_escape, bool *out_oom);
RushVal rush_make_task(RushHeap *h, struct RushVmTask *task, bool *out_oom);
RushVal rush_make_channel(RushHeap *h, struct RushChannel *ch, bool *out_oom);
RushVal rush_val_deep_clone(RushHeap *dst, RushVal v, bool *out_oom);

void rush_list_push(RushHeap *h, RushObjList *list, RushVal v, bool *out_oom);
bool rush_record_get(const RushObjRecord *rec, const char *key, RushVal *out);
void rush_record_set(RushHeap *h, RushObjRecord *rec, const char *key, RushVal val, bool *out_oom);

/* Numeric & equality helpers matching Rush semantics */
bool rush_as_exact_i64(RushVal v, int64_t *out);
bool rush_read_number(RushVal v, double *out);
bool rush_int_f64_eq(int64_t a, double b);
int rush_int_f64_cmp(int64_t a, double b); /* -1, 0, +1, or 2 if unordered (NaN) */
double rush_exact_remainder(double a, double b);
bool rush_values_equal(RushVal a, RushVal b);
size_t rush_utf8_scalar_len(const char *s, size_t byte_len);

const char *rush_builtin_name(RushBuiltinId id);
bool rush_builtin_from_name(const char *name, size_t len, RushBuiltinId *out);
char *rush_format_val(RushVal v);
RushResult rush_val_to_result(RushVal v);

#endif /* RUSH_VALUE_H */
