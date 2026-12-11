#include "bc.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct LocalVar {
    const char *name;
    int depth;
    uint16_t slot;
    bool is_mut;
    bool is_const;
    bool is_captured;
    bool is_int_typed;
} LocalVar;

typedef struct LoopCtx {
    int depth;
    size_t continue_target;
    size_t *break_jumps;
    size_t break_count;
    size_t break_cap;
    struct LoopCtx *prev;
} LoopCtx;

typedef struct FnCompiler {
    struct FnCompiler *enclosing;
    RushBytecodeProgram *prog;
    RushChunk *chunk;
    const char *self_fn_name;
    LocalVar *locals;
    size_t local_count;
    size_t local_cap;
    int scope_depth;
    LoopCtx *loop;
} FnCompiler;

typedef struct CompileEnv {
    RushBytecodeProgram *prog;
    const RushModuleBinding *modules;
    size_t module_count;
    char **out_error;
    uint32_t *out_err_pos;
    bool had_error;
} CompileEnv;

static bool fail_bc(CompileEnv *env, uint32_t pos, const char *msg) {
    if (!env->had_error) {
        env->had_error = true;
        if (env->out_error && !*env->out_error) {
            *env->out_error = strdup(msg);
        }
        if (env->out_err_pos) {
            *env->out_err_pos = pos;
        }
    }
    return false;
}

static bool is_int_type_ann(const RushAstType *ty) {
    if (!ty || !ty->name) return false;
    return strcmp(ty->name, "int") == 0 || strcmp(ty->name, "i64") == 0;
}

static RushChunk *new_chunk(RushBytecodeProgram *prog, const char *name) {
    RushChunk *c = calloc(1, sizeof(RushChunk));
    c->id = (uint32_t)prog->chunk_count;
    c->name = name ? name : "<anon>";
    if (prog->chunk_count == prog->chunk_cap) {
        prog->chunk_cap = prog->chunk_cap ? prog->chunk_cap * 2 : 16;
        prog->chunks = realloc(prog->chunks, prog->chunk_cap * sizeof(RushChunk *));
    }
    prog->chunks[prog->chunk_count++] = c;
    return c;
}

static void mark_local_captured(RushChunk *c, uint16_t slot) {
    if (slot >= c->captured_cap) {
        uint16_t next = c->captured_cap ? c->captured_cap : 16;
        while (next <= slot) next *= 2;
        c->captured_locals = realloc(c->captured_locals, next * sizeof(bool));
        memset(c->captured_locals + c->captured_cap, 0, (next - c->captured_cap) * sizeof(bool));
        c->captured_cap = next;
    }
    c->captured_locals[slot] = true;
}

static size_t emit(FnCompiler *fc, RushInstr instr, uint32_t s, uint32_t e) {
    RushChunk *c = fc->chunk;
    if (c->code_len == c->code_cap) {
        c->code_cap = c->code_cap ? c->code_cap * 2 : 64;
        c->code = realloc(c->code, c->code_cap * sizeof(RushInstr));
        c->spans = realloc(c->spans, c->code_cap * sizeof(uint32_t));
        c->span_ends = realloc(c->span_ends, c->code_cap * sizeof(uint32_t));
    }
    size_t idx = c->code_len++;
    c->code[idx] = instr;
    c->spans[idx] = s;
    c->span_ends[idx] = e;
    return idx;
}

static size_t emit_jump(FnCompiler *fc, RushOpcode op, uint32_t s, uint32_t e) {
    return emit(fc, (RushInstr){.op = (uint8_t)op, .imm8 = 0, .a = 0, .b = 0}, s, e);
}

static void patch_jump(FnCompiler *fc, size_t instr_idx, size_t target) {
    fc->chunk->code[instr_idx].b = (uint32_t)target;
}

static uint32_t add_const(FnCompiler *fc, RushVal v) {
    RushChunk *c = fc->chunk;
    for (size_t i = 0; i < c->const_len; i++) {
        if (rush_values_equal(c->constants[i], v) &&
            rush_is_float(c->constants[i]) == rush_is_float(v) &&
            rush_is_int(c->constants[i]) == rush_is_int(v)) {
            return (uint32_t)i;
        }
    }
    if (c->const_len == c->const_cap) {
        c->const_cap = c->const_cap ? c->const_cap * 2 : 16;
        c->constants = realloc(c->constants, c->const_cap * sizeof(RushVal));
    }
    uint32_t idx = (uint32_t)c->const_len++;
    c->constants[idx] = v;
    return idx;
}

static uint32_t add_str_const(FnCompiler *fc, const char *s, size_t len) {
    bool oom = false;
    RushVal sv = rush_make_str(&fc->prog->const_heap, s, len, &oom);
    return add_const(fc, sv);
}

static int find_struct(const RushBytecodeProgram *prog, const char *name) {
    for (size_t i = 0; i < prog->struct_count; i++) {
        if (strcmp(prog->structs[i].name, name) == 0) {
            return (int)i;
        }
    }
    return -1;
}

static uint16_t alloc_slot(FnCompiler *fc, const char *name, bool is_mut, bool is_const, bool is_int_typed) {
    if (fc->local_count == fc->local_cap) {
        fc->local_cap = fc->local_cap ? fc->local_cap * 2 : 16;
        fc->locals = realloc(fc->locals, fc->local_cap * sizeof(LocalVar));
    }
    uint16_t slot = (uint16_t)fc->local_count;
    fc->locals[fc->local_count++] = (LocalVar){
        .name = name,
        .depth = fc->scope_depth,
        .slot = slot,
        .is_mut = is_mut,
        .is_const = is_const,
        .is_captured = false,
        .is_int_typed = is_int_typed,
    };
    if (fc->local_count > fc->chunk->local_count) {
        fc->chunk->local_count = (uint16_t)fc->local_count;
    }
    if (is_mut) {
        fc->chunk->mut_local_count++;
    }
    return slot;
}

static uint16_t alloc_temp_slot(FnCompiler *fc) {
    return alloc_slot(fc, "", true, false, false);
}

static int resolve_local(const FnCompiler *fc, const char *name) {
    if (!name || !name[0]) return -1;
    for (int i = (int)fc->local_count - 1; i >= 0; i--) {
        if (fc->locals[i].name && fc->locals[i].name[0] &&
            strcmp(fc->locals[i].name, name) == 0) {
            return i;
        }
    }
    return -1;
}

static uint16_t add_upvalue(FnCompiler *fc, bool is_local, uint16_t index) {
    RushChunk *c = fc->chunk;
    for (size_t i = 0; i < c->upval_len; i++) {
        if (c->upvalues[i].is_local == is_local && c->upvalues[i].index == index) {
            return (uint16_t)i;
        }
    }
    if (c->upval_len == c->upval_cap) {
        c->upval_cap = c->upval_cap ? c->upval_cap * 2 : 8;
        c->upvalues = realloc(c->upvalues, c->upval_cap * sizeof(RushUpvalDesc));
    }
    uint16_t uv = (uint16_t)c->upval_len++;
    c->upvalues[uv] = (RushUpvalDesc){.is_local = is_local, .index = index};
    return uv;
}

static int resolve_upvalue(FnCompiler *fc, const char *name) {
    if (!fc->enclosing || !name || !name[0]) return -1;
    int local = resolve_local(fc->enclosing, name);
    if (local >= 0) {
        fc->enclosing->locals[local].is_captured = true;
        mark_local_captured(fc->enclosing->chunk, (uint16_t)local);
        return (int)add_upvalue(fc, true, (uint16_t)local);
    }
    int uv = resolve_upvalue(fc->enclosing, name);
    if (uv >= 0) {
        return (int)add_upvalue(fc, false, (uint16_t)uv);
    }
    return -1;
}

