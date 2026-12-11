#include "aot.h"

#include <math.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

typedef struct AotBuf {
    char *data;
    size_t len;
    size_t cap;
} AotBuf;

static void ab_printf(AotBuf *b, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static void ab_printf(AotBuf *b, const char *fmt, ...) {
    va_list ap, ap2;
    va_start(ap, fmt);
    va_copy(ap2, ap);
    int n = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (n > 0) {
        if (b->len + (size_t)n + 1 > b->cap) {
            b->cap = (b->cap ? b->cap * 2 : 1024) + (size_t)n;
            b->data = realloc(b->data, b->cap);
        }
        vsnprintf(b->data + b->len, (size_t)n + 1, fmt, ap2);
        b->len += (size_t)n;
    }
    va_end(ap2);
}

static const char *aot_c_type(const JitProgramPlan *plan, JitType t) {
    (void)plan;
    switch (t.kind) {
        case JIT_INT: return "int64_t";
        case JIT_FLOAT: return "double";
        case JIT_BOOL: return "bool";
        case JIT_NULL:
        case JIT_ARENA: return "uint64_t";
        case JIT_CLOSURE: return "uint64_t *";
        case JIT_VEC2:
        case JIT_VEC3:
        case JIT_VEC4: return "AotVec";
        case JIT_RANGE: return "AotRange";
        case JIT_PIPELINE: return "AotPipe";
        case JIT_STRUCT: return "AotStruct";
        default: return "int64_t";
    }
}

static bool emit_aot_fn(AotBuf *b, const JitProgramPlan *plan, const JitFuncSpec *sp) {
    const RushChunk *chunk = sp->chunk;
    ab_printf(b, "static %s rush_aot_fn_%u(AotCtx *ctx, uint64_t *env", aot_c_type(plan, sp->return_type), sp->spec_id);
    for (size_t i = 0; i < sp->arg_count; i++) {
        ab_printf(b, ", %s arg_%zu", aot_c_type(plan, sp->arg_types[i]), i);
    }
    ab_printf(b, ") {\n");
    ab_printf(b, "    (void)env;\n");
    ab_printf(b, "    if (ctx->depth_rem <= 0) { fprintf(stderr, \"Call stack overflow\\n\"); exit(1); }\n");
    ab_printf(b, "    ctx->depth_rem--;\n");

    /* Determine local types */
    JitType ltys[JIT_MAX_LOCALS] = {0};
    for (size_t i = 0; i < sp->arg_count; i++) ltys[i] = sp->arg_types[i];
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (!sp->states[pc].reachable) continue;
        for (uint16_t l = 0; l < chunk->local_count; l++) {
            if (sp->states[pc].local_init[l] && ltys[l].kind == JIT_VOID) {
                ltys[l] = sp->states[pc].locals[l];
            }
        }
    }
    for (uint16_t l = 0; l < chunk->local_count; l++) {
        if (sp->captured_locals[l]) {
            ab_printf(b, "    uint64_t *cap_%u = aot_alloc_cell(ctx);\n", l);
        } else if (ltys[l].kind != JIT_VOID) {
            ab_printf(b, "    %s loc_%u = {0};\n", aot_c_type(plan, ltys[l]), l);
        }
    }
    for (size_t i = 0; i < sp->arg_count; i++) {
        if (sp->captured_locals[i]) {
            ab_printf(b, "    *(%s *)cap_%zu = arg_%zu;\n", aot_c_type(plan, sp->arg_types[i]), i, i);
        } else {
            ab_printf(b, "    loc_%zu = arg_%zu;\n", i, i);
        }
    }

    /* Stack slots per static depth */
    size_t max_stack = 1;
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (sp->states[pc].reachable && sp->states[pc].stack_len + 2 > max_stack) {
            max_stack = sp->states[pc].stack_len + 2;
        }
    }

    /* Declare typed SSA-like stack temporaries per (depth, kind) via union */
    ab_printf(b, "    typedef union { int64_t i; double f; bool b; uint64_t *p; AotVec v; AotRange rng; AotPipe pip; AotStruct st; } AotSlot;\n");
    ab_printf(b, "    AotSlot s[%zu] = {0};\n", max_stack);
    ab_printf(b, "    (void)s;\n");

    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (sp->block_starts[pc]) ab_printf(b, "bb_%zu:;\n", pc);
        if (!sp->states[pc].reachable) continue;
        const JitInsnState *st = &sp->states[pc];
        RushInstr ins = chunk->code[pc];
        size_t top = st->stack_len;

        switch ((RushOpcode)ins.op) {
            case OP_CONST: {
                RushVal cv = chunk->constants[ins.b];
                if (rush_is_float(cv)) ab_printf(b, "    s[%zu].f = %.17g;\n", top, rush_as_float(cv));
                else if (rush_is_int(cv)) ab_printf(b, "    s[%zu].i = %lldLL;\n", top, (long long)rush_as_int(cv));
                else if (rush_is_bool(cv)) ab_printf(b, "    s[%zu].b = %s;\n", top, rush_as_bool(cv) ? "true" : "false");
                else ab_printf(b, "    s[%zu].i = 0;\n", top);
                break;
            }
            case OP_NULL: ab_printf(b, "    s[%zu].i = 0;\n", top); break;
            case OP_TRUE: ab_printf(b, "    s[%zu].b = true;\n", top); break;
            case OP_FALSE: ab_printf(b, "    s[%zu].b = false;\n", top); break;
            case OP_POP: break;
            case OP_DUP: ab_printf(b, "    s[%zu] = s[%zu];\n", top, top - 1); break;
            case OP_GET_LOCAL: {
                JitType t = st->locals[ins.a];
                const char *fld = t.kind == JIT_INT ? "i" : t.kind == JIT_FLOAT ? "f" : t.kind == JIT_BOOL ? "b"
                                : t.kind == JIT_CLOSURE ? "p" : t.kind == JIT_RANGE ? "rng" : t.kind == JIT_PIPELINE ? "pip"
                                : t.kind == JIT_STRUCT ? "st" : (t.kind >= JIT_VEC2 && t.kind <= JIT_VEC4) ? "v" : "i";
                if (sp->captured_locals[ins.a]) {
                    ab_printf(b, "    s[%zu].%s = *(%s *)cap_%u;\n", top, fld, aot_c_type(plan, t), ins.a);
                } else {
                    ab_printf(b, "    s[%zu].%s = loc_%u;\n", top, fld, ins.a);
                }
                break;
            }
            case OP_SET_LOCAL: {
                JitType t = st->stack[top - 1];
                const char *fld = t.kind == JIT_INT ? "i" : t.kind == JIT_FLOAT ? "f" : t.kind == JIT_BOOL ? "b"
                                : t.kind == JIT_CLOSURE ? "p" : t.kind == JIT_RANGE ? "rng" : t.kind == JIT_PIPELINE ? "pip"
                                : t.kind == JIT_STRUCT ? "st" : (t.kind >= JIT_VEC2 && t.kind <= JIT_VEC4) ? "v" : "i";
                if (sp->captured_locals[ins.a]) {
                    ab_printf(b, "    *(%s *)cap_%u = s[%zu].%s;\n", aot_c_type(plan, t), ins.a, top - 1, fld);
                } else {
                    ab_printf(b, "    loc_%u = s[%zu].%s;\n", ins.a, top - 1, fld);
                }
                break;
            }
            case OP_INIT_CELL:
                if (sp->captured_locals[ins.a]) ab_printf(b, "    cap_%u = aot_alloc_cell(ctx);\n", ins.a);
                break;
            case OP_GET_UPVAL: {
                JitType t = sp->upval_types[ins.a];
                const char *fld = t.kind == JIT_INT ? "i" : t.kind == JIT_FLOAT ? "f" : t.kind == JIT_BOOL ? "b" : "p";
                ab_printf(b, "    s[%zu].%s = *(%s *)(uintptr_t)env[%u];\n", top, fld, aot_c_type(plan, t), ins.a);
                break;
            }
            case OP_SET_UPVAL: {
                JitType t = sp->upval_types[ins.a];
                const char *fld = t.kind == JIT_INT ? "i" : t.kind == JIT_FLOAT ? "f" : t.kind == JIT_BOOL ? "b" : "p";
                ab_printf(b, "    *(%s *)(uintptr_t)env[%u] = s[%zu].%s;\n", aot_c_type(plan, t), ins.a, top - 1, fld);
                break;
            }
            case OP_ADD_LOCAL_IMM: {
                RushVal cv = chunk->constants[ins.b];
                if (st->locals[ins.a].kind == JIT_FLOAT) {
                    double d = rush_is_float(cv) ? rush_as_float(cv) : (double)rush_as_int(cv);
                    ab_printf(b, "    loc_%u += %.17g;\n    s[%zu].f = loc_%u;\n", ins.a, d, top, ins.a);
                } else {
                    int64_t iv = rush_is_int(cv) ? rush_as_int(cv) : (int64_t)rush_as_float(cv);
                    ab_printf(b, "    loc_%u += %lldLL;\n    s[%zu].i = loc_%u;\n", ins.a, (long long)iv, top, ins.a);
                }
                break;
            }
            case OP_COERCE_INT_LOCAL:
                if (st->locals[ins.a].kind == JIT_FLOAT) ab_printf(b, "    loc_%u = (double)(int64_t)loc_%u;\n", ins.a, ins.a);
                break;
            case OP_COERCE_INT:
                if (st->stack[top - 1].kind == JIT_FLOAT) ab_printf(b, "    s[%zu].i = (int64_t)s[%zu].f;\n", top - 1, top - 1);
                break;
            case OP_MAKE_CLOSURE: {
                const RushChunk *fn = plan->bc->chunks[ins.b];
                if (fn->upval_len == 0) {
                    ab_printf(b, "    s[%zu].p = NULL;\n", top);
                } else {
                    ab_printf(b, "    { uint64_t *ce = aot_alloc_cells(ctx, %zu);\n", fn->upval_len);
                    for (size_t ui = 0; ui < fn->upval_len; ui++) {
                        RushUpvalDesc d = fn->upvalues[ui];
                        if (d.is_local) ab_printf(b, "      ce[%zu] = (uint64_t)(uintptr_t)cap_%u;\n", ui, d.index);
                        else ab_printf(b, "      ce[%zu] = env[%u];\n", ui, d.index);
                    }
                    ab_printf(b, "      s[%zu].p = ce; }\n", top);
                }
                break;
            }
            case OP_ADD: case OP_SUB: case OP_MUL: case OP_DIV: case OP_MOD: case OP_POW: {
                JitType l = st->stack[top - 2], r = st->stack[top - 1];
                if (l.kind >= JIT_VEC2 && l.kind <= JIT_VEC4 && r.kind == l.kind) {
                    const char *opfn = ins.op == OP_ADD ? "aot_vadd" : ins.op == OP_SUB ? "aot_vsub" : ins.op == OP_MUL ? "aot_vmul" : "aot_vdiv";
                    ab_printf(b, "    s[%zu].v = %s(s[%zu].v, s[%zu].v);\n", top - 2, opfn, top - 2, top - 1);
                } else if (l.kind >= JIT_VEC2 && l.kind <= JIT_VEC4) {
                    char rs[32];
                    snprintf(rs, sizeof(rs), r.kind == JIT_INT ? "(double)s[%zu].i" : "s[%zu].f", top - 1);
                    ab_printf(b, "    s[%zu].v = %s(s[%zu].v, %s);\n", top - 2,
                              ins.op == OP_MUL ? "aot_vscale" : "aot_vdiv_s", top - 2, rs);
                } else if (r.kind >= JIT_VEC2 && r.kind <= JIT_VEC4) {
                    char ls[32];
                    snprintf(ls, sizeof(ls), l.kind == JIT_INT ? "(double)s[%zu].i" : "s[%zu].f", top - 2);
                    ab_printf(b, "    s[%zu].v = aot_vscale(s[%zu].v, %s);\n", top - 2, top - 1, ls);
                } else {
                    bool do_int = (l.kind == JIT_INT && r.kind == JIT_INT) ||
                                  (l.kind == JIT_INT && r.kind == JIT_FLOAT && st->stack_exact_int[top - 1] && ins.op != OP_POW) ||
                                  (r.kind == JIT_INT && l.kind == JIT_FLOAT && st->stack_exact_int[top - 2] && ins.op != OP_POW);
                    if (do_int) {
                        const char *lop = l.kind == JIT_INT ? "i" : "f";
                        const char *rop = r.kind == JIT_INT ? "i" : "f";
                        const char *cop = ins.op == OP_ADD ? "+" : ins.op == OP_SUB ? "-" : ins.op == OP_MUL ? "*" : ins.op == OP_DIV ? "/" : "%";
                        ab_printf(b, "    s[%zu].i = (int64_t)s[%zu].%s %s (int64_t)s[%zu].%s;\n",
                                  top - 2, top - 2, lop, cop, top - 1, rop);
                    } else {
                        char ls[32], rs[32];
                        snprintf(ls, sizeof(ls), l.kind == JIT_INT ? "(double)s[%zu].i" : "s[%zu].f", top - 2);
                        snprintf(rs, sizeof(rs), r.kind == JIT_INT ? "(double)s[%zu].i" : "s[%zu].f", top - 1);
                        if (ins.op == OP_MOD) ab_printf(b, "    s[%zu].f = aot_fmod(%s, %s);\n", top - 2, ls, rs);
                        else if (ins.op == OP_POW) ab_printf(b, "    s[%zu].f = pow(%s, %s);\n", top - 2, ls, rs);
                        else {
                            const char *cop = ins.op == OP_ADD ? "+" : ins.op == OP_SUB ? "-" : ins.op == OP_MUL ? "*" : "/";
                            ab_printf(b, "    s[%zu].f = %s %s %s;\n", top - 2, ls, cop, rs);
                        }
                    }
                }
                break;
            }
            case OP_EQ: case OP_NEQ: case OP_LT: case OP_LE: case OP_GT: case OP_GE: {
                JitType l = st->stack[top - 2], r = st->stack[top - 1];
                const char *cop = ins.op == OP_EQ ? "==" : ins.op == OP_NEQ ? "!=" : ins.op == OP_LT ? "<" : ins.op == OP_LE ? "<=" : ins.op == OP_GT ? ">" : ">=";
                const char *lf = l.kind == JIT_INT ? "i" : l.kind == JIT_FLOAT ? "f" : "b";
                const char *rf = r.kind == JIT_INT ? "i" : r.kind == JIT_FLOAT ? "f" : "b";
                ab_printf(b, "    s[%zu].b = (s[%zu].%s %s s[%zu].%s);\n", top - 2, top - 2, lf, cop, top - 1, rf);
                break;
            }
            case OP_JMP: ab_printf(b, "    goto bb_%u;\n", ins.b); break;
            case OP_JMP_IF_FALSE: ab_printf(b, "    if (!s[%zu].b) goto bb_%u;\n", top - 1, ins.b); break;
            case OP_JMP_IF_TRUE: ab_printf(b, "    if (s[%zu].b) goto bb_%u;\n", top - 1, ins.b); break;
            case OP_JMP_IF_FALSE_PEEK: ab_printf(b, "    if (!s[%zu].b) goto bb_%u;\n", top - 1, ins.b); break;
            case OP_JMP_IF_TRUE_PEEK: ab_printf(b, "    if (s[%zu].b) goto bb_%u;\n", top - 1, ins.b); break;
            case OP_REQUIRE_BOOL: break;
            case OP_FOR_PREP:
                ab_printf(b, "    loc_%u = s[%zu].rng;\n", ins.a, top - 1);
                break;
            case OP_FOR_STEP:
                ab_printf(b, "    if (!(loc_%u.step > 0.0 ? loc_%u.cur < loc_%u.end : loc_%u.cur > loc_%u.end)) goto bb_%u;\n",
                          ins.a, ins.a, ins.a, ins.a, ins.a, ins.b);
                ab_printf(b, "    s[%zu].f = loc_%u.cur;\n    loc_%u.cur += loc_%u.step;\n", top, ins.a, ins.a, ins.a);
                break;
            case OP_BUILD_STRUCT: {
                const JitStructLayout *sl = &plan->structs[ins.a];
                size_t base = top - sl->desc->field_count;
                ab_printf(b, "    { AotStruct tmp = {0};\n");
                for (size_t fi = 0; fi < sl->desc->field_count; fi++) {
                    JitType ft = sl->field_types[fi];
                    if (ft.kind == JIT_VEC3 || ft.kind == JIT_VEC2 || ft.kind == JIT_VEC4) {
                        size_t n = rush_jit_type_slots(plan, ft);
                        for (size_t k = 0; k < n; k++) {
                            ab_printf(b, "      tmp.f[%u] = s[%zu].v.v[%zu];\n", (unsigned)(sl->field_offsets[fi] + k), base + fi, k);
                        }
                    } else if (ft.kind == JIT_FLOAT) {
                        ab_printf(b, "      tmp.f[%u] = s[%zu].f;\n", (unsigned)sl->field_offsets[fi], base + fi);
                    } else {
                        ab_printf(b, "      tmp.i[%u] = s[%zu].i;\n", (unsigned)sl->field_offsets[fi], base + fi);
                    }
                }
                ab_printf(b, "      s[%zu].st = tmp; }\n", base);
                break;
            }
            case OP_GET_FIELD: {
                JitType obj_ty = st->stack[top - 1];
                if (obj_ty.kind == JIT_STRUCT) {
                    const JitResolvedOp *ro = &sp->resolved[pc];
                    if (ro->field_type.kind >= JIT_VEC2 && ro->field_type.kind <= JIT_VEC4) {
                        ab_printf(b, "    { AotVec tv = {.dim = %u};\n",
                                  ro->field_type.kind == JIT_VEC2 ? 2u : ro->field_type.kind == JIT_VEC3 ? 3u : 4u);
                        for (uint16_t k = 0; k < ro->field_slot_count; k++) {
                            ab_printf(b, "      tv.v[%u] = s[%zu].st.f[%u];\n", k, top - 1, ro->field_slot_offset + k);
                        }
                        ab_printf(b, "      s[%zu].v = tv; }\n", top - 1);
                    } else if (ro->field_type.kind == JIT_FLOAT) {
                        ab_printf(b, "    s[%zu].f = s[%zu].st.f[%u];\n", top - 1, top - 1, ro->field_slot_offset);
                    } else {
                        ab_printf(b, "    s[%zu].i = s[%zu].st.i[%u];\n", top - 1, top - 1, ro->field_slot_offset);
                    }
                }
                break;
            }
            case OP_CALL_SELF:
            case OP_TAIL_CALL_SELF:
            case OP_CALL:
            case OP_TAIL_CALL: {
                bool is_method = (ins.op == OP_CALL || ins.op == OP_TAIL_CALL);
                size_t c_argc = ins.a;
                size_t base = is_method ? (top - c_argc - 1) : (top - c_argc);
                const JitResolvedOp *ro = &sp->resolved[pc];
                uint32_t tid = (ro->kind == JIT_RES_SELF) ? sp->spec_id : (uint32_t)ro->target_spec_id;
                const JitFuncSpec *ts = plan->specs[tid];
                const char *rfld = ts->return_type.kind == JIT_INT ? "i" : ts->return_type.kind == JIT_FLOAT ? "f" : ts->return_type.kind == JIT_BOOL ? "b" : "p";
                if (is_method) ab_printf(b, "    s[%zu].%s = rush_aot_fn_%u(ctx, s[%zu].p", base, rfld, tid, base);
                else ab_printf(b, "    s[%zu].%s = rush_aot_fn_%u(ctx, env", base, rfld, tid);
                size_t arg_start = is_method ? base + 1 : base;
                for (size_t i = 0; i < c_argc; i++) {
                    JitType at = ts->arg_types[i];
                    const char *af = at.kind == JIT_INT ? "i" : at.kind == JIT_FLOAT ? "f" : at.kind == JIT_BOOL ? "b" : "p";
                    ab_printf(b, ", s[%zu].%s", arg_start + i, af);
                }
                ab_printf(b, ");\n");
                break;
            }
            case OP_CALL_BUILTIN: {
                size_t c_argc = ins.a;
                size_t base = top - c_argc;
                const JitResolvedOp *ro = &sp->resolved[pc];
                if (ro->kind == JIT_RES_ARENA_RUN) {
                    if (ro->arena_cost > ro->arena_cap) {
                        ab_printf(b, "    fprintf(stderr, \"Region cell budget exceeded\\n\"); exit(1);\n");
                    } else {
                        uint32_t tid = (uint32_t)ro->target_spec_id;
                        const JitFuncSpec *ts = plan->specs[tid];
                        const char *rf = ts->return_type.kind == JIT_FLOAT ? "f" : "i";
                        ab_printf(b, "    s[%zu].%s = rush_aot_fn_%u(ctx, s[%zu].p);\n", base, rf, tid, base + 1);
                    }
                    break;
                }
                if (ro->kind == JIT_RES_PIPELINE_FOLD) {
                    JitType seq = ro->pipeline_seq;
                    const JitFuncSpec *fsp = plan->specs[ro->fold_spec_id];
                    const char *af = fsp->return_type.kind == JIT_FLOAT ? "f" : "i";
                    ab_printf(b, "    {\n      AotPipe pp = s[%zu].pip;\n", base);
                    if (ro->acc_type.kind == JIT_INT && fsp->return_type.kind == JIT_FLOAT) {
                        ab_printf(b, "      double acc = (double)s[%zu].i;\n", base + 1);
                    } else {
                        ab_printf(b, "      %s acc = s[%zu].%s;\n", aot_c_type(plan, fsp->return_type), base + 1, af);
                    }
                    ab_printf(b, "      uint64_t *fenv = s[%zu].p;\n", base + 2);
                    ab_printf(b, "      for (double it = pp.rng.cur; pp.rng.step > 0 ? it < pp.rng.end : it > pp.rng.end; it += pp.rng.step) {\n");
                    ab_printf(b, "        double elem = it;\n");
                    for (uint8_t si = 0; si < seq.stage_count; si++) {
                        const JitPipelineStage *st_i = &seq.stages[si];
                        if (st_i->kind == PIPE_STAGE_MAP) {
                            ab_printf(b, "        elem = rush_aot_fn_%d(ctx, pp.envs[%u], elem);\n", st_i->spec_id, si);
                        } else {
                            ab_printf(b, "        if (!rush_aot_fn_%d(ctx, pp.envs[%u], elem)) continue;\n", st_i->spec_id, si);
                        }
                    }
                    ab_printf(b, "        acc = rush_aot_fn_%d(ctx, fenv, acc, elem);\n", ro->fold_spec_id);
                    ab_printf(b, "      }\n      s[%zu].%s = acc;\n    }\n", base, af);
                    break;
                }
                RushBuiltinId bid = ro->builtin_id;
                if (bid == BUILTIN_SIN) ab_printf(b, "    s[%zu].f = sin(s[%zu].f);\n", base, base);
                else if (bid == BUILTIN_COS) ab_printf(b, "    s[%zu].f = cos(s[%zu].f);\n", base, base);
                else if (bid == BUILTIN_SQRT) ab_printf(b, "    s[%zu].f = sqrt(s[%zu].f);\n", base, base);
                else if (bid == BUILTIN_VEC3) {
                    ab_printf(b, "    s[%zu].v = (AotVec){.v = {s[%zu].f, s[%zu].f, s[%zu].f, 0.0}, .dim = 3};\n",
                              base, base, base + 1, base + 2);
                } else if (bid == BUILTIN_VEC2) {
                    ab_printf(b, "    s[%zu].v = (AotVec){.v = {s[%zu].f, s[%zu].f, 0.0, 0.0}, .dim = 2};\n",
                              base, base, base + 1);
                } else if (bid == BUILTIN_DOT) {
                    ab_printf(b, "    s[%zu].f = aot_vdot(s[%zu].v, s[%zu].v);\n", base, base, base + 1);
                } else if (bid == BUILTIN_RANGE_ITER) {
                    ab_printf(b, "    s[%zu].pip = (AotPipe){.rng = {s[%zu].f, s[%zu].f, %s}};\n",
                              base, base, base + 1, c_argc == 3 ? "s[base+2].f" : "1.0");
                } else if (bid == BUILTIN_MAP || bid == BUILTIN_FILTER) {
                    JitType seq = st->stack[base];
                    size_t idx = seq.kind == JIT_PIPELINE ? seq.stage_count : 0;
                    ab_printf(b, "    s[%zu].pip.envs[%zu] = s[%zu].p;\n", base, idx, base + 1);
                } else if (bid == BUILTIN_ARENA) {
                    ab_printf(b, "    s[%zu].i = 0;\n", base);
                }
                break;
            }
            case OP_RETURN: {
                JitType rt = sp->return_type;
                const char *rf = rt.kind == JIT_INT ? "i" : rt.kind == JIT_FLOAT ? "f" : rt.kind == JIT_BOOL ? "b" : rt.kind == JIT_CLOSURE ? "p" : "v";
                ab_printf(b, "    ctx->depth_rem++;\n    return s[%zu].%s;\n", top - 1, rf);
                break;
            }
            default:
                return false;
        }
    }
    ab_printf(b, "}\n\n");
    return true;
}

