#ifndef RUSH_BC_H
#define RUSH_BC_H

#include "ast.h"
#include "value.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum RushOpcode : uint8_t {
    OP_CONST = 0,
    OP_NULL,
    OP_TRUE,
    OP_FALSE,
    OP_POP,
    OP_DUP,

    OP_GET_LOCAL,
    OP_SET_LOCAL,
    OP_INIT_CELL,
    OP_GET_UPVAL,
    OP_SET_UPVAL,
    OP_ADD_LOCAL_IMM,
    OP_COERCE_INT_LOCAL,
    OP_COERCE_INT,

    OP_MAKE_CLOSURE,

    OP_ADD,
    OP_SUB,
    OP_MUL,
    OP_DIV,
    OP_MOD,
    OP_POW,
    OP_NEG,
    OP_POS,
    OP_NOT,
    OP_BIT_NOT,
    OP_BIT_AND,
    OP_BIT_OR,
    OP_BIT_XOR,
    OP_SHL,
    OP_SHR,

    OP_EQ,
    OP_NEQ,
    OP_LT,
    OP_LE,
    OP_GT,
    OP_GE,

    OP_JMP,
    OP_JMP_IF_FALSE,
    OP_JMP_IF_TRUE,
    OP_JMP_IF_FALSE_PEEK,
    OP_JMP_IF_TRUE_PEEK,
    OP_REQUIRE_BOOL,
    OP_COALESCE_SOME,

    OP_FOR_PREP, /* pops iterable, initializes hidden iter slot `a`, jumps to `b` on error? or leaves iter */
    OP_FOR_STEP, /* advances iter slot `a`; pushes item & continues, or jumps to `b` when exhausted */

    OP_BUILD_LIST,
    OP_BUILD_TUPLE,
    OP_BUILD_RECORD,
    OP_BUILD_STRUCT,
    OP_BUILD_VARIANT,
    OP_BUILD_INTERP,

    OP_GET_FIELD,
    OP_SET_FIELD,
    OP_GET_INDEX,
    OP_SET_INDEX,

    OP_MATCH_PAT, /* checks TOS against compiled pattern `a`; on failure pops nothing and jumps to `b` */
    OP_BIND_PAT,  /* pops TOS and binds pattern locals starting at compiled pattern `a` */

    OP_CALL,
    OP_TAIL_CALL,
    OP_CALL_SELF,
    OP_TAIL_CALL_SELF,
    OP_CALL_BUILTIN,
    OP_AWAIT,
    OP_RETURN,
} RushOpcode;

typedef enum RushBoolReqKind : uint8_t {
    BOOL_REQ_COND = 0,
    BOOL_REQ_OPERAND = 1,
    BOOL_REQ_GUARD = 2,
} RushBoolReqKind;

typedef struct RushInstr {
    uint8_t op;
    uint8_t imm8;
    uint16_t a;
    uint32_t b;
} RushInstr;

static_assert(sizeof(RushInstr) == 8, "compact 8-byte bytecode instruction");

typedef struct RushUpvalDesc {
    bool is_local;
    uint16_t index;
} RushUpvalDesc;

typedef struct RushStructDesc {
    const char *name;
    const char **fields;
    size_t field_count;
} RushStructDesc;

typedef struct RushCompiledPat RushCompiledPat;
struct RushCompiledPat {
    RushPatKind kind;
    int32_t bind_slot; /* slot if PAT_BIND */
    const char *text;
    size_t str_len;
    int64_t int_val;
    double float_val;
    bool bool_val;
    RushCompiledPat **items;
    size_t item_count;
    const char **field_keys;
    RushCompiledPat **field_pats;
    size_t field_count;
};

struct RushChunk {
    uint32_t id;
    const char *name;
    uint16_t arity;
    uint16_t local_count;
    uint16_t mut_local_count;
    bool coerce_return_int;
    bool *captured_locals; /* array of length local_count (growable up to max_locals) */
    uint16_t captured_cap;
    bool is_async;
    bool has_try_or_unsupported_jit;

    RushInstr *code;
    uint32_t *spans; /* packed span start per instruction */
    uint32_t *span_ends;
    size_t code_len;
    size_t code_cap;

    RushVal *constants;
    size_t const_len;
    size_t const_cap;

    RushUpvalDesc *upvalues;
    size_t upval_len;
    size_t upval_cap;

    RushCompiledPat **pats;
    size_t pat_len;
    size_t pat_cap;

    RushAstType **param_types;
    RushAstType *ret_type;
};

typedef struct RushBytecodeProgram {
    RushInterner interner;
    RushHeap const_heap;

    RushChunk **chunks;
    size_t chunk_count;
    size_t chunk_cap;
    RushChunk *main_chunk;

    RushStructDesc *structs;
    size_t struct_count;
    size_t struct_cap;
} RushBytecodeProgram;

bool rush_bc_compile(
    const RushAstProgram *ast,
    RushInterner *interner,
    const RushModuleBinding *modules,
    size_t module_count,
    RushBytecodeProgram *out,
    char **out_error,
    uint32_t *out_err_pos
);

void rush_bc_free(RushBytecodeProgram *prog);

#endif /* RUSH_BC_H */