static void begin_scope(FnCompiler *fc) {
    fc->scope_depth++;
}

static void end_scope(FnCompiler *fc) {
    fc->scope_depth--;
    while (fc->local_count > 0 && fc->locals[fc->local_count - 1].depth > fc->scope_depth) {
        fc->local_count--;
    }
}

static RushCompiledPat *compile_pat(FnCompiler *fc, const RushAstPat *pat, bool declare_bindings, bool is_mut) {
    RushCompiledPat *cp = calloc(1, sizeof(RushCompiledPat));
    cp->kind = pat->kind;
    cp->text = pat->name;
    cp->str_len = pat->str_len;
    cp->int_val = pat->int_val;
    cp->float_val = pat->float_val;
    cp->bool_val = pat->bool_val;
    cp->bind_slot = -1;

    switch (pat->kind) {
        case PAT_BIND:
            if (declare_bindings && pat->name) {
                uint16_t slot = alloc_slot(fc, pat->name, is_mut, false, false);
                cp->bind_slot = (int32_t)slot;
            }
            break;
        case PAT_TUPLE:
        case PAT_VARIANT:
            cp->item_count = pat->item_count;
            if (pat->item_count > 0) {
                cp->items = calloc(pat->item_count, sizeof(RushCompiledPat *));
                for (size_t i = 0; i < pat->item_count; i++) {
                    cp->items[i] = compile_pat(fc, pat->items[i], declare_bindings, is_mut);
                }
            }
            break;
        case PAT_RECORD:
            cp->field_count = pat->field_count;
            if (pat->field_count > 0) {
                cp->field_keys = calloc(pat->field_count, sizeof(const char *));
                cp->field_pats = calloc(pat->field_count, sizeof(RushCompiledPat *));
                for (size_t i = 0; i < pat->field_count; i++) {
                    cp->field_keys[i] = pat->fields[i].key;
                    cp->field_pats[i] = compile_pat(fc, pat->fields[i].pat, declare_bindings, is_mut);
                }
            }
            break;
        default:
            break;
    }
    return cp;
}

static uint16_t register_pat(FnCompiler *fc, RushCompiledPat *cp) {
    RushChunk *c = fc->chunk;
    if (c->pat_len == c->pat_cap) {
        c->pat_cap = c->pat_cap ? c->pat_cap * 2 : 8;
        c->pats = realloc(c->pats, c->pat_cap * sizeof(RushCompiledPat *));
    }
    uint16_t idx = (uint16_t)c->pat_len++;
    c->pats[idx] = cp;
    return idx;
}

static bool compile_expr(CompileEnv *env, FnCompiler *fc, const RushAstExpr *e, bool tail_pos);
static bool compile_stmt(CompileEnv *env, FnCompiler *fc, const RushAstStmt *s, bool keep_value);
static bool compile_stmt_list(
    CompileEnv *env,
    FnCompiler *fc,
    RushAstStmt *const *stmts,
    size_t count,
    bool value_expr,
    bool tail_pos
);

static bool expr_has_placeholder(const RushAstExpr *e) {
    if (!e) return false;
    if (e->kind == EXPR_PLACEHOLDER) return true;
    return false;
}

static bool compile_fn_body(
    CompileEnv *env,
    FnCompiler *parent,
    const char *name,
    const RushFnParam *params,
    size_t param_count,
    const RushAstType *ret_type,
    RushAstStmt *const *body_stmts,
    size_t body_count,
    const RushAstExpr *body_expr,
    uint32_t span_start,
    uint32_t span_end,
    RushChunk **out_chunk
) {
    RushChunk *chunk = new_chunk(env->prog, name);
    chunk->arity = (uint16_t)param_count;
    chunk->coerce_return_int = is_int_type_ann(ret_type);
    chunk->ret_type = (RushAstType *)ret_type;
    if (param_count > 0) {
        chunk->param_types = calloc(param_count, sizeof(RushAstType *));
        for (size_t i = 0; i < param_count; i++) {
            chunk->param_types[i] = params[i].type_ann;
        }
    }

    FnCompiler fc = {
        .enclosing = parent,
        .prog = env->prog,
        .chunk = chunk,
        .self_fn_name = name,
        .locals = NULL,
        .local_count = 0,
        .local_cap = 0,
        .scope_depth = 0,
        .loop = NULL,
    };

    /* Allocate parameter slots 0..arity-1 */
    uint16_t *pat_destr_slots = calloc(param_count ? param_count : 1, sizeof(uint16_t));
    for (size_t i = 0; i < param_count; i++) {
        const RushAstPat *p = params[i].pat;
        const char *pname = (p && p->kind == PAT_BIND) ? p->name : "";
        bool is_int_t = is_int_type_ann(params[i].type_ann);
        pat_destr_slots[i] = alloc_slot(&fc, pname, false, true, is_int_t);
        if (is_int_t) {
            emit(&fc, (RushInstr){.op = OP_COERCE_INT_LOCAL, .a = pat_destr_slots[i]}, span_start, span_end);
        }
    }
    /* Destructure tuple/record params after allocating all parameter slots */
    for (size_t i = 0; i < param_count; i++) {
        const RushAstPat *p = params[i].pat;
        if (p && p->kind != PAT_BIND && p->kind != PAT_WILDCARD) {
            emit(&fc, (RushInstr){.op = OP_GET_LOCAL, .a = pat_destr_slots[i]}, p->start, p->end);
            RushCompiledPat *cp = compile_pat(&fc, p, true, false);
            uint16_t pidx = register_pat(&fc, cp);
            emit(&fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, p->start, p->end);
        }
    }
    free(pat_destr_slots);

    bool ok = true;
    if (body_expr) {
        ok = compile_expr(env, &fc, body_expr, !chunk->coerce_return_int);
        if (ok) {
            if (chunk->coerce_return_int) {
                emit(&fc, (RushInstr){.op = OP_COERCE_INT}, span_end, span_end);
            }
            emit(&fc, (RushInstr){.op = OP_RETURN}, span_end, span_end);
        }
    } else {
        ok = compile_stmt_list(env, &fc, body_stmts, body_count, true, !chunk->coerce_return_int);
        if (ok) {
            if (chunk->code_len == 0 || chunk->code[chunk->code_len - 1].op != OP_RETURN) {
                if (chunk->coerce_return_int) {
                    emit(&fc, (RushInstr){.op = OP_COERCE_INT}, span_end, span_end);
                }
                emit(&fc, (RushInstr){.op = OP_RETURN}, span_end, span_end);
            }
        }
    }

    free(fc.locals);
    *out_chunk = chunk;
    return ok;
}