static bool emit_aot_program_c(const JitProgramPlan *plan, AotBuf *b) {
    ab_printf(b,
        "#include <math.h>\n#include <stdbool.h>\n#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n"
        "#if defined(__aarch64__)\n#include <arm_neon.h>\n#elif defined(__x86_64__)\n#include <immintrin.h>\n#endif\n\n"
        "typedef struct { double v[4]; uint32_t dim; } AotVec;\n"
        "typedef struct { double cur, end, step; } AotRange;\n"
        "typedef struct { AotRange rng; uint64_t *envs[8]; } AotPipe;\n"
        "typedef struct { union { double f[8]; int64_t i[8]; }; } AotStruct;\n"
        "typedef struct { int64_t steps_rem, depth_rem; uint64_t cells[256]; size_t bump; } AotCtx;\n\n"
        "static inline uint64_t *aot_alloc_cell(AotCtx *c) { return c->bump < 256 ? &c->cells[c->bump++] : calloc(1, 8); }\n"
        "static inline uint64_t *aot_alloc_cells(AotCtx *c, size_t n) { if (c->bump + n <= 256) { uint64_t *p = &c->cells[c->bump]; c->bump += n; return p; } return calloc(n, 8); }\n"
        "static inline double aot_fmod(double a, double b) { if (fabs(a) <= 9007199254740991.0 && fabs(b) <= 9007199254740991.0 && trunc(a) == a && trunc(b) == b) return copysign((double)((int64_t)a %% (int64_t)b), a); return fmod(a, b); }\n"
        "static inline AotVec aot_vadd(AotVec a, AotVec b) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]+b.v[i]; return r; }\n"
        "static inline AotVec aot_vsub(AotVec a, AotVec b) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]-b.v[i]; return r; }\n"
        "static inline AotVec aot_vmul(AotVec a, AotVec b) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]*b.v[i]; return r; }\n"
        "static inline AotVec aot_vdiv(AotVec a, AotVec b) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]/b.v[i]; return r; }\n"
        "static inline AotVec aot_vscale(AotVec a, double s) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]*s; return r; }\n"
        "static inline AotVec aot_vdiv_s(AotVec a, double s) { AotVec r = {.dim = a.dim}; for (uint32_t i=0;i<a.dim;i++) r.v[i]=a.v[i]/s; return r; }\n"
        "static inline double aot_vdot(AotVec a, AotVec b) {\n"
        "#if defined(__aarch64__)\n"
        "  float64x2_t p = vmulq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&b.v[0]));\n"
        "  if (a.dim == 2) return vgetq_lane_f64(p, 0) + vgetq_lane_f64(p, 1);\n"
        "  if (a.dim == 3) return vgetq_lane_f64(p, 0) + vgetq_lane_f64(p, 1) + a.v[2]*b.v[2];\n"
        "  return vpaddd_f64(vfmaq_f64(p, vld1q_f64(&a.v[2]), vld1q_f64(&b.v[2])));\n"
        "#else\n"
        "  double s = 0.0; for (uint32_t i=0;i<a.dim;i++) s += a.v[i]*b.v[i]; return s;\n"
        "#endif\n"
        "}\n\n"
    );

    /* Forward declarations */
    for (size_t i = 0; i < plan->spec_count; i++) {
        const JitFuncSpec *sp = plan->specs[i];
        ab_printf(b, "static %s rush_aot_fn_%u(AotCtx *ctx, uint64_t *env", aot_c_type(plan, sp->return_type), sp->spec_id);
        for (size_t a = 0; a < sp->arg_count; a++) {
            ab_printf(b, ", %s arg_%zu", aot_c_type(plan, sp->arg_types[a]), a);
        }
        ab_printf(b, ");\n");
    }
    ab_printf(b, "\n");

    for (size_t i = 0; i < plan->spec_count; i++) {
        if (!emit_aot_fn(b, plan, plan->specs[i])) return false;
    }

    const JitFuncSpec *msp = plan->specs[plan->main_spec_id];
    ab_printf(b, "int main(void) {\n    AotCtx ctx = {.steps_rem = 10000000LL, .depth_rem = 512LL};\n");
    ab_printf(b, "    %s res = rush_aot_fn_%d(&ctx, NULL);\n", aot_c_type(plan, msp->return_type), plan->main_spec_id);
    if (msp->return_type.kind == JIT_INT) {
        ab_printf(b, "    printf(\"%%lld\\n\", (long long)res);\n");
    } else if (msp->return_type.kind == JIT_FLOAT) {
        ab_printf(b, "    printf(\"%%.15g\\n\", res);\n");
    } else if (msp->return_type.kind == JIT_BOOL) {
        ab_printf(b, "    printf(\"%%s\\n\", res ? \"true\" : \"false\");\n");
    } else if (msp->return_type.kind >= JIT_VEC2 && msp->return_type.kind <= JIT_VEC4) {
        ab_printf(b, "    printf(\"vec%%u(... )\\n\", res.dim);\n");
    } else {
        ab_printf(b, "    printf(\"null\\n\");\n");
    }
    ab_printf(b, "    return 0;\n}\n");
    return true;
}