static bool compile_call_with_args(
    CompileEnv *env,
    FnCompiler *fc,
    const RushAstExpr *callee,
    RushAstExpr *const *args,
    size_t argc,
    bool tail_pos,
    uint32_t s,
    uint32_t e
) {
    /* Struct construction: Particle({ pos: ..., weight: 1.5 }) */
    if (callee->kind == EXPR_IDENT) {
        int sidx = find_struct(env->prog, callee->u.str.data);
        if (sidx >= 0 && argc == 1) {
            if (args[0]->kind == EXPR_RECORD) {
                const RushStructDesc *sd = &env->prog->structs[sidx];
                bool simple = true;
                for (size_t i = 0; i < args[0]->u.rec.count; i++) {
                    if (args[0]->u.rec.fields[i].is_spread) simple = false;
                }
                if (simple && args[0]->u.rec.count == sd->field_count) {
                    /* Push fields in canonical struct field order! */
                    for (size_t fi = 0; fi < sd->field_count; fi++) {
                        const char *fname = sd->fields[fi];
                        const RushAstExpr *fval = NULL;
                        for (size_t ri = 0; ri < args[0]->u.rec.count; ri++) {
                            if (strcmp(args[0]->u.rec.fields[ri].key, fname) == 0) {
                                fval = args[0]->u.rec.fields[ri].value;
                                break;
                            }
                        }
                        if (!fval) {
                            return fail_bc(env, s, "Missing struct field");
                        }
                        if (!compile_expr(env, fc, fval, false)) return false;
                    }
                    emit(fc, (RushInstr){.op = OP_BUILD_STRUCT, .imm8 = 0, .a = (uint16_t)sidx, .b = (uint32_t)sd->field_count}, s, e);
                    return true;
                }
            }
            if (!compile_expr(env, fc, args[0], false)) return false;
            emit(fc, (RushInstr){.op = OP_BUILD_STRUCT, .imm8 = 1, .a = (uint16_t)sidx, .b = 1}, s, e);
            return true;
        }

        /* Self-recursion without local shadowing? */
        if (fc->self_fn_name && strcmp(callee->u.str.data, fc->self_fn_name) == 0 &&
            resolve_local(fc, fc->self_fn_name) < 0) {
            for (size_t i = 0; i < argc; i++) {
                if (!compile_expr(env, fc, args[i], false)) return false;
            }
            RushOpcode op = tail_pos ? OP_TAIL_CALL_SELF : OP_CALL_SELF;
            emit(fc, (RushInstr){.op = (uint8_t)op, .a = (uint16_t)argc}, s, e);
            return true;
        }

        /* Direct builtin call when not shadowed by local/upvalue */
        RushBuiltinId bid;
        if (resolve_local(fc, callee->u.str.data) < 0 &&
            resolve_upvalue(fc, callee->u.str.data) < 0 &&
            rush_builtin_from_name(callee->u.str.data, callee->u.str.len, &bid)) {
            for (size_t i = 0; i < argc; i++) {
                if (!compile_expr(env, fc, args[i], false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_CALL_BUILTIN, .a = (uint16_t)argc, .b = (uint32_t)bid}, s, e);
            return true;
        }
    }

    if (!compile_expr(env, fc, callee, false)) return false;
    for (size_t i = 0; i < argc; i++) {
        if (!compile_expr(env, fc, args[i], false)) return false;
    }
    RushOpcode op = tail_pos ? OP_TAIL_CALL : OP_CALL;
    emit(fc, (RushInstr){.op = (uint8_t)op, .a = (uint16_t)argc}, s, e);
    return true;
}

static bool compile_pipe(CompileEnv *env, FnCompiler *fc, const RushAstExpr *lhs, const RushAstExpr *rhs, bool tail_pos, uint32_t s, uint32_t e) {
    if (!compile_expr(env, fc, lhs, false)) return false;

    if (rhs->kind == EXPR_CALL) {
        size_t ph_count = 0;
        for (size_t i = 0; i < rhs->u.call.argc; i++) {
            if (expr_has_placeholder(rhs->u.call.args[i])) {
                ph_count++;
            }
        }
        if (ph_count > 0) {
            uint16_t tmp = alloc_temp_slot(fc);
            emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = tmp}, s, e);
            emit(fc, (RushInstr){.op = OP_POP}, s, e);
            /* If callee is builtin/self or general: */
            const RushAstExpr *cal = rhs->u.call.callee;
            RushBuiltinId bid;
            if (cal->kind == EXPR_IDENT && resolve_local(fc, cal->u.str.data) < 0 &&
                resolve_upvalue(fc, cal->u.str.data) < 0 &&
                rush_builtin_from_name(cal->u.str.data, cal->u.str.len, &bid)) {
                for (size_t i = 0; i < rhs->u.call.argc; i++) {
                    if (expr_has_placeholder(rhs->u.call.args[i])) {
                        emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
                    } else if (!compile_expr(env, fc, rhs->u.call.args[i], false)) {
                        return false;
                    }
                }
                emit(fc, (RushInstr){.op = OP_CALL_BUILTIN, .a = (uint16_t)rhs->u.call.argc, .b = (uint32_t)bid}, s, e);
                return true;
            }
            if (!compile_expr(env, fc, cal, false)) return false;
            for (size_t i = 0; i < rhs->u.call.argc; i++) {
                if (expr_has_placeholder(rhs->u.call.args[i])) {
                    emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
                } else if (!compile_expr(env, fc, rhs->u.call.args[i], false)) {
                    return false;
                }
            }
            emit(fc, (RushInstr){.op = (uint8_t)(tail_pos ? OP_TAIL_CALL : OP_CALL), .a = (uint16_t)rhs->u.call.argc}, s, e);
            return true;
        }

        /* No placeholders: prepend LHS as first argument after callee. Keep LHS evaluated BEFORE callee/args by storing in temp! */
        uint16_t tmp = alloc_temp_slot(fc);
        emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = tmp}, s, e);
        emit(fc, (RushInstr){.op = OP_POP}, s, e);
        const RushAstExpr *cal = rhs->u.call.callee;
        RushBuiltinId bid;
        if (cal->kind == EXPR_IDENT && resolve_local(fc, cal->u.str.data) < 0 &&
            resolve_upvalue(fc, cal->u.str.data) < 0 &&
            rush_builtin_from_name(cal->u.str.data, cal->u.str.len, &bid)) {
            emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
            for (size_t i = 0; i < rhs->u.call.argc; i++) {
                if (!compile_expr(env, fc, rhs->u.call.args[i], false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_CALL_BUILTIN, .a = (uint16_t)(rhs->u.call.argc + 1), .b = (uint32_t)bid}, s, e);
            return true;
        }
        if (!compile_expr(env, fc, cal, false)) return false;
        emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
        for (size_t i = 0; i < rhs->u.call.argc; i++) {
            if (!compile_expr(env, fc, rhs->u.call.args[i], false)) return false;
        }
        emit(fc, (RushInstr){.op = (uint8_t)(tail_pos ? OP_TAIL_CALL : OP_CALL), .a = (uint16_t)(rhs->u.call.argc + 1)}, s, e);
        return true;
    }

    /* Bare stage identifier: `x | polygon` or `x | curves.fn` */
    uint16_t tmp = alloc_temp_slot(fc);
    emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = tmp}, s, e);
    emit(fc, (RushInstr){.op = OP_POP}, s, e);
    if (rhs->kind == EXPR_IDENT) {
        RushBuiltinId bid;
        if (resolve_local(fc, rhs->u.str.data) < 0 &&
            resolve_upvalue(fc, rhs->u.str.data) < 0 &&
            rush_builtin_from_name(rhs->u.str.data, rhs->u.str.len, &bid)) {
            emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
            emit(fc, (RushInstr){.op = OP_CALL_BUILTIN, .a = 1, .b = (uint32_t)bid}, s, e);
            return true;
        }
    }
    if (!compile_expr(env, fc, rhs, false)) return false;
    emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = tmp}, s, e);
    emit(fc, (RushInstr){.op = (uint8_t)(tail_pos ? OP_TAIL_CALL : OP_CALL), .a = 1}, s, e);
    return true;
}

static bool compile_expr(CompileEnv *env, FnCompiler *fc, const RushAstExpr *e, bool tail_pos) {
    if (!e) return false;
    uint32_t s = e->start, end = e->end;

    switch (e->kind) {
        case EXPR_NULL:
            emit(fc, (RushInstr){.op = OP_NULL}, s, end);
            return true;
        case EXPR_BOOL:
            emit(fc, (RushInstr){.op = (uint8_t)(e->u.bool_val ? OP_TRUE : OP_FALSE)}, s, end);
            return true;
        case EXPR_INT: {
            RushVal iv = rush_val_int(&fc->prog->const_heap, e->u.int_val, NULL);
            uint32_t ci = add_const(fc, iv);
            emit(fc, (RushInstr){.op = OP_CONST, .b = ci}, s, end);
            return true;
        }
        case EXPR_FLOAT: {
            RushVal fv = rush_val_float(e->u.num.float_val);
            uint32_t ci = add_const(fc, fv);
            emit(fc, (RushInstr){.op = OP_CONST, .b = ci}, s, end);
            return true;
        }
        case EXPR_STR: {
            uint32_t ci = add_str_const(fc, e->u.str.data, e->u.str.len);
            emit(fc, (RushInstr){.op = OP_CONST, .b = ci}, s, end);
            return true;
        }
        case EXPR_INTERP: {
            for (size_t i = 0; i < e->u.list.count; i++) {
                if (!compile_expr(env, fc, e->u.list.parts[i], false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_BUILD_INTERP, .a = (uint16_t)e->u.list.count}, s, end);
            return true;
        }
        case EXPR_IDENT: {
            int local = resolve_local(fc, e->u.str.data);
            if (local >= 0) {
                emit(fc, (RushInstr){.op = OP_GET_LOCAL, .a = (uint16_t)local}, s, end);
                return true;
            }
            int uv = resolve_upvalue(fc, e->u.str.data);
            if (uv >= 0) {
                emit(fc, (RushInstr){.op = OP_GET_UPVAL, .a = (uint16_t)uv}, s, end);
                return true;
            }
            RushBuiltinId bid;
            if (rush_builtin_from_name(e->u.str.data, e->u.str.len, &bid)) {
                uint32_t ci = add_const(fc, rush_val_builtin(bid));
                emit(fc, (RushInstr){.op = OP_CONST, .b = ci}, s, end);
                return true;
            }
            /* Bare enum variant like `Some` / `None` or unresolved symbol? */
            char msg[128];
            snprintf(msg, sizeof(msg), "Undefined variable '%s'", e->u.str.data);
            return fail_bc(env, s, msg);
        }
        case EXPR_PLACEHOLDER:
            return fail_bc(env, s, "Placeholder '_' can only be used in pipeline call arguments");
        case EXPR_LIST: {
            for (size_t i = 0; i < e->u.list.count; i++) {
                if (!compile_expr(env, fc, e->u.list.parts[i], false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_BUILD_LIST, .a = (uint16_t)e->u.list.count}, s, end);
            return true;
        }
        case EXPR_TUPLE: {
            for (size_t i = 0; i < e->u.list.count; i++) {
                if (!compile_expr(env, fc, e->u.list.parts[i], false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_BUILD_TUPLE, .a = (uint16_t)e->u.list.count}, s, end);
            return true;
        }
        case EXPR_RECORD: {
            for (size_t i = 0; i < e->u.rec.count; i++) {
                const RushRecordField *f = &e->u.rec.fields[i];
                if (f->is_spread) {
                    emit(fc, (RushInstr){.op = OP_NULL}, s, end); /* marker for spread */
                } else {
                    uint32_t kci = add_str_const(fc, f->key, strlen(f->key));
                    emit(fc, (RushInstr){.op = OP_CONST, .b = kci}, s, end);
                }
                if (!compile_expr(env, fc, f->value, false)) return false;
            }
            emit(fc, (RushInstr){.op = OP_BUILD_RECORD, .a = (uint16_t)e->u.rec.count}, s, end);
            return true;
        }
        case EXPR_STRUCT_LIT: {
            int sidx = find_struct(env->prog, e->u.rec.struct_name);
            if (sidx < 0) {
                return fail_bc(env, s, "Unknown struct type");
            }
            const RushStructDesc *sd = &env->prog->structs[sidx];
            bool has_spread = false;
            for (size_t i = 0; i < e->u.rec.count; i++) {
                if (e->u.rec.fields[i].is_spread) has_spread = true;
            }
            if (!has_spread && e->u.rec.count == sd->field_count) {
                for (size_t fi = 0; fi < sd->field_count; fi++) {
                    const RushAstExpr *fval = NULL;
                    for (size_t ri = 0; ri < e->u.rec.count; ri++) {
                        if (strcmp(e->u.rec.fields[ri].key, sd->fields[fi]) == 0) {
                            fval = e->u.rec.fields[ri].value;
                            break;
                        }
                    }
                    if (!fval) return fail_bc(env, s, "Missing struct field");
                    if (!compile_expr(env, fc, fval, false)) return false;
                }
                emit(fc, (RushInstr){.op = OP_BUILD_STRUCT, .imm8 = 0, .a = (uint16_t)sidx, .b = (uint32_t)sd->field_count}, s, end);
                return true;
            }
            return fail_bc(env, s, "Invalid struct literal fields");
        }
        case EXPR_UNARY: {
            if (!compile_expr(env, fc, e->u.unary.operand, false)) return false;
            RushOpcode uop = OP_NEG;
            if (e->u.unary.op == UNARY_POS) uop = OP_POS;
            else if (e->u.unary.op == UNARY_NOT) uop = OP_NOT;
            else if (e->u.unary.op == UNARY_BIT_NOT) uop = OP_BIT_NOT;
            emit(fc, (RushInstr){.op = (uint8_t)uop}, s, end);
            return true;
        }
        case EXPR_BINARY: {
            if (e->u.binary.op == BIN_AND) {
                if (!compile_expr(env, fc, e->u.binary.left, false)) return false;
                emit(fc, (RushInstr){.op = OP_REQUIRE_BOOL, .imm8 = BOOL_REQ_OPERAND}, s, end);
                size_t jf = emit_jump(fc, OP_JMP_IF_FALSE_PEEK, s, end);
                emit(fc, (RushInstr){.op = OP_POP}, s, end);
                if (!compile_expr(env, fc, e->u.binary.right, false)) return false;
                emit(fc, (RushInstr){.op = OP_REQUIRE_BOOL, .imm8 = BOOL_REQ_OPERAND}, s, end);
                patch_jump(fc, jf, fc->chunk->code_len);
                return true;
            }
            if (e->u.binary.op == BIN_OR) {
                if (!compile_expr(env, fc, e->u.binary.left, false)) return false;
                emit(fc, (RushInstr){.op = OP_REQUIRE_BOOL, .imm8 = BOOL_REQ_OPERAND}, s, end);
                size_t jt = emit_jump(fc, OP_JMP_IF_TRUE_PEEK, s, end);
                emit(fc, (RushInstr){.op = OP_POP}, s, end);
                if (!compile_expr(env, fc, e->u.binary.right, false)) return false;
                emit(fc, (RushInstr){.op = OP_REQUIRE_BOOL, .imm8 = BOOL_REQ_OPERAND}, s, end);
                patch_jump(fc, jt, fc->chunk->code_len);
                return true;
            }
            if (!compile_expr(env, fc, e->u.binary.left, false)) return false;
            if (!compile_expr(env, fc, e->u.binary.right, false)) return false;
            RushOpcode bop = OP_ADD;
            switch (e->u.binary.op) {
                case BIN_ADD: bop = OP_ADD; break;
                case BIN_SUB: bop = OP_SUB; break;
                case BIN_MUL: bop = OP_MUL; break;
                case BIN_DIV: bop = OP_DIV; break;
                case BIN_MOD: bop = OP_MOD; break;
                case BIN_POW: bop = OP_POW; break;
                case BIN_EQ: bop = OP_EQ; break;
                case BIN_NEQ: bop = OP_NEQ; break;
                case BIN_LT: bop = OP_LT; break;
                case BIN_LE: bop = OP_LE; break;
                case BIN_GT: bop = OP_GT; break;
                case BIN_GE: bop = OP_GE; break;
                case BIN_BIT_AND: bop = OP_BIT_AND; break;
                case BIN_BIT_XOR: bop = OP_BIT_XOR; break;
                case BIN_SHL: bop = OP_SHL; break;
                case BIN_SHR: bop = OP_SHR; break;
                default: break;
            }
            emit(fc, (RushInstr){.op = (uint8_t)bop}, s, end);
            return true;
        }
        case EXPR_COALESCE: {
            if (!compile_expr(env, fc, e->u.binary.left, false)) return false;
            size_t j_some = emit_jump(fc, OP_COALESCE_SOME, s, end);
            if (!compile_expr(env, fc, e->u.binary.right, tail_pos)) return false;
            patch_jump(fc, j_some, fc->chunk->code_len);
            return true;
        }
        case EXPR_PIPE:
            return compile_pipe(env, fc, e->u.binary.left, e->u.binary.right, tail_pos, s, end);
        case EXPR_CALL:
            return compile_call_with_args(env, fc, e->u.call.callee, e->u.call.args, e->u.call.argc, tail_pos, s, end);
        case EXPR_MEMBER: {
            if (!compile_expr(env, fc, e->u.member.obj, false)) return false;
            uint32_t nci = add_str_const(fc, e->u.member.name, strlen(e->u.member.name));
            emit(fc, (RushInstr){.op = OP_GET_FIELD, .b = nci}, s, end);
            return true;
        }
        case EXPR_INDEX: {
            if (!compile_expr(env, fc, e->u.index.obj, false)) return false;
            if (!compile_expr(env, fc, e->u.index.index, false)) return false;
            emit(fc, (RushInstr){.op = OP_GET_INDEX}, s, end);
            return true;
        }
        case EXPR_ASSIGN: {
            const RushAstExpr *tgt = e->u.assign.target;
            RushAssignOp op = e->u.assign.op;
            if (tgt->kind == EXPR_IDENT) {
                const char *vname = tgt->u.str.data;
                int local = resolve_local(fc, vname);
                int uv = (local < 0) ? resolve_upvalue(fc, vname) : -1;
                if (local < 0 && uv < 0) {
                    return fail_bc(env, s, "Undefined assignment target");
                }
                if (local >= 0 && !fc->locals[local].is_mut) {
                    return fail_bc(env, s, "Cannot reassign immutable binding");
                }
                /* Fast superinstruction: x += const_num on local */
                if (op == ASSIGN_ADD && local >= 0 && !fc->locals[local].is_captured &&
                    (e->u.assign.value->kind == EXPR_INT || e->u.assign.value->kind == EXPR_FLOAT)) {
                    RushVal cv = (e->u.assign.value->kind == EXPR_INT)
                        ? rush_val_int(&fc->prog->const_heap, e->u.assign.value->u.int_val, NULL)
                        : rush_val_float(e->u.assign.value->u.num.float_val);
                    uint32_t ci = add_const(fc, cv);
                    emit(fc, (RushInstr){.op = OP_ADD_LOCAL_IMM, .a = (uint16_t)local, .b = ci}, s, end);
                    return true;
                }
                if (op != ASSIGN_EQ) {
                    emit(fc, (RushInstr){
                        .op = (uint8_t)(local >= 0 ? OP_GET_LOCAL : OP_GET_UPVAL),
                        .a = (uint16_t)(local >= 0 ? local : uv)
                    }, s, end);
                }
                if (!compile_expr(env, fc, e->u.assign.value, false)) return false;
                if (op != ASSIGN_EQ) {
                    RushOpcode bop = op == ASSIGN_ADD ? OP_ADD
                                   : op == ASSIGN_SUB ? OP_SUB
                                   : op == ASSIGN_MUL ? OP_MUL
                                   : op == ASSIGN_DIV ? OP_DIV : OP_MOD;
                    emit(fc, (RushInstr){.op = (uint8_t)bop}, s, end);
                }
                emit(fc, (RushInstr){
                    .op = (uint8_t)(local >= 0 ? OP_SET_LOCAL : OP_SET_UPVAL),
                    .a = (uint16_t)(local >= 0 ? local : uv)
                }, s, end);
                return true;
            }
            if (tgt->kind == EXPR_MEMBER) {
                uint32_t nci = add_str_const(fc, tgt->u.member.name, strlen(tgt->u.member.name));
                if (!compile_expr(env, fc, tgt->u.member.obj, false)) return false;
                if (op != ASSIGN_EQ) {
                    emit(fc, (RushInstr){.op = OP_DUP}, s, end);
                    emit(fc, (RushInstr){.op = OP_GET_FIELD, .b = nci}, s, end);
                }
                if (!compile_expr(env, fc, e->u.assign.value, false)) return false;
                if (op != ASSIGN_EQ) {
                    RushOpcode bop = op == ASSIGN_ADD ? OP_ADD
                                   : op == ASSIGN_SUB ? OP_SUB
                                   : op == ASSIGN_MUL ? OP_MUL
                                   : op == ASSIGN_DIV ? OP_DIV : OP_MOD;
                    emit(fc, (RushInstr){.op = (uint8_t)bop}, s, end);
                }
                emit(fc, (RushInstr){.op = OP_SET_FIELD, .b = nci}, s, end);
                return true;
            }
            if (tgt->kind == EXPR_INDEX) {
                if (!compile_expr(env, fc, tgt->u.index.obj, false)) return false;
                if (!compile_expr(env, fc, tgt->u.index.index, false)) return false;
                if (!compile_expr(env, fc, e->u.assign.value, false)) return false;
                emit(fc, (RushInstr){.op = OP_SET_INDEX, .imm8 = (uint8_t)op}, s, end);
                return true;
            }
            return fail_bc(env, s, "Invalid assignment target");
        }
        case EXPR_LAMBDA: {
            RushChunk *fn_chunk = NULL;
            if (!compile_fn_body(
                    env, fc, "<lambda>",
                    e->u.lambda.params, e->u.lambda.param_count, NULL,
                    e->u.lambda.body_stmts, e->u.lambda.body_stmt_count,
                    e->u.lambda.body_expr, s, end, &fn_chunk
                )) {
                return false;
            }
            fn_chunk->is_async = e->u.lambda.is_async;
            emit(fc, (RushInstr){.op = OP_MAKE_CLOSURE, .b = fn_chunk->id}, s, end);
            return true;
        }
        case EXPR_AWAIT: {
            if (!compile_expr(env, fc, e->u.unary.operand, false)) return false;
            emit(fc, (RushInstr){.op = OP_AWAIT}, s, end);
            return true;
        }
        case EXPR_SPAWN: {
            RushChunk *fn_chunk = NULL;
            if (!compile_fn_body(
                    env, fc, "<spawn>",
                    NULL, 0, NULL,
                    NULL, 0,
                    e->u.unary.operand, s, end, &fn_chunk
                )) {
                return false;
            }
            fn_chunk->is_async = true;
            emit(fc, (RushInstr){.op = OP_MAKE_CLOSURE, .b = fn_chunk->id}, s, end);
            emit(fc, (RushInstr){.op = OP_CALL, .a = 0}, s, end);
            return true;
        }
        case EXPR_IF: {
            if (!compile_expr(env, fc, e->u.if_expr.cond, false)) return false;
            size_t j_else = emit_jump(fc, OP_JMP_IF_FALSE, s, end);
            begin_scope(fc);
            if (!compile_stmt_list(env, fc, e->u.if_expr.then_stmts, e->u.if_expr.then_count, true, tail_pos)) {
                return false;
            }
            end_scope(fc);
            size_t j_end = emit_jump(fc, OP_JMP, s, end);
            patch_jump(fc, j_else, fc->chunk->code_len);
            if (e->u.if_expr.else_count > 0) {
                begin_scope(fc);
                if (!compile_stmt_list(env, fc, e->u.if_expr.else_stmts, e->u.if_expr.else_count, true, tail_pos)) {
                    return false;
                }
                end_scope(fc);
            } else {
                emit(fc, (RushInstr){.op = OP_NULL}, s, end);
            }
            patch_jump(fc, j_end, fc->chunk->code_len);
            return true;
        }
        case EXPR_IF_LET: {
            if (!compile_expr(env, fc, e->u.if_expr.cond, false)) return false;
            begin_scope(fc);
            RushCompiledPat *cp = compile_pat(fc, e->u.if_expr.pat, true, false);
            uint16_t pidx = register_pat(fc, cp);
            size_t j_fail = emit(fc, (RushInstr){.op = OP_MATCH_PAT, .a = pidx, .b = 0}, s, end);
            emit(fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, s, end);
            if (!compile_stmt_list(env, fc, e->u.if_expr.then_stmts, e->u.if_expr.then_count, true, tail_pos)) {
                return false;
            }
            end_scope(fc);
            size_t j_end = emit_jump(fc, OP_JMP, s, end);
            patch_jump(fc, j_fail, fc->chunk->code_len);
            emit(fc, (RushInstr){.op = OP_POP}, s, end);
            if (e->u.if_expr.else_count > 0) {
                begin_scope(fc);
                if (!compile_stmt_list(env, fc, e->u.if_expr.else_stmts, e->u.if_expr.else_count, true, tail_pos)) {
                    return false;
                }
                end_scope(fc);
            } else {
                emit(fc, (RushInstr){.op = OP_NULL}, s, end);
            }
            patch_jump(fc, j_end, fc->chunk->code_len);
            return true;
        }
        case EXPR_MATCH: {
            if (!compile_expr(env, fc, e->u.match_expr.scrutinee, false)) return false;
            size_t n = e->u.match_expr.arm_count;
            size_t *end_jumps = calloc(n ? n : 1, sizeof(size_t));
            for (size_t i = 0; i < n; i++) {
                const RushMatchArm *arm = &e->u.match_expr.arms[i];
                begin_scope(fc);
                RushCompiledPat *cp = compile_pat(fc, arm->pat, true, false);
                uint16_t pidx = register_pat(fc, cp);
                size_t j_next = emit(fc, (RushInstr){.op = OP_MATCH_PAT, .a = pidx, .b = 0}, s, end);
                emit(fc, (RushInstr){.op = OP_DUP}, s, end); /* keep scrutinee below in case guard fails */
                emit(fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, s, end);
                size_t j_guard_fail = 0;
                bool has_guard = (arm->guard != NULL);
                if (has_guard) {
                    if (!compile_expr(env, fc, arm->guard, false)) {
                        free(end_jumps);
                        return false;
                    }
                    j_guard_fail = emit_jump(fc, OP_JMP_IF_FALSE, s, end);
                }
                emit(fc, (RushInstr){.op = OP_POP}, s, end); /* pop scrutinee */
                if (!compile_expr(env, fc, arm->value, tail_pos)) {
                    free(end_jumps);
                    return false;
                }
                end_jumps[i] = emit_jump(fc, OP_JMP, s, end);
                size_t next_arm = fc->chunk->code_len;
                patch_jump(fc, j_next, next_arm);
                if (has_guard) {
                    patch_jump(fc, j_guard_fail, next_arm);
                }
                end_scope(fc);
            }
            /* No arm matched: pop scrutinee and trap? Push null or error */
            emit(fc, (RushInstr){.op = OP_POP}, s, end);
            emit(fc, (RushInstr){.op = OP_NULL}, s, end);
            for (size_t i = 0; i < n; i++) {
                patch_jump(fc, end_jumps[i], fc->chunk->code_len);
            }
            free(end_jumps);
            return true;
        }
        case EXPR_BLOCK: {
            begin_scope(fc);
            bool ok = compile_stmt_list(env, fc, e->u.block.stmts, e->u.block.count, true, tail_pos);
            end_scope(fc);
            return ok;
        }
    }
    return false;
}

static void hoist_fn_decls(FnCompiler *fc, RushAstStmt *const *stmts, size_t count) {
    /* Pre-declare all fn slots and allocate their upvalue cells so mutual recursion works cleanly. */
    for (size_t i = 0; i < count; i++) {
        if (stmts[i]->kind == STMT_FN_DECL) {
            uint16_t slot = alloc_slot(fc, stmts[i]->u.fn_decl.name, false, true, false);
            emit(fc, (RushInstr){.op = OP_INIT_CELL, .a = slot}, stmts[i]->start, stmts[i]->end);
        }
    }
}

static bool compile_stmt(CompileEnv *env, FnCompiler *fc, const RushAstStmt *s, bool keep_value) {
    uint32_t st = s->start, en = s->end;
    switch (s->kind) {
        case STMT_EXPR:
            if (!compile_expr(env, fc, s->u.expr, keep_value && fc->enclosing != NULL)) {
                return false;
            }
            if (!keep_value) {
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
            }
            return true;

        case STMT_VAR_DECL: {
            const RushAstPat *pat = s->u.var_decl.pat;
            if (!compile_expr(env, fc, s->u.var_decl.init, false)) return false;

            if (pat->kind == PAT_BIND && s->u.var_decl.else_count == 0) {
                bool is_int_t = is_int_type_ann(s->u.var_decl.type_ann);
                uint16_t slot = alloc_slot(fc, pat->name, s->u.var_decl.is_mut, s->u.var_decl.is_const, is_int_t);
                emit(fc, (RushInstr){.op = OP_INIT_CELL, .a = slot}, st, en);
                if (is_int_t) {
                    emit(fc, (RushInstr){.op = OP_COERCE_INT}, st, en);
                }
                emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = slot}, st, en);
                if (!keep_value) {
                    emit(fc, (RushInstr){.op = OP_POP}, st, en);
                }
                return true;
            }

            if (s->u.var_decl.else_count > 0) {
                RushCompiledPat *cp = compile_pat(fc, pat, true, s->u.var_decl.is_mut);
                uint16_t pidx = register_pat(fc, cp);
                size_t j_ok = emit(fc, (RushInstr){.op = OP_MATCH_PAT, .a = pidx, .b = 0}, st, en);
                size_t j_fail = j_ok;
                /* On match: bind and jump over else */
                emit(fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, st, en);
                size_t j_after = emit_jump(fc, OP_JMP, st, en);
                patch_jump(fc, j_fail, fc->chunk->code_len);
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
                begin_scope(fc);
                if (!compile_stmt_list(env, fc, s->u.var_decl.else_stmts, s->u.var_decl.else_count, false, false)) {
                    return false;
                }
                end_scope(fc);
                patch_jump(fc, j_after, fc->chunk->code_len);
                if (keep_value) {
                    emit(fc, (RushInstr){.op = OP_NULL}, st, en);
                }
                return true;
            }

            /* Simple destructuring `let (a, b) = expr` */
            RushCompiledPat *cp = compile_pat(fc, pat, true, s->u.var_decl.is_mut);
            uint16_t pidx = register_pat(fc, cp);
            emit(fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, st, en);
            if (keep_value) {
                emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            }
            return true;
        }

        case STMT_FN_DECL: {
            RushChunk *fn_chunk = NULL;
            if (!compile_fn_body(
                    env, fc, s->u.fn_decl.name,
                    s->u.fn_decl.params, s->u.fn_decl.param_count, s->u.fn_decl.ret_type,
                    s->u.fn_decl.body, s->u.fn_decl.body_count, NULL, st, en, &fn_chunk
                )) {
                return false;
            }
            fn_chunk->is_async = s->u.fn_decl.is_async;
            int slot = resolve_local(fc, s->u.fn_decl.name);
            if (slot < 0) {
                slot = (int)alloc_slot(fc, s->u.fn_decl.name, false, true, false);
            }
            emit(fc, (RushInstr){.op = OP_MAKE_CLOSURE, .b = fn_chunk->id}, st, en);
            emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = (uint16_t)slot}, st, en);
            if (!keep_value) {
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
            }
            return true;
        }

        case STMT_STRUCT_DECL: {
            RushBytecodeProgram *p = env->prog;
            if (p->struct_count == p->struct_cap) {
                p->struct_cap = p->struct_cap ? p->struct_cap * 2 : 8;
                p->structs = realloc(p->structs, p->struct_cap * sizeof(RushStructDesc));
            }
            size_t fc_cnt = s->u.struct_decl.field_count;
            const char **fnames = fc_cnt ? calloc(fc_cnt, sizeof(const char *)) : NULL;
            for (size_t i = 0; i < fc_cnt; i++) {
                fnames[i] = s->u.struct_decl.fields[i].name;
            }
            p->structs[p->struct_count++] = (RushStructDesc){
                .name = s->u.struct_decl.name,
                .fields = fnames,
                .field_count = fc_cnt,
            };
            if (keep_value) {
                emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            }
            return true;
        }

        case STMT_ENUM_DECL: {
            /* Bind enum name as a record of variant tag constructors? Simple 0-arg variants or constructor functions:
               Wait.after(...) builds Variant("After", [arg]) cleanly! Let's synthesize a record of tiny closures/variants. */
            uint16_t slot = alloc_slot(fc, s->u.enum_decl.name, false, true, false);
            for (size_t i = 0; i < s->u.enum_decl.variant_count; i++) {
                const RushEnumVariantDecl *vd = &s->u.enum_decl.variants[i];
                uint32_t kci = add_str_const(fc, vd->name, strlen(vd->name));
                emit(fc, (RushInstr){.op = OP_CONST, .b = kci}, st, en);
                if (vd->arity == 0) {
                    emit(fc, (RushInstr){.op = OP_BUILD_VARIANT, .a = 0, .b = kci}, st, en);
                } else {
                    RushChunk *vc = new_chunk(env->prog, vd->name);
                    vc->arity = (uint16_t)vd->arity;
                    vc->local_count = (uint16_t)vd->arity;
                    FnCompiler vfc = {.enclosing = NULL, .prog = env->prog, .chunk = vc};
                    for (size_t a = 0; a < vd->arity; a++) {
                        emit(&vfc, (RushInstr){.op = OP_GET_LOCAL, .a = (uint16_t)a}, st, en);
                    }
                    uint32_t tci = add_str_const(&vfc, vd->name, strlen(vd->name));
                    emit(&vfc, (RushInstr){.op = OP_BUILD_VARIANT, .a = (uint16_t)vd->arity, .b = tci}, st, en);
                    emit(&vfc, (RushInstr){.op = OP_RETURN}, st, en);
                    emit(fc, (RushInstr){.op = OP_MAKE_CLOSURE, .b = vc->id}, st, en);
                }
            }
            emit(fc, (RushInstr){.op = OP_BUILD_RECORD, .a = (uint16_t)s->u.enum_decl.variant_count}, st, en);
            emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = slot}, st, en);
            if (!keep_value) {
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
            }
            return true;
        }

        case STMT_TYPE_DECL:
            if (keep_value) {
                emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            }
            return true;

        case STMT_REGION: {
            begin_scope(fc);
            bool ok = compile_stmt_list(env, fc, s->u.region_stmt.body, s->u.region_stmt.body_count, keep_value, false);
            end_scope(fc);
            return ok;
        }

        case STMT_IMPORT: {
            const char *mname = s->u.import_stmt.module_name;
            const char *msrc = NULL;
            for (size_t i = 0; i < env->module_count; i++) {
                if (strcmp(env->modules[i].name, mname) == 0) {
                    msrc = env->modules[i].source;
                    break;
                }
            }
            if (!msrc) {
                char msg[128];
                snprintf(msg, sizeof(msg), "Unknown module '%s'", mname);
                return fail_bc(env, st, msg);
            }
            RushTokenStream mts;
            RushAstProgram mast;
            if (!rush_lex(msrc, strlen(msrc), &env->prog->interner, &mts, env->out_error, env->out_err_pos)) {
                env->had_error = true;
                return false;
            }
            if (!rush_parse(&mts, &env->prog->interner, &mast, env->out_error, env->out_err_pos)) {
                rush_tokens_free(&mts);
                env->had_error = true;
                return false;
            }
            rush_tokens_free(&mts);
            RushChunk *mchunk = NULL;
            bool ok = compile_fn_body(
                env, NULL, mname, NULL, 0, NULL, mast.stmts, mast.stmt_count, NULL, st, en, &mchunk
            );
            rush_ast_free(&mast);
            if (!ok) return false;
            uint16_t slot = alloc_slot(fc, s->u.import_stmt.alias, false, true, false);
            emit(fc, (RushInstr){.op = OP_MAKE_CLOSURE, .b = mchunk->id}, st, en);
            emit(fc, (RushInstr){.op = OP_CALL, .a = 0}, st, en);
            emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = slot}, st, en);
            if (!keep_value) {
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
            }
            return true;
        }

        case STMT_WHILE: {
            size_t loop_start = fc->chunk->code_len;
            LoopCtx lctx = {
                .depth = fc->scope_depth,
                .continue_target = loop_start,
                .break_jumps = NULL,
                .break_count = 0,
                .break_cap = 0,
                .prev = fc->loop,
            };
            fc->loop = &lctx;

            if (!compile_expr(env, fc, s->u.while_stmt.cond, false)) {
                free(lctx.break_jumps);
                fc->loop = lctx.prev;
                return false;
            }
            size_t j_exit = emit_jump(fc, OP_JMP_IF_FALSE, st, en);
            begin_scope(fc);
            if (!compile_stmt_list(env, fc, s->u.while_stmt.body, s->u.while_stmt.body_count, false, false)) {
                free(lctx.break_jumps);
                fc->loop = lctx.prev;
                return false;
            }
            end_scope(fc);
            size_t j_back = emit_jump(fc, OP_JMP, st, en);
            patch_jump(fc, j_back, loop_start);
            patch_jump(fc, j_exit, fc->chunk->code_len);
            for (size_t i = 0; i < lctx.break_count; i++) {
                patch_jump(fc, lctx.break_jumps[i], fc->chunk->code_len);
            }
            free(lctx.break_jumps);
            fc->loop = lctx.prev;
            if (keep_value) emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            return true;
        }

        case STMT_FOR: {
            if (!compile_expr(env, fc, s->u.for_stmt.iter, false)) return false;
            begin_scope(fc);
            uint16_t iter_slot = alloc_temp_slot(fc);
            emit(fc, (RushInstr){.op = OP_FOR_PREP, .a = iter_slot}, st, en);

            size_t loop_start = fc->chunk->code_len;
            size_t j_exit = emit(fc, (RushInstr){.op = OP_FOR_STEP, .a = iter_slot, .b = 0}, st, en);

            LoopCtx lctx = {
                .depth = fc->scope_depth,
                .continue_target = loop_start,
                .break_jumps = NULL,
                .break_count = 0,
                .break_cap = 0,
                .prev = fc->loop,
            };
            fc->loop = &lctx;

            if (s->u.for_stmt.pat->kind == PAT_BIND) {
                uint16_t vslot = alloc_slot(fc, s->u.for_stmt.pat->name, false, true, false);
                emit(fc, (RushInstr){.op = OP_INIT_CELL, .a = vslot}, st, en);
                emit(fc, (RushInstr){.op = OP_SET_LOCAL, .a = vslot}, st, en);
                emit(fc, (RushInstr){.op = OP_POP}, st, en);
            } else {
                RushCompiledPat *cp = compile_pat(fc, s->u.for_stmt.pat, true, false);
                uint16_t pidx = register_pat(fc, cp);
                emit(fc, (RushInstr){.op = OP_BIND_PAT, .a = pidx}, st, en);
            }

            if (!compile_stmt_list(env, fc, s->u.for_stmt.body, s->u.for_stmt.body_count, false, false)) {
                free(lctx.break_jumps);
                fc->loop = lctx.prev;
                return false;
            }

            size_t j_back = emit_jump(fc, OP_JMP, st, en);
            patch_jump(fc, j_back, loop_start);
            patch_jump(fc, j_exit, fc->chunk->code_len);
            for (size_t i = 0; i < lctx.break_count; i++) {
                patch_jump(fc, lctx.break_jumps[i], fc->chunk->code_len);
            }
            free(lctx.break_jumps);
            fc->loop = lctx.prev;
            end_scope(fc);
            if (keep_value) emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            return true;
        }

        case STMT_RETURN: {
            bool is_tail_self = false;
            if (s->u.expr) {
                bool allow_tail = !fc->chunk->coerce_return_int ||
                                  (s->u.expr->kind == EXPR_CALL && s->u.expr->u.call.callee->kind == EXPR_IDENT &&
                                   fc->self_fn_name &&
                                   strcmp(s->u.expr->u.call.callee->u.str.data, fc->self_fn_name) == 0);
                if (!compile_expr(env, fc, s->u.expr, allow_tail)) return false;
                if (fc->chunk->code_len > 0 && fc->chunk->code[fc->chunk->code_len - 1].op == OP_TAIL_CALL_SELF) {
                    is_tail_self = true;
                }
            } else {
                emit(fc, (RushInstr){.op = OP_NULL}, st, en);
            }
            if (fc->chunk->coerce_return_int && !is_tail_self) {
                emit(fc, (RushInstr){.op = OP_COERCE_INT}, st, en);
            }
            emit(fc, (RushInstr){.op = OP_RETURN}, st, en);
            return true;
        }

        case STMT_BREAK: {
            if (!fc->loop) return fail_bc(env, st, "break outside of loop");
            size_t j = emit_jump(fc, OP_JMP, st, en);
            if (fc->loop->break_count == fc->loop->break_cap) {
                fc->loop->break_cap = fc->loop->break_cap ? fc->loop->break_cap * 2 : 4;
                fc->loop->break_jumps = realloc(fc->loop->break_jumps, fc->loop->break_cap * sizeof(size_t));
            }
            fc->loop->break_jumps[fc->loop->break_count++] = j;
            return true;
        }

        case STMT_CONTINUE: {
            if (!fc->loop) return fail_bc(env, st, "continue outside of loop");
            size_t j = emit_jump(fc, OP_JMP, st, en);
            patch_jump(fc, j, fc->loop->continue_target);
            return true;
        }

        case STMT_BLOCK: {
            begin_scope(fc);
            bool ok = compile_stmt_list(env, fc, s->u.block.stmts, s->u.block.count, keep_value, false);
            end_scope(fc);
            return ok;
        }

        case STMT_IF:
        case STMT_IF_LET:
            return true;
    }
    return false;
}