bool rush_aot_emit_and_build(
    const char *source,
    const RushBytecodeProgram *bc,
    const JitProgramPlan *plan,
    const char *output_path,
    char **out_error
) {
    (void)bc;
    AotBuf buf = {0};
    bool ok_emit = plan ? emit_aot_program_c(plan, &buf) : false;
    if (!ok_emit) {
        free(buf.data);
        if (out_error) *out_error = strdup("AOT emission currently supports JIT-eligible programs");
        (void)source;
        return false;
    }

    char c_path[512];
    snprintf(c_path, sizeof(c_path), "%s.rush_aot.c", output_path);
    FILE *f = fopen(c_path, "wb");
    if (!f) {
        free(buf.data);
        if (out_error) *out_error = strdup("Failed to create temporary C file for AOT compilation");
        return false;
    }
    fwrite(buf.data, 1, buf.len, f);
    fclose(f);
    free(buf.data);

    pid_t pid = fork();
    if (pid == 0) {
        execlp(
            "clang",
            "clang",
            "-std=c23",
            "-O3",
#if RUSH_ARCH_ARM64
            "-mcpu=native",
#elif RUSH_ARCH_ARM32
            "-march=armv7-a",
#else
            "-march=x86-64-v3",
            "-mavx2",
            "-mfma",
#endif
            "-fno-math-errno",
            c_path,
            "-lm",
            "-o",
            output_path,
            (char *)NULL
        );
        _exit(127);
    }
    int status = 0;
    waitpid(pid, &status, 0);
    unlink(c_path);
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        if (out_error) *out_error = strdup("clang AOT compilation failed");
        return false;
    }
    return true;
}