static bool compile_stmt_list(
    CompileEnv *env,
    FnCompiler *fc,
    RushAstStmt *const *stmts,
    size_t count,
    bool value_expr,
    bool tail_pos
) {
    if (count == 0) {
        if (value_expr) {
            emit(fc, (RushInstr){.op = OP_NULL}, 0, 0);
        }
        return true;
    }
    hoist_fn_decls(fc, stmts, count);

    for (size_t i = 0; i < count; i++) {
        bool is_last = (i + 1 == count);
        bool keep = value_expr && is_last;
        /* Only pass tail_pos to final expression statement */
        if (keep && stmts[i]->kind == STMT_EXPR) {
            if (!compile_expr(env, fc, stmts[i]->u.expr, tail_pos)) return false;
        } else {
            if (!compile_stmt(env, fc, stmts[i], keep)) return false;
        }
    }
    return true;
}

bool rush_bc_compile(
    const RushAstProgram *ast,
    RushInterner *interner,
    const RushModuleBinding *modules,
    size_t module_count,
    RushBytecodeProgram *out,
    char **out_error,
    uint32_t *out_err_pos
) {
    memset(out, 0, sizeof(*out));
    out->interner = *interner;
    memset(interner, 0, sizeof(*interner));
    rush_heap_init(&out->const_heap, 64u * 1024u * 1024u, true);

    CompileEnv env = {
        .prog = out,
        .modules = modules,
        .module_count = module_count,
        .out_error = out_error,
        .out_err_pos = out_err_pos,
        .had_error = false,
    };

    RushChunk *main_chunk = NULL;
    if (!compile_fn_body(
            &env, NULL, "<main>", NULL, 0, NULL, ast->stmts, ast->stmt_count, NULL, 0, 0, &main_chunk
        )) {
        rush_bc_free(out);
        return false;
    }
    out->main_chunk = main_chunk;
    return true;
}

static void free_compiled_pat(RushCompiledPat *p) {
    if (!p) return;
    for (size_t i = 0; i < p->item_count; i++) {
        free_compiled_pat(p->items[i]);
    }
    free(p->items);
    for (size_t i = 0; i < p->field_count; i++) {
        free_compiled_pat(p->field_pats[i]);
    }
    free(p->field_keys);
    free(p->field_pats);
    free(p);
}

void rush_bc_free(RushBytecodeProgram *prog) {
    for (size_t i = 0; i < prog->chunk_count; i++) {
        RushChunk *c = prog->chunks[i];
        free(c->code);
        free(c->spans);
        free(c->span_ends);
        free(c->constants);
        free(c->upvalues);
        free(c->captured_locals);
        free(c->param_types);
        for (size_t p = 0; p < c->pat_len; p++) {
            free_compiled_pat(c->pats[p]);
        }
        free(c->pats);
        free(c);
    }
    free(prog->chunks);
    for (size_t i = 0; i < prog->struct_count; i++) {
        free((void *)prog->structs[i].fields);
    }
    free(prog->structs);
    rush_heap_destroy(&prog->const_heap);
    rush_interner_free(&prog->interner);
    memset(prog, 0, sizeof(*prog));
}
